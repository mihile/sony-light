"""Inspect and run selected functions from the lab ELF. No radio or device access."""
from pathlib import Path
import sys
import math
import struct
from elftools.elf.elffile import ELFFile
from unicorn import Uc, UcError, UC_ARCH_ARM, UC_MODE_THUMB, UC_MODE_MCLASS, UC_PROT_EXEC, UC_PROT_READ
from unicorn import UC_HOOK_CODE
from unicorn.arm_const import UC_CPU_ARM_CORTEX_M4, UC_ARM_REG_R2, UC_ARM_REG_R3
from unicorn.arm_const import UC_ARM_REG_SP, UC_ARM_REG_PC, UC_ARM_REG_LR, UC_ARM_REG_R0, UC_ARM_REG_R1

directory = Path(sys.argv[1])
cfg = (directory / ".config").read_text().splitlines()
for feature in ("BT_MAX_CONN=2", "BT_ASCS_MAX_ASE_SNK_COUNT=2", "BT_PACS=y",
                "BT_ASCS=y", "BT_BAP_UNICAST_SERVER=y", "BT_ISO_RX=y", "BT_SMP=y",
                "BT_HCI_HOST=y", "ENTROPY_BT_HCI=y", "LIBLC3=y", "BT_PAC_SNK_LOC=y",
                "BT_CAP_ACCEPTOR_SET_MEMBER=y", "BT_CSIP_SET_MEMBER_ENC_SIRK_SUPPORT=y"):
    assert "CONFIG_" + feature in cfg, feature
assert "CONFIG_TEST_CSPRNG_GENERATOR=y" not in cfg
assert "CONFIG_BT_CSIP_SET_MEMBER_TEST_SAMPLE_DATA=y" not in cfg

rom, rom_end = 0x082fe000, 0x084fe000
ram, ram_end = 0x14205000, 0x14243000
u = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
u.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M4)
u.mem_map(rom, rom_end-rom, UC_PROT_READ | UC_PROT_EXEC)
u.mem_map(ram, ram_end-ram)
with (directory / "zephyr.elf").open("rb") as fp:
    elf = ELFFile(fp)
    assert elf["e_machine"] == "EM_ARM" and elf["e_type"] == "ET_EXEC"
    assert rom <= elf["e_entry"] < rom_end
    symbols, local = {}, {}
    unit = None
    for s in elf.get_section_by_name(".symtab").iter_symbols():
        if s["st_info"]["type"] == "STT_FILE":
            unit = s.name
        symbols[s.name] = s["st_value"]
        if unit in ("host.c", "transport.c") and s["st_info"]["bind"] == "STB_LOCAL":
            local[s.name] = s["st_value"]
    symbols.update(local)
    for seg in elf.iter_segments():
        if seg["p_type"] != "PT_LOAD" or not seg["p_memsz"]:
            continue
        v, n = seg["p_vaddr"], seg["p_memsz"]
        assert seg["p_flags"] & 3 != 3, "writable executable segment"
        assert (rom <= v < v+n <= rom_end) or (ram <= v < v+n <= ram_end), hex(v)
        if seg["p_filesz"]:
            assert rom <= seg["p_paddr"] < seg["p_paddr"]+seg["p_filesz"] <= rom_end
            u.mem_write(v, seg.data())
for name in ("bt_enable", "bt_bap_unicast_server_register", "bt_pacs_register",
             "lc3_decode", "bt_le_ext_adv_start", "soc_early_init_hook",
             "bt_cap_acceptor_register", "bt_csip_set_member_generate_rsi", "bt_pacs_set_location"):
    assert rom <= symbols[name] < rom_end, name
print("PASS ARM ELF ranges, LE Audio host, two connection slots, ASCS, PACS and LC3 linked")

stop = 0x100000
u.mem_map(stop, 4096)
def run(name, sp=ram_end, arg=0, err=0):
    u.reg_write(UC_ARM_REG_SP, sp)
    u.reg_write(UC_ARM_REG_LR, stop | 1)
    u.reg_write(UC_ARM_REG_R0, arg)
    u.reg_write(UC_ARM_REG_R1, err)
    u.emu_start(symbols[name] | 1, stop, count=3000)
    assert u.reg_read(UC_ARM_REG_PC) == stop
    return u.reg_read(UC_ARM_REG_R0)

run("soc_early_init_hook")
try:
    run("soc_early_init_hook", ram_end + 8)
