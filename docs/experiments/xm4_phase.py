"""Check the XM4 MEDIA / GAME phase comparison, using numeric summaries only."""
import csv
from collections import defaultdict
from pathlib import Path
from statistics import median
from math import hypot


def calculate(rows):
    trials = defaultdict(list)
    offsets = defaultdict(dict)
    for row in rows:
        key = row['id'], row['side']
        trials[key].append(row)
        current = int(row['left_minus_right_samples'])
        assert offsets[row['mode']].setdefault(row['id'], current) == current
    stats = defaultdict(list)
    for (name, side), blocks in trials.items():
        assert len(blocks) == 3 and side in ('L', 'R')
        assert (name, 'R' if side == 'L' else 'L') in trials
        assert len({b['mode'] for b in blocks}) == 1
        blocks.sort(key=lambda b: int(b['burst']))
        assert [int(b['shift_ms']) for b in blocks] == [0, 10, 0]
        phases, levels = [], []
        for block in blocks:
            offset = int(block['shift_ms']) // 5
            c = [float(block[f'cor{i}']) for i in range(4)]
            p = [int(block[f'rms{i}']) for i in range(4)]
            phases.append(c[-offset:] + c[:-offset])
            levels.append(p[-offset:] + p[:-offset])
        # Use unshifted outer blocks to predict which of the inner block's
        # phases will have the weakest match. No threshold fitted per mode.
        base = [(a+b)/2 for a,b in zip(phases[0], phases[2])]
        hi, lo = max(range(4), key=base.__getitem__), min(range(4), key=base.__getitem__)
        check = phases[1]
        stats[blocks[0]['mode']].append((
            check[hi] - check[lo], levels[1][lo] / levels[1][hi],
            hypot(check[0]-check[2], check[1]-check[3])/2,
        ))
    for mode, results in stats.items():
        diff, rms, amplitude = zip(*results)
        assert len(offsets[mode])*2 == len(results)
        print(f'{mode}: streams={len(results)//2} sides={len(results)} '
              f'predicted gap={median(diff):.3f} [{min(diff):.3f},{max(diff):.3f}] '
              f'RMS ratio={median(rms):.3f} [{min(rms):.3f},{max(rms):.3f}] '
              f'20ms amplitude={median(amplitude):.3f} offsets={offsets[mode]}')


if __name__ == '__main__':
    with Path(__file__).with_suffix('.csv').open(encoding='utf8', newline='') as f:
        calculate(csv.DictReader(f))

