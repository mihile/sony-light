import datetime as dt
import unittest
from unittest.mock import Mock, patch

from xm6_watch import SnapshotSchedule, cache_profiles, comparison, controller, direct_clients, incidents, local_stamp, log_event


class Xm6WatchTest(unittest.TestCase):
    pair = {"AA:01": "L", "AA:02": "R"}

    @patch("xm6_watch.time.monotonic")
    def test_dump_failure_does_not_restart_capture_or_poll_in_a_loop(self, clock):
        clock.return_value = 10
        dump = Mock(side_effect=[ValueError("no summary"), 14])
        schedule = SnapshotSchedule()
        self.assertEqual(schedule.refresh(dump, "phone"), "unavailable-ValueError")
        clock.return_value = 99
        self.assertTrue(schedule.failed)
        schedule.refresh(dump, "phone")
        self.assertEqual(dump.call_count, 1)
        clock.return_value = 100
        self.assertEqual(schedule.refresh(dump, "phone"), 14)
        self.assertFalse(schedule.failed)

    def test_handoff_and_latency_messages_exclude_host_identity(self):
        for raw, event in (
            ("SonyLight: Android MDR action: MultipointSwitchPlayback(00:00:00:00:BB:01)", "MDR switch requested"),
            ("SonyLight: MDR ACK timeout (2) for cmd 0x36, advancing queue", "MDR ACK timeout 2 cmd=0x36"),
            ("PrepareAndSendConfigQos: group_id: 2, xx:xx:xx:xx:aa:01", "L QoS request"),
            ("PrepareAndSendEnable: group_id: 2, xx:xx:xx:xx:aa:02", "R enable request"),
        ):
            self.assertEqual(log_event(raw, self.pair), event)

    def test_handle_reuse(self):
        rows = [(0, 16, bytes.fromhex("3e1f0a001100000202aa") + bytes(23)),
                (10, 32, bytes.fromhex("060403110013")),
                (3713138, 16, bytes.fromhex("050400110016")),
                (4000000, 16, bytes.fromhex("3e1f0a001100000201aa") + bytes(23)),
                (4000100, 16, bytes.fromhex("05040011003e"))]
        self.assertEqual([event for _, event in controller(rows, self.pair)],
                         ["R up", "R disconnect request", "R down 0x16 elapsed_us=3713128",
                          "L up", "L down 0x3e"])

    def test_nearby_ad_is_metadata_only(self):
        ad = bytearray(28)
        ad[0], ad[2:5], ad[7:9] = 0x3e, b"\x0d\x01\x05", b"\x02\xaa"
        ad.extend(bytes.fromhex("02010003164e18"))
        rows = [(100, 16, bytes(ad)), (135, 16, bytes.fromhex("3e1f0a001100000202aa") + bytes(23))]
        self.assertEqual(list(controller(rows, self.pair)), [(100, "R prior adv=184e directed=1"), (135, "R up")])

    def test_first_targeted_announcement_precedes_last_report(self):
        ad = bytearray(28)
        ad[0], ad[2:5], ad[7:9] = 0x3e, b"\x0d\x01\x05", b"\x02\xaa"
        ad.extend(bytes.fromhex("02010004164e1801"))
        rows = [(100, 16, bytes(ad)), (190, 16, bytes(ad)),
                (200, 16, bytes.fromhex("3e1f0a001100000202aa") + bytes(23))]
        self.assertEqual(list(controller(rows, self.pair)), [
            (100, "R first targeted"), (190, "R prior adv=184e directed=1"), (200, "R up")])

    def test_address_cache_excludes_unrelated_hash_and_ambiguous_suffix(self):
        service = b"Service: handle=0x1, end_handle=0x5, uuid=00001800-0000-1000-8000-00805f9b34fb\r\n"
        data = (b"[gatt_cache_00000000aa02]\r\n" + service + b"\r\n[gatt_hash_fake]\r\n" +
                service.replace(b"1800", b"184e") + b"\r\n[gatt_cache_00000000aa01]\r\n" +
                service.replace(b"1800", b"184e") + service.replace(b"1800", b"1850"))
        self.assertEqual(list(cache_profiles(data, self.pair)), [
            "R cached_services=1 ASCS=0 PACS=0 MDR=0", "L cached_services=2 ASCS=1 PACS=1 MDR=0"])
        self.assertFalse(list(cache_profiles(data + data, self.pair)))

    def test_connection_gap_split(self):
        base = dt.datetime(2026, 12, 28, 9, 40, 55)
        rows = [(base + dt.timedelta(milliseconds=ms), e) for ms, e in (
            (353, "HCI L first targeted"), (372, "HCI L up"),
            (2375, "HCI R first targeted"), (2434, "HCI R up"), (16940, "pair timeout"))]
        self.assertIn("targeted_gap_ms=2022.000 L_setup_ms=19.000 R_setup_ms=59.000", next(comparison(rows)))

    def test_no_other_device_or_payload(self):
        line = "PrepareAndSendCodecConfigure: xx:xx:xx:xx:aa:02 -> secret"
        self.assertEqual(log_event(line, self.pair), "R codec request")
        self.assertIsNone(log_event(line.replace("aa:02", "aa:03"), self.pair))
        data = (b"12-28 09:41:00.653--BtGatt.GattService clientConnect(com.google.android.gms)"
                b" -clientIf=102 device=XX:XX:XX:XX:AA:02, transport=LE, addressType=0, isDirect=true")
        self.assertEqual(list(direct_clients(data, self.pair)), [("12-28 09:41:00.653", "R direct gms")])

    def test_new_year(self):
        self.assertEqual(local_stamp("12-31 23:59:59.999", dt.datetime(2027, 1, 1)).year, 2026)

    def test_pc_time_is_adjusted_only_with_recent_clock_measurement(self):
        base = dt.datetime(2026, 12, 28, 9, 40, 55)
        rows = [(base + dt.timedelta(milliseconds=ms), e) for ms, e in (
            (372, "HCI L up"), (1480, "PC render 1"), (2434, "HCI R up"),
            (16940, "log LE stream start timed out"), (2500000, "offset_ms 917 rtt_ms 8"))]
        self.assertIn("gap_ms=2062.0 pc_minus_second_link_ms=-37.0", next(comparison(rows)))
        self.assertIn("unknown timeout", next(comparison(rows[:-1])))

    def test_timeout_attribution(self):
        switch = log_event("SonyLight: Android MDR action: MultipointForceSwitch blocking_mac: 00:00:00:00:BB:01", self.pair)
        rows = ["00.000 HCI L up", "02.062 HCI R up", "11.000 log L codec request",
                "11.000 log R codec request", "11.047 log L ASE CODEC_CONFIGURED",
                "14.500 log LE stream start timed out", "14.500 pair timeout",
                "21.000 HCI R down 0x3e", "46.000 log " + switch]
        result = list(incidents(["2026-12-28 09:41:" + row for row in rows]))
        self.assertEqual(len(result), 1)
        self.assertIn("setup_gap_ms=2062.0 codec_reply_not_seen=R", result[0])
        self.assertIn("stage=CODEC", result[0])
        self.assertIn("log MDR force switch requested", result[0])

    def test_enabling_timeout_captures_stage_gap_and_latency_asymmetry(self):
        rows = [
            "2026-12-29 10:34:36.612 HCI L up",
            "2026-12-29 10:34:36.666 HCI R up",
            "2026-12-29 10:34:37.607 HCI L update status=0 interval=24 latency=0 timeout=500",
            "2026-12-29 10:34:44.011 HCI R update status=0 interval=24 latency=5 timeout=500",
            "2026-12-29 13:14:16.452 log L ASE ENABLING",
            "2026-12-29 13:14:17.101 log R ASE ENABLING",
            "2026-12-29 13:14:19.459 log LE stream start timed out",
            "2026-12-29 13:14:19.460 pair timeout",
            "2026-12-29 13:14:19.486 L down 22",
        ]
        result = list(incidents(rows))
        self.assertEqual(len(result), 1)
        self.assertIn("stage=ENABLING enabling_gap_ms=649.0 latency=L:0,R:5", result[0])

    def test_direct_clients_deduplicates_cis_burst(self):
        data = (
            b"12-29 13:14:27.832--LEASM-CONN CIS 1 to 2, (XX:XX:XX:XX:AA:02)\n"
            b"shim::btm  2026-12-29 13:14:27.833 ISO CIS established event : xx:xx:xx:xx:aa:02 status:HCI_SUCCESS\n"
        )
        self.assertEqual(list(direct_clients(data, self.pair)), [("12-29 13:14:27.832", "R cis 1>2")])


if __name__ == "__main__":
    unittest.main()
