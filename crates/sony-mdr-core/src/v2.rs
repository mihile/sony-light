//! Sony MDR Protocol V2 (Table 1 = DATA_MDR `0x0C`, Table 2 = DATA_MDR_NO2 `0x0E`).
//! Covers WH-1000XM4/XM5/XM6, WF-1000XM4/XM5/XM6, LinkBuds, ULT WEAR, etc.

use crate::frame::DataType;
use crate::protocol::*;
use crate::v1::{upsert_gs, OutgoingPacket};

// Probe the connection mode on these XM4 builds even if SupportFunction omits it.
// The separate 2.1.0 live-control and NC extension checks stay version-specific.
pub(crate) fn xm4_le_audio(state: &DeviceState) -> bool {
    state.protocol == ProtocolVersion::V2
        && state.model_name.trim().eq_ignore_ascii_case("WF-1000XM4")
        && matches!(state.fw_version.trim(), "2.1.0" | "2.3.1")
}

pub(crate) fn can_use_le_audio(state: &DeviceState) -> bool {
    state.protocol == ProtocolVersion::V2 && (state.le_audio_supported || xm4_le_audio(state))
}

pub(crate) fn le_audio_query() -> OutgoingPacket {
    OutgoingPacket {
        data_type: DataType::DataMdr,
        payload: vec![
            t1::cmd::LEA_GET_PARAM,
            t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
        ],
    }
}

pub(crate) fn le_audio_status_query() -> OutgoingPacket {
    OutgoingPacket {
        data_type: DataType::DataMdr,
        payload: vec![
            t1::cmd::LEA_GET_STATUS,
            t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
        ],
    }
}

pub(crate) fn le_audio_capability_query() -> OutgoingPacket {
    OutgoingPacket {
        data_type: DataType::DataMdr,
        payload: vec![
            t1::cmd::LEA_GET_CAPABILITY,
            t1::lea::TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD,
        ],
    }
}

