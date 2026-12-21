//! Test fixture for MDR v2 protocol exchanges.

use crate::frame::{pack_ack, pack_frame, DataType, Frame, FrameDecoder};
use crate::v2;

pub struct VirtualSonyDevice {
    decoder: FrameDecoder,
    tx_seq: u8,
    pub model_name: String,
    pub fw_version: String,
    pub battery_left: u8,
    pub battery_right: u8,
    pub battery_case: u8,
    pub caring_charge_enabled: bool,
    pub caring_charge_threshold: u8,
    pub nc_total_effect: u8,
    pub nc_asm_mode: u8,
    pub voice_focus: u8,
    pub ambient_level: u8,
    pub auto_ambient: u8,
    pub auto_ambient_sens: u8,
    pub speak_to_chat_enabled: bool,
    pub speak_sensitivity: u8,
    pub speak_timeout: u8,
    pub wearing_pause_enabled: bool,
    pub auto_power_off: u8,
    pub touch_presets: Vec<u8>,
    pub multipoint_gs_enabled: bool,
    pub le_audio_enabled: bool,
    pub le_audio_changeable: bool,
    pub alert_enabled: bool,
    pub pending_le_target: Option<bool>,
    pub pairing_mode: bool,
    pub source_switch_enabled: bool,
    pub music_hand_over_enabled: bool,
    pub playback_device_id: u8,
    pub devices: Vec<(String, String, u8)>, // (mac, name, conn_id)
}

impl Default for VirtualSonyDevice {
    fn default() -> Self {
        Self::new_wf1000xm6()
    }
}

impl VirtualSonyDevice {
    pub fn new_wf1000xm6() -> Self {
        Self {
            decoder: FrameDecoder::new(),
            tx_seq: 0,
            model_name: "WF-1000XM6 (Test)".to_string(),
            fw_version: "2.1.0".to_string(),
            battery_left: 84,
            battery_right: 82,
            battery_case: 65,
            caring_charge_enabled: true,
            caring_charge_threshold: 80,
            nc_total_effect: 0x01,
            nc_asm_mode: 0x00, // NC
            voice_focus: 0x00,
            ambient_level: 12,
            auto_ambient: 0x00,
            auto_ambient_sens: 0x00,
            speak_to_chat_enabled: false,
            speak_sensitivity: 0x00,
            speak_timeout: 0x01,
            wearing_pause_enabled: true,
            auto_power_off: 0x10, // WhenRemoved
            touch_presets: vec![0x00, 0x20], // L: Ambient Sound Control, R: Playback Control
            multipoint_gs_enabled: true,
            le_audio_enabled: true,
            le_audio_changeable: true,
            alert_enabled: false,
            pending_le_target: None,
            pairing_mode: false,
            source_switch_enabled: true,
            music_hand_over_enabled: true,
            playback_device_id: 1,
            devices: vec![
                ("AA:BB:CC:11:22:33".to_string(), "Windows PC".to_string(), 1),
                ("DD:EE:FF:44:55:66".to_string(), "Galaxy S25".to_string(), 2),
                ("12:34:56:78:9A:BC".to_string(), "iPad Pro".to_string(), 0),
            ],
        }
    }

    pub fn feed(&mut self, incoming: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for res in self.decoder.push(incoming) {
            if let Ok(frame) = res {
                out.extend(self.handle(frame));
            }
        }
        out
    }

    fn emit(&mut self, dt: DataType, payload: &[u8]) -> Vec<u8> {
        let raw = pack_frame(dt, self.tx_seq, payload);
        self.tx_seq = 1 - self.tx_seq;
        raw
    }

    fn handle(&mut self, frame: Frame) -> Vec<u8> {
        let mut out = Vec::new();
        if frame.data_type == DataType::Ack {
            return out;
        }
        out.extend(pack_ack(frame.seq));

        match frame.data_type {
            DataType::DataMdr => self.handle_t1(&frame.payload, &mut out),
            DataType::DataMdrNo2 => self.handle_t2(&frame.payload, &mut out),
            _ => {}
        }
        out
    }

