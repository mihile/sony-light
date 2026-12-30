"""Bounded XM6 output-presence probe. Optional dependencies: pycaw and comtypes."""
import datetime as dt
from pathlib import Path
import time


def sample(speakers, activate, seconds=12):
    # An absent, different or changing endpoint is unknown, never a silent XM6.
    for _ in range(seconds):
        if Path("STOP").exists():
            break
        endpoint = speakers()
        if endpoint is None or "WF-1000XM6" not in (endpoint.FriendlyName or ""):
            time.sleep(1)
            continue
        meter = activate(endpoint)
        start = dt.datetime.now()
        signal = False
        for _ in range(10):
            if meter.GetPeakValue() > 0:
                signal = True
            time.sleep(.1)
        current = speakers()
        if current is not None and endpoint.id == current.id:
            yield f"{start.isoformat(' ', timespec='milliseconds')} PC xm6_peak={int(signal)}"


if __name__ == "__main__":
    import comtypes
    from pycaw.pycaw import AudioUtilities, IAudioMeterInformation

    def activate(endpoint):
        obj = endpoint._dev.Activate(IAudioMeterInformation._iid_, comtypes.CLSCTX_ALL, None)
        return obj.QueryInterface(IAudioMeterInformation)

    for line in sample(AudioUtilities.GetSpeakers, activate):
        print(line, flush=True)