fn is_mac_ascii(bytes: &[u8]) -> bool {
    bytes.len() == 17
        && bytes.iter().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                *b == b':'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn parse_xm4_le_macs(payload: &[u8]) -> Option<(String, String)> {
    // Live WF-1000XM4 2.3.1 reply: 41 00 + classic(17) + left(17) + right(17) ASCII MACs.
    if payload.len() != 2 + 17 * 3
        || payload[0] != t1::cmd::LEA_RET_CAPABILITY
        || payload[1] != t1::lea::TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD
    {
        return None;
    }
    let classic = &payload[2..19];
    let left = &payload[19..36];
    let right = &payload[36..53];
    if !is_mac_ascii(classic) || !is_mac_ascii(left) || !is_mac_ascii(right) {
        return None;
    }
    Some((
        std::str::from_utf8(right).ok()?.to_ascii_uppercase(),
        std::str::from_utf8(left).ok()?.to_ascii_uppercase(),
    ))
}

pub mod t1 {
    pub mod cmd {
        pub const CONNECT_GET_PROTOCOL_INFO: u8 = 0x00;
        pub const CONNECT_RET_PROTOCOL_INFO: u8 = 0x01;
        pub const CONNECT_GET_CAPABILITY_INFO: u8 = 0x02;
        pub const CONNECT_RET_CAPABILITY_INFO: u8 = 0x03;
        pub const CONNECT_GET_DEVICE_INFO: u8 = 0x04;
        pub const CONNECT_RET_DEVICE_INFO: u8 = 0x05;
        pub const CONNECT_GET_SUPPORT_FUNCTION: u8 = 0x06;
        pub const CONNECT_RET_SUPPORT_FUNCTION: u8 = 0x07;

        pub const COMMON_GET_STATUS: u8 = 0x12;
        pub const COMMON_RET_STATUS: u8 = 0x13;
        pub const COMMON_NTFY_STATUS: u8 = 0x15;

        pub const POWER_GET_CAPABILITY: u8 = 0x20;
        pub const POWER_RET_CAPABILITY: u8 = 0x21;
        pub const POWER_GET_STATUS: u8 = 0x22;
        pub const POWER_RET_STATUS: u8 = 0x23;
        pub const POWER_SET_STATUS: u8 = 0x24;
        pub const POWER_NTFY_STATUS: u8 = 0x25;
        pub const POWER_GET_PARAM: u8 = 0x26;
        pub const POWER_RET_PARAM: u8 = 0x27;
        pub const POWER_SET_PARAM: u8 = 0x28;
        pub const POWER_NTFY_PARAM: u8 = 0x29;

        pub const LEA_GET_CAPABILITY: u8 = 0x40;
        pub const LEA_RET_CAPABILITY: u8 = 0x41;
        pub const LEA_GET_STATUS: u8 = 0x42;
        pub const LEA_RET_STATUS: u8 = 0x43;
        pub const LEA_NTFY_STATUS: u8 = 0x45;
        pub const LEA_GET_PARAM: u8 = 0x46;
        pub const LEA_RET_PARAM: u8 = 0x47;
        pub const LEA_SET_PARAM: u8 = 0x48;
        pub const LEA_NTFY_PARAM: u8 = 0x49;
        pub const LEA_SET_EXTENDED_PARAM: u8 = 0x4C;
        pub const LEA_NTFY_EXTENDED_PARAM: u8 = 0x4D;

        pub const EQEBB_GET_CAPABILITY: u8 = 0x50;
        pub const EQEBB_RET_CAPABILITY: u8 = 0x51;
        pub const EQEBB_GET_PARAM: u8 = 0x56;
        pub const EQEBB_RET_PARAM: u8 = 0x57;
        pub const EQEBB_SET_PARAM: u8 = 0x58;
        pub const EQEBB_NTFY_PARAM: u8 = 0x59;

        pub const NCASM_GET_CAPABILITY: u8 = 0x60;
        pub const NCASM_RET_CAPABILITY: u8 = 0x61;
        pub const NCASM_GET_STATUS: u8 = 0x62;
        pub const NCASM_RET_STATUS: u8 = 0x63;
        pub const NCASM_NTFY_STATUS: u8 = 0x65;
        pub const NCASM_GET_PARAM: u8 = 0x66;
        pub const NCASM_RET_PARAM: u8 = 0x67;
        pub const NCASM_SET_PARAM: u8 = 0x68;
        pub const NCASM_NTFY_PARAM: u8 = 0x69;

        pub const ALERT_SET_STATUS: u8 = 0x94;
        pub const ALERT_SET_PARAM: u8 = 0x98;
        pub const ALERT_NTFY_PARAM: u8 = 0x99;

        pub const PLAY_SET_STATUS: u8 = 0xA4;

        pub const GS_GET_CAPABILITY: u8 = 0xD0;
        pub const GS_RET_CAPABILITY: u8 = 0xD1;
        pub const GS_GET_PARAM: u8 = 0xD6;
        pub const GS_RET_PARAM: u8 = 0xD7;
        pub const GS_SET_PARAM: u8 = 0xD8;
        pub const GS_NTFY_PARAM: u8 = 0xD9;

        pub const AUDIO_GET_PARAM: u8 = 0xE6;
        pub const AUDIO_RET_PARAM: u8 = 0xE7;
        pub const AUDIO_SET_PARAM: u8 = 0xE8;
        pub const AUDIO_NTFY_PARAM: u8 = 0xE9;

        pub const SYSTEM_GET_CAPABILITY: u8 = 0xF0;
        pub const SYSTEM_RET_CAPABILITY: u8 = 0xF1;
        pub const SYSTEM_GET_PARAM: u8 = 0xF6;
        pub const SYSTEM_RET_PARAM: u8 = 0xF7;
        pub const SYSTEM_SET_PARAM: u8 = 0xF8;
        pub const SYSTEM_NTFY_PARAM: u8 = 0xF9;
        pub const SYSTEM_GET_EXT_PARAM: u8 = 0xFA;
        pub const SYSTEM_RET_EXT_PARAM: u8 = 0xFB;
        pub const SYSTEM_SET_EXT_PARAM: u8 = 0xFC;
        pub const SYSTEM_NTFY_EXT_PARAM: u8 = 0xFD;
    }

    pub mod func {
        pub const CODEC_INDICATOR: u8 = 0x12;
        pub const BATTERY_LEVEL_INDICATOR: u8 = 0x20;
        pub const LEFT_RIGHT_BATTERY_LEVEL_INDICATOR: u8 = 0x21;
        pub const CRADLE_BATTERY_LEVEL_INDICATOR: u8 = 0x22;
        pub const POWER_OFF: u8 = 0x23;
        pub const AUTO_POWER_OFF: u8 = 0x24;
        pub const AUTO_POWER_OFF_WITH_WEARING_DETECTION: u8 = 0x25;
        pub const BATTERY_LEVEL_WITH_THRESHOLD: u8 = 0x28;
        pub const LR_BATTERY_LEVEL_WITH_THRESHOLD: u8 = 0x29;
        pub const CRADLE_BATTERY_LEVEL_WITH_THRESHOLD: u8 = 0x2A;
        pub const BATTERY_SAFE_MODE: u8 = 0x2B;
        pub const CARING_CHARGE: u8 = 0x2C;

        pub const CLASSIC_ONLY_LE_CLASSIC_SETTING: u8 = 0x42;

        pub const PRESET_EQ: u8 = 0x50;
        pub const PRESET_EQ_NON_CUSTOMIZABLE: u8 = 0x52;
        pub const PRESET_EQ_AND_ERRORCODE: u8 = 0x57;

        pub const NC_ONOFF_ASM_LEVEL: u8 = 0x64;
        pub const NC_DUAL_SINGLE_ASM_LEVEL: u8 = 0x65;
        pub const ASM_LEVEL: u8 = 0x67;
        pub const MODE_NC_ASM_DUAL_AUTO_LEVEL: u8 = 0x68;
        pub const MODE_NC_ASM_DUAL_SINGLE_LEVEL: u8 = 0x6A;
        pub const MODE_NC_ASM_DUAL_LEVEL: u8 = 0x6B;
        pub const MODE_NC_NCSS_ASM_DUAL_LEVEL: u8 = 0x6C;
        pub const MODE_NC_ASM_DUAL_LEVEL_NA: u8 = 0x6D;

        pub const GENERAL_SETTING_1: u8 = 0xD1;
        pub const GENERAL_SETTING_2: u8 = 0xD2;
        pub const GENERAL_SETTING_3: u8 = 0xD3;
        pub const GENERAL_SETTING_4: u8 = 0xD4;

        pub const CONNECTION_MODE_CLASSIC_AUDIO_LE_AUDIO: u8 = 0xE7;
        pub const UPSCALING_AUTO_OFF: u8 = 0xE2;
        pub const UPSCALING_AUTO_OFF_WITH_REASON: u8 = 0xED;

        pub const PLAYBACK_CONTROL_BY_WEARING: u8 = 0xF1;
        pub const SMART_TALKING_MODE_TYPE1: u8 = 0xF2;
        pub const ASSIGNABLE_SETTING: u8 = 0xF3;
        pub const SMART_TALKING_MODE_TYPE2: u8 = 0xFC;
        pub const ASSIGNABLE_SETTING_WITH_LIMITATION: u8 = 0xFE;
    }

    pub mod power {
        pub const BATTERY: u8 = 0x00;
        pub const LEFT_RIGHT_BATTERY: u8 = 0x01;
        pub const CRADLE_BATTERY: u8 = 0x02;
        pub const POWER_OFF: u8 = 0x03;
        pub const AUTO_POWER_OFF: u8 = 0x04;
        pub const AUTO_POWER_OFF_WEARING_DETECTION: u8 = 0x05;
        pub const BATTERY_WITH_THRESHOLD: u8 = 0x08;
        pub const LR_BATTERY_WITH_THRESHOLD: u8 = 0x09;
        pub const CRADLE_BATTERY_WITH_THRESHOLD: u8 = 0x0A;
        pub const BATTERY_SAFE_MODE: u8 = 0x0B;
        pub const CARING_CHARGE: u8 = 0x0C;
    }

    pub mod ncasm {
        pub const NC_ON_OFF_AND_ASM_SEAMLESS: u8 = 0x13;
        pub const NC_MODE_SWITCH_AND_ASM_SEAMLESS: u8 = 0x14;
        pub const MODE_NC_ASM_AUTO_SEAMLESS: u8 = 0x15;
        pub const MODE_NC_ASM_DUAL_SINGLE_SEAMLESS: u8 = 0x16;
        pub const MODE_NC_ASM_DUAL_SEAMLESS: u8 = 0x17;
        pub const MODE_NC_NCSS_ASM_DUAL_SEAMLESS: u8 = 0x18;
        pub const MODE_NC_ASM_DUAL_SEAMLESS_NA: u8 = 0x19;
        pub const ASM_SEAMLESS: u8 = 0x22;
    }

    pub mod system {
        pub const PLAYBACK_CONTROL_BY_WEARING: u8 = 0x01;
        pub const SMART_TALKING_MODE_TYPE1: u8 = 0x02;
        pub const ASSIGNABLE_SETTINGS: u8 = 0x03;
        pub const SMART_TALKING_MODE_TYPE2: u8 = 0x0C;
        pub const ASSIGNABLE_SETTINGS_WITH_LIMITATION: u8 = 0x0E;
    }

    pub mod lea {
        pub const TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD: u8 = 0x00;
        pub const CLASSIC_ONLY_LE_CLASSIC_SETTING: u8 = 0x0C;
    }

    pub mod alert {
        pub const FIXED_MESSAGE: u8 = 0x00;
        pub const FLEXIBLE_MESSAGE: u8 = 0x06;
    }
}

pub mod t2 {
    pub mod cmd {
        pub const CONNECT_GET_SUPPORT_FUNCTION: u8 = 0x06;
        pub const CONNECT_RET_SUPPORT_FUNCTION: u8 = 0x07;

        pub const POWER_GET_CAPABILITY: u8 = 0x20;
        pub const POWER_RET_CAPABILITY: u8 = 0x21;
        pub const POWER_GET_STATUS: u8 = 0x22;
        pub const POWER_RET_STATUS: u8 = 0x23;
        pub const POWER_NTFY_STATUS: u8 = 0x25;
        pub const POWER_GET_PARAM: u8 = 0x26;
        pub const POWER_RET_PARAM: u8 = 0x27;
        pub const POWER_SET_PARAM: u8 = 0x28;
        pub const POWER_NTFY_PARAM: u8 = 0x29;

        pub const PERI_GET_STATUS: u8 = 0x32;
        pub const PERI_RET_STATUS: u8 = 0x33;
        pub const PERI_SET_STATUS: u8 = 0x34;
        pub const PERI_NTFY_STATUS: u8 = 0x35;
        pub const PERI_GET_PARAM: u8 = 0x36;
        pub const PERI_RET_PARAM: u8 = 0x37;
        pub const PERI_SET_PARAM: u8 = 0x38;
        pub const PERI_NTFY_PARAM: u8 = 0x39;
        pub const PERI_SET_EXTENDED_PARAM: u8 = 0x3C;
        pub const PERI_NTFY_EXTENDED_PARAM: u8 = 0x3D;

        pub const VOICE_GUIDANCE_GET_PARAM: u8 = 0x46;
        pub const VOICE_GUIDANCE_RET_PARAM: u8 = 0x47;
        pub const VOICE_GUIDANCE_SET_PARAM: u8 = 0x48;
    }

    pub mod func {
        pub const CARING_CHARGE_WITH_THRESHOLD: u8 = 0x22;
        pub const PAIRING_DEVICE_MANAGEMENT_CLASSIC_BT: u8 = 0x30;
        pub const SOURCE_SWITCH_CONTROL: u8 = 0x31;
        pub const PAIRING_DEVICE_MANAGEMENT_COD_CLASSIC: u8 = 0x32;
        pub const PAIRING_DEVICE_MANAGEMENT_COD_LE: u8 = 0x33;
        pub const MUSIC_HAND_OVER_SETTING: u8 = 0x34;
        pub const VG_MTK_NO_LANG: u8 = 0x40;
        pub const VG_MTK_LANG: u8 = 0x41;
        pub const VG_MTK_LANG_VOL: u8 = 0x42;
        pub const VG_LANG: u8 = 0x44;
        pub const VG_ON_OFF_ONLY: u8 = 0x45;
    }

    pub mod power {
        pub const CARING_CHARGE_WITH_THRESHOLD: u8 = 0x01;
    }

    pub mod peri {
        pub const PAIRING_CLASSIC_BT: u8 = 0x00;
        pub const SOURCE_SWITCH_CONTROL: u8 = 0x01;
        pub const PAIRING_WITH_COD: u8 = 0x02;
        pub const MUSIC_HAND_OVER_SETTING: u8 = 0x03;
    }
}

fn push_t1(out: &mut Vec<OutgoingPacket>, payload: Vec<u8>) {
    out.push(OutgoingPacket {
        data_type: DataType::DataMdr,
        payload,
    });
}

fn push_t2(out: &mut Vec<OutgoingPacket>, payload: Vec<u8>) {
    out.push(OutgoingPacket {
        data_type: DataType::DataMdrNo2,
        payload,
    });
}

pub fn build_t1_queries(support: &[bool; 256], state: &mut DeviceState) -> Vec<OutgoingPacket> {
    let mut out = Vec::new();
    push_t1(&mut out, vec![t1::cmd::CONNECT_GET_CAPABILITY_INFO, 0x00]);
    push_t1(&mut out, vec![t1::cmd::CONNECT_GET_DEVICE_INFO, 0x01]); // Model Name
    push_t1(&mut out, vec![t1::cmd::CONNECT_GET_DEVICE_INFO, 0x02]); // FW Version
    if support[t1::func::CODEC_INDICATOR as usize] {
        push_t1(&mut out, vec![t1::cmd::COMMON_GET_STATUS, 0x02]); // AUDIO_CODEC
    }
    state.le_audio_supported = support[t1::func::CLASSIC_ONLY_LE_CLASSIC_SETTING as usize];
    if state.le_audio_supported {
        state.le_audio_changeable = true;
        out.push(le_audio_query());
        out.push(le_audio_status_query());
    }

    // Battery queries (prefer threshold variants if advertised, else basic)
    if support[t1::func::BATTERY_LEVEL_WITH_THRESHOLD as usize] {
        push_t1(
            &mut out,
            vec![t1::cmd::POWER_GET_STATUS, t1::power::BATTERY_WITH_THRESHOLD],
        );
    } else if support[t1::func::BATTERY_LEVEL_INDICATOR as usize] {
        push_t1(&mut out, vec![t1::cmd::POWER_GET_STATUS, t1::power::BATTERY]);
    }
    if support[t1::func::LR_BATTERY_LEVEL_WITH_THRESHOLD as usize] {
        push_t1(
            &mut out,
            vec![
                t1::cmd::POWER_GET_STATUS,
                t1::power::LR_BATTERY_WITH_THRESHOLD,
            ],
        );
    } else if support[t1::func::LEFT_RIGHT_BATTERY_LEVEL_INDICATOR as usize] {
        push_t1(
            &mut out,
            vec![t1::cmd::POWER_GET_STATUS, t1::power::LEFT_RIGHT_BATTERY],
        );
    }
    if support[t1::func::CRADLE_BATTERY_LEVEL_WITH_THRESHOLD as usize] {
        push_t1(
            &mut out,
            vec![
                t1::cmd::POWER_GET_STATUS,
                t1::power::CRADLE_BATTERY_WITH_THRESHOLD,
            ],
        );
    } else if support[t1::func::CRADLE_BATTERY_LEVEL_INDICATOR as usize] {
        push_t1(
            &mut out,
            vec![t1::cmd::POWER_GET_STATUS, t1::power::CRADLE_BATTERY],
        );
    }

    // Battery Care (Table 1)
    if support[t1::func::CARING_CHARGE as usize] {
        state.battery_care.supported = true;
        state.battery_care.kind = Some(BatteryCareKind::CaringChargeV2T1);
        push_t1(
            &mut out,
            vec![t1::cmd::POWER_GET_PARAM, t1::power::CARING_CHARGE],
        );
    } else if support[t1::func::BATTERY_SAFE_MODE as usize] {
        state.battery_care.supported = true;
        state.battery_care.kind = Some(BatteryCareKind::BatterySafeModeV2T1);
        push_t1(
            &mut out,
            vec![t1::cmd::POWER_GET_PARAM, t1::power::BATTERY_SAFE_MODE],
        );
    }

    state.power_off_supported = support[t1::func::POWER_OFF as usize];

    // Auto Power Off
    if support[t1::func::AUTO_POWER_OFF_WITH_WEARING_DETECTION as usize] {
        state.auto_power_off.supported = true;
        state.auto_power_off.with_wearing_detection = true;
        push_t1(
            &mut out,
            vec![
                t1::cmd::POWER_GET_CAPABILITY,
                t1::power::AUTO_POWER_OFF_WEARING_DETECTION,
            ],
        );
        push_t1(
            &mut out,
            vec![
                t1::cmd::POWER_GET_PARAM,
                t1::power::AUTO_POWER_OFF_WEARING_DETECTION,
            ],
        );
    } else if support[t1::func::AUTO_POWER_OFF as usize] {
        state.auto_power_off.supported = true;
        state.auto_power_off.with_wearing_detection = false;
        push_t1(
            &mut out,
            vec![t1::cmd::POWER_GET_CAPABILITY, t1::power::AUTO_POWER_OFF],
        );
        push_t1(
            &mut out,
            vec![t1::cmd::POWER_GET_PARAM, t1::power::AUTO_POWER_OFF],
        );
    }

    // NC / ASM variant selection
    let ncasm_inquired = if support[t1::func::MODE_NC_ASM_DUAL_LEVEL_NA as usize] {
        state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamlessNa;
        state.nc_asm.supports_auto_ambient = true;
        Some(t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA)
    } else if support[t1::func::MODE_NC_ASM_DUAL_LEVEL as usize] {
        state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamless;
        Some(t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS)
    } else if support[t1::func::MODE_NC_NCSS_ASM_DUAL_LEVEL as usize] {
        state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamless;
        Some(t1::ncasm::MODE_NC_NCSS_ASM_DUAL_SEAMLESS)
    } else if support[t1::func::MODE_NC_ASM_DUAL_SINGLE_LEVEL as usize] {
        state.nc_asm.wire_variant =
            NcAsmWireVariant::V2ModeNcSwitchSeamless(t1::ncasm::MODE_NC_ASM_DUAL_SINGLE_SEAMLESS);
        Some(t1::ncasm::MODE_NC_ASM_DUAL_SINGLE_SEAMLESS)
    } else if support[t1::func::MODE_NC_ASM_DUAL_AUTO_LEVEL as usize] {
        state.nc_asm.wire_variant =
            NcAsmWireVariant::V2ModeNcSwitchSeamless(t1::ncasm::MODE_NC_ASM_AUTO_SEAMLESS);
        Some(t1::ncasm::MODE_NC_ASM_AUTO_SEAMLESS)
    } else if support[t1::func::NC_DUAL_SINGLE_ASM_LEVEL as usize] {
        state.nc_asm.wire_variant =
            NcAsmWireVariant::V2NcOnOffSeamless(t1::ncasm::NC_MODE_SWITCH_AND_ASM_SEAMLESS);
        Some(t1::ncasm::NC_MODE_SWITCH_AND_ASM_SEAMLESS)
    } else if support[t1::func::NC_ONOFF_ASM_LEVEL as usize] {
        state.nc_asm.wire_variant =
            NcAsmWireVariant::V2NcOnOffSeamless(t1::ncasm::NC_ON_OFF_AND_ASM_SEAMLESS);
        Some(t1::ncasm::NC_ON_OFF_AND_ASM_SEAMLESS)
    } else if support[t1::func::ASM_LEVEL as usize] {
        state.nc_asm.wire_variant = NcAsmWireVariant::V2AsmSeamlessOnly;
        Some(t1::ncasm::ASM_SEAMLESS)
    } else {
        None
    };

    if let Some(inq) = ncasm_inquired {
        state.nc_asm.supported = true;
        push_t1(&mut out, vec![t1::cmd::NCASM_GET_CAPABILITY, inq]);
        push_t1(&mut out, vec![t1::cmd::NCASM_GET_STATUS, inq]);
        push_t1(&mut out, vec![t1::cmd::NCASM_GET_PARAM, inq]);
    }

    // Equalizer (EQ)
    let eq_inq = if support[t1::func::PRESET_EQ_AND_ERRORCODE as usize] {
        Some(0x04) // PRESET_EQ_AND_ERRORCODE (WF-1000XM6)
    } else if support[t1::func::PRESET_EQ as usize] {
        Some(0x00) // PRESET_EQ
    } else if support[t1::func::PRESET_EQ_NON_CUSTOMIZABLE as usize] {
        Some(0x02) // PRESET_EQ_NONCUSTOMIZABLE
    } else {
        None
    };
    if let Some(inq) = eq_inq {
        state.equalizer.supported = true;
        state.equalizer.inquired_type = inq;
        push_t1(&mut out, vec![t1::cmd::EQEBB_GET_CAPABILITY, inq, 0x00]);
        push_t1(&mut out, vec![t1::cmd::EQEBB_GET_PARAM, inq]);
    }

    // DSEE Extreme (Upscaling)
    if support[t1::func::CONNECTION_MODE_CLASSIC_AUDIO_LE_AUDIO as usize]
        && state.model_name.eq_ignore_ascii_case("WF-1000XM6")
    {
        push_t1(&mut out, vec![t1::cmd::AUDIO_GET_PARAM, 0x05]);
    }
    if support[t1::func::UPSCALING_AUTO_OFF as usize]
        || support[t1::func::UPSCALING_AUTO_OFF_WITH_REASON as usize]
    {
        state.dsee_supported = true;
        push_t1(&mut out, vec![t1::cmd::AUDIO_GET_PARAM, 0x01]);
    }

    // System: Wearing pause
    if support[t1::func::PLAYBACK_CONTROL_BY_WEARING as usize] {
        state.wearing_pause_supported = true;
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_PARAM,
                t1::system::PLAYBACK_CONTROL_BY_WEARING,
            ],
        );
    }

    // System: Speak-to-Chat
    if support[t1::func::SMART_TALKING_MODE_TYPE2 as usize] {
        state.speak_to_chat.supported = true;
        state.speak_to_chat.is_type2 = true;
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_PARAM,
                t1::system::SMART_TALKING_MODE_TYPE2,
            ],
        );
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_EXT_PARAM,
                t1::system::SMART_TALKING_MODE_TYPE2,
            ],
        );
    } else if support[t1::func::SMART_TALKING_MODE_TYPE1 as usize] {
        state.speak_to_chat.supported = true;
        state.speak_to_chat.is_type2 = false;
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_PARAM,
                t1::system::SMART_TALKING_MODE_TYPE1,
            ],
        );
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_EXT_PARAM,
                t1::system::SMART_TALKING_MODE_TYPE1,
            ],
        );
    }

    // System: Touch Sensor / Assignable Settings
    if support[t1::func::ASSIGNABLE_SETTING_WITH_LIMITATION as usize] {
        state.touch_sensor.supported = true;
        state.touch_sensor.with_limitation = true;
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_PARAM,
                t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION,
            ],
        );
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_CAPABILITY,
                t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION,
            ],
        );
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_EXT_PARAM,
                t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION,
            ],
        );
    } else if support[t1::func::ASSIGNABLE_SETTING as usize] {
        state.touch_sensor.supported = true;
        state.touch_sensor.with_limitation = false;
        push_t1(
            &mut out,
            vec![t1::cmd::SYSTEM_GET_PARAM, t1::system::ASSIGNABLE_SETTINGS],
        );
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_CAPABILITY,
                t1::system::ASSIGNABLE_SETTINGS,
            ],
        );
        push_t1(
            &mut out,
            vec![
                t1::cmd::SYSTEM_GET_EXT_PARAM,
                t1::system::ASSIGNABLE_SETTINGS,
            ],
        );
    }

    // General Settings 1..4 (GsInquiredType = 0xD1..=0xD4; often holds Multipoint 2-device toggle & tap settings!)
    for &gs_type in &[
        t1::func::GENERAL_SETTING_1,
        t1::func::GENERAL_SETTING_2,
        t1::func::GENERAL_SETTING_3,
        t1::func::GENERAL_SETTING_4,
    ] {
        if support[gs_type as usize] {
            push_t1(&mut out, vec![t1::cmd::GS_GET_CAPABILITY, gs_type]);
            push_t1(&mut out, vec![t1::cmd::GS_GET_PARAM, gs_type]);
        }
    }

    out
}

