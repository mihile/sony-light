"""Build a freestanding ARM component. Optionally exercise the 2.3.1 GATT lab."""
import argparse
import os
from pathlib import Path
import hashlib
import subprocess
import sys
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
DEFAULT_OUT = HERE.parents[1] / "target" / "xm4-ncasm"
APP_MODULE = Path("project/mdr/apps/main_app/src/sony_light_nc")
COMPONENT = ("ncasm.c", "ncasm.h", "gatt.c", "gatt.h", "module.mk")


def default_tools():
    sdk = Path(os.environ.get("ANDROID_SDK_ROOT") or os.environ.get("ANDROID_HOME")
               or Path.home() / "Android/Sdk")
    return sdk / "ndk/29.0.14206865/toolchains/llvm/prebuilt/windows-x86_64/bin"


def build(tools, out, lab, *, gnu=False, source=HERE):
    out.mkdir(parents=True, exist_ok=True)

    def run(tool, *args):
        if gnu:
            tool = "arm-none-eabi-" + {"clang": "gcc", "ld.lld": "ld"}.get(
                tool, tool.removeprefix("llvm-"))
        return subprocess.check_output([tools / tool, *args], text=True, cwd=out)

    def compile_c(name):
        target = [] if gnu else ["--target=arm-none-eabi"]
        run("clang", *target, "-mcpu=cortex-m4", "-mthumb", "-mfloat-abi=soft",
            "-ffreestanding", "-std=c11", "-Os" if gnu else "-Oz",
            "-ffunction-sections", "-fdata-sections", "-Wall", "-Wextra", "-Werror",
            "-c", source / (name + ".c"), "-o", name + ".o")

    compiler = run("clang", "--version").splitlines()[0]
    print(compiler)
    if gnu and run("clang", "-dumpmachine").strip() != "arm-none-eabi":
        raise ValueError("Expected a bare-metal ARM GCC toolchain")
    for name in ("ncasm", "gatt"):
        compile_c(name)
    archive = "libxm4_nc.a"
    run("llvm-ar", "rcsD", archive, "ncasm.o", "gatt.o")
    if run("llvm-ar", "t", archive).splitlines() != ["ncasm.o", "gatt.o"]:
        raise ValueError("Unexpected archive contents")
    run("ld.lld", "-r", "--whole-archive", archive, "-o", "linked.o")
    if run("llvm-nm", "-u", "linked.o").strip():
        raise ValueError("Unresolved component symbols")
    exported = {line.split()[-1] for line in run("llvm-nm", "-g", "--defined-only",
                                                 "linked.o").splitlines() if line.strip()}
    expected = {"nc_read", "nc_write", "nc_capture", "nc_dispatch", "nc_install_resolver",
                "nc_audio_tick", "nc_app_message", "nc_le_table"}
    if exported != expected:
        raise ValueError(f"Component export mismatch: {exported ^ expected}")
    print(run("llvm-size", "linked.o").strip())
    print("ARM component:", out / archive)
    if not lab:
        return

    compile_c("test_port")
    (out / "lab.ld").write_text("""
        PHDRS {
            code PT_LOAD FLAGS(5);
            state PT_LOAD FLAGS(6);
        }
        SECTIONS {
            . = 0x100000;
            .lab : { *(.text*) *(.rodata*) } :code
            .data : { *(.data*) } :state
            ASSERT(SIZEOF(.data) == 0, "Lab loader expects zero initialized state")
            .bss : { *(.bss*) } :state
            ASSERT(. < 0x101000, "Lab overlaps emulator exit")
            /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
        }
    """, encoding="ascii")
    run("ld.lld", "--entry=nc_le_table", "-T", "lab.ld", "test_port.o", archive,
        "-o", "lab.elf")
    if run("llvm-nm", "-u", "lab.elf").strip():
        raise ValueError("Unresolved lab references")
    run("llvm-objcopy", "-O", "binary", "--only-section=.lab", "lab.elf", "lab.section")
    names = {name: int(addr, 16) for addr, kind, name in
             (s.split() for s in run("llvm-nm", "lab.elf").splitlines()) if kind in "Tt"}
    return (out / "lab.section").read_bytes(), names


def export_sources(tools, out, gnu):
    """Export only component sources and verify a clean rebuild from the ZIP."""
    package = out / "xm4-nc-source.zip"
    files = {(APP_MODULE / name).as_posix(): (HERE / name).read_bytes() for name in COMPONENT}
    files["INTEGRATION.md"] = (HERE / "INTEGRATION.md").read_bytes()
    hashes = "".join(f"{hashlib.sha256(data).hexdigest()}  {name}\n"
                     for name, data in sorted(files.items()))
    files["SHA256SUMS"] = hashes.encode("ascii")
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        work = Path(tmp)
        candidate = work / package.name
        with zipfile.ZipFile(candidate, "w") as z:
            for name, data in sorted(files.items()):
                z.writestr(zipfile.ZipInfo(name), data)
        with zipfile.ZipFile(candidate) as z:
            for name, data in files.items():
                if z.read(name) != data:
                    raise ValueError(f"Source differs: {name}")
                z.extract(name, work)
        build(tools, work / "check", False, gnu=gnu, source=work / APP_MODULE)
        ref = (out / "libxm4_nc.a").read_bytes()
        if ref != (work / "check" / "libxm4_nc.a").read_bytes():
            raise ValueError("Exported sources did not reproduce the component")
        candidate.replace(package)
    print("Verified source ZIP:", package)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without -O")
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--llvm", type=Path, default=default_tools())
    group.add_argument("--gnu", type=Path, help="directory with arm-none-eabi-gcc and binutils")
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--image", type=Path, help="local unmodified 2.3.1 sec4 for emulation")
    parser.add_argument("--core", type=Path, help="sony_mdr_core rlib for the 120 app vectors")
    parser.add_argument("--export", action="store_true", help="export and rebuild the source integration ZIP")
    args = parser.parse_args()
    if args.core and not args.image:
        parser.error("--core needs --image")
    tools = (args.gnu or args.llvm).resolve()
    out = args.out.resolve()
    if args.gnu and args.out == DEFAULT_OUT:
        out = out / "gnu"
    module = build(tools, out, args.image is not None, gnu=args.gnu is not None)
    if args.image:
        sys.dont_write_bytecode = True
        from test_gatt import verify
        verify(args.image, tools, module, args.core)
    if args.export:
        export_sources(tools, out, args.gnu is not None)