    fn handle_t1(&mut self, p: &[u8], out: &mut Vec<u8>) {
        if p.is_empty() {
            return;
        }
        use v2::t1::{cmd, func, ncasm, power, system};
        match p[0] {
            cmd::CONNECT_GET_PROTOCOL_INFO => {
                // V2 (0x0002_0000), T1=ENABLE(0x00), T2=ENABLE(0x00)
                let resp = [
                    cmd::CONNECT_RET_PROTOCOL_INFO,
                    0x00,
                    0x00,
                    0x02,
                    0x00,
                    0x00,
                    0x00,
                    0x00,
                ];
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::CONNECT_GET_SUPPORT_FUNCTION => {
                let funcs = [
                    func::CODEC_INDICATOR,
                    func::LR_BATTERY_LEVEL_WITH_THRESHOLD,
                    func::CRADLE_BATTERY_LEVEL_WITH_THRESHOLD,
                    func::POWER_OFF,
                    func::AUTO_POWER_OFF_WITH_WEARING_DETECTION,
                    func::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                    func::MODE_NC_ASM_DUAL_LEVEL_NA,
                    func::PLAYBACK_CONTROL_BY_WEARING,
                    func::SMART_TALKING_MODE_TYPE2,
                    func::ASSIGNABLE_SETTING_WITH_LIMITATION,
                    func::GENERAL_SETTING_1,
                ];
                let mut resp = vec![cmd::CONNECT_RET_SUPPORT_FUNCTION, 0x00, funcs.len() as u8];
                for f in funcs {
                    resp.push(f);
                    resp.push(0x00);
                }
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::CONNECT_GET_DEVICE_INFO => match p.get(1).copied() {
                Some(0x01) => {
                    let mut resp = vec![cmd::CONNECT_RET_DEVICE_INFO, 0x01];
                    push_str(&mut resp, &self.model_name);
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                Some(0x02) => {
                    let mut resp = vec![cmd::CONNECT_RET_DEVICE_INFO, 0x02];
                    push_str(&mut resp, &self.fw_version);
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                _ => {}
            },
            cmd::COMMON_GET_STATUS => {
                let resp = [cmd::COMMON_RET_STATUS, 0x02, 0x10]; // LDAC
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::POWER_GET_STATUS => match p.get(1).copied() {
                Some(power::LR_BATTERY_WITH_THRESHOLD) => {
                    let resp = [
                        cmd::POWER_RET_STATUS,
                        power::LR_BATTERY_WITH_THRESHOLD,
                        self.battery_left,
                        0x00,
                        self.battery_right,
                        0x00,
                        20,
                        20,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                Some(power::LEFT_RIGHT_BATTERY) => {
                    let resp = [
                        cmd::POWER_RET_STATUS,
                        power::LEFT_RIGHT_BATTERY,
                        self.battery_left,
                        0x00,
                        self.battery_right,
                        0x00,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                Some(power::CRADLE_BATTERY_WITH_THRESHOLD) => {
                    let resp = [
                        cmd::POWER_RET_STATUS,
                        power::CRADLE_BATTERY_WITH_THRESHOLD,
                        self.battery_case,
                        0x01, // charging
                        20,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                Some(power::CRADLE_BATTERY) => {
                    let resp = [
                        cmd::POWER_RET_STATUS,
                        power::CRADLE_BATTERY,
                        self.battery_case,
                        0x01,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                _ => {}
            },
            cmd::POWER_GET_CAPABILITY => {
                if p.get(1) == Some(&power::AUTO_POWER_OFF_WEARING_DETECTION) {
                    let resp = [
                        cmd::POWER_RET_CAPABILITY,
                        power::AUTO_POWER_OFF_WEARING_DETECTION,
                        4,
                        0x10, // WhenRemoved
                        0x00, // 5m
                        0x04, // 15m
                        0x11, // Disable
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
            }
            cmd::POWER_GET_PARAM => {
                if p.get(1) == Some(&power::AUTO_POWER_OFF_WEARING_DETECTION) {
                    let resp = [
                        cmd::POWER_RET_PARAM,
                        power::AUTO_POWER_OFF_WEARING_DETECTION,
                        self.auto_power_off,
                        0x10,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
            }
            cmd::POWER_SET_PARAM => {
                if p.len() >= 3 && p[1] == power::AUTO_POWER_OFF_WEARING_DETECTION {
                    self.auto_power_off = p[2];
                    let resp = [
                        cmd::POWER_NTFY_PARAM,
                        power::AUTO_POWER_OFF_WEARING_DETECTION,
                        self.auto_power_off,
                        0x10,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
            }
            cmd::NCASM_GET_PARAM => {
                let resp = [
                    cmd::NCASM_RET_PARAM,
                    ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA,
                    0x01,
                    self.nc_total_effect,
                    self.nc_asm_mode,
                    self.voice_focus,
                    self.ambient_level,
                    self.auto_ambient,
                    self.auto_ambient_sens,
                ];
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::NCASM_SET_PARAM if p.len() >= 9 => {
                self.nc_total_effect = p[3];
                self.nc_asm_mode = p[4];
                self.voice_focus = p[5];
                self.ambient_level = p[6];
                self.auto_ambient = p[7];
                self.auto_ambient_sens = p[8];
                let resp = [
                    cmd::NCASM_NTFY_PARAM,
                    ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA,
                    0x01,
                    self.nc_total_effect,
                    self.nc_asm_mode,
                    self.voice_focus,
                    self.ambient_level,
                    self.auto_ambient,
                    self.auto_ambient_sens,
                ];
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::SYSTEM_GET_PARAM => match p.get(1).copied() {
                Some(system::PLAYBACK_CONTROL_BY_WEARING) => {
                    let resp = [
                        cmd::SYSTEM_RET_PARAM,
                        system::PLAYBACK_CONTROL_BY_WEARING,
                        if self.wearing_pause_enabled { 0x00 } else { 0x01 },
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                Some(system::SMART_TALKING_MODE_TYPE2) => {
                    let resp = [
                        cmd::SYSTEM_RET_PARAM,
                        system::SMART_TALKING_MODE_TYPE2,
                        if self.speak_to_chat_enabled { 0x00 } else { 0x01 },
                        0x01,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                Some(system::ASSIGNABLE_SETTINGS_WITH_LIMITATION) => {
                    let mut resp = vec![
                        cmd::SYSTEM_RET_PARAM,
                        system::ASSIGNABLE_SETTINGS_WITH_LIMITATION,
                        self.touch_presets.len() as u8,
                    ];
                    resp.extend_from_slice(&self.touch_presets);
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                _ => {}
            },
            cmd::SYSTEM_GET_EXT_PARAM => {
                if p.get(1) == Some(&system::SMART_TALKING_MODE_TYPE2) {
                    let resp = [
                        cmd::SYSTEM_RET_EXT_PARAM,
                        system::SMART_TALKING_MODE_TYPE2,
                        self.speak_sensitivity,
                        self.speak_timeout,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
            }
            cmd::SYSTEM_SET_PARAM if p.len() >= 3 => match p[1] {
                system::PLAYBACK_CONTROL_BY_WEARING => {
                    self.wearing_pause_enabled = p[2] == 0x00;
                    let resp = [
                        cmd::SYSTEM_NTFY_PARAM,
                        system::PLAYBACK_CONTROL_BY_WEARING,
                        p[2],
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                system::SMART_TALKING_MODE_TYPE2 => {
                    self.speak_to_chat_enabled = p[2] == 0x00;
                    let resp = [
                        cmd::SYSTEM_NTFY_PARAM,
                        system::SMART_TALKING_MODE_TYPE2,
                        p[2],
                        0x01,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                system::ASSIGNABLE_SETTINGS_WITH_LIMITATION if p.len() >= 4 => {
                    let count = p[2] as usize;
                    self.touch_presets = p.iter().skip(3).take(count).copied().collect();
                    let mut resp = vec![
                        cmd::SYSTEM_NTFY_PARAM,
                        system::ASSIGNABLE_SETTINGS_WITH_LIMITATION,
                        self.touch_presets.len() as u8,
                    ];
                    resp.extend_from_slice(&self.touch_presets);
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
                _ => {}
            },
            cmd::SYSTEM_SET_EXT_PARAM if p.len() >= 4 => {
                if p[1] == system::SMART_TALKING_MODE_TYPE2 {
                    self.speak_sensitivity = p[2];
                    self.speak_timeout = p[3];
                    let resp = [
                        cmd::SYSTEM_NTFY_EXT_PARAM,
                        system::SMART_TALKING_MODE_TYPE2,
                        self.speak_sensitivity,
                        self.speak_timeout,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
            }
            cmd::LEA_GET_STATUS if p.get(1) == Some(&v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING) => {
                let resp = [
                    cmd::LEA_RET_STATUS,
                    v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                    if self.le_audio_changeable { 0x00 } else { 0x01 },
                ];
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::LEA_GET_PARAM if p.get(1) == Some(&v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING) => {
                let resp = [
                    cmd::LEA_RET_PARAM,
                    v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                    if self.le_audio_enabled { 0x00 } else { 0x01 },
                ];
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::LEA_SET_PARAM
                if p.len() >= 4 && p[1] == v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING =>
            {
                let target_le = p[2] == 0x00;
                if self.alert_enabled && p[3] == 0x00 {
                    self.pending_le_target = Some(target_le);
                    let msg = if target_le { 0x0F } else { 0x0E };
                    let resp = [
                        cmd::ALERT_NTFY_PARAM,
                        v2::t1::alert::FLEXIBLE_MESSAGE,
                        msg,
                        0x00,
                        0x01,
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                } else {
                    self.le_audio_enabled = target_le;
                    let resp = [
                        cmd::LEA_NTFY_PARAM,
                        v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                        p[2],
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
            }
            cmd::ALERT_SET_STATUS if p.len() >= 3 && p[1] == v2::t1::alert::FIXED_MESSAGE => {
                self.alert_enabled = p[2] == 0x00;
            }
            cmd::ALERT_SET_PARAM if p.len() >= 4 && p[3] == 0x01 => {
                if let Some(target_le) = self.pending_le_target.take() {
                    self.le_audio_enabled = target_le;
                    let resp = [
                        cmd::LEA_NTFY_PARAM,
                        v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                        if target_le { 0x00 } else { 0x01 },
                    ];
                    out.extend(self.emit(DataType::DataMdr, &resp));
                }
            }
            cmd::GS_GET_CAPABILITY => {
                let mut resp = vec![cmd::GS_RET_CAPABILITY, 0xD1, 0x00, 0x00];
                push_str(&mut resp, "2대 기기 동시 연결 (멀티포인트)");
                push_str(&mut resp, "두 대의 블루투스 기기에 동시 연결");
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::GS_GET_PARAM => {
                let resp = [
                    cmd::GS_RET_PARAM,
                    0xD1,
                    0x00,
                    if self.multipoint_gs_enabled { 0x00 } else { 0x01 },
                ];
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            cmd::GS_SET_PARAM if p.len() >= 4 => {
                self.multipoint_gs_enabled = p[3] == 0x00;
                let resp = [cmd::GS_NTFY_PARAM, 0xD1, 0x00, p[3]];
                out.extend(self.emit(DataType::DataMdr, &resp));
            }
            _ => {}
        }
    }

    fn handle_t2(&mut self, p: &[u8], out: &mut Vec<u8>) {
        if p.is_empty() {
            return;
        }
        use v2::t2::{cmd, func, peri, power};
        match p[0] {
            cmd::CONNECT_GET_SUPPORT_FUNCTION => {
                let funcs = [
                    func::CARING_CHARGE_WITH_THRESHOLD,
                    func::PAIRING_DEVICE_MANAGEMENT_COD_CLASSIC,
                    func::SOURCE_SWITCH_CONTROL,
                    func::MUSIC_HAND_OVER_SETTING,
                ];
                let mut resp = vec![cmd::CONNECT_RET_SUPPORT_FUNCTION, 0x00, funcs.len() as u8];
                for f in funcs {
                    resp.push(f);
                    resp.push(0x00);
                }
                out.extend(self.emit(DataType::DataMdrNo2, &resp));
            }
            cmd::POWER_GET_CAPABILITY => {
                if p.get(1) == Some(&power::CARING_CHARGE_WITH_THRESHOLD) {
                    let resp = [
                        cmd::POWER_RET_CAPABILITY,
                        power::CARING_CHARGE_WITH_THRESHOLD,
                        self.caring_charge_threshold,
                    ];
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
            }
            cmd::POWER_GET_PARAM => {
                if p.get(1) == Some(&power::CARING_CHARGE_WITH_THRESHOLD) {
                    let resp = [
                        cmd::POWER_RET_PARAM,
                        power::CARING_CHARGE_WITH_THRESHOLD,
                        if self.caring_charge_enabled { 0x00 } else { 0x01 },
                    ];
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
            }
            cmd::POWER_SET_PARAM if p.len() >= 3 => {
                if p[1] == power::CARING_CHARGE_WITH_THRESHOLD {
                    self.caring_charge_enabled = p[2] == 0x00;
                    let resp = [
                        cmd::POWER_NTFY_PARAM,
                        power::CARING_CHARGE_WITH_THRESHOLD,
                        p[2],
                    ];
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
            }
            cmd::PERI_GET_STATUS => {
                let resp = [
                    cmd::PERI_RET_STATUS,
                    peri::PAIRING_WITH_COD,
                    if self.pairing_mode { 0x01 } else { 0x00 },
                    if self.pairing_mode { 0x00 } else { 0x01 },
                ];
                out.extend(self.emit(DataType::DataMdrNo2, &resp));
            }
            cmd::PERI_SET_STATUS if p.len() >= 4 => {
                self.pairing_mode = p[2] == 0x01 && p[3] == 0x00;
                let resp = [cmd::PERI_NTFY_STATUS, peri::PAIRING_WITH_COD, p[2], p[3]];
                out.extend(self.emit(DataType::DataMdrNo2, &resp));
            }
            cmd::PERI_GET_PARAM => match p.get(1).copied() {
                Some(peri::PAIRING_WITH_COD) => {
                    let resp = self.build_peri_param(cmd::PERI_RET_PARAM);
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
                Some(peri::SOURCE_SWITCH_CONTROL) => {
                    let v = if self.source_switch_enabled { 0x01 } else { 0x00 };
                    let resp = [cmd::PERI_RET_PARAM, peri::SOURCE_SWITCH_CONTROL, v];
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
                Some(peri::MUSIC_HAND_OVER_SETTING) => {
                    // Sony MessageMdrV2OnOffSettingValue: 0x00 = ON, 0x01 = OFF
                    let v = if self.music_hand_over_enabled { 0x00 } else { 0x01 };
                    let resp = [cmd::PERI_RET_PARAM, peri::MUSIC_HAND_OVER_SETTING, v];
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
                _ => {}
            },
            cmd::PERI_SET_PARAM if p.len() >= 3 => match p[1] {
                peri::SOURCE_SWITCH_CONTROL => {
                    self.source_switch_enabled = p[2] != 0;
                    let resp = [cmd::PERI_NTFY_PARAM, peri::SOURCE_SWITCH_CONTROL, p[2], 0x00];
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
                peri::MUSIC_HAND_OVER_SETTING => {
                    self.music_hand_over_enabled = p[2] == 0x00;
                    let resp = [cmd::PERI_NTFY_PARAM, peri::MUSIC_HAND_OVER_SETTING, p[2]];
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
                _ => {}
            },
            cmd::PERI_SET_EXTENDED_PARAM if p.len() >= 19 => match p[1] {
                peri::PAIRING_WITH_COD if p.len() >= 20 => {
                    let action = p[2];
                    let mac = String::from_utf8_lossy(&p[3..20]).into_owned();
                    if action == 0x02 {
                        self.devices.retain(|dev| dev.0 != mac || dev.2 != 0);
                    } else {
                        for dev in &mut self.devices {
                            if dev.0 == mac {
                                dev.2 = if action == 0x01 { 3 } else { 0 };
                            }
                        }
                    }
                    let resp = self.build_peri_param(cmd::PERI_NTFY_PARAM);
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
                peri::SOURCE_SWITCH_CONTROL => {
                    let mac = String::from_utf8_lossy(&p[2..19]).into_owned();
                    for dev in &self.devices {
                        if dev.0 == mac && dev.2 != 0 {
                            self.playback_device_id = dev.2;
                        }
                    }
                    let resp = self.build_peri_param(cmd::PERI_NTFY_PARAM);
                    out.extend(self.emit(DataType::DataMdrNo2, &resp));
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn build_peri_param(&self, cmd_byte: u8) -> Vec<u8> {
        let mut resp = vec![
            cmd_byte,
            v2::t2::peri::PAIRING_WITH_COD,
            self.devices.len() as u8,
        ];
        for (mac, name, conn_id) in &self.devices {
            let mut m = [0u8; 17];
            let mb = mac.as_bytes();
            let n = mb.len().min(17);
            m[..n].copy_from_slice(&mb[..n]);
            resp.extend_from_slice(&m);
            resp.push(*conn_id);
            resp.extend_from_slice(&[0x24, 0x04, 0x04]); // CoD
            push_str(&mut resp, name);
        }
        resp.push(self.playback_device_id);
        resp
    }
}

fn push_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(255);
    buf.push(len as u8);
    buf.extend_from_slice(&bytes[..len]);
}
