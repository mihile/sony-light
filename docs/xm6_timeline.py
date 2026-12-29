"""Read-only, single-phone XM6 diagnostic. No raw dumps, MACs or titles saved."""
import argparse
import re
import subprocess
import time


def adb(*args):
    return subprocess.check_output(["adb", *args], timeout=20).decode("utf8", "replace")


def incident_event(line):
    """Allowlist only event types and numeric flags. Do not echo device names or IDs."""
    if "OnLeAudioDeviceSetStateTimeout:" in line and "target state: STREAMING" in line:
        return "LE stream start timed out"
    if "disconnectInvalidDevice:" in line and "No mandatory le audio services" in line:
        return "LE required service missing (PACS or ASCS)"
    if "SonyLight:" in line and "Android MDR action: MultipointForceSwitch" in line:
        return "MDR force switch requested"
    if "SonyLightStream:" in line:
        match = re.search(r"ASE left=(true|false|null) right=(true|false|null) media=(true|false|null)", line)
        if match:
            return match[0]
        if "Missing native LE link" in line:
            return "App requested temporary GATT link"
        if "GATT mandatory services available=" in line:
            return "App verified ASCS and PACS" if line.endswith("=true") else "App could not verify ASCS and PACS"
    if "LeAudioService:" in line:
        match = re.search(r"Game mode changing from (true|false) to (true|false)", line)
        if match:
            return match[0]
    if "SonyLight:" in line and "Playback lock flags:" in line:
        match = re.search(r"active_index=(Some\(\d+\)|None), switch=(Some\((?:true|false)\)|None), handover=(Some\((?:true|false)\)|None)", line)
        if match:
            return "MDR " + match[0]


def snapshot():
    # Only compare today's entries. Fast Pair history doesn't carry dates.
    day = adb("shell", "date", "+%m-%d").strip()
    rows = set()
    for line in adb("shell", "dumpsys", "audio").splitlines():
        m = re.search(day + r" (\d\d:\d\d:\d\d):(\d{3}) player piid:(\d+) event:(started|paused|stopped)\b", line)
        if m:
            rows.add(f"{m[1]}.{m[2]} player {m[3]} {m[4]}")
    for line in adb("shell", "dumpsys", "bluetooth_manager").splitlines():
        m = re.search(day + r" (\d\d:\d\d:\d\d\.\d{3}) ISO +CIS (disconnected|established event).*?(?:reason|status):(HCI_\w+)", line)
        if m:
            rows.add(f"{m[1]} CIS {m[2]} {m[3]}")
    for line in adb("logcat", "-d", "-v", "threadtime", "-b", "main", "-b", "events",
                    "-s", "SonyLight:I", "SonyLightStream:I", "bluetooth:E", "LeAudioService:I",
                    "notification_enqueue:I", "MediaSessionService:I").splitlines():
        if not line.startswith(day + " "):
            continue
        event = incident_event(line)
        if event:
            rows.add(f"{line[6:18]} {event}")
        m = re.search(r"XM6 PERI (3[79]/0[123]) value=Some\((\d+)\)", line)
        if m:
            rows.add(f"{line[6:18]} MDR {m[1]} value={m[2]}")
        if "notification_enqueue:" in line and ",com.google.android.gms,123002," in line:
            rows.add(f"{line[6:18]} GMS notification 123002")
        if ("callingPackage:com.android.bluetooth " in line
                and "reason:MediaSessionRecord:pause " in line):
            rows.add(f"{line[6:18]} Bluetooth requested media pause")
        if "XM6: partial lock confirmed, requesting saved route once" in line:
            rows.add(f"{line[6:18]} MDR requested saved route")
    discovery = adb("shell", "dumpsys", "activity", "service",
                    "com.google.android.gms/.nearby.discovery.service.DiscoveryService")
    for line in discovery.splitlines():
        m = re.match(r"\s*(\d\d:\d\d:\d\d):(\d{3}) - .*Succeed, SWITCH_ACTIVE_TO_OTHER,", line)
        if m:
            rows.add(f"{m[1]}.{m[2]} SASS switch to other")
        m = re.match(r"\s*(\d\d:\d\d:\d\d) - .*State:(CONNECTED_\w+).*fromEventStream", line)
        if m:
            role = re.search(r"Active (?:on non-SASS )?seeker", line)
            rows.add(f"{m[1]} SASS {m[2]} {role[0] if role else ''}".rstrip())
    return day, adb("shell", "date", "+%T").strip(), rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--since", default="00:00:00", type=lambda s: time.strftime("%H:%M:%S", time.strptime(s, "%H:%M:%S")))
    parser.add_argument("--watch", action="store_true", help="poll every 5 seconds until Ctrl+C or midnight")
    args = parser.parse_args()
    seen = set()
    start_day = None
    while True:
        day, now, rows = snapshot()
        if start_day and day != start_day:
            break
        start_day = day
        for row in sorted(rows - seen):
            if args.since <= row[:8] <= now:
                print(row, flush=True)
        seen = rows
        if not args.watch:
            break
        time.sleep(5)
