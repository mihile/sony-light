"""Build our standalone function for Cortex-M4 and test on emulated reports."""
from pathlib import Path
import argparse
import struct
import subprocess
import tempfile

from replay import Bud, Galaxy, require, m, Uc, UC_ARCH_ARM, UC_MODE_THUMB, UC_MODE_MCLASS

CODE, STOP, BUF, META = 0x100000, 0x100800, 0x200000, 0x200100


def compile_function(tools):
    src = Path(__file__).with_name("pd40.c")
    with tempfile.TemporaryDirectory() as tmp:
        elf, text = Path(tmp) / "pd40.elf", Path(tmp) / "pd40.text"
        subprocess.run([tools / "arm-none-eabi-gcc", "-mcpu=cortex-m4", "-mthumb",
                        "-Os", "-std=c11", "-Wall", "-Wextra", "-Werror", "-ffreestanding",
                        "-nostdlib", "-Wl,-Ttext=0x100000,-e,xm4_prefer_40ms", src, "-o", elf],
                       check=True)
        subprocess.run([tools / "arm-none-eabi-objcopy", "-O", "binary", "-j", ".text",
                        elf, text], check=True)
        entry = struct.unpack_from("<I", elf.read_bytes(), 24)[0]
        code = text.read_bytes()
        require(CODE <= entry < CODE + len(code) < STOP, "unexpected entry point")
        return entry, code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tools", type=Path, required=True)
    parser.add_argument("--galaxy", type=Path, required=True)
    parser.add_argument("sections", nargs="+", type=Path)
    args = parser.parse_args()
    entry, code = compile_function(args.tools)
    phone = Galaxy(args.galaxy.read_bytes())
    u = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
    u.mem_map(CODE, 0x1000)
    u.mem_map(BUF, 0x2000)
    u.mem_write(CODE, code)

    def check(original, expected, octets, rate=48000, frame=10000, sink=True,
              enabled=True, length=17):
        tail = b"guard"
        u.mem_write(BUF, original + tail)
        u.mem_write(META, struct.pack("<IIHBB", rate, frame, octets, sink, enabled))
        u.reg_write(m.UC_ARM_REG_SP, BUF + 0x1f00)
        u.reg_write(m.UC_ARM_REG_R0, BUF)
        u.reg_write(m.UC_ARM_REG_R1, length)
        u.reg_write(m.UC_ARM_REG_R2, META)
        u.reg_write(m.UC_ARM_REG_LR, STOP | 1)
        u.emu_start(entry | 1, STOP, count=500)
        require(u.reg_read(m.UC_ARM_REG_PC) == STOP, "unexpected stop")
        require(u.reg_read(m.UC_ARM_REG_R0) == (original != expected), "return value mismatch")
        require(u.mem_read(BUF, len(expected + tail)) == expected + tail, "output mismatch")

    for path in args.sections:
        bud = Bud(path.read_bytes())
        for latency, octets in [(1, 100), (3, 120)]:
            _, stock, trial = bud.preference_test(latency, 1, octets)
            check(stock, trial, octets)
            require(phone.select(stock, stock) == 20000 and phone.select(trial, trial) == 40000,
                    "unexpected Galaxy decision")
            check(trial, trial, octets)
            check(stock, stock, octets, length=16)
            check(stock, stock, octets, sink=False)
            check(stock, stock, octets, enabled=False)
            check(stock, stock, octets, rate=32000)
            check(stock, stock, octets, frame=7500)
            check(stock, stock, 155)
            for i in (2, 3, 5, 8, 11, 14):
                other = stock[:i] + bytes([stock[i] ^ 1]) + stock[i+1:]
                check(other, other, octets)
            print(bud.build.version, octets, "octets: 14 ARM checks passed, selector 20000 -> 40000 us")


if __name__ == "__main__":
    main()
