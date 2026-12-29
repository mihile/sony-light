//! Shared LE Audio Bridge helpers for Classic-MDR headsets running in LE Audio mode
//! (e.g. WF-1000XM4 v2.1.0, which lacks Sony's BLE GATT MDR service `5B833E20`).
//!
//! Used by both Windows desktop and Android backends so queueing, optimistic UI state,
//! default capability templates, and cached setting snapshots stay 100% consistent.

use crate::i18n::tr;
use crate::protocol::*;

/// Build a clean baseline `DeviceState` for WF-1000XM4 in LE Audio Bridge mode before
/// any cached MDR snapshot exists. Live BLE L/R battery & FW info are overlaid on top.
pub fn default_xm4_le_bridge_state(model_name: &str, fw_version: &str) -> DeviceState {
    let mut s = DeviceState {
        connected: true,
        status_message: tr("LE 오디오 제어 모드", "LE Audio control mode").to_string(),
        model_name: if model_name.is_empty() {
            "WF-1000XM4".to_string()
        } else {
            model_name.to_string()
        },
        fw_version: fw_version.to_string(),
        le_audio: Some(true),
        le_audio_supported: true,
        le_audio_changeable: true,
        le_audio_bridge: true,
        protocol: ProtocolVersion::V2,
        has_table2: true,
        dsee_supported: true,
        wearing_pause_supported: true,
        power_off_supported: true,
        ..Default::default()
    };

    s.nc_asm = NcAsmState {
        supported: true,
        // The XM4 2.1.0 function table advertises 0x68. Its SET and
        // RET include NcValue before voice focus and the ambient level.
        wire_variant: if s.model_name.trim().eq_ignore_ascii_case("WF-1000XM4")
            && matches!(s.fw_version.trim(), "" | "2.1.0" | "2.3.1")
        {
            NcAsmWireVariant::V2ModeNcSwitchSeamless(
                crate::v2::t1::ncasm::MODE_NC_ASM_AUTO_SEAMLESS,
            )
        } else {
            NcAsmWireVariant::V2DualNcSeamless
        },
        mode: NcAsmMode::Off,
        ambient_level: 10,
        max_ambient_level: 20,
        focus_on_voice: false,
        ..Default::default()
    };

    s.equalizer = EqualizerState {
        supported: true,
        inquired_type: 0x01,
        band_count: 6,
        step_count: 21,
        preset_id: 0x00,
        bands: vec![0; 6],
        presets: [
            0x00, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0xA1, 0xA2,
        ]
        .into_iter()
        .map(|id| EqPresetOption {
            id,
            name: eq_preset_label(id).to_string(),
        })
        .collect(),
    };

    s.speak_to_chat = SpeakToChatState {
        supported: true,
        is_type2: false,
        enabled: false,
        sensitivity: SpeakToChatSensitivity::Auto,
        timeout: SpeakToChatTimeout::Mid,
        voice_focus: false,
    };

    s.auto_power_off = AutoPowerOffState {
        supported: true,
        with_wearing_detection: true,
        current: AutoPowerOffOption::Disable,
        last_selected: AutoPowerOffOption::WhenRemoved,
        candidates: vec![AutoPowerOffOption::WhenRemoved, AutoPowerOffOption::Disable],
    };

    s.touch_sensor = TouchSensorState {
        supported: true,
        with_limitation: false,
        presets: vec![
            TouchPreset::AmbientSoundControl,
            TouchPreset::PlaybackControl,
        ],
        write_status: TouchWriteStatus::Ready,
        ..Default::default()
    };

    s
}

/// Require fresh discovery and a device reading on each new GATT session.
pub fn xm4_open_nc(state: &mut DeviceState, snapshot: &str, read: impl FnOnce() -> Vec<u8>) -> bool {
    if !state.le_audio_bridge || !crate::v2::xm4_le_audio(state) {
        return false;
    }
    state.nc_asm.apply_status = NcApplyStatus::Preview;
    snapshot.starts_with("1|")
        && snapshot.split('|').any(|s| s == "nc_ext=1")
        && snapshot.split('|').any(|s| s.strip_prefix("fw=") == Some(state.fw_version.as_str()))
        && xm4_nc_readback(state, &read())
}

