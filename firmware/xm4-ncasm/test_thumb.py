"""Run the NC adapter and the local WF-1000XM4 handler in isolation."""
from dataclasses import dataclass
import argparse
import hashlib
from pathlib import Path
import struct
import re
import subprocess
import tempfile

from unicorn import Uc, UC_ARCH_ARM, UC_MODE_MCLASS, UC_MODE_THUMB, UC_HOOK_CODE
from unicorn.arm_const import (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3,
                               UC_ARM_REG_LR, UC_ARM_REG_SP, UC_ARM_REG_PC)

FLASH, RAM, NC = 0x082FE000, 0x14200000, 0x14203694
MODULE, STOP, CTX, BUF = 0x100000, 0x101000, 0x200000, 0x200100
ATT, JOB, SESSION = CTX + 0x200, CTX + 0x300, 0x10001


@dataclass(frozen=True)
class Firmware:
    version: str
    handler: int
    get_fields: int
    send: int
    post: int
    copy: int
    external: tuple


IMAGES = {
    "2e6c935214529642b664394cf83884515dbb29354376f144ca70dfe31d9729f6": Firmware(
        "2.1.0", 0x083EDD9C, 0x083D3C54, 0x083EBABC, 0x083BA3F0, 0x084B1A38,
        (0x084B1818, 0x083F1388, 0x083CF528, 0x083B4524, 0x083B18C4, 0x083CF788)),
    "6160f3900502747410e423bf476966424e51174750fb9d835ba31f4ecabbe23e": Firmware(
        "2.3.1", 0x083EDDB4, 0x083D3C24, 0x083EBAD4, 0x083BA3C0, 0x084B1600,
        (0x084B1B40, 0x083F13A0, 0x083CF4F8, 0x083B44F4, 0x083B1894, 0x083CF758)),
}


def build(tools):
    with tempfile.TemporaryDirectory() as tmp:
        obj = Path(tmp) / "nc.o"
        elf = Path(tmp) / "nc.elf"
        code = Path(tmp) / "nc.text"
        def run(name, *args):
            return subprocess.check_output([tools / name, *args], text=True)
        run("clang", "--target=arm-none-eabi", "-mcpu=cortex-m4", "-mthumb",
            "-ffreestanding", "-Oz", "-Wall", "-Werror", "-c",
            Path(__file__).with_name("ncasm.c"), "-o", obj)
        run("ld.lld", "--entry=nc_dispatch", f"-Ttext={MODULE:#x}", obj, "-o", elf)
        if ".rel.text" in run("llvm-readobj", "-r", elf) or run("llvm-nm", "-u", elf).strip():
            raise ValueError("Unexpected external references")
        run("llvm-objcopy", "-O", "binary", "--only-section=.text", elf, code)
        entries = {name: int(addr, 16) for addr, kind, name in
                   (s.split() for s in run("llvm-nm", elf).splitlines()) if kind == "T"}
        return code.read_bytes(), entries


