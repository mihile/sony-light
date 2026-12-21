"""Two independent Cortex-M4 instances. Inject only fixtures into the lab ELF."""
import math
import struct
from elftools.elf.elffile import ELFFile
from unicorn import Uc, UC_MODE_MCLASS, UC_MODE_THUMB, UC_ARCH_ARM, UC_HOOK_CODE
from unicorn.arm_const import (UC_CPU_ARM_CORTEX_M4, UC_ARM_REG_R0 as R0, UC_ARM_REG_R1 as R1,
    UC_ARM_REG_R2 as R2, UC_ARM_REG_R3 as R3, UC_ARM_REG_PC as PC, UC_ARM_REG_SP as SP,
    UC_ARM_REG_LR as LR)

# Same native encoder settings as verify.py, with a 2 kHz input.
second = [
    "f239700d024828c9d4931aa3e335f3b0facbc7ec2d65b11d2d40ddaa187254b287d7cec0d18b106673b479dd42400963293a79c8de8aaaaaa56a56b555ae120fccf4121331924e26fd89efbc8f5212694519460ea68a94519d855b86809acc21167cc274",
    "b00647ff5e20b0c2114e600b4656be01895c7efa1663b00adb1b799dfb91aaa40e03544d10be922a8c023af23eccc839b0f2e0001ca5ffeac3f205818ec396132e8cb3756c5464376da7b5b917af76ce23f228e6b90144253741f3868c85fb851b79d45c",
]
STOP, RAM, END = 0x100000, 0x14205000, 0x14243000
INFO, BUF, DATA = END-0x10000, END-0xff00, END-0xfe00

def fields(die, base=0):
    for x in die.iter_children():
        if x.tag != "DW_TAG_member":
            continue
        name = x.attributes.get("DW_AT_name")
        off = x.attributes.get("DW_AT_data_member_location")
        addr = base + (off.value if off else 0)
        if name:
            yield name.value.decode(), addr
        else:
            yield from fields(x.get_DIE_from_attribute("DW_AT_type"), addr)

def layout(elf):
    result = {}
    for unit in elf.get_dwarf_info().iter_CUs():
        path = unit.get_top_DIE().attributes.get("DW_AT_name")
        if not path or not path.value.replace(b"\\", b"/").endswith(b"src/host.c"):
            continue
        for die in unit.iter_DIEs():
            name = die.attributes.get("DW_AT_name")
            if not name or name.value not in (b"sink", b"net_buf", b"bt_iso_recv_info", b"MpStatus"):
                continue
            if die.tag == "DW_TAG_typedef":
                die = die.get_DIE_from_attribute("DW_AT_type")
            if die.tag == "DW_TAG_structure_type" and "DW_AT_byte_size" in die.attributes:
                result[name.value.decode()] = dict(fields(die), stride=die.attributes["DW_AT_byte_size"].value)
        return result
    raise RuntimeError("host.c debug information missing")

