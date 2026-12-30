"""Local, read-only XM6 recorder. Device selection and output are local to this PC."""
import argparse
import base64
from bisect import bisect_right
import datetime as dt
import os
from pathlib import Path
import re
import struct
import subprocess as sp
import sys
import tempfile
import threading
import time
import xml.etree.ElementTree as ET
import zlib

from xm6_timeline import incident_event


def packets(data):
    """Decode the phone's v2 summary in memory. Its clock is already local."""
    match = re.search(rb"--- BEGIN:BTSNOOP_LOG_SUMMARY [^\n]+\n(.*?)--- END:", data, re.S)
    if not match:
        raise ValueError("no summary")
    raw = base64.b64decode(match[1])
    version, end = struct.unpack_from("<BQ", raw)
    if version != 2:
        raise ValueError("unsupported version")
    buf = zlib.decompress(raw[9:])
    pos = delta = 0
    rows = []
    while pos < len(buf):
        length, _, delay, kind = struct.unpack_from("<HHIB", buf, pos)
        pos += 9
        if length < 1 or pos + length - 1 > len(buf):
            raise ValueError("truncated record")
        delta += delay
        rows.append((delta, kind, buf[pos:pos + length - 1]))
        pos += length - 1
    for offset, kind, data in rows:
        yield end - delta + offset, kind, data


def cis_hints(data, pair):
    """Samsung retains the side, CIS handle and ACL handle beyond the HCI ring."""
    hints = {}
    for m in re.finditer(
            rb"(?m)^(\d\d-\d\d \d\d:\d\d:\d\d\.\d{3})--LEASESM-Send CIS Con Req, "
            rb".{12}([\da-fA-F:]{5}) (?:cig_id 0x[\da-fA-F]+ )?cis_(?:hld|hdl) "
            rb"0x([\da-fA-F]{1,4})(?: \(\d+\))? from 0x([\da-fA-F]{1,4})\b", data):
        side = pair.get(m[2].decode().upper())
        if side:
            key = (int(m[3], 16), int(m[4], 16))
            hints.setdefault(key, []).append((m[1].decode(), side))
    return hints


def controller(rows, pair, hints=None):
    # Track only successful enhanced LE connections. Classic can use the same
    # identity and the controller reuses handles after disconnects.
    suffix = {bytes.fromhex(mac.replace(":", ""))[::-1]: side for mac, side in pair.items()}
    handles = {}
    pending = {}
    reports = {}
    targeted = {}
    streams = {}
    for us, kind, p in rows:
        if len(p) < 5:
            continue
        if (kind == 16 and p[0] == 0x3e and p[2:4] == b"\x0d\x01" and len(p) >= 28
                and p[7:9] in suffix):
            # Count service data at AD boundaries only. The same identity
            # alternates several advertising sets even during healthy playback.
            pos = 28
            while pos < len(p) and p[pos] and pos + p[pos] < len(p):
                if p[pos] >= 3 and p[pos + 1] == 0x16:
                    uuid = int.from_bytes(p[pos+2:pos+4], "little")
                    if uuid in (0x184e, 0xfeaa):
                        reports[p[7:9]] = (us, uuid, int(bool(p[4] & 4)))
                    if uuid == 0x184e and p[pos] >= 4 and p[pos+4] == 1:
                        first, last = targeted.get(p[7:9], (us, us))
                        targeted[p[7:9]] = (first if us - last <= 500000 else us, us)
                pos += p[pos] + 1
        elif kind == 16 and p[:4] == b"\x3e\x1f\x0a\x00" and len(p) >= 33:
            handle = p[4:6]
            handles.pop(handle, None)
            pending.pop(handle, None)
            streams.pop(handle, None)
            if p[8:10] in suffix:
                side = handles[handle] = suffix[p[8:10]]
                burst = targeted.pop(p[8:10], None)
                if burst and 0 <= us - burst[1] <= 500000:
                    yield burst[0], side + " first targeted"
                report = reports.pop(p[8:10], None)
                if report and us - report[0] <= 100000:
                    yield report[0], f"{side} prior adv={report[1]:04x} directed={report[2]}"
                yield us, side + " up"
                interval, latency, timeout = struct.unpack_from("<3H", p, 26)
                if interval and timeout:
                    yield us, f"{side} initial interval={interval} latency={latency} timeout={timeout}"
        elif kind == 32 and p[:2] == b"\x64\x20" and len(p) == 4 + 4 * p[3]:
            # LE Create CIS. Only recover a missing binding at an exact handle
            # pair AND near-simultaneous stack record. Never carry it across dumps.
            when = dt.datetime(1970, 1, 1) + dt.timedelta(microseconds=us)
            for i in range(p[3]):
                pos = 4 + i * 4
                cis, acl = p[pos:pos+2], p[pos+2:pos+4]
                streams.pop(cis, None)
                if acl not in handles and hints:
                    candidates = {s for raw, s in hints.get(struct.unpack_from("<HH", p, pos), ())
                                  if (at := local_stamp(raw, when)) and abs((at-when).total_seconds()) <= .020}
                    if len(candidates) == 1:
                        handles[acl] = candidates.pop()
                if acl in handles:
                    streams[cis] = handles[acl]
                    yield us, f"{handles[acl]} create_cis slot={i+1}/{p[3]}"
        elif kind == 16 and p[:3] == b"\x3e\x1d\x19" and p[4:6] in streams:
            side = streams[p[4:6]]
            if not p[3]:
                yield us, side + " cis_established"
            else:
                streams.pop(p[4:6])
        elif kind == 16 and p[:3] == b"\x05\x04\x00" and len(p) >= 6 and p[3:5] in streams:
            yield us, f"{streams.pop(p[3:5])} cis_end 0x{p[5]:02x}"
        elif (kind == 16 and len(p) == 17 and p[:4] == b"\xff\x0f\xd5\x02"
              and p[4:6] in streams):
            # This Galaxy logs these four integers under "LE Audio ALF".
            # No published units. Do not label them as packet loss or RSSI.
            values = struct.unpack_from("<BHHH", p, 6)
            yield us, f"{streams[p[4:6]]} alf=" + "/".join(map(str, values))
        elif kind == 32 and p[3:5] in handles:
            handle = p[3:5]
            if p[:2] == b"\x06\x04":
                pending[handle] = us
                yield us, handles[handle] + " disconnect request"
            elif p[:2] == b"\x13\x20" and len(p) >= 13:
                a, b, latency, timeout = struct.unpack_from("<4H", p, 5)
                yield us, f"{handles[handle]} update request {a}-{b} latency={latency} timeout={timeout}"
            elif p[:2] == b"\x32\x20" and len(p) >= 10 and not p[5]:
                yield us, f"{handles[handle]} set_phy masks={p[6]}/{p[7]}"
            elif p[:2] == b"\x19\x20":
                yield us, handles[handle] + " encryption_request"
        elif (kind == 16 and p[0] in (0x08, 0x59) and len(p) >= 6 and p[3:5] in handles
              and not p[2] and p[5]):
            yield us, handles[p[3:5]] + " encrypted"
        elif (kind == 16 and len(p) >= 9 and p[0] == 0x0e and p[3:6] == b"\x05\x14\x00"
              and p[6:8] in handles and p[8] != 127):
            yield us, f"{handles[p[6:8]]} rssi={struct.unpack_from('b', p, 8)[0]}"
        elif kind == 16 and p[:2] == b"\x05\x04" and len(p) >= 6 and p[3:5] in handles and not p[2]:
            handle = p[3:5]
            side = handles.pop(handle)
            start = pending.pop(handle, None)
            delay = f" elapsed_us={us-start}" if start is not None else ""
            yield us, f"{side} down 0x{p[5]:02x}{delay}"
        elif kind == 16 and p[4:6] in handles:
            side = handles[p[4:6]]
            if p[:3] == b"\x3e\x0a\x03" and len(p) >= 12:
                interval, latency, timeout = struct.unpack_from("<3H", p, 6)
                yield us, f"{side} update status={p[3]} interval={interval} latency={latency} timeout={timeout}"
            elif p[:3] == b"\x3e\x0c\x04":
                yield us, f"{side} features status=0x{p[3]:02x}"
            elif p[:4] == b"\x3e\x06\x0c\x00" and len(p) >= 8:
                yield us, f"{side} phy={p[6]}/{p[7]}"


