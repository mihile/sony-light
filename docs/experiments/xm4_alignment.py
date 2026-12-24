"""Recheck XM4 phase alignment and test a constrained two-FIFO model.

Reads aggregate correlations only. No device, audio or firmware access.
"""
import cmath
import csv
import math
from collections import defaultdict
from pathlib import Path

FRAME = 480  # 10 ms at 48 kHz
PERIOD = 2 * FRAME
BLOCK = 256
INPUT_CAP, OUTPUT_CAP = 704, 960


def wrap(samples):
    return (samples + FRAME) % PERIOD - FRAME


def phasor(c, shift_ms):
    # Positive angle means a later maximum of the correlation envelope.
    # Burst starts were 0 mod 20 ms except for the programmed shifts.
    fundamental = complex(c[0] - c[2], c[1] - c[3]) / 2
    return fundamental * cmath.exp(1j * math.tau * shift_ms / 20)


def difference(left, right, lag):
    source = cmath.phase(left * right.conjugate()) * PERIOD / math.tau
    return wrap(source), wrap(source + lag)


def alignment(rows):
    streams = defaultdict(dict)
    for row in rows:
        key = row['id'], row['mode'], int(row['left_minus_right_samples'])
        burst = int(row['burst'])
        assert burst not in streams[key] and 1 <= burst <= 6
        assert row['side'] == ('L' if burst % 2 else 'R')
        shift = int(row['shift_ms'])
        assert shift == (10 if burst in (3, 4) else 0)
        c = [float(row[f'cor{i}']) for i in range(4)]
        streams[key][burst] = phasor(c, shift)
    for (name, mode, lag), z in streams.items():
        assert set(z) == set(range(1, 7))
        left, right = (sum(z[i] for i in indices) / 3
                       for indices in ((1, 3, 5), (2, 4, 6)))
        msg = f'{name:7} lag={lag:3} amplitude={abs(left):.3f}/{abs(right):.3f}'
        # GAME is a negative control. Its modulation is too small to time.
        if mode.startswith('MEDIA'):
            src, mic = difference(left, right, lag)
            pairs = [difference(z[i], z[i+1], lag)[0] for i in (1, 3, 5)]
            msg += (f' source={src / 48:+.2f}ms mic={mic / 48:+.2f}ms'
                    f' max_pair_abs={max(map(abs, pairs)) / 48:.2f}ms')
        print(msg)


def fifo(n):
    """One 480-sample write and read per call. No resampling, prefill or loss.

    When the reader cannot take a whole request, model zero output with
    no cursor advance. This is a counterfactual, not a hardware trace.
    """
    pending = ready = 0
    for _ in range(n):
        pending += FRAME
        assert pending <= INPUT_CAP
        blocks, pending = divmod(pending, BLOCK)
        ready += blocks * BLOCK
        assert ready <= OUTPUT_CAP
        underrun = ready < FRAME
        before = ready
        if not underrun:
            ready -= FRAME
        yield blocks, pending, before, underrun, pending + ready


def clock_test(interval_ticks, stamp, n=140):
    """Valid primary headers only, read then release. Stop before resync.

    Ignore timestamp rollover. Offsets are in 312.5 us ticks. A missing
    frame takes a different branch and is outside this model.
    """
    interval_us = (interval_ticks // 2) * 625
    per_event = interval_us // 10000
    expected = count = worst = 0
    for i in range(n):
        error_us = abs(stamp(i, per_event) - expected) * 625 // 2
        count = count + 1 if error_us > interval_us else 0
        worst = max(worst, count)
        if (i + 1) % per_event == 0:
            expected += interval_us * 2 // 625
        if count >= 5:
            return i + 1, worst
    return None, worst


def check():
    # A shifted burst inverts the input-relative modulation. A left delay
    # moves an input-locked envelope later on the microphone timeline.
    ref = phasor([1, 0, 0, 0], 0)
    assert abs(phasor([0, 0, 1, 0], 10) - ref) < 1e-10
    assert difference(ref, ref, 512) == (0, -448)
    common = ref * cmath.exp(-1j * math.tau * 512 / PERIOD)
    assert abs(difference(common, ref, 512)[1]) < 1e-9
    for ticks in (32, 64):
        assert clock_test(ticks, lambda i, n: (i // n) * n * 32) == (None, 0)
        assert clock_test(ticks, lambda i, n: i * 32) == (None, 0)
        assert clock_test(ticks, lambda i, n: (i // n) * n * 32 + ticks) == (None, 0)
        assert clock_test(ticks, lambda i, n: (i // n) * n * 32 + ticks + 1) == (5, 5)
    # A bad timestamp on every second valid header resets the streak on
    # the next normal header. A missing header is NOT simulated here.
    assert clock_test(64, lambda i, n: (i // n) * 64 + 65 * (i % 2)) == (None, 1)
    for payload in (100, 120):
        stride = (payload + 31) & ~3
        entries = 0x450 // stride
        print(f'payload={payload} stride={stride} entries={entries}')
        if payload == 120:
            assert entries == 7
            # Every measurement averages over 14 frames. At stride 2 the
            # same seven physical entries occur once in each parity class.
            for start in range(entries):
                for parity in (0, 1):
                    assert {(start+i) % entries for i in range(parity, 14, 2)} == set(range(entries))
    cycle = math.lcm(FRAME, BLOCK) // FRAME
    trace = list(fifo(100 * cycle))
    assert [i for i, x in enumerate(trace) if x[3]] == [0]
    assert all(x[4] == FRAME for x in trace)
    assert trace[1:cycle+1] == trace[cycle+1:2*cycle+1]
    # A permanent additional backlog cannot fit either FIFO under this
    # schedule. This says nothing about a later start of the DAC clock.
    assert max(x[1] + FRAME for x in trace) == INPUT_CAP
    assert max(x[2] for x in trace) == OUTPUT_CAP
    print(f'cycle={cycle} frames, blocks={[x[0] for x in trace[:cycle]]},'
          f' input residual={[x[1] for x in trace[:cycle]]},'
          f' output peak={max(x[2] for x in trace)}, queued={trace[-1][4]}')


if __name__ == '__main__':
    check()
    with Path(__file__).with_name('xm4_phase.csv').open(encoding='utf8', newline='') as f:
        alignment(csv.DictReader(f))
