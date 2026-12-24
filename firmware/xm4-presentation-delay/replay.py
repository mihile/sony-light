"""Replay only the XM4 ASCS delay fields and Galaxy selection in isolated RAM.

Inputs are read-only. There are no device, network, image-writing or update operations.
Requires Python 3.10+ and unicorn 2.1.4.
"""
import argparse
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path
import struct

from unicorn import (Uc, UC_ARCH_ARM, UC_ARCH_ARM64, UC_MODE_MCLASS, UC_MODE_THUMB,
                     UC_MODE_ARM, UC_PROT_READ, UC_PROT_EXEC, UC_HOOK_CODE)
from unicorn import arm_const as m, arm64_const as a


@dataclass(frozen=True)
class Build:
    version: str
    report: int
    allocate: int
    check: int


BUILDS = {
    "6160f3900502747410e423bf476966424e51174750fb9d835ba31f4ecabbe23e":
        Build("2.3.1", 0x84985ea, 0x83ad628, 0x849959c),
    "2e6c935214529642b664394cf83884515dbb29354376f144ca70dfe31d9729f6":
        Build("2.1.0", 0x849851a, 0x83ad670, 0x84994cc),
}
GALAXY = "c0aaee16ed03560c81ab82f9ae0cf8c2fd08dbee96ceff6b60bc97f123220528"
FLASH = 0x082fe000
RAM = 0x14200000
INPUT, STATE, CODEC, OUTPUT = 0x200000, 0x200100, 0x200200, 0x200300
STOP = 0x201000


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def fields(report):
    return tuple(int.from_bytes(report[i:i+3], "little") for i in (5, 8, 11, 14))


class Bud:
    def __init__(self, raw):
        self.build = BUILDS.get(sha256(raw).hexdigest())
        require(self.build, "Unknown app section. No emulation performed.")
        u = self.cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        u.mem_map(FLASH, len(raw), UC_PROT_READ | UC_PROT_EXEC)
        u.mem_write(FLASH, raw)
        u.mem_map(RAM, 0x5000)
        u.mem_map(INPUT, 0x3000)
        # Invoke the original startup data-copy loop, with the ASCS RAM segment.
        src, first, end = struct.unpack_from("<III", raw, 0x10c)
        u.reg_write(m.UC_ARM_REG_R1, src)
        u.reg_write(m.UC_ARM_REG_R2, first)
        u.reg_write(m.UC_ARM_REG_R3, end)
        u.reg_write(m.UC_ARM_REG_LR, STOP | 1)
        self.run(FLASH + 0x164, STOP, 20000)
        require(u.mem_read(first, end-first) == raw[src-FLASH:src-FLASH+end-first],
                "startup copy mismatch")

        def allocate(cpu, pc, size, user):
            cpu.reg_write(m.UC_ARM_REG_R0, OUTPUT)
            cpu.reg_write(m.UC_ARM_REG_PC, cpu.reg_read(m.UC_ARM_REG_LR))
        u.hook_add(UC_HOOK_CODE, allocate, begin=self.build.allocate, end=self.build.allocate)

    def run(self, start, end, count=600):
        self.cpu.emu_start(start | 1, end, count=count)
        require(self.cpu.reg_read(m.UC_ARM_REG_PC) == end, "unexpected emulator stop")

    def report(self, latency, duration, octets):
        # Start at the Codec Configured branch. Emulate the LTV reader, table lookup
        # and serialization through Preferred_Presentation_Delay_Max, not the radio.
        u = self.cpu
        ltv = bytes((2, 2, duration, 3, 4, octets, 0))
        u.mem_write(INPUT, bytes(0x400))
        u.mem_write(INPUT+3, bytes([1]))
        u.mem_write(INPUT+9, bytes((latency, 2)))
        u.mem_write(INPUT+0x1b, struct.pack("<IB", CODEC, len(ltv)))
        u.mem_write(CODEC, ltv)
        u.reg_write(m.UC_ARM_REG_SP, INPUT+0x2f00)
        u.reg_write(m.UC_ARM_REG_R4, STATE)
        u.reg_write(m.UC_ARM_REG_R5, INPUT)
        self.run(self.build.report, self.build.report+0xfa)
        table = u.reg_read(m.UC_ARM_REG_R7)
        data = bytes(u.mem_read(OUTPUT, 17))
        require(data[2:] == u.mem_read(table, 15), "serialized fields differ from source")
        return table, data

    def accepts_delay_field(self, table, delay):
        # Only the inclusive presentation-delay bounds check, not full QoS acceptance.
        u = self.cpu
        u.reg_write(m.UC_ARM_REG_R8, table)
        u.reg_write(m.UC_ARM_REG_R9, delay)
        u.reg_write(m.UC_ARM_REG_R7, 0xff)
        self.run(self.build.check, self.build.check+0x40)
        return u.reg_read(m.UC_ARM_REG_R7) == 0

    def preference_test(self, latency, duration, octets):
        entry, stock = self.report(latency, duration, octets)
        require(fields(stock) == (20000, 40000, 20000, 40000), "unexpected defaults")
        require([self.accepts_delay_field(entry, n) for n in (19999, 20000, 40000, 40001)]
                == [False, True, True, False], "unexpected acceptance bounds")
        # Change only the preferred minimum in the emulator's volatile copy.
        try:
            self.cpu.mem_write(entry+9, (40000).to_bytes(3, "little"))
            same, trial = self.report(latency, duration, octets)
            require(same == entry and trial[:11] == stock[:11] and trial[14:] == stock[14:]
                    and fields(trial) == (20000, 40000, 40000, 40000), "preference mismatch")
        finally:
            self.cpu.mem_write(entry+9, stock[11:14])
        require(self.report(latency, duration, octets) == (entry, stock), "restore failed")
        return entry, stock, trial