pub fn build_t2_queries(support: &[bool; 256], state: &mut DeviceState) -> Vec<OutgoingPacket> {
    let mut out = Vec::new();

    // Battery Care With Threshold (Table 2 - modern Sony devices such as WF-1000XM5/XM6!)
    if support[t2::func::CARING_CHARGE_WITH_THRESHOLD as usize] {
        state.battery_care.supported = true;
        state.battery_care.kind = Some(BatteryCareKind::CaringChargeWithThresholdV2T2 {
            threshold_pct: 80,
        });
        push_t2(
            &mut out,
            vec![
                t2::cmd::POWER_GET_CAPABILITY,
                t2::power::CARING_CHARGE_WITH_THRESHOLD,
            ],
        );
        push_t2(
            &mut out,
            vec![
                t2::cmd::POWER_GET_PARAM,
                t2::power::CARING_CHARGE_WITH_THRESHOLD,
            ],
        );
    }

    // Multipoint / Paired Device Management (Table 2)
    let has_cod = support[t2::func::PAIRING_DEVICE_MANAGEMENT_COD_CLASSIC as usize]
        || support[t2::func::PAIRING_DEVICE_MANAGEMENT_COD_LE as usize];
    if has_cod {
        state.multipoint.supported = true;
        state.multipoint.with_cod = true;
        push_t2(&mut out, vec![t2::cmd::PERI_GET_STATUS, t2::peri::PAIRING_WITH_COD]);
        push_t2(&mut out, vec![t2::cmd::PERI_GET_PARAM, t2::peri::PAIRING_WITH_COD]);
    } else if support[t2::func::PAIRING_DEVICE_MANAGEMENT_CLASSIC_BT as usize] {
        state.multipoint.supported = true;
        state.multipoint.with_cod = false;
        push_t2(
            &mut out,
            vec![t2::cmd::PERI_GET_STATUS, t2::peri::PAIRING_CLASSIC_BT],
        );
        push_t2(
            &mut out,
            vec![t2::cmd::PERI_GET_PARAM, t2::peri::PAIRING_CLASSIC_BT],
        );
    }

    if support[t2::func::SOURCE_SWITCH_CONTROL as usize] {
        state.multipoint.source_switch_supported = true;
        push_t2(
            &mut out,
            vec![t2::cmd::PERI_GET_PARAM, t2::peri::SOURCE_SWITCH_CONTROL],
        );
    }
    if support[t2::func::MUSIC_HAND_OVER_SETTING as usize] {
        state.multipoint.music_hand_over_supported = true;
        push_t2(
            &mut out,
            vec![t2::cmd::PERI_GET_PARAM, t2::peri::MUSIC_HAND_OVER_SETTING],
        );
    }

    // Voice Guidance (Table 2)
    let vg_inq = if support[t2::func::VG_MTK_LANG_VOL as usize]
        || support[t2::func::VG_MTK_LANG as usize]
    {
        Some(0x01) // MTK_TRANSFER_WO_DISCONNECTION_SUPPORT_LANGUAGE_SWITCH
    } else if support[t2::func::VG_MTK_NO_LANG as usize] {
        Some(0x00)
    } else if support[t2::func::VG_LANG as usize] {
        Some(0x02)
    } else if support[t2::func::VG_ON_OFF_ONLY as usize] {
        Some(0x03)
    } else {
        None
    };
    if let Some(inq) = vg_inq {
        state.voice_guidance.supported = true;
        state.voice_guidance.inquired_type = inq;
        push_t2(&mut out, vec![t2::cmd::VOICE_GUIDANCE_GET_PARAM, inq]);
    }

    out
}