def cache_profiles(data, pair):
    """Snapshot of address-specific service lists only. A cache hit does not prove a live link."""
    subjects = {key.replace(":", "").lower().encode(): side for key, side in pair.items()}
    blocks = {}
    for section in data.split(b"[gatt_cache_")[1:]:
        address, _, body = section.partition(b"]")
        if not re.fullmatch(rb"[a-fA-F0-9]{12}", address):
            continue
        side = subjects.get(address[-4:].lower())
        if not side:
            continue
        body = re.split(rb"\r?\n\r?\n|\r?\n\[", body, maxsplit=1)[0]
        ids = set(re.findall(rb"(?im)^Service: handle=0x[\da-f]+, end_handle=0x[\da-f]+, uuid=([\da-f-]{36})", body.lower()))
        if ids:
            blocks.setdefault(side, []).append(ids)
    for side, groups in blocks.items():
        if len(groups) != 1:
            continue
        ids = groups[0]
        ascs = b"0000184e-0000-1000-8000-00805f9b34fb" in ids
        pacs = b"00001850-0000-1000-8000-00805f9b34fb" in ids
        mdr = b"5b833e20-6bc7-4802-8e9a-723ceca4bd8f" in ids
        yield f"{side} cached_services={len(ids)} ASCS={int(ascs)} PACS={int(pacs)} MDR={int(mdr)}"


def log_event(line, pair):
    # blocking_mac belongs to the other host, not an earbud.
    if "SonyLight:" in line and "Android MDR action: MultipointForceSwitch" in line:
        return incident_event(line)
    if "SonyLight:" in line and "Android MDR action: MultipointSwitchPlayback" in line:
        return "MDR switch requested"
    if "SonyLight:" in line and "Android MDR action: SetLockedPlaybackDevice(" in line:
        if "SetLockedPlaybackDevice(None)" in line:
            return "MDR unlock requested"
        if "SetLockedPlaybackDevice(Some(" in line:
            return "MDR lock requested"
    if "SonyLightStream:" in line:
        m = re.search(r"(?:CIS lost to link timeout side=[LR]|Rejoin balanced request sent=(?:true|false))\b", line)
        if m:
            return m[0]
        m = re.search(
            r"Exact 50ms request via=(direct|shizuku) reason=([a-z_]+) bud=([0-9a-fA-F]{2}:[0-9a-fA-F]{2}) sent=(true|false)\b",
            line,
        )
        if m and (side := pair.get(m[3].upper())):
            return f"{side} exact_50ms via={m[1]} reason={m[2]} sent={m[4]}"
    if "SonyLight:" in line:
        ack = re.search(r"MDR ACK timeout \((\d+)\) for cmd (0x[0-9a-fA-F]{2})\b", line)
        if ack:
            return f"MDR ACK timeout {ack[1]} cmd={ack[2]}"
    if "SonyLightStream:" in line and "ASE sample deadline" in line:
        return "ASE sample deadline"
    match = re.search(r"(?i)(?:[0-9a-fx]{2}:){4}([0-9a-f]{2}:[0-9a-f]{2})", line)
    side = pair.get(match[1].upper()) if match else None
    if match and not side:
        return
    if side:
        if "Found targeted announcement for device" in line:
            return side + " targeted"
        if "PrepareAndSendCodecConfigure:" in line:
            return side + " codec request"
        if "PrepareAndSendConfigQos:" in line:
            return side + " QoS request"
        if "PrepareAndSendEnable:" in line:
            return side + " enable request"
        if "ProcessGattNotifEvent:" in line:
            state = re.search(r"-> (IDLE|CODEC_CONFIGURED|QOS_CONFIGURED|ENABLING|STREAMING|RELEASING)\b", line)
            if state:
                return side + " ASE " + state[1]
        if "le_audio/client.cc" in line and "OnGattConnected:" in line and "status=GATT_SUCCESS" in line:
            return side + " LE client connected"
        if "eatt_l2cap_data_ind: dev_addr=" in line:
            return side + " EATT rx"
    event = incident_event(line)
    if event:
        return (side + " " if side else "") + event