/// Only called after discovery of the private XM4 NC characteristic.
/// A stale preview or a GATT write completion must never become a device reading.
pub fn xm4_nc_readback(state: &mut DeviceState, reply: &[u8]) -> bool {
    if !crate::v2::xm4_le_audio(state)
        || !matches!(reply, [0x67, 0x15, 1, 0..=1, 0..=1, 0..=2, 0..=1, 1..=20])
    {
        return false;
    }
    crate::v2::handle_v2_t1_payload(reply, state, &mut [false; 256]);
    state.nc_asm.apply_status = NcApplyStatus::Ready;
    true
}

pub fn xm4_nc_matches(request: &[u8], reply: &[u8]) -> bool {
    if request.len() != 8 || reply.len() != 8 || request[3] != reply[3] {
        return false;
    }
    // Off retains the previous mode. ANC retains the previous ambient settings.
    request[3] == 0 || (request[4] == reply[4]
        && (request[4] == 0 || request[6..] == reply[6..]))
}

/// True when executing `action` intentionally leaves LE Audio mode (so the bridge
/// must NOT automatically reconnect LE Audio after the Classic RFCOMM burst).
pub fn action_exits_le_audio(action: &DeviceAction) -> bool {
    matches!(
        action,
        DeviceAction::SetLeAudio(false) | DeviceAction::PowerOffDevice
    )
}

/// Only connection changes and power-off trigger a Classic RFCOMM burst.
pub fn action_is_immediate(action: &DeviceAction) -> bool {
    matches!(
        action,
        DeviceAction::SetLeAudio(_)
            | DeviceAction::StartLeAudioPairing
            | DeviceAction::PowerOffDevice
    )
}

/// Queue `action` for the next Classic RFCOMM burst, replacing any superseded pending
/// command of the same category so rapid slider drags / repeated taps send only the
/// final intended state in a single burst.
pub fn coalesce_action(queue: &mut Vec<DeviceAction>, action: DeviceAction) {
    let same_slot = |existing: &DeviceAction, incoming: &DeviceAction| -> bool {
        match (existing, incoming) {
            (DeviceAction::SetNcAsm { .. }, DeviceAction::SetNcAsm { .. })
            | (DeviceAction::SetEqPreset(_), DeviceAction::SetEqPreset(_))
            | (DeviceAction::SetEqBands { .. }, DeviceAction::SetEqBands { .. })
            | (DeviceAction::SetDsee(_), DeviceAction::SetDsee(_))
            | (DeviceAction::SetVoiceGuidance(_), DeviceAction::SetVoiceGuidance(_))
            | (DeviceAction::SetBatteryCare { .. }, DeviceAction::SetBatteryCare { .. })
            | (DeviceAction::SetSpeakToChatEnabled(_), DeviceAction::SetSpeakToChatEnabled(_))
            | (
                DeviceAction::SetSpeakToChatConfig { .. },
                DeviceAction::SetSpeakToChatConfig { .. },
            )
            | (DeviceAction::SetLeAudio(_), DeviceAction::SetLeAudio(_))
            | (DeviceAction::StartLeAudioPairing, DeviceAction::StartLeAudioPairing)
            | (DeviceAction::SetAutoPowerOff(_), DeviceAction::SetAutoPowerOff(_))
            | (DeviceAction::SetWearingPause(_), DeviceAction::SetWearingPause(_))
            | (DeviceAction::SetTouchPresets(_), DeviceAction::SetTouchPresets(_))
            | (DeviceAction::SetAmbientCycleMode(_), DeviceAction::SetAmbientCycleMode(_)) => true,
            (
                DeviceAction::SetGeneralSettingBool { slot: a, .. },
                DeviceAction::SetGeneralSettingBool { slot: b, .. },
            )
            | (
                DeviceAction::SetGeneralSettingList { slot: a, .. },
                DeviceAction::SetGeneralSettingList { slot: b, .. },
            ) => a == b,
            _ => false,
        }
    };

    if let Some(pos) = queue.iter().position(|e| same_slot(e, &action)) {
        queue[pos] = action;
    } else {
        queue.push(action);
    }
}

