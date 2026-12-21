"""Offline-only 2.3.1 GATT table selection, native lookup and callback tests."""
import re
import struct
import uuid
from pathlib import Path

from unicorn import UC_HOOK_CODE
from unicorn.arm_const import (UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_R0,
                               UC_ARM_REG_R1, UC_ARM_REG_R2)
from test_thumb import Lab, CTX, BUF, RAM, FLASH, SESSION, vectors

SELECT, SERVICE, RECORD = 0x08402300, 0x08411F00, 0x08411F4C
NEW, SP = CTX + 0x1000, CTX + 0xF000
FIRST = 0xA310


def verify(image, tools, module, core):
    lab = Lab(image, tools, module)
    if lab.fw.version != "2.3.1":
        raise ValueError("Only the XM4 2.3.1 GATT layout is supported")
    assert lab.native_events
    u = lab.u
    # Reproduce the two initialized RAM blocks from the reset copy table.
    for index in (0x100, 0x10c):
        source, dest, end = struct.unpack("<III", u.mem_read(FLASH + index, 12))
        assert RAM <= dest < end <= RAM + 0x40000
        u.mem_write(dest, bytes(u.mem_read(source, end - dest)))
    test_stock_audio(lab)

    def word(p):
        return int.from_bytes(u.mem_read(p, 4), "little")

    def invoke(name, *args):
        return lab.call(lab.entries[name], *args)

    # Only model the two mode inputs. Capture the selector's actual result,
    # then supply a separate table to the native read-only lookup routines.
    def supply(uc, pc, size, _):
        uc.reg_write(UC_ARM_REG_R0, inputs[pc])
        uc.reg_write(UC_ARM_REG_PC, uc.reg_read(UC_ARM_REG_LR))

    inputs = {}
    inputs_pc = (0x08497C12, 0x083B3608)
    for address in inputs_pc:
        u.hook_add(UC_HOOK_CODE, supply, begin=address, end=address)
    tables = []
    for gate, mode in [(1, 1), (1, 2), (0, 0)]:
        inputs.update(zip(inputs_pc, (gate, mode)))
        tables.append(lab.call(SELECT, 0, 0, 0))
    assert tables == [0x142038C4, 0x14203904, 0x14203944]
    u.hook_add(UC_HOOK_CODE, supply, begin=SELECT, end=SELECT)

    def lookup(func, handle):
        return lab.call(func, 0, handle, 1)

    header = Path(__file__).with_name("ncasm.h").read_text()
    packets = list(vectors(core, lab.fw.version)) if core else []
    # The application endpoint must work without a new service table, before
    # the lab supplies any replacement table to the firmware lookup routines.
    inputs[SELECT] = tables[0]
    assert lookup(SERVICE, FIRST) == 0
    test_app(lab, packets)
    assert lookup(SERVICE, FIRST) == 0

    def identifier(name):
        return uuid.UUID(re.search(rf'NC_{name}_UUID +"([0-9a-f-]+)"', header).group(1)).bytes[::-1]

    for index, table in enumerate(tables):
        inputs[SELECT] = table
        count = next(i for i in range(32) if word(table + i * 4) == 0)
        original = bytes(u.mem_read(table, (count + 1) * 4))
        handles = {}
        for pos in range(count):
            desc = word(table + 4 * pos)
            start, end = struct.unpack("<HH", u.mem_read(desc, 4))
            for h in range(start, end + 1):
                assert h not in handles
                handles[h] = lookup(RECORD, h)
        assert lookup(SERVICE, FIRST) == 0
        storage = NEW + index * 256
        assert invoke("nc_le_table", table, count, storage, count + 1) == table
        selected = invoke("nc_le_table", table, count, storage, 32)
        assert u.mem_read(table, len(original)) == original
        inputs[SELECT] = selected
        if index == 2:
            assert selected == table and lookup(SERVICE, FIRST) == 0
            print("Third table unchanged:", count, "services")
            continue
        assert selected == storage and word(storage + 4 * (count + 1)) == 0
        assert invoke("nc_le_table", storage, count + 1, storage + 128, 32) == storage
        for h, record in handles.items():
            assert lookup(RECORD, h) == record
        service = lookup(SERVICE, FIRST)
        assert service and lookup(SERVICE, FIRST + 3) == 0
        assert u.mem_read(service, 5) == struct.pack("<HHB", FIRST, FIRST + 2, 16)
        primary, decl, value = [lookup(RECORD, FIRST + j) for j in range(3)]
        assert u.mem_read(primary + 8, 16) == identifier("SERVICE")
        assert u.mem_read(decl + 8, 19) == struct.pack("<BH", 0x0a, FIRST + 2) + identifier("VALUE")
        assert u.mem_read(word(value), 16) == identifier("VALUE")
        assert u.mem_read(value + 4, 2) == bytes([0xcc, 0])
        callback = word(value + 8)
        assert callback == lab.entries["access_value"] | 1
        print(f"LE table {index+1}: {count} -> {count+1} services, {len(handles)} handles preserved")
        test_callback(lab, callback, packets)


