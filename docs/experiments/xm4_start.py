"""XM4 2.3.1 BLE playback. Offline cursor arithmetic, no device access.

python xm4_start.py [--firmware DIR]   # optional unpacked sec1/sec4 directory
All SAC quantities are per-channel samples. AFE offsets and credit are bytes.
"""
import argparse
import hashlib
import math
import struct
from pathlib import Path

from xm4_alignment import BLOCK, INPUT_CAP, OUTPUT_CAP


def verify(root):
    dsp = (root / "sec1_0x00013000.bin").read_bytes()
    mcu = (root / "sec4_0x002FE000.bin").read_bytes()
    assert hashlib.sha256(dsp).hexdigest() == "24ad2fda300e57e81e4eea64158a62758c86c8bd023b96dc7b80560ba0b17e73"
    assert hashlib.sha256(mcu).hexdigest() == "6160f3900502747410e423bf476966424e51174750fb9d835ba31f4ecabbe23e"

    def word(data, off):
        return struct.unpack_from("<I", data, off)[0]

    base = 0x082FE000
    assert word(mcu, 0x08380558 - base) == 96000
    rates = word(mcu, 0x083092E8 - base)
    assert word(mcu, rates - base + 7 * 4) == 48000
    for pc, expected in {
        0x083801D2: "00230c93", 0x08380292: "01234093",
        0x083802BC: "8df86351", 0x0838034A: "adf86031",
    }.items():
        assert mcu[pc-base:pc-base+4].hex() == expected
    assert dsp[0x1E94A:0x1E94F].hex() == "0c28826249"
    assert dsp[0x2999B:0x299A4].hex() == "b0bcc2b0bac2b26d2f"
    assert dsp[0x28B4F:0x28B55].hex() == "d2cdf6d09c83"
    assert dsp[0x2B4D2:0x2B4D6].hex() == "cb271df0"  # matching row + 12
    assert dsp[0xECB1D:0xECB25].hex() == "b80ab2cbfd16bb0c"  # skip if state 3
    assert dsp[0xEE896:0xEE8A3].hex() == "e2cafe0c5de05d83c020005904"
    assert dsp[0xEDEA2:0xEDEAC].hex() == "4713011df0c020008935"  # conditional store
    # Xtensa CALL8 displacement is relative to the aligned PC plus four.
    for pc, target in [(0xEDFAB, 0xEDE94), (0xEE05E, 0xEDCB4)]:
        insn = int.from_bytes(dsp[pc:pc+3], "little")
        assert insn & 63 == 0x25 and insn >> 23
        assert (pc & ~3) + 4 + 4 * ((insn >> 6) - (1 << 18)) == target
    # Check selected L32R literals independently of disassembler labels.
    for pc, value in {
        0x21B32: 0xA00, 0x21B35: 0x80318FC, 0x1E964: 0x80302B0,
        0x1E958: 0x45156F8, 0x28B35: 0x45156F8, 0x1D2E6: 0x802FE2C,
        0x1D0DC: 0x803ECA4, 0x2BD0F: 0x803C8CC, 0x29D28: 0x4581928,
        0xEC20B: 0x45176F0, 0x2BD5E: 0x803B81C, 0x28825: 0x803B87C,
        0x288AD: 0x803BAF0, 0x1C7EF: 0x803F074, 0x2C08A: 0x803EAA4,
        0x2EFB1: 0x4586358, 0xECB4D: 0x4593BE8, 0x2BD66: 0x803FBD4,
        0x2CBE3: 0x4584A74, 0xEF35B: 0x458431C, 0x29484: 0x451653C,
        0xECB14: 0x45831DC, 0xEDAC3: 0x803E4A4, 0x2B4A9: 0x4517280,
        0xEC61A: 0x4583FD8, 0x2C996: 0x4583EB8, 0xEE79F: 0x45831DC,
        0x2BD53: 0x1000, 0x0CD83: 0xC0001100, 0x0CD8D: 0x11100,
        0x0C3D6: 0xC0000FD0, 0x07AFA: 0x8013000 + 0x0CDE0,
        0xEC567: 0xC0000E00, 0x09AFD: 0x8013000 + 0x093F8,
    }.items():
        assert dsp[pc] & 15 == 1
        disp = int.from_bytes(dsp[pc+1:pc+3], "little") - 65536
        assert word(dsp, ((pc + 3) & ~3) + 4 * disp) == value, hex(pc)
    # BEQZ.N / BNEZ.N compressed branches that the local decoder skipped.
    for pc, reg, target, nonzero in [
        (0x1D2B7, 9, 0x1D2E4, False), (0x2BD42, 15, 0x2BD50, False),
        (0x28B44, 8, 0x28B80, False), (0x28B86, 8, 0x28B96, False),
        (0x29990, 13, 0x299A4, True),
    ]:
        lo, hi = dsp[pc:pc+2]
        assert lo & 0xCF == (0xCC if nonzero else 0x8C) and hi & 15 == reg
        assert pc + 4 + (lo & 0x30) + (hi >> 4) == target
    print("2.3.1 section hashes, rates, literals and compressed branches OK")