/// Apply an optimistic UI update while in LE Audio Bridge mode so buttons/sliders feel
/// immediate during the short debounce window before the RFCOMM burst runs.
pub fn apply_optimistic(state: &mut DeviceState, action: &DeviceAction) {
    match action {
        DeviceAction::SetNcAsm {
            mode,
            ambient_level,
            focus_on_voice,
            auto_ambient,
            auto_ambient_sensitivity,
            wind_noise_reduction,
        } => {
            state.nc_asm.mode = *mode;
            state.nc_asm.ambient_level = *ambient_level;
            state.nc_asm.focus_on_voice = *focus_on_voice;
            state.nc_asm.auto_ambient = *auto_ambient;
            state.nc_asm.auto_ambient_sensitivity = *auto_ambient_sensitivity;
            state.nc_asm.wind_noise_reduction = *wind_noise_reduction;
        }
        DeviceAction::SetEqPreset(id) => {
            state.equalizer.preset_id = *id;
        }
        DeviceAction::SetEqBands { preset_id, bands } => {
            state.equalizer.preset_id = *preset_id;
            state.equalizer.bands = bands.clone();
        }
        DeviceAction::SetDsee(on) => state.dsee_enabled = *on,
        DeviceAction::SetVoiceGuidance(on) => state.voice_guidance.enabled = *on,
        DeviceAction::SetBatteryCare { enabled } => state.battery_care.enabled = *enabled,
        DeviceAction::SetSpeakToChatEnabled(on) => state.speak_to_chat.enabled = *on,
        DeviceAction::SetSpeakToChatConfig {
            sensitivity,
            timeout,
            voice_focus,
        } => {
            state.speak_to_chat.sensitivity = *sensitivity;
            state.speak_to_chat.timeout = *timeout;
            state.speak_to_chat.voice_focus = *voice_focus;
        }
        DeviceAction::SetLeAudio(target) => {
            state.le_audio_pending = Some(*target);
            state.le_audio_failed = false;
        }
        DeviceAction::StartLeAudioPairing => {
            state.le_audio_pending = Some(true);
            state.le_audio_failed = false;
        }
        DeviceAction::SetAutoPowerOff(opt) => state.auto_power_off.current = *opt,
        DeviceAction::SetWearingPause(on) => state.wearing_pause_enabled = *on,
        DeviceAction::SetTouchPresets(presets) => state.touch_sensor.presets = presets.clone(),
        DeviceAction::SetAmbientCycleMode(mode) => {
            state.touch_sensor.ambient_cycle = Some(*mode);
            state.touch_sensor.ambient_cycle_status = TouchWriteStatus::Pending;
        }
        DeviceAction::SetGeneralSettingBool { slot, enabled } => {
            if let Some(gs) = state.general_settings.iter_mut().find(|g| g.slot == *slot) {
                gs.value = GeneralSettingValue::Bool(*enabled);
            }
        }
        DeviceAction::SetGeneralSettingList { slot, index } => {
            if let Some(gs) = state.general_settings.iter_mut().find(|g| g.slot == *slot) {
                if let GeneralSettingValue::List { selected, .. } = &mut gs.value {
                    *selected = *index as usize;
                }
            }
        }
        _ => {}
    }
}

