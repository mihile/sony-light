//! Sony MDR Protocol V1 (Table 1) encoders and decoders.
//! Covers legacy Sony headphones/earbuds such as WH-1000XM3, WF-1000XM3, WH-XB900N, etc.

use crate::frame::DataType;
use crate::protocol::*;

pub mod cmd {
    pub const CONNECT_GET_PROTOCOL_INFO: u8 = 0x00;
    pub const CONNECT_RET_PROTOCOL_INFO: u8 = 0x01;
    pub const CONNECT_GET_DEVICE_INFO: u8 = 0x04;
    pub const CONNECT_RET_DEVICE_INFO: u8 = 0x05;
    pub const CONNECT_GET_SUPPORT_FUNCTION: u8 = 0x06;
    pub const CONNECT_RET_SUPPORT_FUNCTION: u8 = 0x07;

    pub const COMMON_GET_BATTERY_LEVEL: u8 = 0x10;
    pub const COMMON_RET_BATTERY_LEVEL: u8 = 0x11;
    pub const COMMON_NTFY_BATTERY_LEVEL: u8 = 0x13;
    pub const COMMON_GET_AUDIO_CODEC: u8 = 0x18;
    pub const COMMON_RET_AUDIO_CODEC: u8 = 0x19;
    pub const COMMON_NTFY_AUDIO_CODEC: u8 = 0x1B;

    pub const POWER_SET_OFF: u8 = 0x22;

    pub const NCASM_GET_CAPABILITY: u8 = 0x60;
    pub const NCASM_RET_CAPABILITY: u8 = 0x61;
    pub const NCASM_GET_PARAM: u8 = 0x66;
    pub const NCASM_RET_PARAM: u8 = 0x67;
    pub const NCASM_SET_PARAM: u8 = 0x68;
    pub const NCASM_NTFY_PARAM: u8 = 0x69;

    pub const GS_GET_CAPABILITY: u8 = 0xD0;
    pub const GS_RET_CAPABILITY: u8 = 0xD1;
    pub const GS_GET_PARAM: u8 = 0xD6;
    pub const GS_RET_PARAM: u8 = 0xD7;
    pub const GS_SET_PARAM: u8 = 0xD8;
    pub const GS_NTFY_PARAM: u8 = 0xD9;

    pub const SYSTEM_GET_PARAM: u8 = 0xF6;
    pub const SYSTEM_RET_PARAM: u8 = 0xF7;
    pub const SYSTEM_SET_PARAM: u8 = 0xF8;
    pub const SYSTEM_NTFY_PARAM: u8 = 0xF9;
}

pub mod func {
    pub const BATTERY_LEVEL: u8 = 0x11;
    pub const LEFT_RIGHT_BATTERY_LEVEL: u8 = 0x15;
    pub const CRADLE_BATTERY_LEVEL: u8 = 0x18;
    pub const POWER_OFF: u8 = 0x21;
    pub const NOISE_CANCELLING: u8 = 0x61;
    pub const NOISE_CANCELLING_AND_ASM: u8 = 0x62;
    pub const AMBIENT_SOUND_MODE: u8 = 0x63;
    pub const GENERAL_SETTING1: u8 = 0xD1;
    pub const GENERAL_SETTING2: u8 = 0xD2;
    pub const GENERAL_SETTING3: u8 = 0xD3;
    pub const CONTROL_BY_WEARING: u8 = 0xF3;
    pub const AUTO_POWER_OFF: u8 = 0xF4;
    pub const ASSIGNABLE_SETTINGS: u8 = 0xF6;
}

#[derive(Debug, Clone)]
pub struct OutgoingPacket {
    pub data_type: DataType,
    pub payload: Vec<u8>,
}