def sac(pending, ready, frame):
    """One normal state-4 call at 1:1. Reject errors, truncation and silence."""
    remaining = frame
    while remaining > 0:
        pending += min(BLOCK, remaining)  # f4c1c, f4d80, f4e82
        if pending > INPUT_CAP:
            return None
        if pending < BLOCK or OUTPUT_CAP - ready < remaining:  # f5070, f589c, f4f35
            break
        pending -= BLOCK
        ready += BLOCK
        if ready > OUTPUT_CAP:
            return None
        remaining -= BLOCK
    if remaining > BLOCK or ready < frame:
        return None
    return pending, ready - frame


def cycles(frame):
    # Returning to the same residual requires a multiple of this period.
    # One block at most per chunk. Check longer cycles too.
    period = BLOCK // math.gcd(BLOCK, frame)
    seen = set()
    totals = set()
    for p in range(INPUT_CAP + 1):
        for r in range(OUTPUT_CAP - frame + 1):
            s = (p, r)
            path = {}
            while s is not None and s not in seen and s not in path:
                path[s] = len(path)
                s = sac(*s, frame)
            if s in path:
                assert (len(path) - path[s]) % period == 0
                totals.add(sum(s))
            seen.update(path)
    assert frame in totals
    print(f"SAC frame={frame} residue period={period} calls, "
          f"cycle backlog={min(totals)}..{max(totals)} samples, "
          f"max difference={max(totals)-min(totals)}")
    return totals