/// Serialize user-visible MDR settings into a compact key=value snapshot for instant
/// restoration on the next uninterrupted LE Audio connection.
pub fn encode_cached_state(state: &DeviceState) -> String {
    let mut lines = Vec::new();
    let mut put = |k: &str, v: String| lines.push(format!("{k}={v}"));

    if !state.model_name.is_empty() {
        put("model_name", state.model_name.replace(['\r', '\n'], ""));
    }
    if !state.fw_version.is_empty() {
        put("fw_version", state.fw_version.replace(['\r', '\n'], ""));
    }
    if let Some(c) = state.battery.case.filter(|b| b.is_valid()) {
        put("case_battery", c.level.to_string());
    }
    put("nc_supported", b(state.nc_asm.supported));
    put(
        "nc_mode",
        match state.nc_asm.mode {
            NcAsmMode::Off => "0",
            NcAsmMode::NoiseCancelling => "1",
            NcAsmMode::AmbientSound => "2",
        }
        .to_string(),
    );
    put("nc_ambient_level", state.nc_asm.ambient_level.to_string());
    put(
        "nc_max_ambient_level",
        state.nc_asm.max_ambient_level.to_string(),
    );
    put("nc_focus_voice", b(state.nc_asm.focus_on_voice));

    put("eq_supported", b(state.equalizer.supported));
    put(
        "eq_inquired_type",
        state.equalizer.inquired_type.to_string(),
    );
    put("eq_band_count", state.equalizer.band_count.to_string());
    put("eq_step_count", state.equalizer.step_count.to_string());
    put("eq_preset_id", state.equalizer.preset_id.to_string());
    let bands = state
        .equalizer
        .bands
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",");
    put("eq_bands", bands);
    if !state.equalizer.presets.is_empty() {
        let presets = state
            .equalizer
            .presets
            .iter()
            .map(|p| p.id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        put("eq_preset_ids", presets);
    }

    put("dsee_supported", b(state.dsee_supported));
    put("dsee_enabled", b(state.dsee_enabled));

    put("vg_supported", b(state.voice_guidance.supported));
    put("vg_enabled", b(state.voice_guidance.enabled));

    put("bcare_supported", b(state.battery_care.supported));
    put("bcare_enabled", b(state.battery_care.enabled));

    put("stc_supported", b(state.speak_to_chat.supported));
    put("stc_enabled", b(state.speak_to_chat.enabled));
    put(
        "stc_sens",
        state.speak_to_chat.sensitivity.to_u8().to_string(),
    );
    put(
        "stc_timeout",
        state.speak_to_chat.timeout.to_u8().to_string(),
    );
    put("stc_voice_focus", b(state.speak_to_chat.voice_focus));

    put("apo_supported", b(state.auto_power_off.supported));
    put(
        "apo_current",
        state.auto_power_off.current.to_u8().to_string(),
    );
    if !state.auto_power_off.candidates.is_empty() {
        let cands = state
            .auto_power_off
            .candidates
            .iter()
            .map(|o| o.to_u8().to_string())
            .collect::<Vec<_>>()
            .join(",");
        put("apo_candidates", cands);
    }

    put("wear_supported", b(state.wearing_pause_supported));
    put("wear_enabled", b(state.wearing_pause_enabled));

    put("touch_supported", b(state.touch_sensor.supported));
    if !state.touch_sensor.presets.is_empty() {
        let tp = state
            .touch_sensor
            .presets
            .iter()
            .map(|p| p.to_u8().to_string())
            .collect::<Vec<_>>()
            .join(",");
        put("touch_presets", tp);
    }

    lines.join("\n") + "\n"
}