pub fn handle_v2_t1_payload(
    payload: &[u8],
    state: &mut DeviceState,
    support_t1: &mut [bool; 256],
) -> Vec<OutgoingPacket> {
    if payload.is_empty() {
        return Vec::new();
    }
    match payload[0] {
        t1::cmd::CONNECT_RET_SUPPORT_FUNCTION => {
            support_t1.fill(false);
            // V2T1 ConnectRetSupportFunction: [0x07, fixed=0x00, count, (func, prio)*count]
            if payload.len() >= 3 {
                let count = payload[2] as usize;
                let mut off = 3;
                for _ in 0..count {
                    if off + 1 >= payload.len() {
                        break;
                    }
                    support_t1[payload[off] as usize] = true;
                    off += 2;
                }
            }
            return build_t1_queries(support_t1, state);
        }
        t1::cmd::CONNECT_RET_DEVICE_INFO => {
            let previous_xm4 = xm4_le_audio(state).then(|| state.fw_version.clone());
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
            if xm4_le_audio(state) && !state.le_audio_supported
                && previous_xm4.as_deref() != Some(state.fw_version.as_str())
            {
                state.le_audio = None;
                state.le_audio_changeable = state.fw_version.trim() == "2.1.0";
                return vec![le_audio_query(), le_audio_status_query(), le_audio_capability_query()];
            }
            if !can_use_le_audio(state) {
                state.le_audio = None;
                state.le_audio_changeable = true;
            }
        }
        t1::cmd::LEA_RET_CAPABILITY if xm4_le_audio(state) => {
            if let Some(macs) = parse_xm4_le_macs(payload) {
                log::info!("XM4 LE MACs R={} L={}", macs.0, macs.1);
                state.xm4_le_macs = Some(macs);
            }
        }
        t1::cmd::LEA_RET_STATUS | t1::cmd::LEA_NTFY_STATUS
            if can_use_le_audio(state)
                && matches!(
                    payload,
                    [_, t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING, 0 | 1]
                ) =>
        {
            state.le_audio_changeable = payload[2] == 0;
            if xm4_le_audio(state) {
                log::info!("XM4 {} LE mode changeable={}", state.fw_version, state.le_audio_changeable);
            }
        }
        t1::cmd::LEA_RET_PARAM
            if can_use_le_audio(state)
                && matches!(
                    payload,
                    [_, t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING, 0 | 1]
                ) =>
        {
            state.le_audio = Some(payload[2] == 0);
            if xm4_le_audio(state) {
                log::info!("XM4 {} LE mode readback={}", state.fw_version, payload[2] == 0);
            }
        }
        t1::cmd::LEA_NTFY_PARAM
            if can_use_le_audio(state)
                && state.le_audio_pending.is_none()
                && matches!(
                    payload,
                    [_, t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING, 0 | 1]
                ) =>
        {
            state.le_audio = Some(payload[2] == 0);
        }
        t1::cmd::COMMON_RET_STATUS | t1::cmd::COMMON_NTFY_STATUS => {
            if payload.len() >= 3 && payload[1] == 0x02 {
                state.audio_codec = audio_codec_label(payload[2]).to_string();
            }
        }
        t1::cmd::POWER_RET_STATUS | t1::cmd::POWER_NTFY_STATUS => {
            if payload.len() >= 4 {
                match payload[1] {
                    t1::power::BATTERY => {
                        state.battery.single = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: None,
                        });
                    }
                    t1::power::BATTERY_WITH_THRESHOLD if payload.len() >= 5 => {
                        state.battery.single = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: Some(payload[4]),
                        });
                    }
                    t1::power::LEFT_RIGHT_BATTERY if payload.len() >= 6 => {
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
                    t1::power::LR_BATTERY_WITH_THRESHOLD if payload.len() >= 8 => {
                        state.battery.left = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: Some(payload[6]),
                        });
                        state.battery.right = Some(BatteryReading {
                            level: payload[4],
                            charging: payload[5] != 0,
                            threshold: Some(payload[7]),
                        });
                    }
                    t1::power::CRADLE_BATTERY => {
                        state.battery.case = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: None,
                        });
                    }
                    t1::power::CRADLE_BATTERY_WITH_THRESHOLD if payload.len() >= 5 => {
                        state.battery.case = Some(BatteryReading {
                            level: payload[2],
                            charging: payload[3] != 0,
                            threshold: Some(payload[4]),
                        });
                    }
                    _ => {}
                }
            }
        }
        t1::cmd::POWER_RET_CAPABILITY => {
            if payload.len() >= 3
                && (payload[1] == t1::power::AUTO_POWER_OFF
                    || payload[1] == t1::power::AUTO_POWER_OFF_WEARING_DETECTION)
            {
                let count = payload[2] as usize;
                state.auto_power_off.candidates = payload
                    .iter()
                    .skip(3)
                    .take(count)
                    .map(|&b| AutoPowerOffOption::from_u8(b))
                    .collect();
            }
        }
        t1::cmd::POWER_RET_PARAM | t1::cmd::POWER_NTFY_PARAM => {
            if payload.len() >= 3 {
                match payload[1] {
                    t1::power::CARING_CHARGE => {
                        state.battery_care.supported = true;
                        state.battery_care.kind = Some(BatteryCareKind::CaringChargeV2T1);
                        // OnOffSettingValue: ON=0x00, OFF=0x01
                        state.battery_care.enabled = payload[2] == 0x00;
                    }
                    t1::power::BATTERY_SAFE_MODE => {
                        // Do not overwrite Table 2 CaringChargeWithThreshold (the primary 80% Battery Care setting).
                        if !matches!(
                            state.battery_care.kind,
                            Some(BatteryCareKind::CaringChargeWithThresholdV2T2 { .. })
                        ) {
                            state.battery_care.supported = true;
                            state.battery_care.kind = Some(BatteryCareKind::BatterySafeModeV2T1);
                            state.battery_care.enabled = payload[2] == 0x00;
                        }
                        if payload.len() >= 4 {
                            state.battery_care.effect_active = Some(payload[3] == 0x00);
                        }
                    }
                    t1::power::AUTO_POWER_OFF | t1::power::AUTO_POWER_OFF_WEARING_DETECTION
                        if payload.len() >= 4 =>
                    {
                        state.auto_power_off.supported = true;
                        state.auto_power_off.with_wearing_detection =
                            payload[1] == t1::power::AUTO_POWER_OFF_WEARING_DETECTION;
                        state.auto_power_off.current = AutoPowerOffOption::from_u8(payload[2]);
                        state.auto_power_off.last_selected =
                            AutoPowerOffOption::from_u8(payload[3]);
                    }
                    _ => {}
                }
            }
        }
        t1::cmd::EQEBB_RET_CAPABILITY => {
            if payload.len() >= 5 {
                let inq = payload[1];
                state.equalizer.supported = true;
                state.equalizer.inquired_type = inq;
                state.equalizer.band_count = payload[2];
                state.equalizer.step_count = payload[3];
                let count = payload[4] as usize;
                let mut off = 5usize;
                let mut presets = Vec::with_capacity(count);
                for _ in 0..count {
                    if off >= payload.len() {
                        break;
                    }
                    let id = payload[off];
                    off += 1;
                    let name = read_prefixed_string(payload, &mut off)
                        .unwrap_or_else(|| eq_preset_label(id).to_string());
                    presets.push(EqPresetOption { id, name });
                }
                if !presets.is_empty() {
                    state.equalizer.presets = presets;
                }
            }
        }
        t1::cmd::EQEBB_RET_PARAM | t1::cmd::EQEBB_NTFY_PARAM => {
            if payload.len() >= 4 {
                let inq = payload[1];
                state.equalizer.supported = true;
                state.equalizer.inquired_type = inq;
                state.equalizer.preset_id = payload[2];
                let band_count = payload[3] as usize;
                let half = state.equalizer.half_step();
                if band_count > 0 && payload.len() >= 4 + band_count {
                    state.equalizer.bands = payload[4..4 + band_count]
                        .iter()
                        .map(|&v| (v as i16 - half as i16).clamp(-12, 12) as i8)
                        .collect();
                }
            }
        }
        t1::cmd::AUDIO_RET_PARAM | t1::cmd::AUDIO_NTFY_PARAM => {
            if let [_, 0x05, value, ..] = payload {
                if support_t1[t1::func::CONNECTION_MODE_CLASSIC_AUDIO_LE_AUDIO as usize]
                    && state.model_name.eq_ignore_ascii_case("WF-1000XM6")
                {
                    state.connection_priority = match value {
                        0 => Some(ConnectionPriority::Sound),
                        1 => Some(ConnectionPriority::Reliability),
                        2 => Some(ConnectionPriority::LowLatency),
                        _ => None,
                    };
                }
            }
            if payload.len() >= 3 && payload[1] == 0x01 {
                state.dsee_supported = true;
                state.dsee_enabled = payload[2] == 0x01; // 0x00=OFF, 0x01=AUTO
            }
        }
        t1::cmd::NCASM_RET_CAPABILITY => {
            if payload.len() >= 6 && (10..=40).contains(&payload[5]) {
                state.nc_asm.max_ambient_level = payload[5];
            }
        }
        t1::cmd::NCASM_RET_STATUS | t1::cmd::NCASM_NTFY_STATUS => {
            // [0x63/0x65, inq, status (0x00=enabled, 0x01=disabled)]
        }
        t1::cmd::NCASM_RET_PARAM | t1::cmd::NCASM_NTFY_PARAM => {
            if payload.len() >= 7 {
                let inq = payload[1];
                let total_effect_on = payload[3] == 0x01; // NcAsmOnOffValue: OFF=0, ON=1
                match inq {
                    t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS
                    | t1::ncasm::MODE_NC_NCSS_ASM_DUAL_SEAMLESS => {
                        state.nc_asm.supported = true;
                        state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamless;
                        state.nc_asm.mode = if !total_effect_on {
                            NcAsmMode::Off
                        } else if payload[4] == 0x00 {
                            NcAsmMode::NoiseCancelling
                        } else {
                            NcAsmMode::AmbientSound
                        };
                        state.nc_asm.focus_on_voice = payload[5] == 0x01;
                        state.nc_asm.ambient_level = payload[6].min(state.nc_asm.max_ambient_level);
                    }
                    t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA if payload.len() >= 9 => {
                        state.nc_asm.supported = true;
                        state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamlessNa;
                        state.nc_asm.supports_auto_ambient = true;
                        state.nc_asm.mode = if !total_effect_on {
                            NcAsmMode::Off
                        } else if payload[4] == 0x00 {
                            NcAsmMode::NoiseCancelling
                        } else {
                            NcAsmMode::AmbientSound
                        };
                        state.nc_asm.focus_on_voice = payload[5] == 0x01;
                        state.nc_asm.ambient_level = payload[6].min(state.nc_asm.max_ambient_level);
                        state.nc_asm.auto_ambient = payload[7] == 0x01;
                        state.nc_asm.auto_ambient_sensitivity =
                            AutoAmbientSensitivity::from_v2_u8(payload[8]);
                    }
                    t1::ncasm::MODE_NC_ASM_AUTO_SEAMLESS
                    | t1::ncasm::MODE_NC_ASM_DUAL_SINGLE_SEAMLESS
                        if payload.len() >= 8 =>
                    {
                        state.nc_asm.supported = true;
                        state.nc_asm.wire_variant = NcAsmWireVariant::V2ModeNcSwitchSeamless(inq);
                        state.nc_asm.mode = if !total_effect_on {
                            NcAsmMode::Off
                        } else if payload[4] == 0x00 {
                            NcAsmMode::NoiseCancelling
                        } else {
                            NcAsmMode::AmbientSound
                        };
                        state.nc_asm.focus_on_voice = payload[6] == 0x01;
                        state.nc_asm.ambient_level = payload[7].min(state.nc_asm.max_ambient_level);
                    }
                    t1::ncasm::NC_ON_OFF_AND_ASM_SEAMLESS
                    | t1::ncasm::NC_MODE_SWITCH_AND_ASM_SEAMLESS => {
                        state.nc_asm.supported = true;
                        state.nc_asm.wire_variant = NcAsmWireVariant::V2NcOnOffSeamless(inq);
                        state.nc_asm.mode = if !total_effect_on {
                            NcAsmMode::Off
                        } else if payload[4] != 0x00 {
                            NcAsmMode::NoiseCancelling
                        } else {
                            NcAsmMode::AmbientSound
                        };
                        state.nc_asm.focus_on_voice = payload[5] == 0x01;
                        state.nc_asm.ambient_level = payload[6].min(state.nc_asm.max_ambient_level);
                    }
                    t1::ncasm::ASM_SEAMLESS => {
                        state.nc_asm.supported = true;
                        state.nc_asm.wire_variant = NcAsmWireVariant::V2AsmSeamlessOnly;
                        state.nc_asm.mode = if total_effect_on {
                            NcAsmMode::AmbientSound
                        } else {
                            NcAsmMode::Off
                        };
                        state.nc_asm.focus_on_voice = payload[4] == 0x01;
                        state.nc_asm.ambient_level = payload[5].min(state.nc_asm.max_ambient_level);
                    }
                    _ => {}
                }
            }
        }
        t1::cmd::SYSTEM_RET_CAPABILITY => {
            if payload.len() >= 3
                && matches!(
                    payload[1],
                    t1::system::ASSIGNABLE_SETTINGS
                        | t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION
                )
            {
                let with_lim = payload[1] == t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION;
                if let Some((action, opts)) = parse_assignable_ambient_cycle_cap(payload, with_lim)
                {
                    state.touch_sensor.ambient_cycle_supported = true;
                    state.touch_sensor.ambient_cycle_action = action;
                    state.touch_sensor.ambient_cycle_options = opts;
                }
            }
        }
        t1::cmd::SYSTEM_RET_PARAM | t1::cmd::SYSTEM_NTFY_PARAM => {
            if payload.len() >= 3 {
                match payload[1] {
                    t1::system::PLAYBACK_CONTROL_BY_WEARING => {
                        state.wearing_pause_supported = true;
                        state.wearing_pause_enabled = payload[2] == 0x00;
                    }
                    t1::system::SMART_TALKING_MODE_TYPE1 | t1::system::SMART_TALKING_MODE_TYPE2 => {
                        state.speak_to_chat.supported = true;
                        state.speak_to_chat.is_type2 =
                            payload[1] == t1::system::SMART_TALKING_MODE_TYPE2;
                        state.speak_to_chat.enabled = payload[2] == 0x00;
                    }
                    t1::system::ASSIGNABLE_SETTINGS
                    | t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION
                        if payload.len() >= 4 =>
                    {
                        let count = payload[2] as usize;
                        if payload.len() != 3 + count {
                            return Vec::new();
                        }
                        state.touch_sensor.supported = true;
                        state.touch_sensor.with_limitation =
                            payload[1] == t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION;
                        state.touch_sensor.presets = payload
                            .iter()
                            .skip(3)
                            .take(count)
                            .map(|&b| TouchPreset::from_u8(b))
                            .collect();
                    }
                    _ => {}
                }
            }
        }
        t1::cmd::SYSTEM_RET_EXT_PARAM | t1::cmd::SYSTEM_NTFY_EXT_PARAM => {
            if payload.len() >= 4 {
                match payload[1] {
                    t1::system::SMART_TALKING_MODE_TYPE1 if payload.len() >= 5 => {
                        state.speak_to_chat.sensitivity =
                            SpeakToChatSensitivity::from_u8(payload[2]);
                        state.speak_to_chat.voice_focus = payload[3] == 0x00;
                        state.speak_to_chat.timeout = SpeakToChatTimeout::from_u8(payload[4]);
                    }
                    t1::system::SMART_TALKING_MODE_TYPE2 => {
                        state.speak_to_chat.sensitivity =
                            SpeakToChatSensitivity::from_u8(payload[2]);
                        state.speak_to_chat.timeout = SpeakToChatTimeout::from_u8(payload[3]);
                    }
                    t1::system::ASSIGNABLE_SETTINGS
                    | t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION => {
                        if let Some((action, mode)) = parse_assignable_ambient_cycle_param(payload)
                        {
                            state.touch_sensor.ambient_cycle_supported = true;
                            state.touch_sensor.ambient_cycle_action = action;
                            state.touch_sensor.ambient_cycle = Some(mode);
                        }
                    }
                    _ => {}
                }
            }
        }
        t1::cmd::GS_RET_CAPABILITY => {
            if payload.len() >= 5 {
                let slot = gs_inquired_to_slot(payload[1]);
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
        t1::cmd::GS_RET_PARAM | t1::cmd::GS_NTFY_PARAM => {
            if payload.len() >= 4 {
                let slot = gs_inquired_to_slot(payload[1]);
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
        t2::cmd::VOICE_GUIDANCE_RET_PARAM => {
            if payload.len() >= 3 {
                state.voice_guidance.supported = true;
                state.voice_guidance.inquired_type = payload[1];
                state.voice_guidance.enabled = payload[2] == 0x00; // ON=0x00, OFF=0x01
            }
        }
        _ => {}
    }
    Vec::new()
}

pub fn handle_v2_t2_payload(
    payload: &[u8],
    state: &mut DeviceState,
    support_t2: &mut [bool; 256],
) -> Vec<OutgoingPacket> {
    if payload.is_empty() {
        return Vec::new();
    }
    match payload[0] {
        t2::cmd::CONNECT_RET_SUPPORT_FUNCTION => {
            if payload.len() < 3 || payload.len() < 3 + 2 * payload[2] as usize {
                return Vec::new();
            }
            state.multipoint.capabilities_received = true;
            support_t2.fill(false);
            if payload.len() >= 3 {
                let count = payload[2] as usize;
                let mut off = 3;
                for _ in 0..count {
                    if off + 1 >= payload.len() {
                        break;
                    }
                    support_t2[payload[off] as usize] = true;
                    off += 2;
                }
            }
            return build_t2_queries(support_t2, state);
        }
        t2::cmd::POWER_RET_CAPABILITY => {
            if payload.len() >= 3 && payload[1] == t2::power::CARING_CHARGE_WITH_THRESHOLD {
                let threshold = payload[2];
                state.battery_care.supported = true;
                state.battery_care.threshold_pct = Some(threshold);
                state.battery_care.kind = Some(BatteryCareKind::CaringChargeWithThresholdV2T2 {
                    threshold_pct: threshold,
                });
            }
        }
        t2::cmd::POWER_RET_PARAM | t2::cmd::POWER_NTFY_PARAM => {
            if payload.len() >= 3 && payload[1] == t2::power::CARING_CHARGE_WITH_THRESHOLD {
                state.battery_care.supported = true;
                state.battery_care.enabled = payload[2] == 0x00;
                if state.battery_care.kind.is_none() {
                    state.battery_care.kind =
                        Some(BatteryCareKind::CaringChargeWithThresholdV2T2 {
                            threshold_pct: state.battery_care.threshold_pct.unwrap_or(80),
                        });
                }
            }
        }
        t2::cmd::PERI_RET_STATUS | t2::cmd::PERI_NTFY_STATUS => {
            if payload.len() >= 4
                && (payload[1] == t2::peri::PAIRING_CLASSIC_BT
                    || payload[1] == t2::peri::PAIRING_WITH_COD)
            {
                // btMode: 0=NORMAL, 1=INQUIRY_SCAN_MODE; enableDisable: 0=ENABLE, 1=DISABLE
                state.multipoint.pairing_mode = payload[2] == 0x01 && payload[3] == 0x00;
            }
        }
        t2::cmd::PERI_RET_PARAM | t2::cmd::PERI_NTFY_PARAM => {
            if payload.len() >= 3 {
                match payload[1] {
                    t2::peri::PAIRING_CLASSIC_BT | t2::peri::PAIRING_WITH_COD => {
                        let with_cod = payload[1] == t2::peri::PAIRING_WITH_COD;
                        state.multipoint.supported = true;
                        state.multipoint.with_cod = with_cod;
                        parse_paired_devices(payload, with_cod, &mut state.multipoint);
                    }
                    t2::peri::SOURCE_SWITCH_CONTROL => {
                        state.multipoint.source_switch_supported = true;
                        let accepted = payload[2] <= 1
                            && (payload[0] != t2::cmd::PERI_NTFY_PARAM
                                || payload.get(3).copied().unwrap_or(0) == 0);
                        if accepted {
                            state.multipoint.source_switch_enabled = payload[2] != 0;
                            state.multipoint.source_switch_received = true;
                        }
                        if payload[0] == t2::cmd::PERI_NTFY_PARAM
                            && payload.len() >= 4
                            && payload[3] != 0x00
                            && !state.multipoint.last_switch_error
                        {
                            state.multipoint.last_switch_error = true;
                            state.multipoint.last_switch_notice = Some(match payload[3] {
                                0x02 => crate::i18n::tr(
                                    "통화 중에는 재생 기기 설정을 변경할 수 없습니다.",
                                    "Cannot change playback device settings during a call.",
                                )
                                .to_string(),
                                0x04 => crate::i18n::tr(
                                    "음성 비서 동작 중에는 변경할 수 없습니다.",
                                    "Cannot change while the voice assistant is active.",
                                )
                                .to_string(),
                                code => {
                                    if crate::i18n::is_ko() {
                                        format!("재생 전환 제어 응답 오류 (0x{code:02X})")
                                    } else {
                                        format!("Playback switch control error (0x{code:02X})")
                                    }
                                }
                            });
                        }
                    }
                    t2::peri::MUSIC_HAND_OVER_SETTING => {
                        state.multipoint.music_hand_over_supported = true;
                        // Sony MessageMdrV2OnOffSettingValue: 0x00 = ON (auto handover enabled), 0x01 = OFF (blocked)
                        if payload[2] <= 1
                            && (payload[0] != t2::cmd::PERI_NTFY_PARAM
                                || payload.get(3).copied().unwrap_or(0) == 0)
                        {
                            state.multipoint.music_hand_over_enabled = payload[2] == 0x00;
                            state.multipoint.music_hand_over_received = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        t2::cmd::PERI_NTFY_EXTENDED_PARAM => {
            if let [_, inq @ (t2::peri::PAIRING_CLASSIC_BT | t2::peri::PAIRING_WITH_COD), 0x20..=0x23, ..] = payload {
                let mut followups = Vec::new();
                push_t2(&mut followups, vec![t2::cmd::PERI_GET_PARAM, *inq]);
                return followups;
            }
            if payload.len() >= 20 && payload[1] == t2::peri::SOURCE_SWITCH_CONTROL {
                let result = payload[2];
                let target_mac = String::from_utf8_lossy(&payload[3..20]).into_owned();
                let target_name = state
                    .multipoint
                    .devices
                    .iter()
                    .find(|d| d.mac == target_mac)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| target_mac.clone());
                if result == 0x00 {
                    // Acceptance is not a route report. Keep the previous source
                    // until PERI_RET_PARAM / PERI_NTFY_PARAM confirms playback_id.
                    state.multipoint.last_switch_error = false;
                    state.multipoint.last_switch_notice = Some(if crate::i18n::is_ko() {
                        format!("이어폰이 {target_name} 전환 요청을 받았습니다. 선택 기기 확인 중…")
                    } else {
                        format!("Headset accepted switch to {target_name}. Confirming active device…")
                    });
                    let inq = if state.multipoint.with_cod {
                        t2::peri::PAIRING_WITH_COD
                    } else {
                        t2::peri::PAIRING_CLASSIC_BT
                    };
                    let mut followups = Vec::new();
                    push_t2(&mut followups, vec![t2::cmd::PERI_GET_PARAM, inq]);
                    return followups;
                } else {
                    // Never fake `is_playback_device` when the earbud rejected the switch!
                    state.multipoint.last_switch_error = true;
                    let mut followups = Vec::new();
                    state.multipoint.last_switch_notice = Some(match result {
                        0x02 => crate::i18n::tr(
                            "통화 중에는 재생 기기를 전환할 수 없습니다.",
                            "Cannot switch playback device during a call.",
                        )
                        .to_string(),
                        0x03 => {
                            // A peer may have initiated the switch. Only the session
                            // knows whether this app has a matching user request.
                            crate::i18n::tr(
                                "대상 기기의 오디오 연결이 준비되지 않았습니다. 연결 후 재생해 주세요.",
                                "Audio connection is not ready on the target device. Connect and start playback.",
                            )
                            .to_string()
                        }
                        0x04 => crate::i18n::tr(
                            "음성 비서 동작 중에는 재생 기기를 전환할 수 없습니다.",
                            "Cannot switch playback device while the voice assistant is active.",
                        )
                        .to_string(),
                        code => {
                            if crate::i18n::is_ko() {
                                format!("재생 기기 전환에 실패했습니다 (오류 코드 0x{code:02X}).")
                            } else {
                                format!("Failed to switch playback device (error 0x{code:02X}).")
                            }
                        }
                    });
                    // Re-query paired devices to ensure the active playback indicator stays accurate
                    let inq = if state.multipoint.with_cod {
                        t2::peri::PAIRING_WITH_COD
                    } else {
                        t2::peri::PAIRING_CLASSIC_BT
                    };
                    push_t2(&mut followups, vec![t2::cmd::PERI_GET_PARAM, inq]);
                    return followups;
                }
            }
        }
        t2::cmd::VOICE_GUIDANCE_RET_PARAM => {
            if payload.len() >= 3 {
                state.voice_guidance.supported = true;
                state.voice_guidance.inquired_type = payload[1];
                state.voice_guidance.enabled = payload[2] == 0x00; // ON=0x00, OFF=0x01
            }
        }
        _ => {}
    }
    Vec::new()
}

fn parse_paired_devices(payload: &[u8], with_cod: bool, mp: &mut MultipointState) {
    // [cmd, inquiredType, count, (mac[17], connectedStatus, [cod:3], name:PrefixedString)*count, playbackDeviceId]
    if payload.len() < 4 {
        return;
    }
    let count = payload[2] as usize;
    let mut off = 3usize;
    let mut raw_entries = Vec::with_capacity(count);
    for _ in 0..count {
        if off + 18 > payload.len() {
            return;
        }
        let mac = String::from_utf8_lossy(&payload[off..off + 17]).into_owned();
        off += 17;
        let conn_status = payload[off];
        off += 1;
        if with_cod {
            if off + 3 > payload.len() {
                return;
            }
            off += 3;
        }
        let Some(name) = read_prefixed_string(payload, &mut off) else {
            return;
        };
        raw_entries.push((mac, name, conn_status));
    }
    let Some(&playback_id) = payload.get(off) else {
        return;
    };
    let has_slot1 = raw_entries.iter().any(|(_, _, s)| *s == 1);
    let has_slot2 = raw_entries.iter().any(|(_, _, s)| *s == 2);
    let has_disconnected = raw_entries.iter().any(|(_, _, s)| *s == 0);
    let playback_hidden =
        playback_id != 0 && !raw_entries.iter().any(|(_, _, s)| *s == playback_id);
    mp.route_received = true;
    mp.hidden_slot_suspected = playback_hidden || (has_slot2 && !has_slot1 && has_disconnected);
    mp.devices = raw_entries
        .into_iter()
        .map(|(mac, name, conn_status)| PairedDevice {
            mac,
            name,
            connected: conn_status != 0,
            is_playback_device: conn_status != 0 && conn_status == playback_id,
        })
        .collect();
}

pub fn ncasm_inquired_type(variant: NcAsmWireVariant) -> Option<u8> {
    match variant {
        NcAsmWireVariant::V2DualNcSeamlessNa => Some(t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA),
        NcAsmWireVariant::V2DualNcSeamless => Some(t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS),
        NcAsmWireVariant::V2ModeNcSwitchSeamless(inq)
        | NcAsmWireVariant::V2NcOnOffSeamless(inq) => Some(inq),
        NcAsmWireVariant::V2AsmSeamlessOnly => Some(t1::ncasm::ASM_SEAMLESS),
        _ => None,
    }
}

pub fn encode_v2_action(action: &DeviceAction, state: &DeviceState) -> Vec<OutgoingPacket> {
    let mut out = Vec::new();
    match action {
        DeviceAction::SetNcAsm {
            mode,
            ambient_level,
            focus_on_voice,
            auto_ambient,
            auto_ambient_sensitivity,
            ..
        } => {
            let total_effect = if *mode == NcAsmMode::Off { 0x00 } else { 0x01 };
            let nc_asm_mode = if *mode == NcAsmMode::AmbientSound {
                0x01
            } else {
                0x00
            };
            let voice = if *focus_on_voice { 0x01 } else { 0x00 };
            let level = (*ambient_level).clamp(0, state.nc_asm.max_ambient_level);
            let value_change = 0x01; // CHANGED

            match state.nc_asm.wire_variant {
                NcAsmWireVariant::V2DualNcSeamlessNa => {
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::NCASM_SET_PARAM,
                            t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA,
                            value_change,
                            total_effect,
                            nc_asm_mode,
                            voice,
                            level,
                            if *auto_ambient { 0x01 } else { 0x00 },
                            auto_ambient_sensitivity.to_v2_u8(),
                        ],
                    );
                }
                NcAsmWireVariant::V2DualNcSeamless | NcAsmWireVariant::Unknown => {
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::NCASM_SET_PARAM,
                            t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS,
                            value_change,
                            total_effect,
                            nc_asm_mode,
                            voice,
                            level,
                        ],
                    );
                }
                NcAsmWireVariant::V2ModeNcSwitchSeamless(inq) => {
                    let nc_val = if *mode == NcAsmMode::NoiseCancelling {
                        0x02 // ON_DUAL
                    } else {
                        0x00
                    };
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::NCASM_SET_PARAM,
                            inq,
                            value_change,
                            total_effect,
                            nc_asm_mode,
                            nc_val,
                            voice,
                            level,
                        ],
                    );
                }
                NcAsmWireVariant::V2NcOnOffSeamless(inq) => {
                    let nc_on = if *mode == NcAsmMode::NoiseCancelling {
                        0x01
                    } else {
                        0x00
                    };
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::NCASM_SET_PARAM,
                            inq,
                            value_change,
                            total_effect,
                            nc_on,
                            voice,
                            level,
                        ],
                    );
                }
                NcAsmWireVariant::V2AsmSeamlessOnly => {
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::NCASM_SET_PARAM,
                            t1::ncasm::ASM_SEAMLESS,
                            value_change,
                            total_effect,
                            voice,
                            level,
                        ],
                    );
                }
                _ => {}
            }
        }
        DeviceAction::SetEqPreset(preset_id) => {
            let inq = state.equalizer.inquired_type;
            // Send 0 bands to select preset cleanly (device applies preset's stored curve and notifies back)
            push_t1(&mut out, vec![t1::cmd::EQEBB_SET_PARAM, inq, *preset_id, 0x00]);
        }
        DeviceAction::SetEqBands { preset_id, bands } => {
            let inq = state.equalizer.inquired_type;
            let half = state.equalizer.half_step() as i16;
            let mut p = vec![
                t1::cmd::EQEBB_SET_PARAM,
                inq,
                *preset_id,
                bands.len() as u8,
            ];
            for &b in bands {
                p.push((b as i16 + half).clamp(0, 255) as u8);
            }
            push_t1(&mut out, p);
        }
        DeviceAction::SetConnectionPriority(target) => {
            if state.connected && state.model_name.eq_ignore_ascii_case("WF-1000XM6")
                && state.connection_priority.is_some_and(|current| current != *target)
                && state.le_audio_changeable
                && state.le_audio_pending.is_none()
            {
                push_t1(&mut out, vec![t1::cmd::ALERT_SET_STATUS, t1::alert::FIXED_MESSAGE, 0x00]);
                push_t1(&mut out, vec![t1::cmd::AUDIO_SET_PARAM, 0x05, *target as u8, 0x00]);
            }
        }
        DeviceAction::SetDsee(enabled) => {
            push_t1(
                &mut out,
                vec![
                    t1::cmd::AUDIO_SET_PARAM,
                    0x01,
                    if *enabled { 0x01 } else { 0x00 },
                ],
            );
        }
        DeviceAction::SetVoiceGuidance(enabled) => {
            push_t2(
                &mut out,
                vec![
                    t2::cmd::VOICE_GUIDANCE_SET_PARAM,
                    state.voice_guidance.inquired_type,
                    if *enabled { 0x00 } else { 0x01 },
                ],
            );
        }
        DeviceAction::SetBatteryCare { enabled } => {
            let on_off = if *enabled { 0x00 } else { 0x01 };
            match state.battery_care.kind {
                Some(BatteryCareKind::CaringChargeWithThresholdV2T2 { .. }) => {
                    push_t2(
                        &mut out,
                        vec![
                            t2::cmd::POWER_SET_PARAM,
                            t2::power::CARING_CHARGE_WITH_THRESHOLD,
                            on_off,
                        ],
                    );
                }
                Some(BatteryCareKind::CaringChargeV2T1) => {
                    push_t1(
                        &mut out,
                        vec![t1::cmd::POWER_SET_PARAM, t1::power::CARING_CHARGE, on_off],
                    );
                }
                Some(BatteryCareKind::BatterySafeModeV2T1) => {
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::POWER_SET_PARAM,
                            t1::power::BATTERY_SAFE_MODE,
                            on_off,
                            0x00, // NOT_TO_CHANGE effect control
                        ],
                    );
                }
                None => {}
            }
        }
        DeviceAction::SetSpeakToChatEnabled(enabled) => {
            let inq = if state.speak_to_chat.is_type2 {
                t1::system::SMART_TALKING_MODE_TYPE2
            } else {
                t1::system::SMART_TALKING_MODE_TYPE1
            };
            let on_off = if *enabled { 0x00 } else { 0x01 };
            // [SYSTEM_SET_PARAM, type, onOffValue, previewModeOnOffValue=OFF(0x01)]
            push_t1(&mut out, vec![t1::cmd::SYSTEM_SET_PARAM, inq, on_off, 0x01]);
        }
        DeviceAction::SetSpeakToChatConfig {
            sensitivity,
            timeout,
            voice_focus,
        } => {
            if state.speak_to_chat.is_type2 {
                push_t1(
                    &mut out,
                    vec![
                        t1::cmd::SYSTEM_SET_EXT_PARAM,
                        t1::system::SMART_TALKING_MODE_TYPE2,
                        sensitivity.to_u8(),
                        timeout.to_u8(),
                    ],
                );
            } else {
                push_t1(
                    &mut out,
                    vec![
                        t1::cmd::SYSTEM_SET_EXT_PARAM,
                        t1::system::SMART_TALKING_MODE_TYPE1,
                        sensitivity.to_u8(),
                        if *voice_focus { 0x00 } else { 0x01 },
                        timeout.to_u8(),
                    ],
                );
            }
        }
        DeviceAction::SetLeAudio(enable) => {
            if state.connected
                && can_use_le_audio(state)
                && state.le_audio == Some(!*enable)
                && state.le_audio_changeable
                && state.le_audio_pending.is_none()
            {
                if state.le_audio_supported {
                    // Official CLASSIC_ONLY_LE_CLASSIC_SETTING (WF-1000XM6, WF-1000XM5, etc.).
                    push_t1(
                        &mut out,
                        vec![t1::cmd::ALERT_SET_STATUS, t1::alert::FIXED_MESSAGE, 0x00],
                    );
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::LEA_SET_PARAM,
                            t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                            if *enable { 0x00 } else { 0x01 },
                            0x00, // SETTING_AND_CONNECTION_METHOD_CHANGE
                        ],
                    );
                } else if *enable {
                    // XM4: SETTING_CHANGE(1) enables LE Audio directly.
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::LEA_SET_PARAM,
                            t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                            0x00,
                            0x01,
                        ],
                    );
                } else {
                    // XM4: Classic-only needs the fixed-message confirmation exchange.
                    push_t1(
                        &mut out,
                        vec![t1::cmd::ALERT_SET_STATUS, t1::alert::FIXED_MESSAGE, 0x00],
                    );
                    push_t1(
                        &mut out,
                        vec![
                            t1::cmd::LEA_SET_PARAM,
                            t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                            0x01,
                            0x00,
                        ],
                    );
                }
            }
        }
        DeviceAction::StartLeAudioPairing => {
            if state.connected && can_use_le_audio(state) && state.le_audio_pending.is_none() {
                push_t1(
                    &mut out,
                    vec![t1::cmd::ALERT_SET_STATUS, t1::alert::FIXED_MESSAGE, 0x00],
                );
                // Verified on WF-1000XM4 2.3.1: 0x4C 0x00 0x02 enables LE Audio and
                // enters LE Audio pairing (AD Flags 0x06 + CSIP RSI) on both L and R
                // after replying 0x98 0x00 0x2F 0x01 to the 0x99 0x00 0x2F 0x01 prompt.
                push_t1(
                    &mut out,
                    vec![
                        t1::cmd::LEA_SET_EXTENDED_PARAM,
                        t1::lea::TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD,
                        0x02, // DISCONNECT_CLASSIC_BY_PAIRING_LE
                    ],
                );
            }
        }
        DeviceAction::SetPairingMode(enable) => {
            let inq = if state.multipoint.with_cod {
                t2::peri::PAIRING_WITH_COD
            } else {
                t2::peri::PAIRING_CLASSIC_BT
            };
            let mode = if *enable { 0x01 } else { 0x00 };
            let en = if *enable { 0x00 } else { 0x01 };
            push_t2(&mut out, vec![t2::cmd::PERI_SET_STATUS, inq, mode, en]);
        }
        DeviceAction::MultipointConnect(mac) => {
            push_peri_ext(&mut out, state.multipoint.with_cod, 0x01, mac);
        }
        DeviceAction::MultipointDisconnect(mac) => {
            push_peri_ext(&mut out, state.multipoint.with_cod, 0x00, mac);
        }
        DeviceAction::MultipointUnpair(mac) => {
            if state.multipoint.can_unpair(mac) {
                push_peri_ext(&mut out, state.multipoint.with_cod, 0x02, mac);
            }
        }
        DeviceAction::MultipointForceSwitch { blocking_mac } => {
            push_peri_ext(&mut out, state.multipoint.with_cod, 0x00, blocking_mac);
        }
        DeviceAction::MultipointSwitchPlayback(mac) => {
            // If playback device was fixed/locked, unlock switching (sourceKeeping=0x01 OFF)
            // and re-enable music handover (isOn=0x00 ON) first.
            if state.multipoint.source_switch_supported && !state.multipoint.source_switch_enabled {
                push_t2(
                    &mut out,
                    vec![t2::cmd::PERI_SET_PARAM, t2::peri::SOURCE_SWITCH_CONTROL, 0x01],
                );
            }
            if state.multipoint.music_hand_over_supported
                && !state.multipoint.music_hand_over_enabled
            {
                push_t2(
                    &mut out,
                    vec![
                        t2::cmd::PERI_SET_PARAM,
                        t2::peri::MUSIC_HAND_OVER_SETTING,
                        0x00,
                    ],
                );
            }
            let mut p = vec![
                t2::cmd::PERI_SET_EXTENDED_PARAM,
                t2::peri::SOURCE_SWITCH_CONTROL,
            ];
            p.extend_from_slice(&mac_to_17_bytes(mac));
            push_t2(&mut out, p);
        }
        DeviceAction::SetLockedPlaybackDevice(mac_opt) => {
            // Sony MessageMdrV2OnOffSettingValue: 0x00 = ON, 0x01 = OFF.
            // - SOURCE_SWITCH_CONTROL (sourceKeeping): 0x00 = ON (fixed/locked), 0x01 = OFF (free switching)
            // - MUSIC_HAND_OVER_SETTING (isOn):        0x01 = OFF (block handover), 0x00 = ON (allow handover)
            // IMPORTANT: If the target device is NOT currently the active playback device, we must
            // ONLY unlock (SSC=0x01 + MHO=0x00) and send 0x3C source switch here — NEVER lock
            // in the same burst before WF-1000XM6 finishes switching, because locking immediately
            // aborts/clobbers the in-flight 0x3C switch! MdrSession applies SSC=0x00 + MHO=0x01
            // as soon as hardware confirms playback moved to `mac`.
            match mac_opt {
                Some(mac) => {
                    let already_active = state
                        .multipoint
                        .devices
                        .iter()
                        .any(|d| d.mac == *mac && d.is_playback_device);
                    if already_active {
                        if state.multipoint.source_switch_supported {
                            push_t2(
                                &mut out,
                                vec![t2::cmd::PERI_SET_PARAM, t2::peri::SOURCE_SWITCH_CONTROL, 0x00],
                            );
                        }
                        if state.multipoint.music_hand_over_supported {
                            push_t2(
                                &mut out,
                                vec![
                                    t2::cmd::PERI_SET_PARAM,
                                    t2::peri::MUSIC_HAND_OVER_SETTING,
                                    0x01,
                                ],
                            );
                        }
                    } else {
                        if state.multipoint.source_switch_supported
                            && !state.multipoint.source_switch_enabled
                        {
                            push_t2(
                                &mut out,
                                vec![t2::cmd::PERI_SET_PARAM, t2::peri::SOURCE_SWITCH_CONTROL, 0x01],
                            );
                        }
                        if state.multipoint.music_hand_over_supported
                            && !state.multipoint.music_hand_over_enabled
                        {
                            push_t2(
                                &mut out,
                                vec![
                                    t2::cmd::PERI_SET_PARAM,
                                    t2::peri::MUSIC_HAND_OVER_SETTING,
                                    0x00,
                                ],
                            );
                        }
                        let mut p = vec![
                            t2::cmd::PERI_SET_EXTENDED_PARAM,
                            t2::peri::SOURCE_SWITCH_CONTROL,
                        ];
                        p.extend_from_slice(&mac_to_17_bytes(mac));
                        push_t2(&mut out, p);
                    }
                }
                None => {
                    if state.multipoint.source_switch_supported {
                        push_t2(
                            &mut out,
                            vec![t2::cmd::PERI_SET_PARAM, t2::peri::SOURCE_SWITCH_CONTROL, 0x01],
                        );
                    }
                    if state.multipoint.music_hand_over_supported {
                        push_t2(
                            &mut out,
                            vec![
                                t2::cmd::PERI_SET_PARAM,
                                t2::peri::MUSIC_HAND_OVER_SETTING,
                                0x00,
                            ],
                        );
                    }
                }
            }
        }
        DeviceAction::RefreshMultipoint => {
            let inq = if state.multipoint.with_cod {
                t2::peri::PAIRING_WITH_COD
            } else {
                t2::peri::PAIRING_CLASSIC_BT
            };
            push_t2(&mut out, vec![t2::cmd::PERI_GET_PARAM, inq]);
            if state.multipoint.source_switch_supported {
                push_t2(
                    &mut out,
                    vec![t2::cmd::PERI_GET_PARAM, t2::peri::SOURCE_SWITCH_CONTROL],
                );
            }
            if state.multipoint.music_hand_over_supported {
                push_t2(
                    &mut out,
                    vec![t2::cmd::PERI_GET_PARAM, t2::peri::MUSIC_HAND_OVER_SETTING],
                );
            }
        }
        DeviceAction::SetAutoPowerOff(opt) => {
            let inq = if state.auto_power_off.with_wearing_detection {
                t1::power::AUTO_POWER_OFF_WEARING_DETECTION
            } else {
                t1::power::AUTO_POWER_OFF
            };
            let last = if *opt == AutoPowerOffOption::Disable {
                state.auto_power_off.last_selected.to_u8()
            } else {
                opt.to_u8()
            };
            push_t1(
                &mut out,
                vec![t1::cmd::POWER_SET_PARAM, inq, opt.to_u8(), last],
            );
        }
        DeviceAction::SetWearingPause(enabled) => {
            let v = if *enabled { 0x00 } else { 0x01 };
            push_t1(
                &mut out,
                vec![
                    t1::cmd::SYSTEM_SET_PARAM,
                    t1::system::PLAYBACK_CONTROL_BY_WEARING,
                    v,
                ],
            );
        }
        DeviceAction::SetTouchPresets(presets) => {
            let inq = if state.touch_sensor.with_limitation {
                t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION
            } else {
                t1::system::ASSIGNABLE_SETTINGS
            };
            let mut p = vec![t1::cmd::SYSTEM_SET_PARAM, inq, presets.len() as u8];
            for preset in presets {
                p.push(preset.to_u8());
            }
            push_t1(&mut out, p);
        }
        DeviceAction::SetAmbientCycleMode(mode) => {
            if state.touch_sensor.ambient_cycle_supported {
                let inq = if state.touch_sensor.with_limitation {
                    t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION
                } else {
                    t1::system::ASSIGNABLE_SETTINGS
                };
                push_t1(
                    &mut out,
                    vec![
                        t1::cmd::SYSTEM_SET_EXT_PARAM,
                        inq,
                        0x01, // 1 preset
                        TouchPreset::AmbientSoundControl.to_u8(),
                        0x01, // 1 action
                        state.touch_sensor.ambient_cycle_action,
                        *mode as u8,
                    ],
                );
            }
        }
        DeviceAction::SetGeneralSettingBool { slot, enabled } => {
            let xm4_mp = state.model_name.eq_ignore_ascii_case("WF-1000XM4")
                && state.general_settings.iter().any(|g| g.slot == *slot && g.title == "MULTIPOINT_SETTING");
            if xm4_mp {
                if *enabled && (state.le_audio != Some(false) || state.le_audio_pending.is_some()) {
                    return out;
                }
                // XM4 2.3.1 requires enabling fixed-message alerts (0x94 00 00) and confirming
                // alert 0x07 for both enabling and disabling MULTIPOINT_SETTING.
                push_t1(&mut out, vec![t1::cmd::ALERT_SET_STATUS, t1::alert::FIXED_MESSAGE, 0]);
            }
            let v = if *enabled { 0x00 } else { 0x01 };
            push_t1(
                &mut out,
                vec![t1::cmd::GS_SET_PARAM, slot_to_gs_inquired(*slot), 0x00, v],
            );
        }
        DeviceAction::SetGeneralSettingList { slot, index } => {
            push_t1(
                &mut out,
                vec![
                    t1::cmd::GS_SET_PARAM,
                    slot_to_gs_inquired(*slot),
                    0x01,
                    *index,
                ],
            );
        }
        DeviceAction::RefreshBattery => {
            if state.battery.single.is_some() {
                let t = if state.battery.single.and_then(|b| b.threshold).is_some() {
                    t1::power::BATTERY_WITH_THRESHOLD
                } else {
                    t1::power::BATTERY
                };
                push_t1(&mut out, vec![t1::cmd::POWER_GET_STATUS, t]);
            }
            if state.battery.left.is_some() || state.battery.right.is_some() {
                let t = if state.battery.left.and_then(|b| b.threshold).is_some() {
                    t1::power::LR_BATTERY_WITH_THRESHOLD
                } else {
                    t1::power::LEFT_RIGHT_BATTERY
                };
                push_t1(&mut out, vec![t1::cmd::POWER_GET_STATUS, t]);
            }
            if state.battery.case.is_some() {
                let t = if state.battery.case.and_then(|b| b.threshold).is_some() {
                    t1::power::CRADLE_BATTERY_WITH_THRESHOLD
                } else {
                    t1::power::CRADLE_BATTERY
                };
                push_t1(&mut out, vec![t1::cmd::POWER_GET_STATUS, t]);
            }
        }
        DeviceAction::PowerOffDevice => {
            push_t1(
                &mut out,
                vec![t1::cmd::POWER_SET_STATUS, t1::power::POWER_OFF, 0x01],
            );
        }
    }
    out
}