def test_stock_audio(lab):
    """Check the stock vendor audio setter offline. No transport is involved."""
    lab.init()
    before = lab.original_get(0x15)
    response = BUF + 128
    allocator = 0x083973D4

    def allocate(uc, pc, size, _):
        assert uc.reg_read(UC_ARM_REG_R1) == 0x900
        assert uc.reg_read(UC_ARM_REG_R2) == 3
        uc.reg_write(UC_ARM_REG_R0, response)
        uc.reg_write(UC_ARM_REG_PC, uc.reg_read(UC_ARM_REG_LR))

    hook = lab.u.hook_add(UC_HOOK_CODE, allocate, begin=allocator, end=allocator)
    try:
        for mode in (0, 1, 2):
            frame = struct.pack("<BBHHHB", 5, 0x5a, 5, 0x900, 4, mode)
            lab.u.mem_write(BUF, frame)
            lab.u.mem_write(response, bytes(3))
            assert lab.call(0x08398394, BUF, len(frame), 7) == response
            assert 0x08398120 in lab.trace and 0x083D0424 not in lab.trace
            assert bytes(lab.u.mem_read(response, 3)) == bytes([4, 0, 1])
            assert not lab.events and lab.original_get(0x15) == before
    finally:
        lab.u.hook_del(hook)
    print("Stock audio setter: identical status for all three inputs, no NC change")


def test_app(lab, packets):
    out = BUF + 64
    get = bytes.fromhex("66 15")
    set_ambient = bytes.fromhex("68 15 01 01 01 00 01 0d")
    session = SESSION + 10

    def peer(s, opcode=0x12):
        lab.call(lab.entries["lab_peer"], CTX, s, opcode)

    def tick():
        return lab.call(lab.entries["lab_audio_tick"], 0, 0, 0)

    def request(packet, conn=42):
        lab.u.mem_write(BUF, packet)
        n = lab.call(lab.entries["nc_app_message"], conn, BUF, len(packet), out)
        assert n in (0, 1, 8)
        return bytes(lab.u.mem_read(out, n)) if n else b""

    lab.init()
    assert not request(get)
    peer(session)
    assert not request(get)
    assert tick() == 0
    assert request(get) == bytes.fromhex("67 15 01 01 00 02 00 0a")
    assert not request(get, 43)
    for invalid in [get[:1], get+b"0", b"\x66\x17", set_ambient[:-1],
                    set_ambient[:7]+b"\x15", set_ambient+b"0", bytes(8)]:
        assert not request(invalid)
    peer(session, 0x52)
    assert not request(get) and not request(set_ambient)
    peer(session)
    assert request(set_ambient) == b"\x01" and not request(set_ambient)
    peer(session+1)
    assert not request(get) and not request(set_ambient)
    assert tick() != 0 and not lab.events
    for packet in [set_ambient, *packets]:
        old = request(get)
        lab.events.clear()
        assert request(packet) == b"\x01"
        assert request(get) == old and not lab.events
        assert tick() == 0 and len(lab.events) == 1
        observed = request(get)
        assert lab.original_get(0x15) == [observed]
        assert observed[3] == packet[3]
        if packet[3]:
            assert observed[4] == packet[4]
        if packet[4]:
            assert observed[6:] == packet[6:]
    peer(0)
    assert tick() != 0
    print("Application payload path without new GATT records passed",
          len(packets), "encoder vectors; transport binding simulated")