/// Overlay a previously saved snapshot onto `state`.
pub fn decode_cached_state(text: &str, state: &mut DeviceState) {
    for (k, v) in text.lines().filter_map(|line| line.split_once('=')) {
        let k = k.trim();
        let v = v.trim();
        match k {
            "model_name" if !v.is_empty() && state.model_name.is_empty() => {
                state.model_name = v.to_string();
            }
            "fw_version" if !v.is_empty() && state.fw_version.is_empty() => {
                state.fw_version = v.to_string();
            }
            "case_battery" => {
                if let Ok(lvl) = v.parse::<u8>() {
                    if lvl <= 100 {
                        state.battery.case = Some(BatteryReading {
                            level: lvl,
                            charging: false,
                            threshold: None,
                        });
                    }
                }
            }
            "nc_supported" => state.nc_asm.supported = parse_bool(v),
            "nc_mode" => {
                state.nc_asm.mode = match v {
                    "1" => NcAsmMode::NoiseCancelling,
                    "2" => NcAsmMode::AmbientSound,
                    _ => NcAsmMode::Off,
                };
            }
            "nc_ambient_level" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.nc_asm.ambient_level = n.min(20);
                }
            }
            "nc_max_ambient_level" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.nc_asm.max_ambient_level = n.clamp(1, 20);
                }
            }
            "nc_focus_voice" => state.nc_asm.focus_on_voice = parse_bool(v),
            "eq_supported" => state.equalizer.supported = parse_bool(v),
            "eq_inquired_type" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.equalizer.inquired_type = n;
                }
            }
            "eq_band_count" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.equalizer.band_count = n;
                }
            }
            "eq_step_count" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.equalizer.step_count = n;
                }
            }
            "eq_preset_id" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.equalizer.preset_id = n;
                }
            }
            "eq_bands" if !v.is_empty() => {
                let parsed: Vec<i8> = v.split(',').filter_map(|x| x.parse::<i8>().ok()).collect();
                if !parsed.is_empty() {
                    state.equalizer.bands = parsed;
                }
            }
            "eq_preset_ids" if !v.is_empty() => {
                let parsed: Vec<EqPresetOption> = v
                    .split(',')
                    .filter_map(|x| x.parse::<u8>().ok())
                    .map(|id| EqPresetOption {
                        id,
                        name: eq_preset_label(id).to_string(),
                    })
                    .collect();
                if !parsed.is_empty() {
                    state.equalizer.presets = parsed;
                }
            }
            "dsee_supported" => state.dsee_supported = parse_bool(v),
            "dsee_enabled" => state.dsee_enabled = parse_bool(v),
            "vg_supported" => state.voice_guidance.supported = parse_bool(v),
            "vg_enabled" => state.voice_guidance.enabled = parse_bool(v),
            "bcare_supported" => state.battery_care.supported = parse_bool(v),
            "bcare_enabled" => state.battery_care.enabled = parse_bool(v),
            "stc_supported" => state.speak_to_chat.supported = parse_bool(v),
            "stc_enabled" => state.speak_to_chat.enabled = parse_bool(v),
            "stc_sens" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.speak_to_chat.sensitivity = SpeakToChatSensitivity::from_u8(n);
                }
            }
            "stc_timeout" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.speak_to_chat.timeout = SpeakToChatTimeout::from_u8(n);
                }
            }
            "stc_voice_focus" => state.speak_to_chat.voice_focus = parse_bool(v),
            "apo_supported" => state.auto_power_off.supported = parse_bool(v),
            "apo_current" => {
                if let Ok(n) = v.parse::<u8>() {
                    state.auto_power_off.current = AutoPowerOffOption::from_u8(n);
                }
            }
            "apo_candidates" if !v.is_empty() => {
                let parsed: Vec<AutoPowerOffOption> = v
                    .split(',')
                    .filter_map(|x| x.parse::<u8>().ok())
                    .map(AutoPowerOffOption::from_u8)
                    .collect();
                if !parsed.is_empty() {
                    state.auto_power_off.candidates = parsed;
                }
            }
            "wear_supported" => state.wearing_pause_supported = parse_bool(v),
            "wear_enabled" => state.wearing_pause_enabled = parse_bool(v),
            "touch_supported" => state.touch_sensor.supported = parse_bool(v),
            "touch_presets" if !v.is_empty() => {
                let parsed: Vec<TouchPreset> = v
                    .split(',')
                    .filter_map(|x| x.parse::<u8>().ok())
                    .map(TouchPreset::from_u8)
                    .collect();
                if !parsed.is_empty() {
                    state.touch_sensor.presets = parsed;
                }
            }
            _ => {}
        }
    }
}