pub fn build_initial_queries_from_support(support: &[bool; 256]) -> Vec<OutgoingPacket> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<OutgoingPacket>, payload: Vec<u8>| {
        out.push(OutgoingPacket {
            data_type: DataType::DataMdr,
            payload,
        });
    };

    push(&mut out, vec![cmd::CONNECT_GET_DEVICE_INFO, 0x01]); // Model Name
    push(&mut out, vec![cmd::CONNECT_GET_DEVICE_INFO, 0x02]); // FW Version
    push(&mut out, vec![cmd::COMMON_GET_AUDIO_CODEC, 0x00]);

    if support[func::BATTERY_LEVEL as usize] {
        push(&mut out, vec![cmd::COMMON_GET_BATTERY_LEVEL, 0x00]);
    }
    if support[func::LEFT_RIGHT_BATTERY_LEVEL as usize] {
        push(&mut out, vec![cmd::COMMON_GET_BATTERY_LEVEL, 0x01]);
    }
    if support[func::CRADLE_BATTERY_LEVEL as usize] {
        push(&mut out, vec![cmd::COMMON_GET_BATTERY_LEVEL, 0x02]);
    }

    if support[func::NOISE_CANCELLING_AND_ASM as usize] {
        push(&mut out, vec![cmd::NCASM_GET_CAPABILITY, 0x02]);
        push(&mut out, vec![cmd::NCASM_GET_PARAM, 0x02]);
    } else if support[func::AMBIENT_SOUND_MODE as usize] {
        push(&mut out, vec![cmd::NCASM_GET_CAPABILITY, 0x01]);
        push(&mut out, vec![cmd::NCASM_GET_PARAM, 0x01]);
    }

    if support[func::CONTROL_BY_WEARING as usize] {
        push(&mut out, vec![cmd::SYSTEM_GET_PARAM, 0x01]);
    }
    if support[func::AUTO_POWER_OFF as usize] {
        push(&mut out, vec![cmd::SYSTEM_GET_PARAM, 0x02]);
    }
    if support[func::ASSIGNABLE_SETTINGS as usize] {
        push(&mut out, vec![cmd::SYSTEM_GET_PARAM, 0x05]);
    }

    for (slot, &f) in [
        func::GENERAL_SETTING1,
        func::GENERAL_SETTING2,
        func::GENERAL_SETTING3,
    ]
    .iter()
    .enumerate()
    {
        if support[f as usize] {
            let gs_type = (slot as u8) + 1;
            push(&mut out, vec![cmd::GS_GET_CAPABILITY, gs_type]);
            push(&mut out, vec![cmd::GS_GET_PARAM, gs_type]);
        }
    }

    out
}

