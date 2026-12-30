import datetime as dt
import unittest
from unittest.mock import Mock, patch

from xm6_meter import sample
from xm6_watch import (SnapshotSchedule, cache_profiles, cis_hints, comparison, controller, current_switch,
                       direct_clients, host_glitches, incidents, local_stamp, log_event, meter_trigger, mirror_events,
                       phy_report, radio_losses, stream_setups)


class Xm6WatchTest(unittest.TestCase):
    pair = {"AA:01": "L", "AA:02": "R"}

    @patch("xm6_watch.time.monotonic", return_value=345)
    def test_ignore_replayed_switches_and_rate_limit(self, _clock):
        now = dt.datetime(2026, 12, 30, 2, 3, 4)
        event = "MDR switch requested"
        self.assertTrue(current_switch(event, now, now, 0))
        self.assertFalse(current_switch(event, now, now, 340))
        self.assertFalse(current_switch(event, now - dt.timedelta(minutes=1), now, 0))
        self.assertFalse(current_switch("L ASE STREAMING", now, now, 0))

    def test_host_markers_do_not_attribute_to_device_or_log_payload(self):
        event = ("<Event xmlns='http://schemas.microsoft.com/win/2004/08/events'><System>"
                 "<Provider Name='Microsoft-Windows-Audio'/><EventID>41</EventID>"
                 "<TimeCreated SystemTime='2026-12-29T13:33:08.0010000Z'/></System>"
                 "<EventData>private</EventData></Event>")
        data = event + event.replace("41", "127") + event.replace("Microsoft-Windows-Audio", "other")
        rows = list(host_glitches(data.encode("utf-16-le")))
        self.assertEqual(len(rows), 1)
        self.assertTrue(rows[0].endswith(" PC audio_marker=41"))

    def test_receiver_state_does_not_imply_audio_or_leak_player_details(self):
        data = (b"2026-12-29_22:30:05.100\npackage:com.soundmirror.app uid:905\n"
                b" AudioPlaybackConfiguration piid:64 deviceIds:[] u/pid:905/2 state:started secret\n"
                b" ducked players piids:\n"
                b"12-29 22:30:02:100 new player piid:64 uid/pid:905/2 package:com.soundmirror.app type:x\n"
                b"12-29 22:30:02:105 player piid:64 event:started\n"
                b"12-29 22:30:03:115 releasing player piid:64, uid:905\n"
                b"12-29 22:30:04:100 new player piid:64 package:other.app type:x\n"
                b"12-29 22:30:04:105 player piid:64 event:paused\n")
        self.assertEqual(list(mirror_events(data)), [
            "2026-12-29 22:30:02.105 SoundMirror started",
            "2026-12-29 22:30:05.100 SoundMirror observed_active=1"])
        self.assertEqual(list(mirror_events(data.split(b" ducked")[0])), [])

    def test_restart_does_not_backfill_failed_attempt(self):
        rows = [
            ("14.281", "SoundMirror stopped"), ("17.259", "log L QoS request"),
            ("17.259", "log R QoS request"), ("17.320", "log R ASE QOS_CONFIGURED"),
            ("20.493", "log L ASE QOS_CONFIGURED"), ("20.756", "pair timeout"),
            ("21.010", "log L QoS request"), ("21.011", "log R QoS request"),
            ("21.072", "log R ASE QOS_CONFIGURED"), ("21.115", "log R ASE STREAMING"),
            ("24.000", "log MDR switch requested"),
            ("24.550", "log MDR active_index=Some(0), switch=Some(true), handover=Some(true)")]
        report = list(stream_setups([(dt.datetime.fromisoformat("2026-12-29 22:35:" + s), e) for s, e in rows]))
        self.assertEqual(len(report), 3)
        self.assertIn("timeout=1 requested=LR L_qos_ms=3234 R_qos_ms=61 streaming_seen=none", report[0])
        self.assertIn("L_qos_ms=unknown R_qos_ms=61 streaming_seen=R", report[1])
        self.assertIn("last_mirror=stopped@", report[2])
        self.assertIn("reported_index=0 report_ms=550", report[2])
        self.assertIn("qos_L_minus_R_ms=3173", next(incidents(
            ["2026-12-29 22:35:" + s + " " + e for s, e in rows])))

    def test_slow_single_bud_and_repeated_timeouts(self):
        rows = [("05.701", "L down 8"), ("05.701671", "HCI L down 0x08"),
                ("06.049", "L up"), ("22.230", "HCI L down 0x08"),
                ("22.231", "L down 8"), ("26.595", "L up"),
                ("51.169", "log L QoS request"), ("55.496", "log L ASE QOS_CONFIGURED"),
                ("57.454", "L cis 1>2"), ("57.519", "log L ASE STREAMING")]
        records = [(dt.datetime.fromisoformat("2026-12-30 13:21:" + s), e) for s, e in rows]
        first, second = list(radio_losses(records))
        self.assertIn("acl_ms=348 lost_again_ms=16529", first)
        self.assertNotIn("cis_ms", first)
        self.assertIn("acl_ms=4365 cis_ms=35224 ase_ms=35289", second)
        self.assertIn("requested=L L_qos_ms=4327 R_qos_ms=unknown streaming_seen=L", next(stream_setups(records)))
        self.assertEqual(log_event("SonyLight: Android MDR action: SetLockedPlaybackDevice(Some(secret))",
                                   self.pair), "MDR lock requested")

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
            ("SonyLightStream: Exact 50ms request via=direct reason=gms_drift bud=AA:02 sent=true", "R exact_50ms via=direct reason=gms_drift sent=true"),
        ):
            self.assertEqual(log_event(raw, self.pair), event)
        self.assertIsNone(log_event("SonyLightStream: Exact 50ms request via=direct reason=connect bud=AA:99 sent=true", self.pair))

    def test_handle_reuse(self):
        rows = [(0, 16, bytes.fromhex("3e1f0a001100000202aa") + bytes(23)),
                (10, 32, bytes.fromhex("060403110013")),
                (3713138, 16, bytes.fromhex("050400110016")),
                (4000000, 16, bytes.fromhex("3e1f0a001100000201aa") + bytes(23)),
                (4000100, 16, bytes.fromhex("05040011003e"))]
        self.assertEqual([event for _, event in controller(rows, self.pair)],
                         ["R up", "R disconnect request", "R down 0x16 elapsed_us=3713128",
                          "L up", "L down 0x3e"])

    def test_cis_mapping_when_the_ring_has_lost_the_acl_start(self):
        hints = cis_hints(
            b"01-01 00:00:00.103--LEASESM-Send CIS Con Req, xx:xx:xx:xx:aa:01 cig_id 0x2 cis_hld 0x7 (1) from 0x9\n"
            b"01-01 00:01:00.103--LEASESM-Send CIS Con Req, xx:xx:xx:xx:aa:02 cis_hdl 0x7 from 0x9\n", self.pair)
        rows = [(100000, 32, bytes.fromhex("6420050107000900")),
                (200000, 16, bytes.fromhex("3e1d19000700") + bytes(25)),
                (210000, 32, bytes.fromhex("32200709000002010000")),
                (220000, 16, bytes.fromhex("ff0fd5020700024600ca00ae151f000000")),
                (230000, 16, bytes.fromhex("3e060c0009000201")),
                (5000000, 16, bytes.fromhex("050400070008")),
                (5001000, 16, bytes.fromhex("050400090008")),
                (5002000, 16, bytes.fromhex("3e060c0009000201"))]
        self.assertEqual([e for _, e in controller(rows, self.pair, hints)],
                         ["L create_cis slot=1/1", "L cis_established", "L set_phy masks=2/1",
                          "L alf=2/70/202/5550", "L phy=2/1", "L cis_end 0x08", "L down 0x08"])
        self.assertFalse(list(controller(rows, self.pair)))
        self.assertFalse(list(controller([(t+50000, k, b) for t, k, b in rows], self.pair, hints)))
        later = list(controller([(t+60000000, k, b) for t, k, b in rows], self.pair, hints))
        self.assertEqual(later[0][1], "R create_cis slot=1/1")
        hints[(7, 9)].append(("01-01 00:00:00.102", "R"))
        self.assertFalse(list(controller(rows, self.pair, hints)))

    def test_phy_timing_rejects_ambiguous_requests_and_stays_on_one_side(self):
        base = dt.datetime(2026, 12, 30)
        rows = [(0, "L cis_established"), (10, "L set_phy masks=2/1"), (12, "R phy=2/1"),
                (20, "L update status=0 interval=24 latency=0 timeout=500"),
                (40, "L alf=2/70/216/5614"), (1010, "L phy=2/1"), (5700, "L cis_end 0x08"),
                (6000, "L cis_established"), (6100, "L set_phy masks=2/1"),
                (6200, "L set_phy masks=2/1"), (6400, "L phy=2/1"),
                (7000, "R cis_established"), (7050, "R set_phy masks=2/1"),
                (7100, "R down 0x08"), (7300, "R phy=2/1")]
        self.assertEqual(list(phy_report([(base+dt.timedelta(milliseconds=m), "HCI "+e) for m, e in rows])),
                         ["2026-12-30 00:00:00.000 L cis_to_request_ms=10.0 phy_2_1_ms=1000.0 "
                          "end_in_10s=0x08 alf2_minus_phy_complete_ms=-970.0"])

    def test_controller_reports_link_health_without_command_payloads(self):
        conn = bytes.fromhex("3e1f0a001100000201aa") + bytes(16) + bytes.fromhex("24000000f40100")
        rows = [(0, 16, conn), (10, 32, bytes.fromhex("19201c1100")+b"private"),
                (20, 16, bytes.fromhex("0e07010514001100d1")),
                (22, 16, bytes.fromhex("0e070105140011007f")),
                (25, 16, bytes.fromhex("59050011000110")),
                (30, 16, bytes.fromhex("3e060c0011000202"))]
        self.assertEqual([e for _, e in controller(rows, self.pair)],
                         ["L up", "L initial interval=36 latency=0 timeout=500", "L encryption_request",
                          "L rssi=-47", "L encrypted", "L phy=2/2"])

    def test_measure_startup_separately_from_post_start_phy(self):
        base = dt.datetime(2026, 12, 30)
        rows = [(-2000, "HCI R initial interval=40 latency=5 timeout=500"),
                (-2000, "HCI R up"), (-1999.998, "R up"), (-3, "log R QoS request"),
                (-1, "HCI R create_cis slot=1/2"), (0, "HCI R cis_established"),
                (.35, "log R ASE STREAMING"), (.351, "HCI R set_phy masks=2/1"),
                (.4, "HCI R update status=0 interval=24 latency=0 timeout=500"),
                (2.85, "HCI R phy=2/1"), (3, "HCI R cis_end 0x16"),
                (4, "HCI R cis_established"), (4.1, "HCI R set_phy masks=2/1"),
                (4.2, "log R ASE STREAMING"), (4.4, "HCI R phy=2/1")]
        a, b = list(phy_report([(base+dt.timedelta(seconds=sec), e) for sec, e in rows]))
        self.assertIn("create_to_cis_ms=1000.0 qos_to_stream_ms=3350 acl_interval_ms=50 latency=5", a)
        self.assertIn("phy_2_1_ms=2499.0", a)
        self.assertNotIn("qos_to_stream_ms", b)
        self.assertNotIn("create_to_cis_ms", b)
        self.assertIn("acl_interval_ms=30 latency=0", b)

    def test_prior_phy_can_finish_while_new_audio_setup_is_pending(self):
        base = dt.datetime(2026, 12, 30)
        rows = [(0, "cis_end 0x16"), (.1, "set_phy masks=2/2"),
                (1.6, "create_cis slot=1/2"), (2.7, "phy=2/2"),
                (3.2, "cis_established"), (3.5, "set_phy masks=2/1"), (6, "phy=2/1")]
        records = [(base + dt.timedelta(seconds=t), "HCI R " + e) for t, e in rows]
        self.assertIn("prior_phy_2_2_ms=2600.0 prior_phy_done_minus_create_ms=1100.0",
                      next(phy_report(records)))
        self.assertNotIn("prior_phy", next(phy_report(records[2:])))

    def test_loss_context_is_bounded_to_one_link_and_merges_delayed_callback(self):
        base = dt.datetime(2026, 12, 30)
        rows = [(0, "HCI L initial interval=24 latency=0 timeout=500"), (0, "HCI L up"),
                (140, "HCI L rssi=-63"), (208, "HCI L encrypted"), (1000, "HCI L phy=2/1"),
                (1300, "HCI R phy=2/2"), (5698, "HCI L cis_end 0x08"), (5700, "HCI L down 0x08"),
                (5927, "L down 8"), (6100, "HCI L up"), (11700, "HCI L down 0x08")]
        a, b = list(radio_losses([(base+dt.timedelta(milliseconds=m), e) for m, e in rows]))
        self.assertIn("interval_ms=30 latency=0 supervision_ms=5000 up_to_encrypted_ms=208", a)
        self.assertIn("last_phy=2/1 phy_age_ms=4700.0 rssi=-63 rssi_age_ms=5560 cis_reason=0x08", a)
        self.assertIn("acl_ms=400 lost_again_ms=6000", a)
        self.assertEqual(b, "2026-12-30 00:00:11.700 L timeout=0x08")

    @patch("xm6_meter.time.sleep")
    @patch("xm6_meter.Path.exists", return_value=False)
    def test_meter_rejects_wrong_or_changed_endpoint(self, exists, sleep):
        xm6 = Mock(id="private", FriendlyName="headphones (WF-1000XM6)")
        other = Mock(id="spk", FriendlyName="other")
        speakers = Mock(side_effect=[None, other, xm6, other, xm6, xm6, xm6, xm6])
        activate = Mock()
        activate.return_value.GetPeakValue.side_effect = [0]*10 + [0.9] + [0]*19
        results = list(sample(speakers, activate, seconds=5))
        self.assertEqual([s[24:] for s in results], ["PC xm6_peak=1", "PC xm6_peak=0"])
        self.assertEqual(activate.call_count, 3)
        now = dt.datetime.now()
        self.assertTrue(meter_trigger("L QoS request", now, now))
        self.assertFalse(meter_trigger("L ASE STREAMING", now-dt.timedelta(seconds=8), now))
        self.assertFalse(meter_trigger("R EATT rx", now, now))

    def test_meter_needs_recent_clock_sample_and_does_not_imply_ear_output(self):
        base = dt.datetime(2026, 12, 30)
        rows = [(-40, "PC render 1"), (0, "HCI R cis_established"), (0.2, "HCI R set_phy masks=2/1"),
                (1, "HCI R phy=2/1"), (3.2, "PC xm6_peak=1")]
        records = [(base+dt.timedelta(seconds=m), e) for m, e in rows]
        self.assertNotIn("pc_peak_near_start", next(phy_report(records)))
        self.assertNotIn("pc_peak_near_start", next(phy_report(records+[(base, "offset_ms -300 rtt_ms 101")])))
        self.assertIn("pc_peak_near_start=1", next(phy_report(records+[(base, "offset_ms -300 rtt_ms 14")])))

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