fn b(val: bool) -> String {
    if val { "1" } else { "0" }.to_string()
}

fn parse_bool(s: &str) -> bool {
    matches!(s, "1" | "true" | "TRUE")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_monitor_does_not_invent_a_codec() {
        let state = default_xm4_le_bridge_state("WF-1000XM4", "2.3.1");
        assert!(state.le_audio_bridge);
        assert!(state.audio_codec.is_empty());
    }

    #[test]
    fn xm4_nc_requires_fresh_discovery_and_readback_on_each_session() {
        let reply = vec![0x67, 0x15, 1, 0, 0, 2, 0, 20];
        let mut s = default_xm4_le_bridge_state("WF-1000XM4", "2.3.1");
        for snap in ["0|fw=2.3.1|nc_ext=1", "1|fw=2.3.1", "1|nc_ext=1", "1|fw=2.1.0|nc_ext=1"] {
            assert!(!xm4_open_nc(&mut s, snap, || panic!("unexpected read")));
            assert_eq!(s.nc_asm.apply_status, NcApplyStatus::Preview);
        }
        let snap = "1|nc_ext=1|fw=2.3.1";
        assert!(!xm4_open_nc(&mut s, snap, Vec::new));
        assert!(xm4_open_nc(&mut s, snap, || reply));
        assert_eq!(s.nc_asm.apply_status, NcApplyStatus::Ready);
        assert_eq!(s.nc_asm.mode, NcAsmMode::Off);
        assert!(!xm4_open_nc(&mut s, "1|fw=2.3.1", Vec::new));
        assert_eq!(s.nc_asm.apply_status, NcApplyStatus::Preview);
    }

    #[test]
    fn xm4_nc_requires_actual_mode_and_ambient_parameters() {
        let mut s = default_xm4_le_bridge_state("WF-1000XM4", "");
        decode_cached_state("fw_version=2.1.0", &mut s);
        assert_eq!(s.nc_asm.wire_variant, NcAsmWireVariant::V2ModeNcSwitchSeamless(0x15));
        let request = [0x68, 0x15, 1, 1, 1, 0, 1, 13];
        let mut reply = [0x67, 0x15, 1, 1, 1, 2, 1, 13];
        assert!(!xm4_nc_readback(&mut s, &request));
        assert!(!xm4_nc_readback(&mut s, &reply[..7]));
        assert!(xm4_nc_readback(&mut s, &reply));
        assert!(xm4_nc_matches(&request, &reply));
        assert_eq!(s.nc_asm.ambient_level, 13);
        for i in [3, 4, 6, 7] {
            reply[i] ^= 1;
            assert!(!xm4_nc_matches(&request, &reply));
            reply[i] ^= 1;
        }
        s.model_name = "WF-1000XM6".into();
        assert!(!xm4_nc_readback(&mut s, &reply));
    }

    #[test]
    fn coalesce_replaces_same_setting_and_keeps_distinct_ones() {
        let mut q = Vec::new();
        coalesce_action(
            &mut q,
            DeviceAction::SetNcAsm {
                mode: NcAsmMode::AmbientSound,
                ambient_level: 10,
                focus_on_voice: false,
                auto_ambient: false,
                auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                wind_noise_reduction: false,
            },
        );
        coalesce_action(&mut q, DeviceAction::SetDsee(true));
        coalesce_action(
            &mut q,
            DeviceAction::SetNcAsm {
                mode: NcAsmMode::AmbientSound,
                ambient_level: 18,
                focus_on_voice: true,
                auto_ambient: false,
                auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                wind_noise_reduction: false,
            },
        );
        assert_eq!(q.len(), 2);
        assert_eq!(
            q[0],
            DeviceAction::SetNcAsm {
                mode: NcAsmMode::AmbientSound,
                ambient_level: 18,
                focus_on_voice: true,
                auto_ambient: false,
                auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                wind_noise_reduction: false,
            }
        );
        assert_eq!(q[1], DeviceAction::SetDsee(true));
    }

    #[test]
    fn cache_roundtrip_preserves_settings() {
        let mut orig = default_xm4_le_bridge_state("WF-1000XM4", "2.1.0");
        orig.nc_asm.mode = NcAsmMode::AmbientSound;
        orig.nc_asm.ambient_level = 16;
        orig.nc_asm.focus_on_voice = true;
        orig.equalizer.preset_id = 0xA1;
        orig.equalizer.bands = vec![3, 0, 0, 2, 4, 6];
        orig.dsee_enabled = true;
        orig.speak_to_chat.enabled = true;
        orig.speak_to_chat.sensitivity = SpeakToChatSensitivity::High;
        orig.speak_to_chat.timeout = SpeakToChatTimeout::Fast;
        orig.auto_power_off.current = AutoPowerOffOption::WhenRemoved;
        orig.wearing_pause_enabled = true;
        orig.touch_sensor.presets = vec![TouchPreset::VolumeControl, TouchPreset::PlaybackControl];
        orig.battery.case = Some(BatteryReading {
            level: 92,
            charging: false,
            threshold: None,
        });

        let encoded = encode_cached_state(&orig);
        let mut restored = default_xm4_le_bridge_state("WF-1000XM4", "2.1.0");
        decode_cached_state(&encoded, &mut restored);

        assert_eq!(restored.nc_asm.mode, NcAsmMode::AmbientSound);
        assert_eq!(restored.nc_asm.ambient_level, 16);
        assert!(restored.nc_asm.focus_on_voice);
        assert_eq!(restored.equalizer.preset_id, 0xA1);
        assert_eq!(restored.equalizer.bands, vec![3, 0, 0, 2, 4, 6]);
        assert!(restored.dsee_enabled);
        assert!(restored.speak_to_chat.enabled);
        assert_eq!(
            restored.speak_to_chat.sensitivity,
            SpeakToChatSensitivity::High
        );
        assert_eq!(restored.speak_to_chat.timeout, SpeakToChatTimeout::Fast);
        assert_eq!(
            restored.auto_power_off.current,
            AutoPowerOffOption::WhenRemoved
        );
        assert!(restored.wearing_pause_enabled);
        assert_eq!(
            restored.touch_sensor.presets,
            vec![TouchPreset::VolumeControl, TouchPreset::PlaybackControl]
        );
        assert_eq!(restored.battery.case.map(|b| b.level), Some(92));
    }

    #[test]
    fn exit_detection_flags_classic_switch_and_power_off() {
        assert!(action_exits_le_audio(&DeviceAction::SetLeAudio(false)));
        assert!(action_exits_le_audio(&DeviceAction::PowerOffDevice));
        assert!(!action_exits_le_audio(&DeviceAction::SetLeAudio(true)));
        assert!(!action_exits_le_audio(&DeviceAction::SetDsee(true)));
    }

    #[test]
    fn multiple_settings_queue_until_explicit_apply() {
        let mut q = Vec::new();
        let actions = [
            DeviceAction::SetNcAsm {
                mode: NcAsmMode::NoiseCancelling,
                ambient_level: 10,
                focus_on_voice: false,
                auto_ambient: false,
                auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                wind_noise_reduction: false,
            },
            DeviceAction::SetDsee(true),
            DeviceAction::SetEqPreset(0xA1),
            DeviceAction::SetSpeakToChatEnabled(true),
        ];
        for act in actions {
            assert!(!action_is_immediate(&act));
            coalesce_action(&mut q, act);
        }
        assert_eq!(q.len(), 4);
        assert!(action_is_immediate(&DeviceAction::SetLeAudio(false)));
        assert!(action_is_immediate(&DeviceAction::PowerOffDevice));
    }
}