fn push_peri_ext(out: &mut Vec<OutgoingPacket>, with_cod: bool, action: u8, mac: &str) {
    let inq = if with_cod {
        t2::peri::PAIRING_WITH_COD
    } else {
        t2::peri::PAIRING_CLASSIC_BT
    };
    let mut p = vec![t2::cmd::PERI_SET_EXTENDED_PARAM, inq, action];
    p.extend_from_slice(&mac_to_17_bytes(mac));
    push_t2(out, p);
}

fn gs_inquired_to_slot(inq: u8) -> u8 {
    match inq {
        0xD1 => 0,
        0xD2 => 1,
        0xD3 => 2,
        0xD4 => 3,
        other => other.saturating_sub(1),
    }
}

fn slot_to_gs_inquired(slot: u8) -> u8 {
    match slot {
        0 => 0xD1,
        1 => 0xD2,
        2 => 0xD3,
        3 => 0xD4,
        other => 0xD1 + (other & 3),
    }
}

/// Official MDR actions that stabilize WF-1000XM4 LE Audio (state=1):
/// - DSEE Extreme OFF keeps DSP input at 48 kHz (250 us HWSRC margin vs 166.7 us at 96 kHz).
/// - Multipoint OFF disables Classic multi-device contention while LE Audio is active.
pub fn xm4_le_prep_actions(state: &DeviceState) -> Vec<DeviceAction> {
    let mut actions = Vec::new();
    if state.dsee_enabled {
        actions.push(DeviceAction::SetDsee(false));
    }
    if let Some(slot) = state.general_settings.iter().find_map(|g| {
        if g.title == "MULTIPOINT_SETTING" && matches!(g.value, GeneralSettingValue::Bool(true)) {
            Some(g.slot)
        } else {
            None
        }
    }) {
        actions.push(DeviceAction::SetGeneralSettingBool { slot, enabled: false });
    }
    actions
}