def direct_clients(data, pair):
    seen_cis = {}
    for line in data.splitlines():
        if b"--LEASM-CONN CIS 1 to 2," in line or b" CIS established event " in line and b"status:HCI_SUCCESS" in line:
            stamp = re.search(rb"\b(\d\d-\d\d \d\d:\d\d:\d\d\.\d{3})", line)
            mac = re.search(rb"(?i)(?:[0-9a-fx]{2}:){4}([0-9a-f]{2}:[0-9a-f]{2})", line)
            if stamp and mac and (side := pair.get(mac[1].upper().decode())):
                raw_stamp = stamp[1].decode()
                cur = dt.datetime.strptime("2000-" + raw_stamp, "%Y-%m-%d %H:%M:%S.%f")
                prev = seen_cis.get(side)
                if prev is not None and abs((cur - prev).total_seconds()) <= 0.05:
                    continue
                seen_cis[side] = cur
                yield raw_stamp, f"{side} cis 1>2"
            continue
        if b"--BtGatt.GattService clientConnect(" not in line or b"isDirect=true" not in line:
            continue
        match = re.match(rb"(\d\d-\d\d \d\d:\d\d:\d\d\.\d{3})--BtGatt.GattService clientConnect\("
                         rb"(com\.google\.android\.gms|com\.sonylight\.app)\).*?device=.{12}([0-9a-fA-F:]{5}),", line)
        if match and (side := pair.get(match[3].upper().decode())):
            client = "gms" if match[2].endswith(b".gms") else "app"
            yield match[1].decode(), f"{side} direct {client}"


def local_stamp(value, now):
    # Yearless timestamps from logcat and the Samsung ring.
    try:
        stamp = dt.datetime.fromisoformat(f"{now.year}-{value}")
        if stamp > now + dt.timedelta(days=1):
            stamp = stamp.replace(year=stamp.year-1)
        return stamp
    except ValueError:
        return None


# Filter on the phone as well. Only the receiver's playback transitions and
# active/inactive observations leave the parser. Never retain player IDs.
MEDIA_QUERY = (
    "date +%F_%T.%3N; cmd package list packages -U --user 0 com.soundmirror.app; "
    "dumpsys -t 2 audio | grep -E 'AudioPlaybackConfiguration piid:|ducked players piids:|"
    "new player piid:|releasing player piid:|player piid:[0-9]+ event:(started|paused|stopped)'"
)


def mirror_events(data):
    lines = data.decode("utf-8", "replace").splitlines()
    if not lines:
        return
    now = dt.datetime.fromisoformat(lines[0].replace("_", " "))
    uid = None
    active = set()
    owned = set()
    complete = False
    for line in lines[1:]:
        if line.startswith("package:"):
            m = re.fullmatch(r"package:com\.soundmirror\.app uid:(\d+)", line)
            if m:
                uid = m[1]
        elif line.lstrip().startswith("AudioPlaybackConfiguration piid:"):
            match = re.search(r"piid:(\d+) .*?u/pid:(\d+)/\d+ state:started\b", line)
            if match and match[2] == uid:
                active.add(match[1])
        elif line.strip().startswith("ducked players piids:"):
            complete = True
        elif "player piid:" in line:
            m = re.match(r"(\d\d-\d\d \d\d:\d\d:\d\d):(\d{3}) (new |releasing )?player piid:(\d+)\b", line)
            if not m:
                continue
            if m[3] == "new ":
                owned.discard(m[4])
                if " package:com.soundmirror.app " in line:
                    owned.add(m[4])
            elif m[3] == "releasing ":
                owned.discard(m[4])
            elif m[4] in owned:
                state = re.search(r"event:(started|paused|stopped)\b", line)
                when = local_stamp(m[1] + "." + m[2], now)
                if state and when and now - dt.timedelta(days=1) <= when <= now + dt.timedelta(seconds=5):
                    yield f"{when.isoformat(' ', timespec='milliseconds')} SoundMirror {state[1]}"
    if complete and uid is not None:
        yield f"{now.isoformat(' ', timespec='milliseconds')} SoundMirror observed_active={int(bool(active))}"


def windows_events():
    exe = Path(os.environ["SystemRoot"]) / "System32" / "wevtutil.exe"
    data = sp.check_output([str(exe), "qe", "Microsoft-Windows-Audio/Operational",
                            "/q:*[System[EventID=65] and EventData[Data='WF-1000XM6']]",
                            "/rd:true", "/c:128", "/f:xml", "/uni:true"],
                           stderr=sp.DEVNULL, timeout=8, creationflags=sp.CREATE_NO_WINDOW)
    for item in ET.fromstring("<events>" + data.decode("utf-16-le").lstrip("\ufeff") + "</events>"):
        fields = {x.get("Name"): x.text for x in item.findall("./{*}EventData/{*}Data")}
        if fields.get("flow") == "0" and fields.get("NewState") in ("1", "2", "4", "8"):
            value = item.find("./{*}System/{*}TimeCreated").get("SystemTime")
            stamp = dt.datetime.fromisoformat(value).astimezone().replace(tzinfo=None)
            yield f"{stamp.isoformat(' ', timespec='milliseconds')} PC render {fields['NewState']}"


def current_switch(event, stamp, now, last_probe):
    # logcat -T also returns historical lines on every ADB reconnect.
    return (event in ("MDR switch requested", "MDR force switch requested")
            and abs((now - stamp).total_seconds()) < 5 and time.monotonic() - last_probe >= 300)


def meter_trigger(event, stamp, now):
    # Do not sample current PC output for historical callbacks after ADB reconnect.
    return (abs((now - stamp).total_seconds()) < 3 and re.fullmatch(
        r"[LR] (?:QoS request|ASE ENABLING|ASE STREAMING)", event) is not None)