except UcError:
    pc = u.reg_read(UC_ARM_REG_PC)
    assert bytes(u.mem_read(pc, 2))[1] == 0xde, hex(pc)
else:
    raise AssertionError("invalid stack was accepted")
print("PASS early stack check accepts aligned RAM and rejects out-of-range MSP")
assert run("open_controller") == (1 << 32) - 19
print("PASS missing controller returns -ENODEV")

# Drive the actual linked event handlers with synthetic connection indices.
# Intercept the OS timer and HCI request; no radio behavior is inferred.
calls = []
def intercepted(cpu, pc, size, name):
    calls.append(name)
    if name != "bt_conn_index":
        cpu.reg_write(UC_ARM_REG_R0, 0)
    cpu.reg_write(UC_ARM_REG_PC, cpu.reg_read(UC_ARM_REG_LR))

for fn in ("bt_conn_index", "k_work_reschedule", "bt_le_ext_adv_start"):
    address = symbols[fn] & ~1
    u.hook_add(UC_HOOK_CODE, intercepted, fn, begin=address, end=address)

u.mem_write(symbols["adv"], ram.to_bytes(4, "little"))
for a, b in ((0,1), (1,0)):
    for event, peer, error, mask in (
        ("connected", a, 1, 0), ("connected", a, 0, 1 << a),
        ("connected", b, 0, 3), ("disconnected", a, 0, 1 << b),
        ("connected", a, 0, 3), ("disconnected", b, 0, 1 << a),
        ("disconnected", a, 0, 0)):
        calls.clear()
        run(event, arg=peer, err=error)
        assert "k_work_reschedule" in calls
        assert int.from_bytes(u.mem_read(symbols["connected_mask"], 4), "little") == mask
        run("advertise")
        assert calls.count("bt_le_ext_adv_start") == int(mask != 3)
print("PASS both host orders, failed connection, full slots, disconnect and re-advertise requests")

# Two consecutive 10 ms frames from the pinned liblc3 native encoder, 100 bytes
# each, mono 48 kHz, signed PCM round(10000 * sin(pi * sample_index / 24)).
frames = [
    "f07889ebc25e8031a341563485eeaaadddc828ae36db047601f4e8f8d4b72564442e7ae97ecd7eef812e51b36f8aea42426c2fbce321a344ad555552b555aad5a6789a20697f1905465a349cdac977c028b7b869b512760b51e64f0680ceed51147bf24c",
    "3867b604f5f62076ba3133d2a3392eb87e087b8e95577db92ec59f3e6cae0680e6aa0afcba4e84718b0df062e8c162ee47647d69dee96bf99a81509760b03cd9344b8c2318955495591a363b33fff2981c58382803904921b3036b06844ff44897d9e5f4",
]
def codec_call(fn, *args):
    sp = ram_end - 16
    for reg, val in zip((UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3), args):
        u.reg_write(reg, val)
    if len(args) > 4:
        u.mem_write(sp, struct.pack("<II", *args[4:]))
    u.reg_write(UC_ARM_REG_SP, sp)
    u.reg_write(UC_ARM_REG_LR, stop | 1)
    u.emu_start(symbols[fn] | 1, stop, count=2500000)
    assert u.reg_read(UC_ARM_REG_PC) == stop
    return u.reg_read(UC_ARM_REG_R0)

state, packet, pcm = ram_end - 0x18000, ram_end - 0x10000, ram_end - 0xf000
decoder = codec_call("lc3_setup_decoder", 10000, 48000, 0, state)
assert decoder
for frame in frames:
    u.mem_write(packet, bytes.fromhex(frame))
    assert codec_call("lc3_decode", decoder, packet, 100, 0, pcm, 1) == 0
samples = struct.unpack("<480h", u.mem_read(pcm, 960))
energy = sum(v*v for v in samples)
tone = sum(v * complex(math.cos(math.pi*i/24), math.sin(math.pi*i/24))
           for i, v in enumerate(samples))
assert 6000 < math.sqrt(energy/480) < 8000 and 2*abs(tone)**2/(480*energy) > 0.95
print("PASS linked ARM LC3 decoder, two 48 kHz frames, 1 kHz tone recovered")

# Exercise both sides after a simulated bond, codec setup and ISO delivery.
from verify_pair import check_pair
check_pair(directory / "zephyr.elf", symbols, frames)
print("No silicon boot, paired peers, DSP, TWS or firmware update verified.")
