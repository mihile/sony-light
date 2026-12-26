//! `sony-mdr-core`: Pure Rust Sony MDR v1/v2 Bluetooth protocol engine.

#[cfg(test)]
mod test_device;
pub mod frame;
pub mod le_bridge;
pub mod protocol;
pub mod session;
pub mod v1;
pub mod v2;

pub use frame::{DataType, Frame, FrameDecoder, FrameError};
pub use protocol::*;
pub use session::MdrSession;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xm4_mode_change_requires_both_buds() {
        let reading = |level| Some(BatteryReading { level, charging: false, threshold: None });
        for (left, right, ready) in [(28, 0, false), (0, 26, false), (28, 255, false), (28, 26, true)] {
            let pair = BatteryState { left: reading(left), right: reading(right), ..Default::default() };
            assert_eq!(pair.has_live_pair(), ready);
        }
        assert!(!BatteryState::default().has_live_pair());
    }
    use crate::test_device::VirtualSonyDevice;
    use crate::frame::{pack_frame, unpack_frame};

    #[test]
    fn frame_escape_roundtrip_with_special_bytes() {
        let payload = vec![0x3C, 0x3D, 0x3E, 0x00, 0xFF, 0x3D, 0x3C];
        let packed = pack_frame(DataType::DataMdr, 1, &payload);
        assert_eq!(*packed.first().unwrap(), frame::START_MARKER);
        assert_eq!(*packed.last().unwrap(), frame::END_MARKER);
        // Inner body must contain no unescaped 0x3C or 0x3E
        assert!(!packed[1..packed.len() - 1].contains(&0x3C));
        assert!(!packed[1..packed.len() - 1].contains(&0x3E));

        let unpacked = unpack_frame(&packed).expect("valid frame");
        assert_eq!(unpacked.data_type, DataType::DataMdr);
        assert_eq!(unpacked.seq, 1);
        assert_eq!(unpacked.payload, payload);
    }

    #[test]
    fn streaming_decoder_handles_fragmentation_and_garbage() {
        let f1 = pack_frame(DataType::DataMdr, 0, &[0x00, 0x00]);
        let f2 = pack_frame(DataType::Ack, 1, &[]);
        let mut wire = vec![0x99, 0xAA]; // leading noise
        wire.extend_from_slice(&f1);
        wire.extend_from_slice(&f2);

        let mut dec = FrameDecoder::new();
        let mut got = Vec::new();
        for chunk in wire.chunks(3) {
            for r in dec.push(chunk) {
                got.push(r.expect("frame ok"));
            }
        }
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].payload, vec![0x00, 0x00]);
        assert_eq!(got[1].data_type, DataType::Ack);
    }

    fn exchange(session: &mut MdrSession, dev: &mut VirtualSonyDevice, mut outgoing: Vec<Vec<u8>>) {
        let mut guard = 0;
        while !outgoing.is_empty() && guard < 128 {
            guard += 1;
            let mut next = Vec::new();
            for pkt in outgoing {
                let rx = dev.feed(&pkt);
                if !rx.is_empty() {
                    next.extend(session.on_bytes_received(&rx));
                }
            }
            outgoing = next;
        }
    }

    #[test]
    fn unpair_only_removes_the_selected_inactive_device_after_reply() {
        let mut session = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        let tx = session.start_handshake("Unpair test");
        exchange(&mut session, &mut dev, tx);
        let original = session.state.multipoint.devices.clone();
        let mac = original.iter().find(|d| !d.connected).unwrap().mac.clone();
        for d in original.iter().filter(|d| d.connected) {
            assert!(session.apply_action(DeviceAction::MultipointUnpair(d.mac.clone())).is_empty());
        }
        session.state.multipoint.locked_playback_mac = Some(mac.clone());
        let action = DeviceAction::MultipointUnpair(mac.clone());
        assert!(session.apply_action(action.clone()).is_empty());
        session.state.multipoint.locked_playback_mac = None;
        for (cod, inq) in [(false, 0x00), (true, 0x02)] {
            session.state.multipoint.with_cod = cod;
            let packets = v2::encode_v2_action(&action, &session.state);
            assert_eq!(packets.len(), 1);
            assert_eq!(packets[0].payload, [&[0x3c, inq, 0x02][..], mac.as_bytes()].concat());
        }
        let tx = session.apply_action(action.clone());
        assert_eq!(session.state.multipoint.devices, original);
        exchange(&mut session, &mut dev, tx);
        assert_eq!(session.state.multipoint.devices, original.into_iter().filter(|d| d.mac != mac).collect::<Vec<_>>());
        assert!(session.apply_action(action).is_empty());
    }

    #[test]
    fn phone_lock_uses_primary_route_when_buds_disagree() {
        let mut s = MdrSession::new();
        let mut secondary = VirtualSonyDevice::new_wf1000xm6();
        secondary.model_name = "WF-1000XM6".into();
        secondary.playback_device_id = 2;
        secondary.source_switch_enabled = false;
        secondary.music_hand_over_enabled = false;
        let init = s.start_handshake("Android BLE GATT");
        s.set_secondary_ble(true);
        exchange(&mut s, &mut secondary, init);
        let phone = "DD:EE:FF:44:55:66".to_string();
        assert!(s
            .state
            .multipoint
            .devices
            .iter()
            .any(|d| d.mac == phone && d.is_playback_device));
        let tx = s.apply_action(DeviceAction::SetLockedPlaybackDevice(Some(phone.clone())));
        assert!(tx.is_empty());
        assert!(s.needs_primary_control());
        assert_eq!(s.state.multipoint.route_control, RouteControl::Checking);
        assert!(s.state.multipoint.locked_playback_mac.is_none());

        let mut primary = VirtualSonyDevice::new_wf1000xm6();
        primary.model_name = "WF-1000XM6".into();
        primary.playback_device_id = 1;
        primary.source_switch_enabled = false;
        primary.music_hand_over_enabled = false;
        let init = s.rebind_xm6(false);
        assert!(!s.state.multipoint.route_received);
        exchange(&mut s, &mut primary, init);
        assert_eq!(primary.playback_device_id, 2);
        assert!(!primary.source_switch_enabled);
        assert!(!primary.music_hand_over_enabled);
        assert_eq!(s.state.multipoint.locked_playback_mac, Some(phone));
        assert_eq!(s.state.multipoint.route_control, RouteControl::Ready);
        assert!(s.state.multipoint.hardware_locked());
    }

    #[test]
    fn passive_bud_cannot_move_or_replace_the_saved_lock() {
        let mut s = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        dev.model_name = "WF-1000XM6".into();
        let phone = "DD:EE:FF:44:55:66".to_string();
        s.set_persisted_locked_mac(Some(phone.clone()));
        let init = s.start_handshake("Windows BLE GATT");
        s.set_secondary_ble(true);
        exchange(&mut s, &mut dev, init);
        assert_eq!(dev.playback_device_id, 1);
        assert!(dev.source_switch_enabled && dev.music_hand_over_enabled);
        assert!(!s.needs_primary_control());
        assert!(s
            .apply_action(DeviceAction::SetLockedPlaybackDevice(None))
            .is_empty());
        assert!(s.needs_primary_control());
        let init = s.rebind_xm6(true);
        exchange(&mut s, &mut dev, init);
        assert_eq!(s.state.multipoint.locked_playback_mac, Some(phone));
        assert_eq!(s.state.multipoint.route_control, RouteControl::Unavailable);
        assert!(!s.needs_primary_control());
        assert_eq!(dev.playback_device_id, 1);
    }

    #[test]
    fn end_to_end_v2_handshake_and_all_controls() {
        let mut session = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();

        let init = session.start_handshake("Test");
        exchange(&mut session, &mut dev, init);

        assert_eq!(session.state.protocol, ProtocolVersion::V2);
        assert_eq!(session.state.model_name, "WF-1000XM6 (Test)");
        assert_eq!(session.state.fw_version, "2.1.0");
        assert_eq!(session.state.audio_codec, "LDAC");
        assert_eq!(session.state.battery.left.unwrap().level, 84);
        assert_eq!(session.state.battery.right.unwrap().level, 82);
        assert_eq!(session.state.battery.case.unwrap().level, 65);
        assert!(session.state.battery_care.supported);
        assert!(session.state.battery_care.enabled);
        assert_eq!(session.state.battery_care.threshold_pct, Some(80));
        assert!(session.state.nc_asm.supported);
        assert_eq!(session.state.nc_asm.mode, NcAsmMode::NoiseCancelling);
        assert!(session.state.speak_to_chat.supported);
        assert!(session.state.multipoint.supported);
        assert_eq!(session.state.multipoint.devices.len(), 3);
        assert!(session.state.touch_sensor.supported);
        assert_eq!(session.state.touch_sensor.presets.len(), 2);

        // 1. Switch to Ambient Sound Level 17 + Focus on Voice + Auto Ambient High
        let tx = session.apply_action(DeviceAction::SetNcAsm {
            mode: NcAsmMode::AmbientSound,
            ambient_level: 17,
            focus_on_voice: true,
            auto_ambient: true,
            auto_ambient_sensitivity: AutoAmbientSensitivity::High,
            wind_noise_reduction: false,
        });
        exchange(&mut session, &mut dev, tx);
        assert_eq!(session.state.nc_asm.mode, NcAsmMode::AmbientSound);
        assert_eq!(session.state.nc_asm.ambient_level, 17);
        assert!(session.state.nc_asm.focus_on_voice);
        assert!(session.state.nc_asm.auto_ambient);
        assert_eq!(
            session.state.nc_asm.auto_ambient_sensitivity,
            AutoAmbientSensitivity::High
        );

        // 2. Toggle Battery Care OFF
        let tx = session.apply_action(DeviceAction::SetBatteryCare { enabled: false });
        exchange(&mut session, &mut dev, tx);
        assert!(!dev.caring_charge_enabled);
        assert!(!session.state.battery_care.enabled);

        // 3. Toggle Speak-to-Chat ON + sensitivity High + timeout Slow
        let tx = session.apply_action(DeviceAction::SetSpeakToChatEnabled(true));
        exchange(&mut session, &mut dev, tx);
        assert!(dev.speak_to_chat_enabled);
        let tx = session.apply_action(DeviceAction::SetSpeakToChatConfig {
            sensitivity: SpeakToChatSensitivity::High,
            timeout: SpeakToChatTimeout::Slow,
            voice_focus: false,
        });
        exchange(&mut session, &mut dev, tx);
        assert_eq!(
            session.state.speak_to_chat.sensitivity,
            SpeakToChatSensitivity::High
        );
        assert_eq!(
            session.state.speak_to_chat.timeout,
            SpeakToChatTimeout::Slow
        );

        // 4. Switch Multipoint playback device to Galaxy S25
        let tx = session.apply_action(DeviceAction::MultipointSwitchPlayback(
            "DD:EE:FF:44:55:66".to_string(),
        ));
        exchange(&mut session, &mut dev, tx);
        let s25 = session
            .state
            .multipoint
            .devices
            .iter()
            .find(|d| d.mac == "DD:EE:FF:44:55:66")
            .unwrap();
        assert!(s25.is_playback_device);

        // 5. Update Auto Power Off & Wearing Pause & Touch Preset
        let tx = session.apply_action(DeviceAction::SetAutoPowerOff(AutoPowerOffOption::Min15));
        exchange(&mut session, &mut dev, tx);
        assert_eq!(session.state.auto_power_off.current, AutoPowerOffOption::Min15);

        let tx = session.apply_action(DeviceAction::SetWearingPause(false));
        exchange(&mut session, &mut dev, tx);
        assert!(!session.state.wearing_pause_enabled);

        let tx = session.apply_action(DeviceAction::SetTouchPresets(vec![
            TouchPreset::VolumeControl,
            TouchPreset::AmbientSoundControl,
        ]));
        exchange(&mut session, &mut dev, tx);
        assert_eq!(
            session.state.touch_sensor.presets,
            vec![TouchPreset::VolumeControl, TouchPreset::AmbientSoundControl]
        );
        assert_eq!(session.state.touch_sensor.write_status, TouchWriteStatus::Ready);
    }

    #[test]
    fn touch_write_ignored_by_firmware_is_reported_and_shows_real_values() {
        let mut s = MdrSession::new();
        s.state.protocol = ProtocolVersion::V2;
        s.state.touch_sensor.supported = true;
        s.state.touch_sensor.presets = vec![TouchPreset::PlaybackControl, TouchPreset::PlaybackControl];
        s.apply_action(DeviceAction::SetTouchPresets(vec![
            TouchPreset::PlaybackControl,
            TouchPreset::TrackControl,
        ]));
        assert_eq!(s.state.touch_sensor.write_status, TouchWriteStatus::Pending);
        // Earbuds ignore the write and echo the old values via SYSTEM_NTFY_PARAM.
        s.on_bytes_received(&frame::pack_frame(
            DataType::DataMdr,
            0,
            &[0xF9, 0x03, 0x02, 0x20, 0x20],
        ));
        assert_eq!(s.state.touch_sensor.write_status, TouchWriteStatus::Pending);
        let tx = s.on_bytes_received(&frame::pack_ack(0));
        assert_eq!(tx, vec![frame::pack_frame(DataType::DataMdr, 1, &[0xF6, 0x03])]);
        s.on_bytes_received(&frame::pack_frame(
            DataType::DataMdr,
            1,
            &[0xF7, 0x03, 0x02, 0x20, 0x20],
        ));
        assert_eq!(s.state.touch_sensor.write_status, TouchWriteStatus::Rejected);
        assert_eq!(
            s.state.touch_sensor.presets,
            vec![TouchPreset::PlaybackControl, TouchPreset::PlaybackControl]
        );
    }

    #[test]
    fn switch_acceptance_waits_for_the_actual_route_before_locking() {
        let mut state = DeviceState::default();
        let mut support = [false; 256];
        let mut list = vec![0x37, 2, 2];
        let pc = b"11:22:33:44:55:66";
        let phone = b"AA:BB:CC:DD:EE:FF";
        for (address, slot) in [(pc, 1), (phone, 2)] {
            list.extend_from_slice(address);
            list.extend_from_slice(&[slot, 0, 0, 0, 1, b'A']);
        }
        list.push(1);
        v2::handle_v2_t2_payload(&list, &mut state, &mut support);
        let mut ack = vec![0x3d, 1, 0];
        ack.extend_from_slice(phone);
        let reads = v2::handle_v2_t2_payload(&ack, &mut state, &mut support);
        assert_eq!(reads[0].payload, [0x36, 2]);
        assert!(state.multipoint.devices[0].is_playback_device);
        assert!(!state.multipoint.devices[1].is_playback_device);
        *list.last_mut().unwrap() = 2;
        v2::handle_v2_t2_payload(&list, &mut state, &mut support);
        assert!(state.multipoint.devices[1].is_playback_device);
    }

    #[test]
    fn source_switch_failure_only_refreshes_state_without_a_user_request() {
        let mut state = DeviceState::default();
        state.multipoint.supported = true;
        state.multipoint.with_cod = true;
        state.multipoint.devices = vec![
            PairedDevice {
                mac: "DD:EE:FF:44:55:66".to_string(),
                name: "S25 Edge".to_string(),
                connected: true,
                is_playback_device: false,
            },
            PairedDevice {
                mac: "AA:BB:CC:11:22:33".to_string(),
                name: "DESKTOP".to_string(),
                connected: true,
                is_playback_device: true,
            },
        ];
        let mut support_t2 = [false; 256];

        // Simulate WF-1000XM6 LE Audio reply: PERI_NTFY_EXTENDED_PARAM (0x3D, 0x01, 0x03=FAIL_A2DP_NOT_CONNECT, MAC)
        let mut payload = vec![0x3D, 0x01, 0x03];
        payload.extend_from_slice(b"DD:EE:FF:44:55:66");
        let followups = v2::handle_v2_t2_payload(&payload, &mut state, &mut support_t2);

        // Must NOT falsely mark S25 Edge as playback device
        assert!(!state.multipoint.devices[0].is_playback_device);
        assert!(state.multipoint.devices[1].is_playback_device);
        assert!(state.multipoint.last_switch_error);
        assert!(state
            .multipoint
            .last_switch_notice
            .as_deref()
            .unwrap_or("")
            .contains("오디오 연결이 준비되지 않았습니다"));
        assert_eq!(followups.len(), 1);
        assert_eq!(followups[0].payload, vec![0x36, 0x02]);
    }

    #[test]
    fn locked_playback_device_auto_restores_on_reconnect() {
        // Simulate a fresh reconnect session where user previously locked Galaxy S25,
        // while the virtual earbud boots unlocked on Windows PC (id=1).
        let mut session = MdrSession::new();
        session.set_persisted_locked_mac(Some("DD:EE:FF:44:55:66".to_string()));
        let mut dev = VirtualSonyDevice::new_wf1000xm6();

        let tx = session.start_handshake("Reconnect Test");
        exchange(&mut session, &mut dev, tx);

        // Earbud should have been switched back to Galaxy S25 AND locked (both SSC + MHO = 0) on reconnect!
        let s25 = session
            .state
            .multipoint
            .devices
            .iter()
            .find(|d| d.mac == "DD:EE:FF:44:55:66")
            .unwrap();
        assert!(s25.is_playback_device);
        assert_eq!(
            session.state.multipoint.locked_playback_mac.as_deref(),
            Some("DD:EE:FF:44:55:66")
        );
        assert!(!session.state.multipoint.source_switch_enabled);
        assert!(!session.state.multipoint.music_hand_over_enabled);
        assert!(!dev.source_switch_enabled);
        assert!(!dev.music_hand_over_enabled);

        // Explicit unlock clears the persisted lock and restores both free switching & music handover
        let tx = session.apply_action(DeviceAction::SetLockedPlaybackDevice(None));
        exchange(&mut session, &mut dev, tx);
        assert!(session.state.multipoint.locked_playback_mac.is_none());
        assert!(session.state.multipoint.source_switch_enabled);
        assert!(session.state.multipoint.music_hand_over_enabled);
        assert!(dev.source_switch_enabled);
        assert!(dev.music_hand_over_enabled);
    }

    #[test]
    fn set_locked_on_non_active_device_switches_first_then_locks() {
        let mut session = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();

        let init = session.start_handshake("Switch-Then-Lock Test");
        exchange(&mut session, &mut dev, init);

        // Lock PC first (currently playing device) so BOTH SSC & MHO are 0x00
        let tx = session.apply_action(DeviceAction::SetLockedPlaybackDevice(Some(
            "AA:BB:CC:11:22:33".to_string(),
        )));
        exchange(&mut session, &mut dev, tx);
        assert!(!dev.source_switch_enabled);
        assert!(!dev.music_hand_over_enabled);

        // Now request lock on Galaxy S25 (NOT currently playing) while PC is locked!
        // Must unlock BOTH SSC+MHO first, switch via 0x3C, wait for confirmation, THEN lock SSC+MHO!
        let tx = session.apply_action(DeviceAction::SetLockedPlaybackDevice(Some(
            "DD:EE:FF:44:55:66".to_string(),
        )));
        exchange(&mut session, &mut dev, tx);

        let s25 = session
            .state
            .multipoint
            .devices
            .iter()
            .find(|d| d.mac == "DD:EE:FF:44:55:66")
            .unwrap();
        assert!(s25.is_playback_device, "Galaxy S25 should now be playback device");
        assert!(!dev.source_switch_enabled, "SSC should be locked after switch completes");
        assert!(!dev.music_hand_over_enabled, "MHO should be locked after switch completes");
    }

    #[test]
    fn le_audio_0x03_rejection_triggers_automatic_force_handoff() {
        let mut session = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        let init = session.start_handshake("LE Audio Fallback Test");
        exchange(&mut session, &mut dev, init);

        let request = session.apply_action(DeviceAction::MultipointSwitchPlayback(
            "DD:EE:FF:44:55:66".into(),
        ));
        let sent = unpack_frame(&request[0]).unwrap();
        assert!(sent.payload.starts_with(&[0x3C, 0x01]));
        session.on_bytes_received(&frame::pack_ack(sent.seq));
        // Inject a synthetic WF-1000XM6 LE Audio 0x03 (FAIL_A2DP_NOT_CONNECT) reply targeting Galaxy S25
        let mut reject_payload = vec![0x3D, 0x01, 0x03];
        reject_payload.extend_from_slice(b"DD:EE:FF:44:55:66");
        let frame = pack_frame(DataType::DataMdrNo2, 0, &reject_payload);
        let outgoing = session.on_bytes_received(&frame);

        // Session must automatically initiate force-handoff (no blocking error state)
        assert!(!session.state.multipoint.last_switch_error);
        assert!(session
            .state
            .multipoint
            .last_switch_notice
            .as_deref()
            .unwrap_or("")
            .contains("자동 재연결"));
        // Verify a DISCONNECT packet (0x3C, 0x02, 0x00, blocking_mac) is queued/sent
        let mut saw_disconnect = false;
        let mut all_frames = outgoing;
        let mut guard = 0;
        while !all_frames.is_empty() && guard < 16 {
            guard += 1;
            let mut next = Vec::new();
            for raw in all_frames {
                if let Ok(f) = unpack_frame(&raw) {
                    if f.data_type == DataType::DataMdrNo2
                        && f.payload.starts_with(&[0x3C, 0x02, 0x00])
                        && f.payload[3..20] == *b"AA:BB:CC:11:22:33"
                    {
                        saw_disconnect = true;
                    }
                }
                let rx = dev.feed(&raw);
                if !rx.is_empty() {
                    next.extend(session.on_bytes_received(&rx));
                }
            }
            all_frames = next;
        }
        assert!(saw_disconnect, "Expected automatic force-handoff DISCONNECT of blocking device");
    }

    #[test]
    fn unsolicited_switch_failure_keeps_desktop_playing_and_locked() {
        let mut s = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        let init = s.start_handshake("BLE");
        exchange(&mut s, &mut dev, init);
        let lock = s.apply_action(DeviceAction::SetLockedPlaybackDevice(Some(
            "AA:BB:CC:11:22:33".into(),
        )));
        assert!(!s.state.multipoint.hardware_locked());
        exchange(&mut s, &mut dev, lock);
        assert!(s.state.multipoint.hardware_locked());
        let mut rejected = vec![0x3D, 1, 3];
        rejected.extend_from_slice(b"DD:EE:FF:44:55:66");
        let mut packets = s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &rejected));
        for _ in 0..20 {
            let mut next = vec![];
            for packet in packets {
                let f = unpack_frame(&packet).unwrap();
                assert!(
                    f.data_type == DataType::Ack
                        || (f.data_type == DataType::DataMdrNo2 && f.payload[0] == 0x36)
                );
                next.extend(s.on_bytes_received(&dev.feed(&packet)));
            }
            packets = next;
            if packets.is_empty() {
                break;
            }
        }
        assert!(s.is_idle());
        assert!(s.state.multipoint.hardware_locked());
        assert!(!s.state.multipoint.last_switch_error);
        assert_eq!(dev.playback_device_id, 1);
        assert_eq!(
            s.state.multipoint.locked_playback_mac.as_deref(),
            Some("AA:BB:CC:11:22:33")
        );
    }

    #[test]
    fn xm6_windows_rechecks_partial_lock_then_restores_only_the_saved_route() {
        for transport in ["Windows RFCOMM v2", "Windows BLE GATT"] {
            for target in [1u8, 2] {
                let mut dev = VirtualSonyDevice::new_wf1000xm6();
                dev.model_name = "WF-1000XM6".into();
                dev.music_hand_over_enabled = false;
                dev.playback_device_id = 3 - target;
                let original_devices = dev.devices.clone();
                let saved = dev.devices[usize::from(target - 1)].0.clone();
                let mut session = MdrSession::new();
                session.set_persisted_locked_mac(Some(saved.clone()));
                let packets = session.start_handshake(transport);
                exchange(&mut session, &mut dev, packets);
                assert_eq!(dev.playback_device_id, 3 - target);
                assert!(dev.source_switch_enabled && !dev.music_hand_over_enabled);
                session.force_partial_lock_recheck_due_for_test();
                let packets = session.poll_timeout();
                exchange(&mut session, &mut dev, packets);
                assert_eq!(dev.playback_device_id, target);
                assert_eq!(dev.devices, original_devices);
                assert!(session.state.multipoint.hardware_locked());
                assert_eq!(session.state.multipoint.locked_playback_mac, Some(saved));
                assert!(!dev.source_switch_enabled && !dev.music_hand_over_enabled);
            }
        }
    }

    #[test]
    fn xm6_windows_leaves_phone_playing_without_a_saved_lock_or_after_peer_unlock() {
        for transport in ["Windows RFCOMM v2", "Windows BLE GATT"] {
            for peer_unlock in [false, true] {
                let mut dev = VirtualSonyDevice::new_wf1000xm6();
                dev.model_name = "WF-1000XM6".into();
                dev.music_hand_over_enabled = false;
                dev.playback_device_id = 2;
                let mut session = MdrSession::new();
                if peer_unlock {
                    session.set_persisted_locked_mac(Some(dev.devices[0].0.clone()));
                }
                let packets = session.start_handshake(transport);
                exchange(&mut session, &mut dev, packets);
                if peer_unlock {
                    session.force_partial_lock_recheck_due_for_test();
                    dev.music_hand_over_enabled = true;
                }
                let packets = session.poll_timeout();
                exchange(&mut session, &mut dev, packets);
                assert_eq!(dev.playback_device_id, 2);
                assert!(dev.source_switch_enabled);
                assert_eq!(dev.music_hand_over_enabled, peer_unlock);
                assert!(session.state.multipoint.locked_playback_mac.is_none());
            }
        }
    }

    #[test]
    fn xm6_timeout_relocks_only_an_already_selected_target_after_manual_control() {
        for active in [1, 2] {
            let mut s = MdrSession::new();
            let mut dev = VirtualSonyDevice::new_wf1000xm6();
            dev.model_name = "WF-1000XM6".into();
            dev.playback_device_id = active;
            s.set_persisted_locked_mac(Some(dev.devices[1].0.clone()));
            let init = s.start_handshake("Android BLE GATT");
            s.note_lock_timeout();
            exchange(&mut s, &mut dev, init);
            assert_eq!(dev.playback_device_id, active);
            assert_eq!(s.state.multipoint.hardware_locked(), active == 2);
            assert_eq!(s.state.multipoint.locked_playback_mac.is_some(), active == 2);
        }
    }

    #[test]
    fn xm6_restart_does_not_restore_a_lock_released_by_the_other_host() {
        for active in [1, 2] {
            let mut s = MdrSession::new();
            s.set_persisted_locked_mac(Some("AA:BB:CC:11:22:33".into()));
            let mut dev = VirtualSonyDevice::new_wf1000xm6();
            dev.model_name = "WF-1000XM6".into();
            dev.playback_device_id = active;
            let init = s.start_handshake("Android BLE GATT");
            exchange(&mut s, &mut dev, init);
            assert!(s.state.multipoint.lock_status_known());
            assert!(dev.source_switch_enabled && dev.music_hand_over_enabled);
            assert_eq!(dev.playback_device_id, active);
            assert!(s.state.multipoint.locked_playback_mac.is_none());
            s.reset();
            assert!(s.state.multipoint.locked_playback_mac.is_none());
        }
    }

    #[test]
    fn xm6_primary_rechecks_lock_on_rebind_without_switching() {
        let mut s = MdrSession::new();
        let pc = "AA:BB:CC:11:22:33".to_string();
        s.set_persisted_locked_mac(Some(pc.clone()));
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        dev.model_name = "WF-1000XM6".into();
        dev.source_switch_enabled = false;
        dev.music_hand_over_enabled = false;
        let init = s.start_handshake("Windows BLE GATT");
        exchange(&mut s, &mut dev, init);
        assert_eq!(s.state.multipoint.locked_playback_mac.as_ref(), Some(&pc));
        dev.source_switch_enabled = true;
        dev.music_hand_over_enabled = true;
        dev.playback_device_id = 2;
        let init = s.rebind_xm6(false);
        exchange(&mut s, &mut dev, init);
        assert_eq!(dev.playback_device_id, 2);
        assert!(s.state.multipoint.locked_playback_mac.is_none());
        assert!(dev.source_switch_enabled && dev.music_hand_over_enabled);
    }

    #[test]
    fn xm6_primary_follows_confirmed_lock_when_old_host_is_unpaired() {
        let mut s = MdrSession::new();
        s.set_persisted_locked_mac(Some("00:11:22:33:44:55".into()));
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        dev.model_name = "WF-1000XM6".into();
        dev.source_switch_enabled = false;
        dev.music_hand_over_enabled = false;
        dev.playback_device_id = 2;
        let init = s.start_handshake("Android BLE GATT");
        exchange(&mut s, &mut dev, init);
        assert_eq!(
            s.state.multipoint.locked_playback_mac.as_deref(),
            Some("DD:EE:FF:44:55:66")
        );
        assert!(s.state.multipoint.hardware_locked());
        assert_eq!(dev.playback_device_id, 2);
    }

    #[test]
    fn xm6_mixed_flags_wait_for_complete_unlock_without_writing() {
        let mut s = MdrSession::new();
        s.set_persisted_locked_mac(Some("AA:BB:CC:11:22:33".into()));
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        dev.model_name = "WF-1000XM6".into();
        dev.source_switch_enabled = true;
        dev.music_hand_over_enabled = false;
        dev.playback_device_id = 2;
        let init = s.start_handshake("Windows BLE GATT");
        exchange(&mut s, &mut dev, init);
        assert!(dev.source_switch_enabled && !dev.music_hand_over_enabled);
        assert!(s.state.multipoint.locked_playback_mac.is_some());
        dev.music_hand_over_enabled = true;
        let poll = s.apply_action(DeviceAction::RefreshMultipoint);
        exchange(&mut s, &mut dev, poll);
        assert!(s.state.multipoint.locked_playback_mac.is_none());
        assert_eq!(dev.playback_device_id, 2);
    }

    #[test]
    fn rejected_handover_notification_does_not_change_lock_flags() {
        let mut s = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        dev.model_name = "WF-1000XM6".into();
        dev.source_switch_enabled = false;
        dev.music_hand_over_enabled = false;
        let init = s.start_handshake("BLE");
        exchange(&mut s, &mut dev, init);
        assert!(s.state.multipoint.hardware_locked());
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[0x39, 3, 0, 2]));
        assert!(s.state.multipoint.hardware_locked());
    }

    #[test]
    fn startup_honors_existing_desktop_lock_over_stale_phone_preference() {
        let mut s = MdrSession::new();
        s.set_persisted_locked_mac(Some("DD:EE:FF:44:55:66".into()));
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        dev.source_switch_enabled = false;
        dev.music_hand_over_enabled = false;
        let init = s.start_handshake("BLE");
        exchange(&mut s, &mut dev, init);
        assert_eq!(dev.playback_device_id, 1);
        assert!(s.state.multipoint.hardware_locked());
        assert_eq!(
            s.state.multipoint.locked_playback_mac.as_deref(),
            Some("AA:BB:CC:11:22:33")
        );
        // A busy response during a call is not a request to unlock.
        let busy = pack_frame(DataType::DataMdrNo2, 0, &[0x39, 1, 1, 2]);
        s.on_bytes_received(&busy);
        assert_eq!(
            s.state.multipoint.locked_playback_mac.as_deref(),
            Some("AA:BB:CC:11:22:33")
        );
        assert!(s.state.multipoint.hardware_locked());
    }

    #[test]
    fn malformed_list_does_not_remove_a_locked_device() {
        let mut s = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        let init = s.start_handshake("BLE");
        exchange(&mut s, &mut dev, init);
        let before = s.state.multipoint.devices.clone();
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[0x37, 2, 2, 0]));
        assert_eq!(s.state.multipoint.devices, before);
    }

    #[test]
    fn wf1000xm6_ncasm_capability_and_notify_parsing() {
        let mut state = DeviceState::default();
        let mut support = [false; 256];
        state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamlessNa;
        assert_eq!(v2::ncasm_inquired_type(NcAsmWireVariant::V2DualNcSeamlessNa), Some(0x19));

        // Real WF-1000XM6 v2.0.5 NCASM_RET_CAPABILITY (0x61, 0x19) -> max ambient 20 (0x14)
        let cap = [0x61, 0x19, 0x02, 0x00, 0x01, 0x14, 0x01, 0x01, 0x01, 0x14, 0x01];
        v2::handle_v2_t1_payload(&cap, &mut state, &mut support);
        assert_eq!(state.nc_asm.max_ambient_level, 20);

        // Real WF-1000XM6 v2.0.5 NCASM_NTFY_PARAM (0x69, 0x19) -> Ambient Sound level 15
        let ntfy = [0x69, 0x19, 0x01, 0x01, 0x01, 0x00, 0x0F, 0x00, 0x02];
        v2::handle_v2_t1_payload(&ntfy, &mut state, &mut support);
        assert_eq!(state.nc_asm.mode, NcAsmMode::AmbientSound);
        assert_eq!(state.nc_asm.ambient_level, 15);
        assert!(!state.nc_asm.focus_on_voice);
        assert!(!state.nc_asm.auto_ambient);
        assert_eq!(state.nc_asm.auto_ambient_sensitivity, AutoAmbientSensitivity::Low);
    }

    #[test]
    fn duplicate_rx_retransmission_only_acks_without_reexecuting() {
        let mut session = MdrSession::new();
        let _ = session.start_handshake("Dedup Test");
        // ACK our CONNECT_GET_PROTOCOL_INFO (seq=0 -> ACK seq=1)
        let _ = session.on_bytes_received(&frame::pack_ack(0));

        // First CONNECT_RET_PROTOCOL_INFO (seq=0) should ACK and enqueue T1+T2 support queries
        let proto_reply = pack_frame(
            DataType::DataMdr,
            0,
            &[0x01, 0x00, 0x03, 0x00, 0x30, 0x33, 0x00, 0x00],
        );
        let first_out = session.on_bytes_received(&proto_reply);
        assert_eq!(first_out.len(), 2, "Expected ACK + first support query");

        // Complete T1 + T2 ACKs so tx_queue becomes empty
        let _ = session.on_bytes_received(&frame::pack_ack(1)); // ACKs T1, sends T2
        let _ = session.on_bytes_received(&frame::pack_ack(0)); // ACKs T2, idle
        assert!(session.is_idle());

        // Retransmitted identical CONNECT_RET_PROTOCOL_INFO (same seq=0) must ONLY send ACK
        let dup_out = session.on_bytes_received(&proto_reply);
        assert_eq!(dup_out.len(), 1, "Duplicate frame must only reply with ACK");
        let ack_frame = unpack_frame(&dup_out[0]).unwrap();
        assert_eq!(ack_frame.data_type, DataType::Ack);
        assert_eq!(ack_frame.seq, 1);
        assert!(session.is_idle(), "Duplicate frame must not re-enqueue queries");
    }

    #[test]
    fn lock_unlock_wire_bytes_match_sony_on_off_polarity() {
        let mut state = DeviceState::default();
        state.multipoint.supported = true;
        state.multipoint.source_switch_supported = true;
        state.multipoint.source_switch_enabled = true;
        state.multipoint.music_hand_over_supported = true;
        state.multipoint.music_hand_over_enabled = true;
        state.multipoint.devices = vec![PairedDevice {
            mac: "DD:EE:FF:44:55:66".to_string(),
            name: "S25 Edge".to_string(),
            connected: true,
            is_playback_device: true,
        }];

        // Locking active device: SSC sourceKeeping=0x00 (ON/locked), MHO isOn=0x01 (OFF/blocked)
        let lock_pkts = v2::encode_v2_action(
            &DeviceAction::SetLockedPlaybackDevice(Some("DD:EE:FF:44:55:66".to_string())),
            &state,
        );
        assert_eq!(lock_pkts.len(), 2);
        assert_eq!(lock_pkts[0].payload, vec![0x38, 0x01, 0x00]);
        assert_eq!(lock_pkts[1].payload, vec![0x38, 0x03, 0x01]);

        // Unlocking: SSC sourceKeeping=0x01 (OFF/free), MHO isOn=0x00 (ON/allowed)
        let unlock_pkts = v2::encode_v2_action(&DeviceAction::SetLockedPlaybackDevice(None), &state);
        assert_eq!(unlock_pkts.len(), 2);
        assert_eq!(unlock_pkts[0].payload, vec![0x38, 0x01, 0x01]);
        assert_eq!(unlock_pkts[1].payload, vec![0x38, 0x03, 0x00]);

        // Parsing: 0x37 0x03 0x00 -> music_hand_over_enabled = true; 0x37 0x03 0x01 -> false
        let mut support = [false; 256];
        v2::handle_v2_t2_payload(&[0x37, 0x03, 0x01], &mut state, &mut support);
        assert!(!state.multipoint.music_hand_over_enabled);
        v2::handle_v2_t2_payload(&[0x37, 0x03, 0x00], &mut state, &mut support);
        assert!(state.multipoint.music_hand_over_enabled);
    }

    #[test]
    fn wf1000xm6_classic_and_le_audio_roundtrip_via_virtual_device() {
        let mut s = MdrSession::new();
        let mut dev = VirtualSonyDevice::new_wf1000xm6();
        let init = s.start_handshake("BLE");
        exchange(&mut s, &mut dev, init);
        assert!(s.state.le_audio_supported);
        assert!(s.state.le_audio_changeable);
        assert_eq!(s.state.le_audio, Some(true));

        // LE Audio -> Classic Audio (device sends flexible alert 0x0E; session auto-confirms)
        let to_classic = s.apply_action(DeviceAction::SetLeAudio(false));
        exchange(&mut s, &mut dev, to_classic);
        assert!(!dev.le_audio_enabled);
        assert_eq!(s.state.le_audio_pending, Some(false));
        // Readback confirms Classic Audio and restores alert status
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.force_le_readback_due_for_test();
        let poll = s.poll_timeout();
        exchange(&mut s, &mut dev, poll);
        assert_eq!(s.state.le_audio, Some(false));
        assert_eq!(s.state.le_audio_pending, None);
        assert!(!s.state.le_audio_failed);
        assert!(!dev.alert_enabled);

        // Classic Audio -> LE Audio (device sends flexible alert 0x0F; session auto-confirms)
        let to_le = s.apply_action(DeviceAction::SetLeAudio(true));
        exchange(&mut s, &mut dev, to_le);
        assert!(dev.le_audio_enabled);
        s.force_le_readback_due_for_test();
        let poll = s.poll_timeout();
        exchange(&mut s, &mut dev, poll);
        assert_eq!(s.state.le_audio, Some(true));
        assert_eq!(s.state.le_audio_pending, None);
        assert!(!s.state.le_audio_failed);
        assert!(!dev.alert_enabled);
    }

    #[test]
    fn hidden_xm4_le_to_classic_slot_detected_and_local_mac_protected() {
        let mut state = DeviceState::default();
        let mut support = [false; 256];
        let pc = b"AA:BB:CC:11:22:33";
        let phone = b"DD:EE:FF:44:55:66";
        let make_37 = |pc_status: u8, phone_status: u8, playback_id: u8| {
            let mut p = vec![0x37, 0x00, 0x02];
            p.extend_from_slice(pc);
            p.push(pc_status);
            p.push(2);
            p.extend_from_slice(b"PC");
            p.extend_from_slice(phone);
            p.push(phone_status);
            p.push(3);
            p.extend_from_slice(b"S25");
            p.push(playback_id);
            p
        };

        // 1. Clean 2-device Classic connection: slot 1 & slot 2 both present -> no hidden slot
        v2::handle_v2_t2_payload(&make_37(1, 2, 2), &mut state, &mut support);
        assert!(!state.multipoint.hidden_slot_suspected);
        assert!(state.multipoint.devices[0].connected);
        assert!(state.multipoint.devices[1].connected);

        // 2. Clean single-device Classic connection in slot 1 -> no hidden slot
        v2::handle_v2_t2_payload(&make_37(0, 1, 1), &mut state, &mut support);
        assert!(!state.multipoint.hidden_slot_suspected);

        // 3. WF-1000XM4 2.3.1 LE->Classic bug: PC in poisoned slot 0 reports 0x00 while phone is 0x02
        state.multipoint.local_mac = Some("AA:BB:CC:11:22:33".to_string());
        v2::handle_v2_t2_payload(&make_37(0, 2, 2), &mut state, &mut support);
        assert!(state.multipoint.hidden_slot_suspected);
        assert!(state.multipoint.local_hidden());
        assert!(!state.multipoint.can_unpair("AA:BB:CC:11:22:33"));

        // 4. Both slots poisoned (0x00 / 0x00) while playback_id = 1
        v2::handle_v2_t2_payload(&make_37(0, 0, 1), &mut state, &mut support);
        assert!(state.multipoint.hidden_slot_suspected);
        assert!(state.multipoint.local_hidden());
    }
}