pub fn handle_v1_payload(
    payload: &[u8],
    state: &mut DeviceState,
    support: &mut [bool; 256],
) -> Vec<OutgoingPacket> {
    if payload.is_empty() {
        return Vec::new();
    }
    match payload[0] {
        cmd::CONNECT_RET_SUPPORT_FUNCTION => {
            support.fill(false);
            if payload.len() >= 3 {
                let count = payload[2] as usize;
                for &f in payload.iter().skip(3).take(count) {
                    support[f as usize] = true;
                }
            }
            state.power_off_supported = support[func::POWER_OFF as usize];
            state.wearing_pause_supported = support[func::CONTROL_BY_WEARING as usize];
            state.auto_power_off.supported = support[func::AUTO_POWER_OFF as usize];
            state.touch_sensor.supported = support[func::ASSIGNABLE_SETTINGS as usize];
            if support[func::NOISE_CANCELLING_AND_ASM as usize] {
                state.nc_asm.supported = true;
                state.nc_asm.wire_variant = NcAsmWireVariant::V1NcAsm { nc_setting_type: 2 };
            } else if support[func::AMBIENT_SOUND_MODE as usize] {
                state.nc_asm.supported = true;
                state.nc_asm.wire_variant = NcAsmWireVariant::V1AsmOnly;
            }
            return build_initial_queries_from_support(support);
        }
        cmd::CONNECT_RET_DEVICE_INFO => {
            if payload.len() >= 3 {
                let mut off = 2;
                match payload[1] {
                    0x01 => {
                        if let Some(name) = read_prefixed_string(payload, &mut off) {
                            state.model_name = name;
                        }
                    }
                    0x02 => {
                        if let Some(fw) = read_prefixed_string(payload, &mut off) {
                            state.fw_version = fw;
                        }
                    }
                    _ => {}
                }
            }
        }
        cmd::COMMON_RET_AUDIO_CODEC | cmd::COMMON_NTFY_AUDIO_CODEC => {
            if payload.len() >= 3 {
                state.audio_codec = audio_codec_label(payload[2]).to_string();
            }
        }
        cmd::COMMON_RET_BATTERY_LEVEL | cmd::COMMON_NTFY_BATTERY_LEVEL => {
            if payload.len() >= 4 {
                match payload[1] {
                    0x00 => {
                        state.battery.single = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: None,
                        });
                    }
                    0x01 if payload.len() >= 6 => {
                        state.battery.left = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: None,
                        });
                        state.battery.right = Some(BatteryReading {
                            level: payload[4],
                            charging: payload[5] != 0,
                            threshold: None,
                        });
                    }
                    0x02 => {
                        state.battery.case = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: None,
                        });
                    }
                    _ => {}
                }
            }
        }
        cmd::NCASM_RET_CAPABILITY => {
            if payload.len() >= 4 && payload[1] == 0x02 {
                let nc_setting_type = payload[2];
                state.nc_asm.supported = true;
                state.nc_asm.wire_variant = NcAsmWireVariant::V1NcAsm { nc_setting_type };
                state.nc_asm.supports_wind_reduction = nc_setting_type == 0x02;
            }
        }
        cmd::NCASM_RET_PARAM | cmd::NCASM_NTFY_PARAM => {
            if payload.len() >= 2 {
                match payload[1] {
                    0x02 if payload.len() >= 8 => {
                        // [cmd, 0x02, effect(0=off,1=on), ncType, ncVal, asmType, asmId(0=normal,1=voice), asmVal]
                        let effect_on = payload[2] == 0x01;
                        let nc_type = payload[3];
                        let nc_val = payload[4];
                        let asm_id = payload[6];
                        let asm_val = payload[7];
                        state.nc_asm.supported = true;
                        state.nc_asm.wire_variant = NcAsmWireVariant::V1NcAsm {
                            nc_setting_type: nc_type,
                        };
                        state.nc_asm.supports_wind_reduction = nc_type == 0x02;
                        state.nc_asm.focus_on_voice = asm_id == 0x01;
                        state.nc_asm.ambient_level = asm_val.min(state.nc_asm.max_ambient_level);
                        if !effect_on {
                            state.nc_asm.mode = NcAsmMode::Off;
                            state.nc_asm.wind_noise_reduction = false;
                        } else if nc_val > 0 {
                            state.nc_asm.mode = NcAsmMode::NoiseCancelling;
                            state.nc_asm.wind_noise_reduction = nc_type == 0x02 && nc_val == 0x01;
                        } else {
                            state.nc_asm.mode = NcAsmMode::AmbientSound;
                            state.nc_asm.wind_noise_reduction = false;
                        }
                    }
                    0x01 if payload.len() >= 6 => {
                        let effect_on = payload[2] == 0x01;
                        let asm_id = payload[4];
                        let asm_val = payload[5];
                        state.nc_asm.supported = true;
                        state.nc_asm.wire_variant = NcAsmWireVariant::V1AsmOnly;
                        state.nc_asm.mode = if effect_on {
                            NcAsmMode::AmbientSound
                        } else {
                            NcAsmMode::Off
                        };
                        state.nc_asm.focus_on_voice = asm_id == 0x01;
                        state.nc_asm.ambient_level = asm_val.min(state.nc_asm.max_ambient_level);
                    }
                    _ => {}
                }
            }
        }
        cmd::SYSTEM_RET_PARAM | cmd::SYSTEM_NTFY_PARAM => {
            if payload.len() >= 3 {
                match payload[1] {
                    0x01 => {
                        // Control by wearing: 0x00 = ON, 0x01 = OFF
                        state.wearing_pause_supported = true;
                        state.wearing_pause_enabled = payload[2] == 0x00;
                    }
                    0x02 if payload.len() >= 4 => {
                        state.auto_power_off.supported = true;
                        state.auto_power_off.current = AutoPowerOffOption::from_u8(payload[2]);
                        state.auto_power_off.last_selected =
                            AutoPowerOffOption::from_u8(payload[3]);
                    }
                    0x05 if payload.len() >= 4 => {
                        let count = payload[2] as usize;
                        let presets: Vec<TouchPreset> = payload
                            .iter()
                            .skip(3)
                            .take(count)
                            .map(|&b| TouchPreset::from_u8(b))
                            .collect();
                        state.touch_sensor.supported = true;
                        state.touch_sensor.presets = presets;
                    }
                    _ => {}
                }
            }
        }
        cmd::GS_RET_CAPABILITY => {
            if payload.len() >= 5 {
                let slot = payload[1].saturating_sub(1);
                let setting_type = payload[2];
                let mut off = 4;
                let title = read_prefixed_string(payload, &mut off).unwrap_or_else(|| {
                    if crate::i18n::is_ko() {
                        format!("일반 설정 {}", slot + 1)
                    } else {
                        format!("General Setting {}", slot + 1)
                    }
                });
                let subtitle = read_prefixed_string(payload, &mut off).unwrap_or_default();
                let value = if setting_type == 0x01 {
                    let mut opts = Vec::new();
                    if off < payload.len() {
                        let count = payload[off] as usize;
                        off += 1;
                        for _ in 0..count {
                            if off >= payload.len() {
                                break;
                            }
                            off += 1; // string format
                            let name = read_prefixed_string(payload, &mut off).unwrap_or_default();
                            let _desc = read_prefixed_string(payload, &mut off);
                            opts.push(name);
                        }
                    }
                    GeneralSettingValue::List {
                        selected: 0,
                        options: opts,
                    }
                } else {
                    GeneralSettingValue::Bool(false)
                };
                upsert_gs(&mut state.general_settings, slot, title, subtitle, value);
            }
        }
        cmd::GS_RET_PARAM | cmd::GS_NTFY_PARAM => {
            if payload.len() >= 4 {
                let slot = payload[1].saturating_sub(1);
                let setting_type = payload[2];
                let val = payload[3];
                if let Some(gs) = state.general_settings.iter_mut().find(|g| g.slot == slot) {
                    match (&mut gs.value, setting_type) {
                        (GeneralSettingValue::Bool(b), 0x00) => *b = val == 0x00,
                        (GeneralSettingValue::List { selected, .. }, 0x01) => {
                            *selected = val as usize
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
    Vec::new()
}

pub fn encode_v1_action(action: &DeviceAction, state: &DeviceState) -> Vec<OutgoingPacket> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<OutgoingPacket>, payload: Vec<u8>| {
        out.push(OutgoingPacket {
            data_type: DataType::DataMdr,
            payload,
        });
    };

    match action {
        DeviceAction::SetNcAsm {
            mode,
            ambient_level,
            focus_on_voice,
            wind_noise_reduction,
            ..
        } => {
            let effect = if *mode == NcAsmMode::Off { 0x00 } else { 0x01 };
            let asm_id = if *focus_on_voice { 0x01 } else { 0x00 };
            let level = (*ambient_level).clamp(0, state.nc_asm.max_ambient_level);
            match state.nc_asm.wire_variant {
                NcAsmWireVariant::V1AsmOnly => {
                    push(
                        &mut out,
                        vec![cmd::NCASM_SET_PARAM, 0x01, effect, 0x02, asm_id, level],
                    );
                }
                NcAsmWireVariant::V1NcAsm { nc_setting_type } => {
                    let nc_val = match *mode {
                        NcAsmMode::NoiseCancelling => {
                            if nc_setting_type == 0x02 {
                                if *wind_noise_reduction {
                                    0x01
                                } else {
                                    0x02
                                }
                            } else {
                                0x01
                            }
                        }
                        _ => 0x00,
                    };
                    let asm_val = if *mode == NcAsmMode::AmbientSound {
                        level.max(1)
                    } else {
                        0
                    };
                    push(
                        &mut out,
                        vec![
                            cmd::NCASM_SET_PARAM,
                            0x02,
                            effect,
                            nc_setting_type,
                            nc_val,
                            0x02,
                            asm_id,
                            asm_val,
                        ],
                    );
                }
                _ => {}
            }
        }
        DeviceAction::SetAutoPowerOff(opt) => {
            let last = if *opt == AutoPowerOffOption::Disable {
                state.auto_power_off.last_selected.to_u8()
            } else {
                opt.to_u8()
            };
            push(&mut out, vec![cmd::SYSTEM_SET_PARAM, 0x02, opt.to_u8(), last]);
        }
        DeviceAction::SetWearingPause(enabled) => {
            let v = if *enabled { 0x00 } else { 0x01 };
            push(&mut out, vec![cmd::SYSTEM_SET_PARAM, 0x01, v]);
        }
        DeviceAction::SetTouchPresets(presets) => {
            let mut p = vec![cmd::SYSTEM_SET_PARAM, 0x05, presets.len() as u8];
            for preset in presets {
                p.push(preset.to_u8());
            }
            push(&mut out, p);
        }
        DeviceAction::SetGeneralSettingBool { slot, enabled } => {
            let v = if *enabled { 0x00 } else { 0x01 };
            push(&mut out, vec![cmd::GS_SET_PARAM, slot + 1, 0x00, v]);
        }
        DeviceAction::SetGeneralSettingList { slot, index } => {
            push(&mut out, vec![cmd::GS_SET_PARAM, slot + 1, 0x01, *index]);
        }
        DeviceAction::RefreshBattery => {
            push(&mut out, vec![cmd::COMMON_GET_BATTERY_LEVEL, 0x00]);
            push(&mut out, vec![cmd::COMMON_GET_BATTERY_LEVEL, 0x01]);
            push(&mut out, vec![cmd::COMMON_GET_BATTERY_LEVEL, 0x02]);
        }
        DeviceAction::PowerOffDevice => {
            // NOTE: In V1 only, 0x22 0x03 0x01 powers off the headset.
            push(&mut out, vec![cmd::POWER_SET_OFF, 0x03, 0x01]);
        }
        _ => {}
    }

    out
}

pub(crate) fn upsert_gs(
    list: &mut Vec<GeneralSetting>,
    slot: u8,
    title: String,
    subtitle: String,
    value: GeneralSettingValue,
) {
    if let Some(existing) = list.iter_mut().find(|g| g.slot == slot) {
        existing.title = title;
        existing.subtitle = subtitle;
        existing.value = value;
    } else {
        list.push(GeneralSetting {
            slot,
            title,
            subtitle,
            value,
        });
        list.sort_by_key(|g| g.slot);
    }
}
