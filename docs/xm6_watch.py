"""Local, read-only XM6 recorder. Device selection and output are local to this PC."""
import argparse
import base64
import datetime as dt
import os
from pathlib import Path
import re
import struct
import subprocess as sp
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


def controller(rows, pair):
    # Track only successful enhanced LE connections. Classic can use the same
    # identity and the controller reuses handles after disconnects.
    suffix = {bytes.fromhex(mac.replace(":", ""))[::-1]: side for mac, side in pair.items()}
    handles = {}
    pending = {}
    reports = {}
    targeted = {}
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
        elif kind == 16 and p[:3] == b"\x3e\x1f\x0a" and p[3] == 0:
            handle = p[4:6]
            handles.pop(handle, None)
            pending.pop(handle, None)
            if p[8:10] in suffix:
                side = handles[handle] = suffix[p[8:10]]
                burst = targeted.pop(p[8:10], None)
                if burst and 0 <= us - burst[1] <= 500000:
                    yield burst[0], side + " first targeted"
                report = reports.pop(p[8:10], None)
                if report and us - report[0] <= 100000:
                    yield report[0], f"{side} prior adv={report[1]:04x} directed={report[2]}"
                yield us, side + " up"
        elif kind == 32 and p[3:5] in handles:
            handle = p[3:5]
            if p[:2] == b"\x06\x04":
                pending[handle] = us
                yield us, handles[handle] + " disconnect request"
            elif p[:2] == b"\x13\x20" and len(p) >= 13:
                a, b, latency, timeout = struct.unpack_from("<4H", p, 5)
                yield us, f"{handles[handle]} update request {a}-{b} latency={latency} timeout={timeout}"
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
            for row in rows:
                day = dt.date.fromisoformat(row[:10])
                if not 0 <= (today - day).days < 14:
                    continue
                dest = self.folder / f"events-{day}.log"
                if day not in self.cache:
                    self.cache[day] = set(dest.read_text().splitlines()) if dest.exists() else set()
                saved = self.cache[day]
                if len(saved) < 40000 and row not in saved:
                    with dest.open("a", encoding="ascii") as f:
                        print(row, file=f)
                    saved.add(row)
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
            journal.save([measure_clock(args.adb, target)])
            journal.save(list(windows_events()))
        except (OSError, sp.SubprocessError, ValueError, ET.ParseError):
            pass  # Host clock or audio channel unavailable. Still save the phone trace.
        data = adb("-s", target, "shell", "dumpsys", "-t", "3", "bluetooth_manager", timeout=7)
        observed = adb("-s", target, "shell", "date", "+%F_%T.%3N").decode().strip().replace("_", " ")
        stamp = dt.datetime.fromisoformat(observed).isoformat(" ", timespec="milliseconds")
        rows = [f"{stamp} {profile}" for profile in cache_profiles(data, pair)]
        for us, event in controller(packets(data), pair):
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

    def consume(stream):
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
            if asymmetric or any(s in event for s in ("stream start timed out", "required service missing",
                                        "LE client connected", "GATT link", "ASE STREAMING", " targeted")):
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