class Bud:
    def __init__(self, elf, symbols, offsets, rank):
        self.syms, self.off, self.rank = symbols, offsets, rank
        self.now, self.out, self.inbox, self.tx = 1, [], None, None
        u = self.cpu = Uc(UC_ARCH_ARM, UC_MODE_MCLASS | UC_MODE_THUMB)
        u.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M4)
        u.mem_map(0x082fe000, 0x200000)
        u.mem_map(RAM, END-RAM)
        u.mem_map(STOP, 4096)
        for seg in elf.iter_segments():
            if seg["p_type"] == "PT_LOAD" and seg["p_filesz"]:
                u.mem_write(seg["p_vaddr"], seg.data())
        for name in ("k_work_reschedule", "xm4_exchange", "xm4_pcm", "xm4_pair_clock", "bt_conn_index"):
            pc = symbols[name] & ~1
            u.hook_add(UC_HOOK_CODE, self.io, name, begin=pc, end=pc)
        u.mem_write(symbols["pair"] + offsets["MpStatus"]["rank"], bytes([rank]))
        u.mem_write(INFO + offsets["bt_iso_recv_info"]["flags"], b"\x01")
        u.mem_write(BUF + offsets["net_buf"]["data"], struct.pack("<I", DATA))
        u.mem_write(BUF + offsets["net_buf"]["len"], struct.pack("<H", 100))
        for source in range(2):
            off = offsets["sink"]
            base = self.sink(source)
            self.call("connected", source ^ (rank-1), 0)
            dec = self.call("lc3_setup_decoder", 10000, 48000, 0, base + off["memory"])
            assert dec
            u.mem_write(base + off["decoder"], struct.pack("<I", dec))
            u.mem_write(base + off["id"], bytes([1,source+1,2,3,4,5,6]))
            u.mem_write(base + off["octets"], struct.pack("<I", 100))

    def sink(self, source):
        return self.syms["sinks"] + (source ^ (self.rank-1)) * self.off["sink"]["stride"]

    def io(self, u, pc, size, name):
        a, b = u.reg_read(R0), u.reg_read(R1)
        rc = 0
        if name == "xm4_exchange":
            self.tx = bytes(u.mem_read(a, self.off["MpStatus"]["stride"]))
            if self.inbox is not None:
                u.mem_write(b, self.inbox)
                self.inbox = None
                rc = 1
        elif name == "xm4_pcm":
            assert b == 480
            self.out.append(struct.unpack("<480h", u.mem_read(a, 960)))
        elif name == "xm4_pair_clock":
            u.mem_write(a, struct.pack("<I", self.now))
        elif name == "bt_conn_index":
            rc = a
        u.reg_write(R0, rc)
        u.reg_write(PC, u.reg_read(LR))

    def call(self, name, *args):
        for reg, val in zip((R0,R1,R2,R3), args):
            self.cpu.reg_write(reg, val)
        self.cpu.reg_write(SP, END)
        self.cpu.reg_write(LR, STOP | 1)
        self.cpu.emu_start(self.syms[name] | 1, STOP, count=2500000)
        assert self.cpu.reg_read(PC) == STOP
        return self.cpu.reg_read(R0)

    def feed(self, source, frame):
        self.cpu.mem_write(DATA, bytes.fromhex(frame))
        self.call("receive", self.sink(source), INFO, BUF)

    def tone(self, khz):
        assert self.out
        samples = self.out[-1]
        energy = sum(v*v for v in samples)
        tone = sum(v*complex(math.cos(math.pi*i*khz/24), math.sin(math.pi*i*khz/24))
                   for i,v in enumerate(samples))
        assert energy and 2*abs(tone)**2/(480*energy) > 0.93
        assert self.cpu.mem_read(self.syms["connected_mask"], 4) == b"\x03\0\0\0"

def check_pair(path, symbols, first):
    for simultaneous in (False, True):
        scenario(path, symbols, first, simultaneous)

def scenario(path, symbols, first, simultaneous):
    with path.open("rb") as f:
        elf = ELFFile(f)
        offsets = layout(elf)
        left, right = (Bud(elf, symbols, offsets, rank) for rank in (1,2))
    # Start with disjoint feeds. Establish the 1 kHz source on both before
    # introducing the second shared stream. Sample output after status exchange.
    initial = 1 if simultaneous else 0
    heard = [False, False]
    for i in range(44):
        for bud in (left,right):
            bud.now = 10*i+1
            bud.out.clear()
            if i == 22:
                bud.call("stopped", bud.sink(initial), 0)
            for src in ([0,1] if bud is left else [1,0]):
                if i == 0 and src != bud.rank-1:
                    continue
                if not simultaneous and i < 8 and src == 1 and bud is left:
                    continue
                if i >= 22 and src == initial:
                    continue
                bud.feed(src, (first,second)[src][min(i,1)])
            assert len(bud.out) <= 1
        if i%2 == 0:
            left.call("synchronize", 0)
            right.call("synchronize", 0)
            left.inbox, right.inbox = right.tx, left.tx
        if i == 0:
            assert not left.out and not right.out
        assert bool(left.out) == bool(right.out), ("different output timing", i)
        if left.out:
            phase = int(i >= 22)
            heard[phase] = True
            for bud in (left,right):
                bud.tone(1 + (initial ^ phase))
    assert all(heard)
    for bud in (left,right):
        bud.now += 200
        bud.out.clear()
        bud.feed(1-initial, (first, second)[1-initial][1])
        assert not bud.out
    print(f"PASS two ARM instances: reversed slots, LC3 {1+initial} to {2-initial} kHz, same output ticks, both ACL flags retained, peer timeout mutes")