pub(crate) fn mac_to_17_bytes(mac: &str) -> [u8; 17] {
    let mut buf = [0u8; 17];
    let bytes = mac.as_bytes();
    let n = bytes.len().min(17);
    buf[..n].copy_from_slice(&bytes[..n]);
    buf
}

fn parse_assignable_ambient_cycle_cap(
    payload: &[u8],
    with_limitation: bool,
) -> Option<(u8, Vec<AmbientCycleMode>)> {
    let mut off = 2 + usize::from(with_limitation);
    let key_count = *payload.get(off)? as usize;
    off += 1;
    for _ in 0..key_count {
        if off + 4 > payload.len() {
            return None;
        }
        off += 3; // key, type, defaultPreset
        let preset_count = payload[off] as usize;
        off += 1;
        for _ in 0..preset_count {
            if off + 2 > payload.len() {
                return None;
            }
            let preset = payload[off];
            let fixed_count = payload[off + 1] as usize;
            off += 2;
            if off + fixed_count * 2 + 1 > payload.len() {
                return None;
            }
            off += fixed_count * 2;
            let cust_count = payload[off] as usize;
            off += 1;
            for _ in 0..cust_count {
                if off + 3 > payload.len() {
                    return None;
                }
                let action = payload[off];
                let fn_count = payload[off + 2] as usize;
                off += 3;
                if off + fn_count > payload.len() {
                    return None;
                }
                let fns = &payload[off..off + fn_count];
                off += fn_count;
                if preset == TouchPreset::AmbientSoundControl.to_u8() {
                    let opts: Vec<AmbientCycleMode> = fns
                        .iter()
                        .filter_map(|&b| AmbientCycleMode::from_u8(b))
                        .collect();
                    if !opts.is_empty() {
                        return Some((action, opts));
                    }
                }
            }
        }
    }
    None
}

fn parse_assignable_ambient_cycle_param(payload: &[u8]) -> Option<(u8, AmbientCycleMode)> {
    let mut off = 2;
    let preset_count = *payload.get(off)? as usize;
    off += 1;
    for _ in 0..preset_count {
        if off + 2 > payload.len() {
            return None;
        }
        let preset = payload[off];
        let action_count = payload[off + 1] as usize;
        off += 2;
        if off + action_count * 2 > payload.len() {
            return None;
        }
        for _ in 0..action_count {
            let action = payload[off];
            let func = payload[off + 1];
            off += 2;
            if preset == TouchPreset::AmbientSoundControl.to_u8() {
                if let Some(mode) = AmbientCycleMode::from_u8(func) {
                    return Some((action, mode));
                }
            }
        }
    }
    None
}
