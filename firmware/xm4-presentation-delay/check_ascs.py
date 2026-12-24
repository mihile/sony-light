"""Check one XM4 MEDIA resume per saved Xm4Ascs log, offline only."""
import argparse
from pathlib import Path
import re


def trace(lines, side):
    history = []
    last = None
    enabling = False
    for line in lines:
        match = re.search(rf"Xm4Ascs\s*:\s*{side} 2bc4 notify=([\da-fA-F]+)", line)
        if not match:
            continue
        value = bytes.fromhex(match[1])
        if len(value) < 2 or value[0] != 1:
            continue
        state = value[1]
        if state in (0, 1, 6):
            last = None
            enabling = False
        elif state == 2:
            if len(value) != 17 or value[4:11] != bytes.fromhex("10270000027800"):
                raise ValueError(f"{side}: unexpected MEDIA QoS")
            pd = int.from_bytes(value[-3:], "little")
            history.append(pd)
            last = (value[2:4], pd)
            enabling = False
        elif state in (3, 4):
            if not last or value[2:4] != last[0]:
                raise ValueError(f"{side}: missing or mismatched QoS")
            if state == 3:
                enabling = True
            elif enabling:
                return last, history
            else:
                raise ValueError(f"{side}: missing Enabling")
        else:
            raise ValueError(f"{side}: unexpected state {state}")
    raise ValueError(f"{side}: no Streaming notification")


def check(lines):
    (left, lh), (right, rh) = (trace(lines, side) for side in "LR")
    if left[0][0] != right[0][0] or left[0][1] == right[0][1] or left[1] != right[1]:
        raise ValueError("stereo mismatch")
    return left[1], lh, rh


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, nargs="+")
    for path in parser.parse_args().log:
        delay, left, right = check(path.read_text(encoding="utf-8-sig").splitlines())
        print(f"{path.name}: L {left} R {right} last pre-stream QoS {delay} us")