class Lab:
    def __init__(self, image, tools, module=None):
        data = image.read_bytes()
        fw = self.fw = IMAGES.get(hashlib.sha256(data).hexdigest())
        if fw is None:
            raise ValueError("Expected the unmodified XM4 2.1.0 or 2.3.1 sec4 image")
        print("Testing WF-1000XM4", fw.version)
        code, self.entries = module if module is not None else build(tools)
        u = self.u = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        u.mem_map(FLASH, len(data))
        u.mem_write(FLASH, data)
        u.mem_map(RAM, 0x40000)
        u.mem_map(MODULE, 0x2000)
        u.mem_write(MODULE, code)
        u.mem_map(CTX, 0x10000)
        self.events = []
        self.native_events = fw.version == "2.3.1"
        self.sent = []
        self.trace = []
        # No physical DSP, peer, persistence, log sink or RTOS in this test.
        self.stubs = {*fw.external, fw.post, fw.send, fw.copy}
        u.hook_add(UC_HOOK_CODE, self.step)

    def step(self, u, pc, size, _):
        self.trace.append(pc)
        if pc not in self.stubs:
            return
        a, b, c = [u.reg_read(r) for r in (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2)]
        if pc == self.fw.post:
            self.events.append(a)
            if self.native_events:
                return
        elif pc == self.fw.send:
            self.sent.append(bytes(u.mem_read(a, b)))
        elif pc == self.fw.copy:
            u.mem_write(a, bytes(u.mem_read(b, c)))
        u.reg_write(UC_ARM_REG_R0, 0)
        u.reg_write(UC_ARM_REG_PC, u.reg_read(UC_ARM_REG_LR))

    def call(self, func, a, b, c, d=0):
        u = self.u
        self.trace.clear()
        for reg, value in [(UC_ARM_REG_R0, a), (UC_ARM_REG_R1, b), (UC_ARM_REG_R2, c),
                           (UC_ARM_REG_R3, d), (UC_ARM_REG_SP, CTX + 0xF000),
                           (UC_ARM_REG_LR, STOP | 1)]:
            u.reg_write(reg, value)
        try:
            u.emu_start(func | 1, STOP, count=6000)
        except Exception:
            print("Last PCs", [hex(x) for x in self.trace[-12:]])
            raise
        assert u.reg_read(UC_ARM_REG_PC) == STOP
        return u.reg_read(UC_ARM_REG_R0)

    def init(self, flags=bytes([1]*5)):
        self.u.mem_write(JOB, bytes(16))
        self.u.mem_write(CTX, flags + struct.pack("<3xII", self.fw.handler | 1, self.fw.get_fields | 1))
        self.u.mem_write(NC, bytes([1, 0, 25, 0, 1, 0, 0, 9]) + bytes(48))
        self.events.clear()
        self.sent.clear()

    def capture(self, opcode, packet=b"", offset=0, session=SESSION):
        self.u.mem_write(ATT, struct.pack("<IHHB3xI", session, offset, len(packet), opcode, BUF))
        if packet:
            self.u.mem_write(BUF, packet)
        return self.call(self.entries["nc_capture"], CTX, ATT, JOB)

    def dispatch(self, session=SESSION):
        self.u.mem_write(BUF, bytes(8))  # original ATT buffer is no longer valid
        return self.call(self.entries["nc_dispatch"], CTX, session, JOB, BUF)

    def write(self, packet):
        self.u.mem_write(BUF, packet)
        return self.call(self.entries["nc_write"], CTX, BUF, len(packet))

    def read(self):
        self.u.mem_write(BUF, bytes(8))
        status = self.call(self.entries["nc_read"], CTX, BUF, 8)
        return status, bytes(self.u.mem_read(BUF, 8))

    def original_get(self, variant):
        self.sent.clear()
        self.u.mem_write(BUF, bytes([variant]))
        self.call(self.fw.handler, 0x66, BUF, 0)
        return self.sent.copy()


def vectors(lib, version):
    deps = lib.parent if lib.parent.name == "deps" else lib.parent / "deps"
    with tempfile.TemporaryDirectory() as tmp:
        program = Path(tmp) / "vectors.exe"
        subprocess.run(["rustc", "--edition=2021", Path(__file__).with_name("vectors.rs"),
                        "-L", f"dependency={deps}", "--extern",
                        f"sony_mdr_core={lib}", "-o", program], check=True)
        data = subprocess.check_output([program, version])
    assert len(data) == 120 * 8
    return iter(data[i:i+8] for i in range(0, len(data), 8))