def test_callback(lab, callback, packets):
    u = lab.u

    def peer(op, session=SESSION):
        lab.call(lab.entries["lab_peer"], CTX, session, op)

    def access(rw, data=b"", connection=42, offset=0, length=None):
        u.mem_write(SP, struct.pack("<I", offset))
        u.mem_write(BUF, data or bytes(8))
        return lab.call(callback, rw, connection, BUF, len(data) if length is None else length)

    def tick():
        return lab.call(lab.entries["lab_audio_tick"], 0, 0, 0)

    lab.init()
    peer(0x0a)
    assert access(0, length=8) == 0
    assert tick() == 0
    assert access(0) == 8 and access(0, length=8) == 8
    assert u.mem_read(BUF, 8) == bytes.fromhex("67 15 01 01 00 02 00 0a")
    packet = bytes.fromhex("68 15 01 01 01 00 01 0d")
    peer(0x52)
    assert access(1, packet) == 0
    peer(0x12)
    for i in range(5):
        assert access(1, packet) == 8
        u.mem_write(CTX+i, bytes(1))
        assert access(1, packet) == 0
        assert tick() != 0 and not lab.events
        u.mem_write(CTX+i, bytes([1]))
        assert access(1, packet) == 0
        assert tick() == 0 and not lab.events
    assert access(1, packet, connection=43) == 0
    assert access(1, packet, offset=1) == 0
    assert access(2, packet) == 0
    assert access(1, packet[:-1]) == 0
    assert access(1, packet) == 8
    assert access(1, packet) == 0
    peer(0x12, SESSION + 1)
    assert access(1, packet) == 0
    assert tick() != 0 and not lab.events
    for raw, expected in [(packet, 3), (bytes.fromhex("68 15 01 01 00 02 00 14"), 1),
                          (bytes.fromhex("68 15 01 00 00 00 00 14"), 2)]:
        lab.events.clear()
        assert access(1, raw) == 8 and not lab.events
        peer(0x0a, SESSION+1)
        assert access(0, length=8) == 8
        assert u.mem_read(BUF+3, 2) != raw[3:5]
        u.mem_write(BUF, bytes(8))
        assert tick() == 0 and lab.events == [expected]
        assert 0x083B8A28 in lab.trace and 0x083D0424 in lab.trace
        assert tick() == 0 and lab.events == [expected]
        peer(0x0a, SESSION + 1)
        assert access(0, length=8) == 8
        assert u.mem_read(BUF + 3, 2) == raw[3:5]
        peer(0x12, SESSION + 1)
    print("Native lookup -> component queue -> native mode change and readback passed")
    peer(0x12)
    assert tick() == 0
    for raw in packets:
        lab.events.clear()
        peer(0x12)
        assert access(1, raw) == 8
        assert tick() == 0
        enabled, ambient, _, voice, level = raw[3:]
        assert lab.events == [2 if not enabled else 3 if ambient else 1]
        peer(0x0a)
        assert access(0, length=8) == 8
        observed = bytes(u.mem_read(BUF, 8))
        assert observed[3] == enabled
        if enabled:
            assert observed[4] == ambient
        if ambient:
            assert observed[6:] == bytes([voice, level])
        assert lab.original_get(0x15) == [observed]
    peer(0x0a, 0)
    assert tick() != 0
    assert access(0, length=8) == 0
    if packets:
        print(len(packets), "Sony Light requests and native readbacks passed")