def probe_meter(folder, journal):
    # Optional pycaw helper in its own process, so COM/device changes can't
    # stall logcat. Never open a playback stream or collect PCM or process IDs.
    try:
        result = sp.check_output([sys.executable, "-B", str(Path(__file__).resolve().with_name("xm6_meter.py"))],
                                 cwd=folder, stderr=sp.DEVNULL, creationflags=sp.CREATE_NO_WINDOW, timeout=20)
        if (folder / "STOP").exists():
            return
        rows = [line for line in result.decode("ascii", "ignore").splitlines()
                if re.fullmatch(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3} PC xm6_peak=[01]", line)]
        journal.save(rows)
    except (OSError, sp.SubprocessError):
        journal.save([f"{dt.datetime.now().isoformat(' ', timespec='milliseconds')} PC meter unavailable"])


def host_glitches(data):
    """These are host-wide markers. They don't identify a bud or prove a dropout."""
    for item in ET.fromstring("<events>" + data.decode("utf-16-le").lstrip("\ufeff") + "</events>"):
        system = item.find("./{*}System")
        if system is None or system.find("{*}Provider").get("Name") != "Microsoft-Windows-Audio":
            continue
        code = int(system.findtext("{*}EventID"))
        if 26 <= code <= 49:
            stamp = dt.datetime.fromisoformat(system.find("{*}TimeCreated").get("SystemTime")).astimezone()
            yield f"{stamp.replace(tzinfo=None).isoformat(' ', timespec='milliseconds')} PC audio_marker={code}"


def probe_switch(folder, journal, duration=30):
    """Short ETW GlitchDetection window. No audio clients, PCM or persistent ETL."""
    system = Path(os.environ["SystemRoot"]) / "System32"
    options = dict(stderr=sp.DEVNULL, creationflags=sp.CREATE_NO_WINDOW, timeout=8)
    tag = "SonyLightSwitch" + str(os.getpid()) + str(time.monotonic_ns())
    start = dt.datetime.now()
    try:
        if not next(windows_events(), "").endswith(" PC render 1"):
            return
        with tempfile.TemporaryDirectory(dir=folder, prefix="host-") as tmp:
            path = str(Path(tmp) / "glitch.etl")
            logman = str(system / "logman.exe")
            try:
                sp.check_output([logman, "create", "trace", tag, "-ets", "-o", path, "-max", "8",
                                 "-p", "Microsoft-Windows-Audio", "0x0400000000000000", "5"], **options)
                start = dt.datetime.now()
                for _ in range(duration):
                    if (folder / "STOP").exists():
                        break
                    time.sleep(1)
            finally:
                sp.check_output([logman, "stop", tag, "-ets"], **options)
            elapsed = (dt.datetime.now() - start).total_seconds()
            result = sp.check_output([str(system / "wevtutil.exe"), "qe", path, "/lf:true", "/f:xml",
                                      "/q:*[System[Provider[@Name='Microsoft-Windows-Audio']]]",
                                      "/uni:true", "/c:256"], **options)
            markers = list(host_glitches(result))
            journal.save([f"{start.isoformat(' ', timespec='milliseconds')} PC switch_probe "
                          f"seconds={elapsed:.1f} host_markers={len(markers)} limit=256", *markers])
    except (OSError, sp.SubprocessError, ValueError, ET.ParseError):
        journal.save([f"{start.isoformat(' ', timespec='milliseconds')} PC switch_probe unavailable"])


def measure_clock(adb, target):
    # Send multiple queries over one shell to exclude adb startup from the best sample.
    with sp.Popen([adb, "-s", target, "shell", "-T", "sh"], stdin=sp.PIPE, stdout=sp.PIPE,
                  stderr=sp.DEVNULL, creationflags=sp.CREATE_NO_WINDOW) as proc:
        timer = threading.Timer(6, proc.kill)
        timer.start()
        try:
            samples = []
            for _ in range(4):
                start = time.time_ns() // 1000000
                proc.stdin.write(b"date +%s%3N\n")
                proc.stdin.flush()
                phone = int(proc.stdout.readline())
                end = time.time_ns() // 1000000
                samples.append((end-start, phone-(start+end)//2, phone))
            width, offset, phone = min(samples)
            stamp = dt.datetime.fromtimestamp(phone / 1000)
            return f"{stamp.isoformat(' ', timespec='milliseconds')} offset_ms {offset} rtt_ms {width}"
        finally:
            proc.kill()
            timer.cancel()


def comparison(records):
    """Compare only sessions with two LE connections, without assuming PC and phone clocks match."""
    offsets = [(t, int(e.split()[1])) for t, e in records if e.startswith("offset_ms ") and int(e.split()[3]) < 100]
    renders = [t for t, e in records if e == "PC render 1"]
    links = {}
    bursts = {}
    for i, (stamp, event) in enumerate(records):
        if event in ("HCI L first targeted", "HCI R first targeted"):
            bursts[event[4]] = stamp
        if event.startswith(("HCI L down ", "HCI R down ")):
            links.pop(event[4], None)
            bursts.pop(event[4], None)
        if event not in ("HCI L up", "HCI R up"):
            continue
        links[event[4]] = stamp
        if len(links) < 2 or max(links.values()) - min(links.values()) > dt.timedelta(seconds=10):
            continue
        gap = round(abs((links["L"] - links["R"]).total_seconds()) * 1000, 3)
        timing = ""
        if all(side in bursts and 0 <= (links[side] - bursts[side]).total_seconds() <= 5 for side in "LR"):
            adv_gap = abs((bursts["L"] - bursts["R"]).total_seconds()) * 1000
            timing = f" targeted_gap_ms={adv_gap:.3f}" + "".join(
                f" {side}_setup_ms={(links[side]-bursts[side]).total_seconds()*1000:.3f}" for side in "LR")
        links.clear()
        bursts.clear()
        close = [(abs((stamp-t).total_seconds()), offset) for t, offset in offsets
                 if abs((stamp-t).total_seconds()) <= 3600]
        pc = "unknown"
        if close:
            age, offset = min(close)
            deltas = [(t-stamp).total_seconds()*1000 + offset for t in renders
                      if abs((t-stamp).total_seconds()*1000 + offset) <= 10000]
            if deltas:
                pc = f"{min(deltas, key=abs):.1f} clock_sample_age_s={round(age)}"
        observed = set()
        result = "unknown"
        for t, e in records[i+1:]:
            if (t-stamp).total_seconds() > 120 or e in ("HCI L up", "HCI R up"):
                break
            if e in ("pair timeout", "log LE stream start timed out"):
                result = "timeout"
                break
            if e in ("log L ASE STREAMING", "log R ASE STREAMING", "L cis 1>2", "R cis 1>2"):
                observed.add(e.removeprefix("log ")[0])
            if len(observed) == 2 or e == "log ASE left=true right=true media=true":
                result = "both_streaming"
                break
            if e.startswith(("HCI L down", "HCI R down")):
                result = "link_down"
                break
        yield f"{stamp.isoformat(' ', timespec='milliseconds')} gap_ms={gap}{timing} pc_minus_second_link_ms={pc} {result}"


def stream_setups(records):
    """Pair per-ear setup replies within a single attempt. Do not infer audibility."""
    latest_mirror = None
    latest_render = None
    start = None
    for i, (stamp, event) in enumerate(records):
        if event.startswith("SoundMirror "):
            latest_mirror = (stamp, event.split()[1])
        if event.startswith("PC render "):
            latest_render = (stamp, event.split()[2])
        switch = event in ("log MDR switch requested", "log MDR force switch requested")
        if not switch:
            if event not in ("log L QoS request", "log R QoS request"):
                continue
            if start and (stamp-start).total_seconds() <= 0.1 and event != first:
                continue
            start, first = stamp, event
        fields = [stamp.isoformat(" ", timespec="milliseconds"), "switch" if switch else "setup"]
        if latest_render:
            fields.append(f"last_pc_render_state={latest_render[1]}@{latest_render[0]:%m-%dT%T}")
        if latest_mirror:
            fields.append(f"last_mirror={latest_mirror[1]}@{latest_mirror[0]:%m-%dT%T.%f}"[:-3])
        requests, replies, streams = {}, {}, {}
        for j in range(i, len(records)):
            t, e = records[j]
            # Reattaching one ear to an already streaming group took 6.35 s.
            if (t-stamp).total_seconds() > (5 if switch else 15):
                break
            if j != i and e in ("log MDR switch requested", "log MDR force switch requested"):
                break
            if e in ("pair timeout", "log LE stream start timed out"):
                fields.append("timeout=1")
                break
            if switch:
                if e.startswith("log MDR active_index=Some("):
                    fields.append("reported_index=" + e.split("(", 1)[1].split(")", 1)[0])
                    fields.append(f"report_ms={(t-stamp).total_seconds()*1000:.0f}")
                    break
                continue
            if e in ("log L QoS request", "log R QoS request"):
                if e[4] in requests or (t-stamp).total_seconds() > 0.1:
                    break
                requests[e[4]] = t
            elif e in ("log L ASE QOS_CONFIGURED", "log R ASE QOS_CONFIGURED") and e[4] in requests:
                replies.setdefault(e[4], t)
            elif e in ("log L ASE STREAMING", "log R ASE STREAMING") and e[4] in replies:
                streams.setdefault(e[4], t)
                if len(streams) == 2:
                    break
            elif e in ("log L ASE RELEASING", "log R ASE RELEASING"):
                break
            elif e.startswith(("HCI L down ", "HCI R down ")) and e[4] in requests:
                break
        if not switch:
            fields.append("requested=" + "".join(sorted(requests)))
            fields += [f"{side}_qos_ms={(replies[side]-requests[side]).total_seconds()*1000:.0f}"
                       if side in replies else f"{side}_qos_ms=unknown" for side in ("L", "R")]
            fields.append("streaming_seen=" + ("".join(sorted(streams)) or "none"))
        yield " ".join(fields)


def phy_windows(records):
    """Match each audio start to one unambiguous controller PHY request/result.

    Count from the command, not from the audio start or the last GATT callback.
    A PHY update complete is a local event, not a remote acknowledgement.
    """
    for side in "LR":
        hci = [(t, e[6:]) for t, e in records if e.startswith(f"HCI {side} ")]
        for i, (start, event) in enumerate(hci):
            if event != "cis_established":
                continue
            request = done = alf = None
            end = "unobserved"
            for j in range(i + 1, len(hci)):
                t, item = hci[j]
                if ((t - start).total_seconds() > 10 or item == "up"
                        or item.startswith(("create_cis", "cis_established"))):
                    break
                if item.startswith(("cis_end ", "down ")):
                    end = item.split()[1]
                    break
                if item.startswith("alf=2/") and alf is None:
                    alf = t
                if done is not None:
                    continue
                if (t - start).total_seconds() > 6:
                    break
                if item.startswith("set_phy "):
                    if item != "set_phy masks=2/1" or request is not None:
                        break
                    request = t
                elif item.startswith("phy=") and request is not None:
                    if item != "phy=2/1":
                        break
                    done = t
            if done is not None:
                yield start, side, request, done, alf, end


def setup_context(records, start, side, request, done):
    """Keep actual setup timing separate from a later ACL PHY procedure."""
    index = bisect_right(records, (start, "\uffff"))
    cis = qos = ase = params = idle_request = idle_done = None
    idle_search = True
    current_attempt = True
    for j in range(index-1, -1, -1):
        t, e = records[j]
        if e.startswith((f"HCI {side} down ", side + " down ")):
            break
        if e in (f"HCI {side} up", side + " up"):
            # The "initial" event sorts before HCI up. Samsung can report
            # the same ACL a few milliseconds later, with lower precision.
            if params is None:
                for k in range(j-1, -1, -1):
                    at, event = records[k]
                    if (t-at).total_seconds() > .020 or event.startswith(f"HCI {side} down "):
                        break
                    if event.startswith(f"HCI {side} initial "):
                        params = event
                        break
            break
        if params is None and e.startswith((f"HCI {side} initial ", f"HCI {side} update status=0 ")):
            params = e
        if e.startswith(f"HCI {side} cis_end ") or (e == f"HCI {side} cis_established" and t != start):
            current_attempt = False
        if current_attempt and (start-t).total_seconds() <= 15:
            if idle_search and e.startswith((f"HCI {side} phy=", f"HCI {side} set_phy ")):
                if idle_done is None and e == f"HCI {side} phy=2/2":
                    idle_done = t
                else:
                    if idle_done and e == f"HCI {side} set_phy masks=2/2":
                        idle_request = t
                    idle_search = False
            if e.startswith(f"HCI {side} create_cis ") and cis is None:
                cis = t
            if e == f"log {side} QoS request" and qos is None:
                qos = t
        if params is not None and (not current_attempt or (start-t).total_seconds() > 15):
            break
    for j in range(index, len(records)):
        t, e = records[j]
        if t > done:
            break
        if t <= request and e.startswith(f"HCI {side} update status=0 "):
            params = e
        if e == f"log {side} ASE STREAMING" and ase is None:
            ase = t
        if e == f"log {side} QoS request":
            qos = None
    if cis:
        yield f"create_to_cis_ms={(start-cis).total_seconds()*1000:.1f}"
        if idle_request and idle_request <= cis:
            yield f"prior_phy_2_2_ms={(idle_done-idle_request).total_seconds()*1000:.1f}"
            yield f"prior_phy_done_minus_create_ms={(idle_done-cis).total_seconds()*1000:.1f}"
    if qos and cis and qos <= cis and ase:
        yield f"qos_to_stream_ms={(ase-qos).total_seconds()*1000:.0f}"
    match = re.search(r"interval=(\d+) latency=(\d+) timeout=(\d+)", params or "")
    if match:
        yield f"acl_interval_ms={int(match[1])*1.25:g} latency={match[2]} supervision_ms={int(match[3])*10}"


def phy_report(records):
    offsets = [(t, int(e.split()[1])) for t, e in records if e.startswith("offset_ms ") and int(e.split()[3]) < 100]
    pc = [(t, e[-1]) for t, e in records if e.startswith("PC render ")]
    peaks = [(t, e[-1]) for t, e in records if e.startswith("PC xm6_peak=")]
    for start, side, request, done, alf, end in sorted(phy_windows(records)):
        fields = [start.isoformat(" ", timespec="milliseconds"), side,
                  f"cis_to_request_ms={(request-start).total_seconds()*1000:.1f}",
                  f"phy_2_1_ms={(done-request).total_seconds()*1000:.1f}",
                  f"end_in_10s={end}"]
        if alf:
            fields.append(f"alf2_minus_phy_complete_ms={(alf-done).total_seconds()*1000:.1f}")
        fields.extend(setup_context(records, start, side, request, done))
        offset = min(offsets, key=lambda x: abs(x[0]-start), default=None)
        calibrated = offset and abs((offset[0]-start).total_seconds()) < 300
        pc_time = start - dt.timedelta(milliseconds=offset[1]) if calibrated else start
        before = next(((t, state) for t, state in reversed(pc) if t <= pc_time), None)
        if before:
            fields.append(f"last_pc_render={before[1]}@{before[0]:%m-%dT%T}")
        if calibrated:
            # The meter stamps the start of each one-second sample window.
            samples = [value for at, value in peaks
                       if -1 <= (at-start).total_seconds()+offset[1]/1000 <= 3]
            if samples:
                fields.append("pc_peak_near_start=" + max(samples))
        yield " ".join(fields)


def loss_context(records, i, side):
    """Limit evidence to this ACL lifetime. Never project an old RSSI onto a loss."""
    t = records[i][0]
    last = {}
    for j in range(i-1, -1, -1):
        when, e = records[j]
        age = (t-when).total_seconds()
        if age > 60:
            break
        if e.startswith((side + " down ", f"HCI {side} down ")):
            if age > .3:
                break
            continue
        if not e.startswith(f"HCI {side} "):
            continue
        event = e[6:]
        if event == "up":
            last["up"] = when, event
            continue  # "initial" sorts before "up" at the same timestamp.
        if "up" in last and when < last["up"][0]:
            break
        if event.startswith(("initial ", "update status=0 ")):
            last.setdefault("params", (when, event))
        if event.startswith(("encrypted", "rssi=", "phy=", "cis_end ")):
            last.setdefault(event.split()[0].split("=")[0], (when, event))
    if "params" in last:
        match = re.search(r"interval=(\d+) latency=(\d+) timeout=(\d+)", last["params"][1])
        if match:
            yield f"interval_ms={int(match[1])*1.25:g} latency={match[2]} supervision_ms={int(match[3])*10}"
    if "up" in last and "encrypted" in last:
        yield f"up_to_encrypted_ms={(last['encrypted'][0]-last['up'][0]).total_seconds()*1000:.0f}"
    if "phy" in last:
        when, event = last["phy"]
        yield f"last_{event} phy_age_ms={(t-when).total_seconds()*1000:.1f}"
    if "rssi" in last:
        when, event = last["rssi"]
        yield f"{event} rssi_age_ms={(t-when).total_seconds()*1000:.0f}"
    if "cis_end" in last and (t-last["cis_end"][0]).total_seconds() <= .05:
        yield "cis_reason=" + last["cis_end"][1].split()[1]


def radio_losses(records):
    """Keep control route and audio rejoin distinct. ACL up is not a CIS."""
    previous = {}
    flags = None
    for i, (t, e) in enumerate(records):
        if e.startswith("log MDR active_index="):
            flags = (t, e.split(", ", 1)[1])
        if not re.fullmatch(r"(?:[LR] down 8|HCI [LR] down 0x08(?: elapsed_us=\d+)?)", e):
            continue
        side = e.removeprefix("HCI ")[0]
        # The Samsung disconnection callback can trail HCI by 227 ms.
        if side in previous and (t-previous[side]).total_seconds() <= 0.30:
            continue
        previous[side] = t
        fields = [t.isoformat(" ", timespec="milliseconds"), side, "timeout=0x08"]
        fields.extend(loss_context(records, i, side))
        if flags is not None and (t-flags[0]).total_seconds() <= 60:
            fields.append(f"last_flags_at={flags[0]:%T} {flags[1]}")
        seen = set()
        for j in range(i+1, len(records)):
            stamp, event = records[j]
            ms = (stamp-t).total_seconds() * 1000
            if ms > 120000:
                break
            if ms <= 300 and event in (side + " down 8", f"HCI {side} down 0x08"):
                continue
            if ms > 50 and event.startswith((side + " down ", f"HCI {side} down ")):
                fields.append(f"lost_again_ms={ms:.0f}")
                break
            stage = {f"{side} up": "acl", f"HCI {side} up": "acl",
                     f"{side} cis 1>2": "cis", f"log {side} ASE STREAMING": "ase"}.get(event)
            if stage and stage not in seen:
                fields.append(f"{stage}_ms={ms:.0f}")
                seen.add(stage)
                if stage == "ase":
                    break
        yield " ".join(fields)


def incidents(rows):
    """Correlate each stream timeout with the surrounding XM6 setup attempt."""
    records = []
    for row in rows:
        day, clock, event = row.split(" ", 2)
        records.append((dt.datetime.fromisoformat(day + " " + clock), event))
    records.sort()
    latencies = {}
    for i, (stamp, event) in enumerate(records):
        if event in ("HCI L up", "HCI R up", "L up", "R up"):
            latencies.pop(event.split()[-2], None)
        elif " down " in event:
            side = event.removeprefix("HCI ").split()[0]
            if side in ("L", "R"):
                latencies.pop(side, None)
        elif event.startswith(("HCI L update status=0 ", "HCI R update status=0 ")):
            m = re.search(r"\blatency=(\d+)\b", event)
            if m:
                latencies[event.split()[1]] = int(m[1])
        if event not in ("pair timeout", "log LE stream start timed out"):
            continue
        if event.startswith("log ") and any(
            e == "pair timeout" and abs((t - stamp).total_seconds()) <= 0.05
            for t, e in records
        ):
            continue
        before = [(t, e) for t, e in records[:i] if (stamp-t).total_seconds() <= 60]
        recent = [(t, e) for t, e in before if (stamp-t).total_seconds() <= 5]
        requests = {e.split()[1]: t for t, e in recent if e in ("log L codec request", "log R codec request")}
        enabling = {e.split()[1]: t for t, e in recent if e in ("log L ASE ENABLING", "log R ASE ENABLING")}
        qos = {e.split()[1]: t for t, e in recent if e in ("log L ASE QOS_CONFIGURED", "log R ASE QOS_CONFIGURED")}
        cis_start = any(e in ("L cis 0>1", "R cis 0>1") for _, e in recent)
        if not requests and not enabling and not qos and not cis_start and event != "pair timeout":
            continue
        stage = ("ENABLING" if enabling or cis_start else
                 "QOS" if qos else
                 "CODEC" if requests else "unknown")
        up = {e.split()[-2]: t for t, e in before if e in ("HCI L up", "HCI R up", "L up", "R up")}
        gap = round(abs((up["L"]-up["R"]).total_seconds())*1000, 3) if len(up) == 2 else None
        missing = [side for side, start in sorted(requests.items()) if not any(
            t >= start and e == f"log {side} ASE CODEC_CONFIGURED" for t, e in before)]
        extras = [f"stage={stage}"]
        if len(enabling) == 2:
            enabling_gap = round(abs((enabling["L"] - enabling["R"]).total_seconds()) * 1000, 1)
            extras.append(f"enabling_gap_ms={enabling_gap}")
        if latencies:
            lat_text = ",".join(f"{s}:{latencies[s]}" for s in ("L", "R") if s in latencies)
            extras.append(f"latency={lat_text}")
        if len(qos) == 2:
            gap_ms = (qos["L"] - qos["R"]).total_seconds() * 1000
            extras.append(f"qos_L_minus_R_ms={gap_ms:.0f}")
        after = []
        for t, e in records[i+1:]:
            if (t-stamp).total_seconds() > 90 or (t != stamp and e in ("pair timeout", "log LE stream start timed out")):
                break
            if (" down " in e or "features status=0x3e" in e or "required service missing" in e
                    or "force switch" in e or "prior adv=" in e or "ASE STREAMING" in e
                    or "cached_services=" in e and ("ASCS=0" in e or "PACS=0" in e)):
                if e not in after:
                    after.append(e)
        yield (f"{stamp.isoformat(' ', timespec='milliseconds')} setup_gap_ms={gap} "
               f"codec_reply_not_seen={','.join(missing) if requests else 'unknown'} "
               + " ".join(extras) + (" " + " | ".join(after) if after else ""))


class Journal:
    def __init__(self, folder):
        self.folder = folder
        self.lock = threading.Lock()
        self.cache = {}
        self.dirty = True
        for path in folder.glob("events-????-??-??.log"):
            try:
                day = dt.date.fromisoformat(path.stem[7:])
            except ValueError:
                continue
            if 0 <= (dt.date.today() - day).days < 14:
                self.cache[day] = set(path.read_text().splitlines())

    def save(self, rows):
        today = dt.date.today()
        with self.lock:
            additions = {}
            for row in rows:
                day = dt.date.fromisoformat(row[:10])
                if not 0 <= (today - day).days < 14:
                    continue
                dest = self.folder / f"events-{day}.log"
                if day not in self.cache:
                    self.cache[day] = set(dest.read_text().splitlines()) if dest.exists() else set()
                saved = self.cache[day]
                if row not in saved:
                    batch = additions.setdefault(day, {})
                    if len(saved) + len(batch) < 40000:
                        batch[row] = None
            for day, batch in additions.items():
                if not batch:
                    continue
                with (self.folder / f"events-{day}.log").open("a", encoding="ascii") as f:
                    f.writelines(row + "\n" for row in batch)
                self.cache[day].update(batch)
                self.dirty = True
            for day in list(self.cache):
                if (today-day).days >= 14:
                    del self.cache[day]
                    self.dirty = True

    def status(self, state):
        for path in self.folder.glob("events-????-??-??.log"):
            if re.fullmatch(r"events-\d{4}-\d\d-\d\d\.log", path.name) and path.stem[7:] < str(dt.date.today()-dt.timedelta(days=13)):
                path.unlink(missing_ok=True)
        (self.folder / "status.txt").write_text(f"{dt.datetime.now():%F %T} pid={os.getpid()} {state}\n")

    def summarize(self):
        with self.lock:
            if not self.dirty:
                return
            rows = [row for values in self.cache.values() for row in values]
            self.dirty = False
        dest = self.folder / "incidents.txt"
        output = "".join(row + "\n" for row in incidents(rows))
        if not dest.exists() or dest.read_text() != output:
            dest.write_text(output)
        records = sorted((dt.datetime.fromisoformat(row[:row.find(" ", 11)]), row[row.find(" ", 11)+1:]) for row in rows)
        (self.folder / "connections.txt").write_text("".join(row + "\n" for row in comparison(records)))
        (self.folder / "setups.txt").write_text("".join(row + "\n" for row in stream_setups(records)))
        (self.folder / "radio-losses.txt").write_text("".join(row + "\n" for row in radio_losses(records)))
        (self.folder / "phy-transitions.txt").write_text("".join(row + "\n" for row in phy_report(records)))


class SnapshotSchedule:
    """Don't tear down logcat or poll a busy Bluetooth service on dump errors."""
    def __init__(self):
        self.next_try = 0
        self.failed = False
        self.result = 0

    def refresh(self, snapshot, target):
        if time.monotonic() >= self.next_try:
            try:
                self.result = snapshot(target)
                self.failed = False
            except (OSError, sp.SubprocessError, ValueError, struct.error, zlib.error) as exc:
                self.result = "unavailable-" + type(exc).__name__
                self.failed = True
            self.next_try = time.monotonic() + (90 if self.failed else 10)
        return self.result


def watch(args):
    import msvcrt
    folder = args.output
    folder.mkdir(parents=True, exist_ok=True)
    guard = (folder / "watch.lock").open("a+b")
    msvcrt.locking(guard.fileno(), msvcrt.LK_NBLCK, 1)
    pair = {args.left.upper(): "L", args.right.upper(): "R"}
    journal = Journal(folder)
    capture = threading.Event()
    flags = sp.CREATE_NO_WINDOW

    def adb(*cmd, timeout=20):
        return sp.check_output([args.adb, *cmd], timeout=timeout, stderr=sp.DEVNULL, creationflags=flags)

    def snapshot(target):
        try:
            journal.save(list(mirror_events(adb("-s", target, "shell", MEDIA_QUERY, timeout=5))))
        except (OSError, sp.SubprocessError, ValueError):
            pass
        try:
            journal.save([measure_clock(args.adb, target)])
            journal.save(list(windows_events()))
        except (OSError, sp.SubprocessError, ValueError, ET.ParseError):
            pass  # Host clock or audio channel unavailable. Still save the phone trace.
        data = adb("-s", target, "shell", "dumpsys", "-t", "3", "bluetooth_manager", timeout=7)
        observed = adb("-s", target, "shell", "date", "+%F_%T.%3N").decode().strip().replace("_", " ")
        stamp = dt.datetime.fromisoformat(observed).isoformat(" ", timespec="milliseconds")
        rows = [f"{stamp} {profile}" for profile in cache_profiles(data, pair)]
        for us, event in controller(packets(data), pair, cis_hints(data, pair)):
            stamp = dt.datetime(1970, 1, 1) + dt.timedelta(microseconds=us)
            rows.append(f"{stamp:%Y-%m-%d %H:%M:%S.%f} HCI {event}")
        for value, event in direct_clients(data, pair):
            stamp = local_stamp(value, dt.datetime.now())
            if stamp:
                rows.append(f"{stamp.isoformat(' ', timespec='milliseconds')} {event}")
        journal.save(sorted(rows))
        return len(rows)

    def import_phone(target):
        try:
            data = adb("-s", target, "shell", "run-as", "com.sonylight.app", "cat", "no_backup/xm6-links.log")
        except sp.SubprocessError:
            return 0
        rows = [s for s in data.decode("ascii", "ignore").splitlines() if re.fullmatch(
            r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3} (?:L|R|pair) (?:timeout|configure|cis [0-2]>[0-2]|direct (?:gms|app)|up|down \d{1,3}|rssi -?\d{1,3})", s)]
        journal.save(rows)
        return len(rows)

    last_probe = -float("inf")
    meter = None

    def consume(stream):
        nonlocal last_probe, meter
        previous = {}
        for raw in stream:
            line = raw.decode("utf8", "replace")
            event = log_event(line.rstrip(), pair)
            if not event or not re.match(r"^\d\d-\d\d \d\d:\d\d:\d\d\.\d{3} ", line):
                continue
            now = dt.datetime.now()
            stamp = local_stamp(line[:18], now)
            if stamp is None:
                continue
            asymmetric = event in ("ASE left=true right=false media=true", "ASE left=false right=true media=true")
            if "required service missing" in event or event.endswith("EATT rx") or asymmetric:
                window = 5 if event.endswith("EATT rx") else 30
                if event in previous and (stamp-previous[event]).total_seconds() < window:
                    continue
                previous[event] = stamp
            journal.save([f"{stamp.isoformat(' ', timespec='milliseconds')} log {event}"])
            if meter_trigger(event, stamp, now) and (meter is None or not meter.is_alive()):
                meter = threading.Thread(target=probe_meter, args=(folder, journal), daemon=False)
                meter.start()
            if current_switch(event, stamp, now, last_probe):
                last_probe = time.monotonic()
                threading.Thread(target=probe_switch, args=(folder, journal), daemon=False).start()
            if asymmetric or any(s in event for s in ("stream start timed out", "required service missing",
                                        "CIS lost to link timeout", "Rejoin balanced request",
                                        "LE client connected", "GATT link", "ASE STREAMING", " targeted",
                                        "MDR switch requested", "MDR force switch requested")):
                capture.set()

    schedule = SnapshotSchedule()
    while not (folder / "STOP").exists():
        process = None
        try:
            devices = [s.split()[0] for s in adb("devices").decode().splitlines() if s.endswith("\tdevice")]
            target = next((s for s in devices if s == args.serial), None)
            if not target:
                target = next((s for s in devices if s.startswith("adb-" + args.serial + "-")
                               and adb("-s", s, "shell", "getprop", "ro.serialno").decode().strip() == args.serial), None)
            if not target:
                journal.status("waiting for paired phone")
                time.sleep(15)
                continue
            process = sp.Popen([args.adb, "-s", target, "logcat", "-T", "3000", "-b", "main", "-v", "threadtime",
                                "-s", "bluetooth:I", "SonyLight:I", "SonyLightStream:I", "LeAudioService:I"],
                               stdout=sp.PIPE, stderr=sp.DEVNULL, creationflags=flags)
            reader = threading.Thread(target=consume, args=(process.stdout,), daemon=True)
            reader.start()
            count, synced = schedule.refresh(snapshot, target), import_phone(target)
            while reader.is_alive() and not (folder / "STOP").exists():
                journal.summarize()
                journal.status(f"connected hci_rows={count} phone_rows={synced}")
                for _ in range(12):
                    if capture.wait(5) or not reader.is_alive() or (folder / "STOP").exists():
                        break
                if not reader.is_alive() or (folder / "STOP").exists():
                    break
                if capture.is_set():
                    time.sleep(10)
                    capture.clear()
                    if (folder / "STOP").exists():
                        break
                    count = schedule.refresh(snapshot, target)
                elif schedule.failed:
                    count = schedule.refresh(snapshot, target)
                synced = import_phone(target)
        except (OSError, sp.SubprocessError, ValueError, struct.error, zlib.error) as exc:
            journal.status("retry " + type(exc).__name__)
        finally:
            if process is not None:
                process.kill()
                process.wait()
                reader.join(timeout=3)
        time.sleep(5)
    journal.status("stopped")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--left", required=True)
    parser.add_argument("--right", required=True)
    parser.add_argument("--output", type=Path, required=True)
    options = parser.parse_args()
    if options.left.upper() == options.right.upper() or not all(
            re.fullmatch(r"[0-9a-fA-F]{2}:[0-9a-fA-F]{2}", s) for s in (options.left, options.right)):
        parser.error("provide distinct two-byte suffixes")
    watch(options)