class Galaxy:
    """Isolate the delay selector from S937NKSSCDZL2. Stub iterators and logging."""

    def __init__(self, raw):
        require(sha256(raw).hexdigest() == GALAXY, "Unsupported Bluetooth library")
        u = self.cpu = Uc(UC_ARCH_ARM64, UC_MODE_ARM)
        u.mem_map(0x540000, 0x20000, UC_PROT_READ | UC_PROT_EXEC)
        u.mem_write(0x540000, raw[0x540000:0x560000])
        u.mem_map(0xe5f000, 0x1000, UC_PROT_READ | UC_PROT_EXEC)
        u.mem_map(0x1000000, 0x10000)
        self.left, self.right = 0x1004000, 0x1005000

        def mock(cpu, pc, size, user):
            x0, x1 = cpu.reg_read(a.UC_ARM64_REG_X0), cpu.reg_read(a.UC_ARM64_REG_X1)
            if pc == 0x54061c:  # first active device
                result = self.left
            elif pc == 0x540744:  # next device
                result = self.right if x1 == self.left else 0
            elif pc == 0x551268:  # first active sink endpoint
                result = x0 + 0x400
            else:  # no more endpoints per device, or diagnostic log
                result = 0
            cpu.reg_write(a.UC_ARM64_REG_X0, result)
            cpu.reg_write(a.UC_ARM64_REG_PC, cpu.reg_read(a.UC_ARM64_REG_LR))

        for site in (0x54061c, 0x540744, 0x551268, 0x5524e4, 0xe5fca4):
            u.hook_add(UC_HOOK_CODE, mock, begin=site, end=site)

    def select(self, left, right):
        u = self.cpu
        for dev, report in ((self.left, left), (self.right, right)):
            u.mem_write(dev+0x400+0x1cc, struct.pack("<4I", *fields(report)))
        out = 0x1001400
        u.mem_write(out, bytes(4))
        u.reg_write(a.UC_ARM64_REG_SP, 0x100f000)
        u.reg_write(a.UC_ARM64_REG_X18, 0x1001000)
        u.reg_write(a.UC_ARM64_REG_TPIDR_EL0, 0x1001800)
        u.reg_write(a.UC_ARM64_REG_X0, 0x1002000)
        u.reg_write(a.UC_ARM64_REG_X1, out)
        u.reg_write(a.UC_ARM64_REG_X2, 1)
        u.emu_start(0x543bc4, 0x543e08, count=500)
        require(u.reg_read(a.UC_ARM64_REG_PC) == 0x543e08, "selector did not return")
        if u.reg_read(a.UC_ARM64_REG_X0) == 0:
            return None
        return int.from_bytes(u.mem_read(out, 4), "little")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sections", type=Path, nargs="+")
    parser.add_argument("--galaxy", type=Path, help="Optional S937NKSSCDZL2 libbluetooth_jni.so")
    args = parser.parse_args()
    phone = Galaxy(args.galaxy.read_bytes()) if args.galaxy else None
    for section in args.sections:
        bud = Bud(section.read_bytes())
        entries = set()
        for latency in (1, 3):
            for duration, sizes in [(0, [30, 45, 60, 75, 90, 117]),
                                    (1, [40, 60, 80, 100, 120, 155])]:
                for octets in sizes:
                    entry, stock, trial = bud.preference_test(latency, duration, octets)
                    entries.add(entry)
                    if phone:
                        require(phone.select(stock, stock) == 20000, "stock selection")
                        require(phone.select(trial, trial) == 40000, "trial selection")
                    if duration == 1 and (latency, octets) in [(1, 100), (3, 120)]:
                        rtn, transport = struct.unpack_from("<BH", stock, 2)
                        require((rtn, transport) == ((5, 20) if latency == 1 else (13, 100)),
                                "mismatch with captured XM4 profile")
                        print(bud.build.version, octets, "octets, RTN", rtn, "MTL", transport,
                              "ms:", fields(stock), "->", fields(trial))
        require(len(entries) == 24, "unexpected number of distinct entries")
        print("24 entries passed, including delay bounds and RAM restore.")
        if phone:
            print("Galaxy selector: 24 stock pairs at 20000 us, 24 trial pairs at 40000 us.")


if __name__ == "__main__":
    main()