def irq_advance(frame_us, period_ms, fs_in, fs_out, width):
    # 0xecb53: paired source release and W advance if stream state != 3.
    paired = (frame_us * width // 1000) * fs_in // 1000
    # 0xecdd3: BLE + HWSRC underrun, same increment to W and sink+0x64.
    credit = period_ms * width * fs_out // 1000
    return paired, credit


def commit(w, credit, count, capacity):
    # 0xeec65, 0xeeda8: accepted writes only. Count already in ring bytes.
    paid = min(credit, count)
    return (w + count - paid) % capacity, credit - paid


def non_src_recovery(old, cur, capacity):
    # 0xecd98..0xecdb1. Both arms project the last read delta once.
    if cur > old:
        return (2 * cur - old) % capacity
    return (capacity - old + 2 * cur) % capacity


def recovery_targets():
    # Hypothetical first crossing at 96 kHz, format width in bytes.
    # Both sinks started at R=0, W=one period + 32 bytes. No other commit.
    # The values below are required positions, NOT measured IRQ times.
    for width in (2, 4, 8):
        capacity = 960 * 4 * width
        initial = 960 * width + 32
        targets = []
        for gap in (504, 512):
            cur = (initial + 2 * gap * width) // 2
            assert initial < cur < capacity
            new = non_src_recovery(0, cur, capacity)
            assert new - initial == 2 * gap * width
            targets.append(cur // width)
            for old in (0, capacity - cur, capacity - 8):
                assert non_src_recovery(old, (old+cur) % capacity, capacity) == (old+new) % capacity
        print(f"non-SRC width={width} required first read at 96k={targets} for 504/512 at 48k")


def hwsrc_ring_check():
    # Exact BLE music HWSRC0 output ring geometry:
    # sec4 0x08380330: fs_out=96000; sec1 0x1e94c->0x29903: width=2 B (16-bit);
    # sec1 0x23002->0x29930: ch=2 (DAC stereo); sec1 0x2bd53: OUT_SIZE=0x1000 (4096 B).
    out_size, fs_out, ch, width = 0x1000, 96000, 2, 2
    stride_96k = ch * width
    stride_48k = stride_96k * (fs_out // 48000)
    b_per_ms = fs_out * stride_96k // 1000
    assert out_size // stride_48k == 512
    for fs_in in (48000, 96000):
        init_in_10 = (fs_in * ch * width // 1000) * 10 + 32
        init_out_10 = init_in_10 * (fs_out // fs_in) + 32
        margin_us = (init_out_10 - 10 * b_per_ms) * 1000 / b_per_ms
        assert init_out_10 < out_size
        # 0xec579 (bgeu OUT_RD, OUT_WR): once OUT_RD >= OUT_WR, rem wraps to ~4096 B > 5 ms.
        for late in (0, 1, 16, 128, 500):
            out_rd = (init_out_10 + late * stride_96k) % out_size
            rem = (init_out_10 + out_size - out_rd) if out_rd >= init_out_10 else (init_out_10 - out_rd)
            assert rem > 5 * b_per_ms
        init_in_75 = (fs_in * ch * width // 1000) * 15 + 32
        init_out_75 = init_in_75 * (fs_out // fs_in) + 32
        assert init_out_75 > out_size
        print(f"HWSRC0 0x1000=512@48k fs_in={fs_in}: 10ms fill={init_out_10}B "
              f"(margin={margin_us:.1f}us < 0x1000), 7.5ms fill={init_out_75}B (> 0x1000)")


def check():
    hwsrc_ring_check()
    recovery_targets()
    # Music path only, zero explicit duration, no +0x184 override.
    for us, expected in [(7500, (720, 7, 15, 360, 336)),
                         (10000, (960, 10, 10, 480, 480))]:
        requested = us * 96 // 1000
        period = requested // (96000 // 1000)
        initial_ms = 10 if period == 10 else 15
        paired, debt = irq_advance(us, period, 96000, 96000, 4)
        result = requested, period, initial_ms, paired // 8, debt // 8
        assert result == expected
        print(f"music {us}us: frames96k, period_ms, initial_ms (before +32B), "
              f"paired48k, credit48k={result}")
    for frame in (480, 360):
        totals = cycles(frame)
        assert not any(t + gap in totals for gap in (504, 512) for t in totals)
    cases = 0
    for frame_us in (7500, 10000):
        for period_ms in (2, 7, 10):
            for rate in (48000, 96000):
                for width in (2, 4, 8):
                    paired, debt = irq_advance(frame_us, period_ms, rate, 96000, width)
                    assert paired * 48000 == (frame_us * 48 // 1000) * rate * width
                    # Use a test ring, independent of the live allocation.
                    capacity = 4 * frame_us * 96 // 1000 * width
                    for initial in (0, capacity - 32):
                        for count in (paired, debt, debt + 32, 32):
                            normal, w, credit = initial, (initial + debt) % capacity, debt
                            for _ in range(math.ceil(debt / count) + 1):
                                normal = (normal + count) % capacity
                                w, credit = commit(w, credit, count, capacity)
                                assert (w - normal) % capacity == credit % capacity
                            assert (w, credit) == (normal, 0)
                            cases += 1
    print(f"BLE credit checks={cases}, residual write offset after repayment=0 bytes")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O to enable checks")
    parser = argparse.ArgumentParser()
    parser.add_argument("--firmware", type=Path)
    args = parser.parse_args()
    if args.firmware:
        verify(args.firmware)
    check()
