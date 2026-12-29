//! Shared Sony MDR protocol constants, domain state, and user actions.

/// Sony MDR V2 Bluetooth Classic RFCOMM Service UUID (WH-1000XM4/XM5/XM6, WF-1000XM4/XM5/XM6, LinkBuds, ULT).
pub const SERVICE_UUID_V2: &str = "956C7B26-D49A-4BA8-B03F-B17D393CB6E2";
/// Sony MDR V1 Bluetooth Classic RFCOMM Service UUID (WH-1000XM3, WF-1000XM3, older models).
pub const SERVICE_UUID_V1: &str = "96CC203E-5068-46AD-B32D-E316F5E069BA";
/// Sony MDR V2 BLE GATT Service UUID (XM5 / XM6 / LE Audio devices).
pub const SERVICE_UUID_BLE: &str = "5B833E20-6BC7-4802-8E9A-723CECA4BD8F";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProtocolVersion {
    #[default]
    Unknown,
    V1,
    V2,
}

use crate::i18n::tr;

impl ProtocolVersion {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => tr("감지 중...", "Detecting..."),
            Self::V1 => "MDR v1",
            Self::V2 => "MDR v2",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BluetoothDeviceEntry {
    pub name: String,
    pub mac: String,
    pub connected: bool,
    pub is_ble: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryReading {
    /// Percentage 0..=100 (0xFF means unknown/disconnected bud).
    pub level: u8,
    pub charging: bool,
    pub threshold: Option<u8>,
}

impl BatteryReading {
    pub fn is_valid(self) -> bool {
        self.level <= 100
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatteryState {
    pub single: Option<BatteryReading>,
    pub left: Option<BatteryReading>,
    pub right: Option<BatteryReading>,
    pub case: Option<BatteryReading>,
}

impl BatteryState {
    /// XM4 can report zero for the remote bud during a split Classic reconnect.
    /// A nonzero stereo reading is a prerequisite for changing the pair's mode.
    pub fn has_live_pair(&self) -> bool {
        [self.left, self.right].into_iter().all(|bud| {
            bud.is_some_and(|b| (1..=100).contains(&b.level) && !b.charging)
        })
    }

    pub fn has_any(&self) -> bool {
        self.single.is_some() || self.left.is_some() || self.right.is_some() || self.case.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryCareKind {
    /// MDR V2 Table 1 `PowerInquiredType::CARING_CHARGE` (0x0C)
    CaringChargeV2T1,
    /// MDR V2 Table 2 `PowerInquiredType::CARING_CHARGE_WITH_THRESHOLD` (0x01)
    CaringChargeWithThresholdV2T2 { threshold_pct: u8 },
    /// MDR V2 Table 1 `PowerInquiredType::BATTERY_SAFE_MODE` (0x0B)
    BatterySafeModeV2T1,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatteryCareState {
    pub supported: bool,
    pub kind: Option<BatteryCareKind>,
    pub enabled: bool,
    pub effect_active: Option<bool>,
    pub threshold_pct: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NcAsmMode {
    #[default]
    Off,
    NoiseCancelling,
    AmbientSound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoAmbientSensitivity {
    #[default]
    Standard,
    High,
    Low,
}

impl AutoAmbientSensitivity {
    pub fn from_v2_u8(v: u8) -> Self {
        match v {
            0x01 => Self::High,
            0x02 => Self::Low,
            _ => Self::Standard,
        }
    }

    pub fn to_v2_u8(self) -> u8 {
        match self {
            Self::Standard => 0x00,
            Self::High => 0x01,
            Self::Low => 0x02,
        }
    }

    pub fn label_ko(self) -> &'static str {
        match self {
            Self::Standard => tr("표준", "Standard"),
            Self::High => tr("높음", "High"),
            Self::Low => tr("낮음", "Low"),
        }
    }
}

/// Wire variant used by the connected device for NC/ASM commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NcAsmWireVariant {
    #[default]
    Unknown,
    /// V2 `0x17`: Dual NC + Seamless ASM (WH-1000XM4/XM5, WF-1000XM5)
    V2DualNcSeamless,
    /// V2 `0x19`: Dual NC + Seamless ASM + Noise Adaptation / Auto Ambient (WH/WF-1000XM5/XM6)
    V2DualNcSeamlessNa,
    /// V2 `0x15` / `0x16`: Mode NC/ASM with NcValue byte (WF-1000XM4 2.1.0 uses 0x15)
    V2ModeNcSwitchSeamless(u8),
    /// V2 `0x13` / `0x14`: NC On/Off + Seamless ASM
    V2NcOnOffSeamless(u8),
    /// V2 `0x22`: Ambient Sound Seamless only
    V2AsmSeamlessOnly,
    /// V1 `0x02`: NC + ASM (WH-1000XM3 etc.)
    V1NcAsm { nc_setting_type: u8 },
    /// V1 `0x01`: ASM only
    V1AsmOnly,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NcApplyStatus {
    #[default]
    Ready,
    Preview,
    Queued,
    Applying,
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NcAsmState {
    pub apply_status: NcApplyStatus,
    pub supported: bool,
    pub wire_variant: NcAsmWireVariant,
    pub mode: NcAsmMode,
    /// 0..=20 (20 = max pass-through)
    pub ambient_level: u8,
    pub max_ambient_level: u8,
    pub focus_on_voice: bool,
    pub supports_auto_ambient: bool,
    pub auto_ambient: bool,
    pub auto_ambient_sensitivity: AutoAmbientSensitivity,
    /// Wind noise reduction (V1 DUAL_SINGLE_OFF: SINGLE=1)
    pub supports_wind_reduction: bool,
    pub wind_noise_reduction: bool,
}

impl Default for NcAsmState {
    fn default() -> Self {
        Self {
            supported: false,
            apply_status: NcApplyStatus::Ready,
            wire_variant: NcAsmWireVariant::Unknown,
            mode: NcAsmMode::Off,
            ambient_level: 10,
            max_ambient_level: 20,
            focus_on_voice: false,
            supports_auto_ambient: false,
            auto_ambient: false,
            auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
            supports_wind_reduction: false,
            wind_noise_reduction: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpeakToChatSensitivity {
    #[default]
    Auto,
    High,
    Low,
}

impl SpeakToChatSensitivity {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0x01 => Self::High,
            0x02 => Self::Low,
            _ => Self::Auto,
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::Auto => 0x00,
            Self::High => 0x01,
            Self::Low => 0x02,
        }
    }

    pub fn label_ko(self) -> &'static str {
        match self {
            Self::Auto => tr("자동", "Auto"),
            Self::High => tr("높음", "High"),
            Self::Low => tr("낮음", "Low"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpeakToChatTimeout {
    Fast, // ~5s
    #[default]
    Mid, // ~15s
    Slow, // ~30s
    None, // Do not end automatically
}

impl SpeakToChatTimeout {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0x00 => Self::Fast,
            0x01 => Self::Mid,
            0x02 => Self::Slow,
            _ => Self::None,
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::Fast => 0x00,
            Self::Mid => 0x01,
            Self::Slow => 0x02,
            Self::None => 0x03,
        }
    }

    pub fn label_ko(self) -> &'static str {
        match self {
            Self::Fast => tr("짧음 (5초)", "Short (5s)"),
            Self::Mid => tr("표준 (15초)", "Standard (15s)"),
            Self::Slow => tr("김 (30초)", "Long (30s)"),
            Self::None => tr("자동 종료 안 함", "Do not close automatically"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpeakToChatState {
    pub supported: bool,
    pub is_type2: bool,
    pub enabled: bool,
    pub sensitivity: SpeakToChatSensitivity,
    pub timeout: SpeakToChatTimeout,
    pub voice_focus: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub mac: String,
    pub name: String,
    pub connected: bool,
    pub is_playback_device: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MultipointState {
    /// A missing Table 2 response is not evidence that multipoint is unsupported.
    pub capabilities_received: bool,
    pub route_received: bool,
    pub route_control: RouteControl,
    pub source_switch_received: bool,
    pub music_hand_over_received: bool,
    pub supported: bool,
    pub with_cod: bool,
    pub pairing_mode: bool,
    pub source_switch_supported: bool,
    /// Wire value `1` = free switching allowed, `0` = playback device fixed/locked.
    pub source_switch_enabled: bool,
    pub music_hand_over_supported: bool,
    /// Wire value `0` = automatic music handover enabled, `1` = disabled.
    pub music_hand_over_enabled: bool,
    /// Persisted MAC of the device the user locked playback to (restored on reconnect).
    pub locked_playback_mac: Option<String>,
    /// Local host Bluetooth MAC when connected over Classic RFCOMM (if known by the OS).
    pub local_mac: Option<String>,
    /// True when `0x37 0x00` shows a missing slot 1 or an unmatched playback ID
    /// (observed on WF-1000XM4 2.3.1 after switching from LE Audio to Classic).
    pub hidden_slot_suspected: bool,
    pub devices: Vec<PairedDevice>,
    pub last_switch_notice: Option<String>,
    pub last_switch_error: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RouteControl {
    #[default]
    Ready,
    Checking,
    Unavailable,
}

impl MultipointState {
    pub fn local_hidden(&self) -> bool {
        self.local_mac.as_deref().is_some_and(|local| {
            self.devices
                .iter()
                .any(|d| d.mac.eq_ignore_ascii_case(local) && !d.connected)
        })
    }

    pub fn can_unpair(&self, mac: &str) -> bool {
        self.supported && self.route_received
            && mac.len() == 17
            && mac.bytes().enumerate().all(|(i, b)| {
                if i % 3 == 2 { b == b':' } else { b.is_ascii_hexdigit() }
            })
            && !self.locked_playback_mac.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(mac))
            && !self.local_mac.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(mac))
            && self.devices.iter().any(|d| d.mac == mac && !d.connected && !d.is_playback_device)
    }

    pub fn lock_status_known(&self) -> bool {
        self.source_switch_supported
            && self.source_switch_received
            && (!self.music_hand_over_supported || self.music_hand_over_received)
    }

    pub fn hardware_locked(&self) -> bool {
        self.lock_status_known()
            && !self.source_switch_enabled
            && (!self.music_hand_over_supported || !self.music_hand_over_enabled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoPowerOffOption {
    #[default]
    Disable,
    Min5,
    Min15,
    Min30,
    Min60,
    Min180,
    WhenRemoved,
}

impl AutoPowerOffOption {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0x00 => Self::Min5,
            0x01 => Self::Min30,
            0x02 => Self::Min60,
            0x03 => Self::Min180,
            0x04 => Self::Min15,
            0x10 => Self::WhenRemoved,
            _ => Self::Disable,
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::Min5 => 0x00,
            Self::Min30 => 0x01,
            Self::Min60 => 0x02,
            Self::Min180 => 0x03,
            Self::Min15 => 0x04,
            Self::WhenRemoved => 0x10,
            Self::Disable => 0x11,
        }
    }

    pub fn label_ko(self) -> &'static str {
        match self {
            Self::Disable => tr("끄기 (자동 종료 안 함)", "Off (Do not turn off)"),
            Self::WhenRemoved => tr("헤드폰/이어폰 벗으면 자동 종료", "Off when headphones are taken off"),
            Self::Min5 => tr("5분 후", "After 5 min"),
            Self::Min15 => tr("15분 후", "After 15 min"),
            Self::Min30 => tr("30분 후", "After 30 min"),
            Self::Min60 => tr("1시간 후", "After 1 hour"),
            Self::Min180 => tr("3시간 후", "After 3 hours"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoPowerOffState {
    pub supported: bool,
    pub with_wearing_detection: bool,
    pub current: AutoPowerOffOption,
    pub last_selected: AutoPowerOffOption,
    pub candidates: Vec<AutoPowerOffOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPreset {
    AmbientSoundControl,
    VolumeControl,
    PlaybackControl,
    TrackControl,
    VoiceRecognition,
    GoogleAssistant,
    AmazonAlexa,
    QuickAccess,
    AmbientAndQuickAccess,
    NoFunction,
    Raw(u8),
}

impl TouchPreset {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0x00 => Self::AmbientSoundControl,
            0x10 => Self::VolumeControl,
            0x20 => Self::PlaybackControl,
            0x21 => Self::TrackControl,
            0x30 => Self::VoiceRecognition,
            0x31 => Self::GoogleAssistant,
            0x32 => Self::AmazonAlexa,
            0x35 => Self::AmbientAndQuickAccess,
            0x36 => Self::QuickAccess,
            0xFF => Self::NoFunction,
            other => Self::Raw(other),
        }
    }

    pub fn to_u8(self) -> u8 {
        match self {
            Self::AmbientSoundControl => 0x00,
            Self::VolumeControl => 0x10,
            Self::PlaybackControl => 0x20,
            Self::TrackControl => 0x21,
            Self::VoiceRecognition => 0x30,
            Self::GoogleAssistant => 0x31,
            Self::AmazonAlexa => 0x32,
            Self::AmbientAndQuickAccess => 0x35,
            Self::QuickAccess => 0x36,
            Self::NoFunction => 0xFF,
            Self::Raw(v) => v,
        }
    }

    pub fn label_ko(self) -> &'static str {
        match self {
            Self::AmbientSoundControl => tr("주변 사운드 제어", "Ambient Sound Control"),
            Self::VolumeControl => tr("볼륨 제어", "Volume Control"),
            Self::PlaybackControl => tr("재생 제어", "Playback Control"),
            Self::TrackControl => tr("트랙 제어", "Track Control"),
            Self::VoiceRecognition => tr("음성 인식", "Voice Assistant"),
            Self::GoogleAssistant => tr("Google 어시스턴트", "Google Assistant"),
            Self::AmazonAlexa => "Amazon Alexa",
            Self::QuickAccess => "Quick Access",
            Self::AmbientAndQuickAccess => tr("주변 사운드 + Quick Access", "Ambient Sound + Quick Access"),
            Self::NoFunction => tr("기능 없음 (비활성화)", "Not Assigned"),
            Self::Raw(_) => tr("기타 프리셋", "Other Preset"),
        }
    }

    pub fn common_presets() -> &'static [Self] {
        &[
            Self::AmbientSoundControl,
            Self::PlaybackControl,
            Self::VolumeControl,
            Self::VoiceRecognition,
            Self::QuickAccess,
            Self::NoFunction,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AmbientCycleMode {
    /// 노이즈 캔슬링 / 주변 사운드 / 끄기
    NcAsmOff = 0x01,
    /// 노이즈 캔슬링 / 주변 사운드
    NcAsm = 0x02,
    /// 노이즈 캔슬링 / 끄기
    NcOff = 0x03,
    /// 주변 사운드 / 끄기
    AsmOff = 0x04,
}

impl AmbientCycleMode {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x01 => Some(Self::NcAsmOff),
            0x02 => Some(Self::NcAsm),
            0x03 => Some(Self::NcOff),
            0x04 => Some(Self::AsmOff),
            _ => None,
        }
    }

    pub fn flags(self) -> (bool, bool, bool) {
        match self {
            Self::NcAsmOff => (true, true, true),
            Self::NcAsm => (true, true, false),
            Self::NcOff => (true, false, true),
            Self::AsmOff => (false, true, true),
        }
    }

    pub fn from_flags(nc: bool, asm: bool, off: bool) -> Option<Self> {
        match (nc, asm, off) {
            (true, true, true) => Some(Self::NcAsmOff),
            (true, true, false) => Some(Self::NcAsm),
            (true, false, true) => Some(Self::NcOff),
            (false, true, true) => Some(Self::AsmOff),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TouchSensorState {
    pub supported: bool,
    pub with_limitation: bool,
    /// Typically `[Left, Right]` for TWS or `[Single]` for over-ear headphones.
    pub presets: Vec<TouchPreset>,
    pub write_status: TouchWriteStatus,
    pub ambient_cycle_supported: bool,
    pub ambient_cycle: Option<AmbientCycleMode>,
    pub ambient_cycle_options: Vec<AmbientCycleMode>,
    pub ambient_cycle_action: u8,
    pub ambient_cycle_status: TouchWriteStatus,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TouchWriteStatus {
    #[default]
    Ready,
    Pending,
    Rejected,
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeneralSettingValue {
    Bool(bool),
    List {
        selected: usize,
        options: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneralSetting {
    /// Slot 0..=3 -> GENERAL_SETTING1..=4
    pub slot: u8,
    pub title: String,
    pub subtitle: String,
    pub value: GeneralSettingValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqPresetOption {
    pub id: u8,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EqualizerState {
    pub supported: bool,
    pub inquired_type: u8,
    pub band_count: u8,
    pub step_count: u8,
    pub preset_id: u8,
    pub bands: Vec<i8>,
    pub presets: Vec<EqPresetOption>,
}

impl EqualizerState {
    pub fn half_step(&self) -> i8 {
        let s = if self.step_count == 0 {
            13
        } else {
            self.step_count
        };
        (s / 2) as i8
    }

    pub fn preset_name(&self, id: u8) -> String {
        if let Some(found) = self.presets.iter().find(|p| p.id == id) {
            if !found.name.is_empty() {
                return found.name.clone();
            }
        }
        eq_preset_label(id).to_string()
    }
}

pub fn eq_preset_label(id: u8) -> &'static str {
    match id {
        0x00 => tr("끄기 (Off)", "Off"),
        0x01 => "Rock",
        0x02 => "Pop",
        0x03 => "Jazz",
        0x04 => "Dance",
        0x05 => "EDM",
        0x06 => "R&B / Hip-Hop",
        0x07 => "Acoustic",
        0x10 => "Bright",
        0x11 => "Excited",
        0x12 => "Mellow",
        0x13 => "Relaxed",
        0x14 => "Vocal",
        0x15 => "Treble Boost",
        0x16 => "Bass Boost",
        0x17 => "Speech",
        0x20 => "Game",
        0x30 => "Heavy",
        0x31 => "Clear",
        0x32 => "Hard",
        0x33 => "Soft",
        0xA0 => "Custom",
        0xA1 => "Custom 1",
        0xA2 => "Custom 2",
        0xA3 => "Custom 3",
        0xA4 => "Custom 4",
        0xA5 => "Custom 5",
        _ => tr("프리셋", "Preset"),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceGuidanceState {
    pub supported: bool,
    pub inquired_type: u8,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ConnectionPriority {
    Sound = 0,
    Reliability = 1,
    LowLatency = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceState {
    pub connected: bool,
    pub status_message: String,
    pub model_name: String,
    pub fw_version: String,
    pub audio_codec: String,
    pub connection_priority: Option<ConnectionPriority>,
    /// A live PC music link without a Sony settings session.
    pub audio_only: bool,
    /// Confirmed connection preference, independent of the current stream codec.
    pub le_audio: Option<bool>,
    /// True when the device officially advertises CLASSIC_ONLY_LE_CLASSIC_SETTING (0x42).
    pub le_audio_supported: bool,
    /// False while the device temporarily locks LE/Classic switching (e.g. bud in case / active call).
    pub le_audio_changeable: bool,
    pub le_audio_pending: Option<bool>,
    pub le_audio_failed: bool,
    /// True when connected in LE Audio Bridge mode (passive BLE battery/info monitoring
    /// with on-demand short Classic RFCOMM sync + automatic LE Audio restore).
    pub le_audio_bridge: bool,
    /// True when LE Audio and Classic RFCOMM coexist simultaneously for live control.
    pub le_audio_live: bool,
    /// True while a Classic RFCOMM sync/apply burst + LE Audio restore is in progress.
    pub le_audio_syncing: bool,
    /// WF-1000XM4 LE Audio bud MAC addresses `(right, left)` reported by T1 `41 00`.
    pub xm4_le_macs: Option<(String, String)>,
    pub protocol: ProtocolVersion,
    pub has_table2: bool,
    pub battery: BatteryState,
    pub battery_care: BatteryCareState,
    pub nc_asm: NcAsmState,
    pub equalizer: EqualizerState,
    pub dsee_supported: bool,
    pub dsee_enabled: bool,
    pub voice_guidance: VoiceGuidanceState,
    pub speak_to_chat: SpeakToChatState,
    pub multipoint: MultipointState,
    pub auto_power_off: AutoPowerOffState,
    pub wearing_pause_supported: bool,
    pub wearing_pause_enabled: bool,
    pub touch_sensor: TouchSensorState,
    pub general_settings: Vec<GeneralSetting>,
    pub power_off_supported: bool,
}

impl Default for DeviceState {
    fn default() -> Self {
        Self {
            connected: false,
            status_message: tr("연결되지 않음", "Not connected").to_string(),
            model_name: String::new(),
            fw_version: String::new(),
            audio_codec: String::new(),
            connection_priority: None,
            audio_only: false,
            le_audio: None,
            le_audio_supported: false,
            le_audio_changeable: true,
            le_audio_pending: None,
            le_audio_failed: false,
            le_audio_bridge: false,
            le_audio_live: false,
            le_audio_syncing: false,
            xm4_le_macs: None,
            protocol: ProtocolVersion::Unknown,
            has_table2: false,
            battery: BatteryState::default(),
            battery_care: BatteryCareState::default(),
            nc_asm: NcAsmState::default(),
            equalizer: EqualizerState::default(),
            dsee_supported: false,
            dsee_enabled: false,
            voice_guidance: VoiceGuidanceState::default(),
            speak_to_chat: SpeakToChatState::default(),
            multipoint: MultipointState::default(),
            auto_power_off: AutoPowerOffState::default(),
            wearing_pause_supported: false,
            wearing_pause_enabled: false,
            touch_sensor: TouchSensorState::default(),
            general_settings: Vec::new(),
            power_off_supported: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceAction {
    SetNcAsm {
        mode: NcAsmMode,
        ambient_level: u8,
        focus_on_voice: bool,
        auto_ambient: bool,
        auto_ambient_sensitivity: AutoAmbientSensitivity,
        wind_noise_reduction: bool,
    },
    SetEqPreset(u8),
    SetEqBands {
        preset_id: u8,
        bands: Vec<i8>,
    },
    SetDsee(bool),
    SetConnectionPriority(ConnectionPriority),
    SetVoiceGuidance(bool),
    SetBatteryCare {
        enabled: bool,
    },
    SetSpeakToChatEnabled(bool),
    SetSpeakToChatConfig {
        sensitivity: SpeakToChatSensitivity,
        timeout: SpeakToChatTimeout,
        voice_focus: bool,
    },
    SetLeAudio(bool),
    StartLeAudioPairing,
    SetPairingMode(bool),
    MultipointConnect(String),
    MultipointDisconnect(String),
    MultipointUnpair(String),
    MultipointSwitchPlayback(String),
    /// LE Audio fallback: disconnect blocking playback device, then auto-reconnect after ~4s.
    MultipointForceSwitch {
        blocking_mac: String,
    },
    /// Lock playback to a specific paired device MAC (`Some(mac)`), or unlock (`None`).
    /// Persisted across disconnects/reconnects.
    SetLockedPlaybackDevice(Option<String>),
    RefreshMultipoint,
    SetAutoPowerOff(AutoPowerOffOption),
    SetWearingPause(bool),
    SetTouchPresets(Vec<TouchPreset>),
    SetAmbientCycleMode(AmbientCycleMode),
    SetGeneralSettingBool {
        slot: u8,
        enabled: bool,
    },
    SetGeneralSettingList {
        slot: u8,
        index: u8,
    },
    RefreshBattery,
    PowerOffDevice,
}

/// Helper to read a 1-byte length-prefixed UTF-8 string used across Sony MDR packets.
pub fn read_prefixed_string(data: &[u8], offset: &mut usize) -> Option<String> {
    if *offset >= data.len() {
        return None;
    }
    let len = data[*offset] as usize;
    *offset += 1;
    if *offset + len > data.len() {
        return None;
    }
    let s = String::from_utf8_lossy(&data[*offset..*offset + len]).into_owned();
    *offset += len;
    Some(s)
}

pub fn audio_codec_label(code: u8) -> &'static str {
    match code {
        0x01 => "SBC",
        0x02 => "AAC",
        0x10 => "LDAC",
        0x20 => "aptX",
        0x21 => "aptX HD",
        0x30 => "LC3 (LE Audio)",
        // 0x00 = UNSETTLED (no active audio stream yet), 0xFE/0xFF = OUT_OF_RANGE/OTHER -> hide badge
        _ => "",
    }
}