def test(lab, packets):
    lab.init()
    assert lab.original_get(0x17) == []
    assert lab.original_get(0x15) == [bytes.fromhex("67 15 01 01 00 02 00 0a")]
    # Replay the disabled state observed over Classic MDR on 2.3.1.
    lab.u.mem_write(NC+4, bytes([0, 0, 0, 19]))
    assert lab.original_get(0x15) == [bytes.fromhex("67 15 01 00 00 02 00 14")]
    print("Stock GET 0x15 returned 8 bytes. GET 0x17 returned no packet.")
    for mode, event in [(0, 1), (1, 3), (2, 2)]:
        for focus in (0, 1):
            for level in range(1, 21):
                lab.init()
                enabled, asm = int(mode != 2), int(mode == 1)
                packet = next(packets)
                assert packet == bytes([0x68, 0x15, 1, enabled, asm, 2 if mode == 0 else 0, focus, level])
                assert lab.capture(0x12, packet) == 0 and not lab.events
                assert lab.dispatch() == 0
                assert lab.fw.handler in lab.trace and lab.events == [event], (mode, lab.events)
                if asm:
                    assert lab.u.mem_read(NC+6, 2) == bytes([focus, level-1])
                if not lab.native_events:
                    # The older target still stops at the event boundary.
                    lab.u.mem_write(NC+4, bytes([0 if not enabled else asm+1, 0, focus, level-1]))
                assert lab.capture(0x0a) == 0
                status = lab.dispatch()
                result = bytes(lab.u.mem_read(BUF, 8))
                assert status == 0 and result[3] == enabled
                if enabled:
                    assert result[4] == asm
                if asm or not lab.native_events:
                    assert result[6:] == packet[6:]
                assert lab.original_get(0x15) == [result]
    kind = "native mode" if lab.native_events else "supplied mode"
    print(f"120 SET and GET comparisons passed ({kind}). DSP/RTOS not simulated.")
    lab.init()
    valid = bytes.fromhex("68 15 01 01 01 00 01 0d")
    for op in [0x0a, 0x16, 0x18, 0x52]:
        assert lab.capture(op, valid) == 3
    assert lab.capture(0x12, valid, offset=1) == 3
    assert lab.capture(0x12, valid + bytes(256)) == 3
    assert lab.capture(0x12, valid, session=0) == 3
    assert lab.capture(0x12, valid) == 0
    assert lab.capture(0x0a) == 2
    assert lab.dispatch(session=SESSION + 0x10000) == 1
    assert lab.dispatch() == 3 and not lab.events
    assert lab.capture(0x12, valid) == 0
    assert lab.dispatch() == 0 and lab.events == [3]
    assert lab.dispatch() == 3 and lab.events == [3]
    for i in range(5):
        flags = bytearray([1]*5)
        flags[i] = 0
        lab.init()
        assert lab.capture(0x12, valid) == 0
        lab.u.mem_write(CTX, bytes(flags))
        assert lab.dispatch() != 0 and not lab.events
        assert lab.capture(0x12, valid) != 0
        lab.init(bytes(flags))
        assert lab.write(valid) != 0 and lab.fw.handler not in lab.trace
        assert lab.read()[0] != 0 and lab.fw.get_fields not in lab.trace
    lab.init()
    for packet in [valid[:n] for n in range(8)] + [valid+b"0"] + [
            valid[:i]+bytes([bad])+valid[i+1:] for i, bad in
            enumerate([0x66, 0x17, 0, 0, 2, 2, 2, 21])] + [valid[:7]+bytes(1)]:
        assert lab.capture(0x12, packet) == 3
        assert lab.write(packet) == 3 and lab.fw.handler not in lab.trace
    assert not lab.events
    print("5 unavailable contexts and 18 malformed writes rejected.")
    print("ATT operation checks, session changes and replay tests passed.")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without -O")
    p = argparse.ArgumentParser()
    p.add_argument("image", type=Path)
    p.add_argument("llvm_bin", type=Path)
    p.add_argument("core_rlib", type=Path)
    args = p.parse_args()
    here = Path(__file__).resolve().parent
    bridge = (here.parents[1] / "android/app/src/main/java/com/sonylight/app/BluetoothBridge.kt")
    android = bridge.read_text(encoding="utf-8")
    header = (here / "ncasm.h").read_text()
    for name, field in [("SERVICE", "ncService"), ("VALUE", "ncValue")]:
        uuid = re.search(rf'NC_{name}_UUID +"([0-9a-f-]+)"', header).group(1)
        assert f'{field} = UUID.fromString("{uuid}")' in android
    lab = Lab(args.image, args.llvm_bin)
    test(lab, vectors(args.core_rlib, lab.fw.version))
