//! Stateful Sony MDR protocol session handling ARQ, handshake, and V1/V2 dispatch.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::frame::{pack_ack, pack_frame, DataType, Frame, FrameDecoder};
use crate::protocol::*;
use crate::v1::{self, OutgoingPacket};
use crate::v2;

/// Stop-and-wait ARQ timeout before retrying or advancing the TX queue.
const ACK_TIMEOUT: Duration = Duration::from_millis(1200);
/// Classic RFCOMM over a dual-ACL multipoint link can have 1.5–2.5s RTT while another host streams A2DP.
const ACK_TIMEOUT_RFCOMM: Duration = Duration::from_millis(2500);
const XM6_IDLE_INTERVAL: Duration = Duration::from_millis(2000);
const IDLE_SYNC_INTERVAL: Duration = Duration::from_secs(6);
// On the phone, the observed XM6 control link negotiated a 50 ms interval
// and peripheral latency 5. Even one wake interval can exceed 240 ms.
// Allow two such intervals and scheduling slack for a read/ACK exchange.
const fn xm6_status_timeout(android: bool) -> Duration {
    Duration::from_millis(if android { 750 } else { 240 })
}
const XM6_STATUS_TIMEOUT: Duration = xm6_status_timeout(cfg!(target_os = "android"));
const MAX_RETRIES: u8 = 2;

#[derive(Debug)]
struct InFlight {
    packet: OutgoingPacket,
    seq: u8,
    sent_at: Instant,
    retries: u8,
}

#[derive(Debug)]
struct PendingSwitchVerify {
    target_mac: String,
    target_name: String,
    sent_at: Option<Instant>,
    query_sent: bool,
}

/// On WF-1000XM6 a secondary GATT endpoint can echo a SET in its own
/// GET response even though the primary never changed. Wait for 0x69.
struct PendingNc {
    packet: OutgoingPacket,
    requested: Instant,
    retried: bool,
}

struct LeSwitch {
    sent: Instant,
    awaiting_alert: bool,
    restore_alert: bool,
    queried: bool,
}

struct PendingTouch {
    presets: Vec<TouchPreset>,
    query: Option<(u8, Option<Instant>)>,
}

fn is_idle_status_read(packet: &OutgoingPacket) -> bool {
    matches!(
        (packet.data_type, packet.payload.as_slice()),
        (DataType::DataMdr, [v2::t1::cmd::NCASM_GET_PARAM, _])
            | (DataType::DataMdrNo2, [v2::t2::cmd::PERI_GET_PARAM, _])
    )
}

fn touch_write_type(packet: &OutgoingPacket) -> Option<u8> {
    match (packet.data_type, packet.payload.as_slice()) {
        (
            DataType::DataMdr,
            [v2::t1::cmd::SYSTEM_SET_PARAM, inq, ..],
        ) if matches!(
            *inq,
            v2::t1::system::ASSIGNABLE_SETTINGS | v2::t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION
        ) => Some(*inq),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum PartialLock {
    RecheckAt(Instant),
    Reading,
    AwaitTarget,
}

pub struct MdrSession {
    secondary_ble: bool,
    ble: bool,
    priority_request: Option<(ConnectionPriority, Instant, u8)>,
    le_switch: Option<LeSwitch>,
    pending_le: Option<(bool, Instant)>,
    pending_nc: Option<PendingNc>,
    pending_touch: Option<PendingTouch>,
    pending_ambient_cycle: Option<(AmbientCycleMode, Instant)>,
    mp_prompt: Option<(u8, Instant)>,
    mp_restart: Option<Instant>,
    pending_route: Option<(DeviceAction, Instant)>,
    pub state: DeviceState,
    decoder: FrameDecoder,
    tx_seq: u8,
    tx_queue: VecDeque<OutgoingPacket>,
    in_flight: Option<InFlight>,
    support_v1: [bool; 256],
    support_v2_t1: [bool; 256],
    support_v2_t2: [bool; 256],
    pending_reconnect: Option<(String, Instant)>,
    pending_switch_verify: Option<PendingSwitchVerify>,
    pending_lock_after_switch: Option<(String, Instant)>,
    pending_lock_verify: Option<Instant>,
    // XM6 can briefly report the other source between videos.
    takeover_probe: Option<(String, Instant, bool)>,
    partial_lock: Option<PartialLock>,
    lock_switch_blocked_until: Option<Instant>,
    last_lock_enforce: Option<Instant>,
    last_force_handoff: Option<Instant>,
    last_multipoint_poll: Instant,
    last_control_ack: Instant,
    handshake_deadline: Option<Instant>,
    table2_retry_at: Option<Instant>,
    check_saved_lock: bool,
    interrupted_lock: bool,
    persisted_locked_mac: Option<String>,
    local_bt_mac: Option<String>,
    consecutive_ack_timeouts: u8,
    last_rx_data: Option<(u8, u8, Vec<u8>)>,
    background: bool,
}

impl Default for MdrSession {
    fn default() -> Self {
        Self::new()
    }
}

impl MdrSession {
    pub fn new() -> Self {
        Self {
            state: DeviceState::default(),
            secondary_ble: false,
            ble: false,
            priority_request: None,
            le_switch: None,
            pending_le: None,
            pending_nc: None,
            pending_touch: None,
            pending_ambient_cycle: None,
            mp_prompt: None,
            mp_restart: None,
            pending_route: None,
            decoder: FrameDecoder::new(),
            tx_seq: 0,
            tx_queue: VecDeque::new(),
            in_flight: None,
            support_v1: [false; 256],
            support_v2_t1: [false; 256],
            support_v2_t2: [false; 256],
            pending_reconnect: None,
            pending_switch_verify: None,
            pending_lock_after_switch: None,
            pending_lock_verify: None,
            takeover_probe: None,
            partial_lock: None,
            lock_switch_blocked_until: None,
            last_lock_enforce: None,
            last_force_handoff: None,
            last_multipoint_poll: Instant::now(),
            last_control_ack: Instant::now(),
            handshake_deadline: None,
            table2_retry_at: None,
            check_saved_lock: false,
            interrupted_lock: false,
            persisted_locked_mac: None,
            local_bt_mac: None,
            consecutive_ack_timeouts: 0,
            last_rx_data: None,
            background: false,
        }
    }

    fn ack_timeout(&self) -> Duration {
        if self.ble {
            ACK_TIMEOUT
        } else {
            ACK_TIMEOUT_RFCOMM
        }
    }

    fn ack_timeout_limit(&self) -> u8 {
        if self.ble { 3 } else { 5 }
    }

    /// True when the remote Bluetooth GATT/RFCOMM link has dropped ACKs repeatedly (e.g. TWS bud role switch).
    pub fn link_unresponsive(&self) -> bool {
        // The protocol query is alone in the queue. Once it expires there
        // are no periodic polls to trigger two more timeouts. An ACK without
        // protocol information must also be bounded.
        if self.state.protocol == ProtocolVersion::Unknown
            && self.handshake_deadline.is_some_and(|deadline| {
                self.consecutive_ack_timeouts > 0 || Instant::now() >= deadline
            })
        {
            return true;
        }
        // Give a user request queued during the final idle timeout a chance
        // to restore primary control before starting passive recovery.
        self.consecutive_ack_timeouts >= self.ack_timeout_limit() && self.pending_nc.is_none()
    }

    /// Inject the persisted locked playback device MAC (survives app restarts & reconnects).
    pub fn set_persisted_locked_mac(&mut self, mac: Option<String>) {
        self.interrupted_lock = false;
        self.partial_lock = None;
        self.takeover_probe = None;
        self.persisted_locked_mac = mac.clone();
        self.state.multipoint.locked_playback_mac = mac;
        self.last_lock_enforce = None;
        self.lock_switch_blocked_until = None;
    }

    /// Record the local host's Classic Bluetooth adapter MAC when using Classic RFCOMM.
    pub fn set_local_bt_mac(&mut self, mac: Option<String>) {
        self.local_bt_mac = mac.clone();
        self.state.multipoint.local_mac = mac;
    }

    pub fn is_idle(&self) -> bool {
        self.in_flight.is_none() && self.tx_queue.is_empty()
    }

    /// Only an existing primary XM6 session with a saved target may monitor
    /// playback changes. Never claim another host's control connection.
    pub fn monitors_xm6_lock(&self) -> bool {
        self.state.connected && self.is_xm6() && !self.secondary_ble
            && self.state.protocol == ProtocolVersion::V2
            && self.state.multipoint.supported
            && self.state.multipoint.locked_playback_mac.is_some()
    }

    /// The Android background read normally blocks for 5 seconds. The
    /// takeover confirmation expires in 2 seconds, even with an empty TX queue.
    pub fn lock_timer_pending(&self) -> bool {
        self.takeover_probe.is_some()
            || matches!(self.partial_lock, Some(PartialLock::RecheckAt(_)))
            || self.pending_lock_after_switch.is_some()
            || self.pending_lock_verify.is_some()
            || self.pending_switch_verify.is_some()
            || self.pending_reconnect.is_some()
    }

    fn enqueue_hw_lock(&mut self, locked: bool) {
        // Sony MessageMdrV2OnOffSettingValue: 0x00 = ON, 0x01 = OFF.
        // - SOURCE_SWITCH_CONTROL (sourceKeeping): 0x00 = ON (locked), 0x01 = OFF (free)
        // - MUSIC_HAND_OVER_SETTING (isOn):        0x01 = OFF (block handover), 0x00 = ON (allow handover)
        let ssc_v = if locked { 0x00 } else { 0x01 };
        let mho_v = if locked { 0x01 } else { 0x00 };
        if self.state.multipoint.source_switch_supported {
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdrNo2,
                payload: vec![
                    v2::t2::cmd::PERI_SET_PARAM,
                    v2::t2::peri::SOURCE_SWITCH_CONTROL,
                    ssc_v,
                ],
            });
        }
        if self.state.multipoint.music_hand_over_supported {
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdrNo2,
                payload: vec![
                    v2::t2::cmd::PERI_SET_PARAM,
                    v2::t2::peri::MUSIC_HAND_OVER_SETTING,
                    mho_v,
                ],
            });
        }
    }

    pub fn reset(&mut self) {
        self.interrupted_lock = false;
        self.partial_lock = None;
        self.takeover_probe = None;
        self.state = DeviceState::default();
        self.pending_touch = None;
        self.pending_ambient_cycle = None;
        self.priority_request = None;
        self.mp_prompt = None;
        self.mp_restart = None;
        self.le_switch = None;
        self.pending_le = None;
        self.pending_nc = None;
        self.pending_route = None;
        self.secondary_ble = false;
        self.ble = false;
        self.decoder.clear();
        self.tx_seq = 0;
        self.tx_queue.clear();
        self.in_flight = None;
        self.support_v1.fill(false);
        self.support_v2_t1.fill(false);
        self.support_v2_t2.fill(false);
        self.pending_reconnect = None;
        self.pending_switch_verify = None;
        self.pending_lock_after_switch = None;
        self.pending_lock_verify = None;
        self.lock_switch_blocked_until = None;
        self.last_lock_enforce = None;
        self.last_force_handoff = None;
        self.last_multipoint_poll = Instant::now();
        self.last_control_ack = self.last_multipoint_poll;
        self.consecutive_ack_timeouts = 0;
        self.last_rx_data = None;
        self.state.multipoint.locked_playback_mac = self.persisted_locked_mac.clone();
        self.state.multipoint.local_mac = self.local_bt_mac.clone();
        self.check_saved_lock = self.persisted_locked_mac.is_some();
        self.handshake_deadline = None;
        self.table2_retry_at = None;
    }

    /// Begin a new connection handshake. Returns initial wire bytes to transmit.
    pub fn start_handshake(&mut self, transport_label: &str) -> Vec<Vec<u8>> {
        self.reset();
        self.ble = transport_label.contains("BLE");
        let hs_secs = if self.ble { 4 } else { 8 };
        self.handshake_deadline = Some(Instant::now() + Duration::from_secs(hs_secs));
        self.state.connected = true;
        self.state.status_message = if crate::i18n::is_ko() {
            format!("핸드셰이크 중 ({transport_label})...")
        } else {
            format!("Handshaking ({transport_label})...")
        };
        self.enqueue(OutgoingPacket {
            data_type: DataType::DataMdr,
            payload: vec![v2::t1::cmd::CONNECT_GET_PROTOCOL_INFO, 0x00],
        });
        self.pump_tx()
    }

    pub fn set_secondary_ble(&mut self, secondary: bool) {
        self.interrupted_lock = false;
        self.partial_lock = None;
        self.takeover_probe = None;
        self.secondary_ble = secondary;
    }

    pub fn note_lock_timeout(&mut self) {
        self.interrupted_lock = self.ble && !self.secondary_ble && self.check_saved_lock;
    }

    /// Pause idle BLE status polling while the mobile UI is backgrounded, and
    /// immediately trigger a fresh sync when returning to the foreground.
    pub fn set_background(&mut self, background: bool) -> Vec<Vec<u8>> {
        let was_bg = self.background;
        self.background = background;
        if was_bg && !background && self.state.connected && self.state.protocol == ProtocolVersion::V2 {
            let now = Instant::now();
            self.last_multipoint_poll = now;
            self.last_control_ack = now;
            if self.is_idle() && self.consecutive_ack_timeouts < self.ack_timeout_limit() {
                if self.state.nc_asm.supported {
                    self.enqueue_nc_status();
                }
                if self.state.multipoint.supported {
                    let refresh =
                        v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state);
                    for p in refresh {
                        self.enqueue(p);
                    }
                }
                return self.pump_tx();
            }
        }
        Vec::new()
    }

    pub fn expecting_mp_restart(&self) -> bool {
        self.mp_restart.is_some_and(|sent| sent.elapsed() < Duration::from_secs(3))
    }

    pub fn has_pending_mp_prompt(&self) -> bool {
        self.mp_prompt.is_some()
    }

    /// Never reclaim an established session after losing the control channel.
    /// The OS audio connection can outlive it, including on the XM6 over GATT.
    pub fn yield_on_control_loss(&self) -> bool {
        self.state.protocol != ProtocolVersion::Unknown
    }

    // Multipoint is a Table 2 feature on both Classic RFCOMM and BLE.
    // It can be reported before the noise-control capability arrives.
    fn is_xm6(&self) -> bool {
        self.state.model_name.eq_ignore_ascii_case("WF-1000XM6")
    }

    pub fn is_xm6_ble(&self) -> bool {
        self.ble
            && self.is_xm6()
            && self.state.nc_asm.wire_variant == NcAsmWireVariant::V2DualNcSeamlessNa
    }

    /// Claim the primary endpoint only on user input. Two idle hosts
    /// repeatedly reclaiming the same GATT subscription would fight forever.
    pub fn needs_primary_control(&self) -> bool {
        if self.secondary_ble && (self.pending_route.is_some() || self.pending_le.is_some()) {
            return true;
        }
        self.pending_nc.as_ref().is_some_and(|nc| {
            !nc.retried
                && (self.secondary_ble || nc.requested.elapsed() >= Duration::from_millis(1100))
        })
    }

    fn discard_nc_writes(&mut self) {
        let is_nc = |p: &OutgoingPacket| {
            p.data_type == DataType::DataMdr
                && p.payload.first() == Some(&v2::t1::cmd::NCASM_SET_PARAM)
        };
        self.tx_queue.retain(|p| !is_nc(p));
        // Keep the ACK slot until it is answered or expires, but never
        // retransmit a superseded or expired sound setting.
        if let Some(tx) = self.in_flight.as_mut().filter(|tx| is_nc(&tx.packet)) {
            tx.retries = MAX_RETRIES;
        }
    }

    /// The peer is the other endpoint of the same pair. Renew only the
    /// transport sequence, retaining capabilities, playback lock and timers.
    pub fn rebind_xm6(&mut self, secondary: bool) -> Vec<Vec<u8>> {
        self.interrupted_lock = false;
        self.partial_lock = None;
        self.takeover_probe = None;
        self.secondary_ble = secondary;
        if self.pending_touch.take().is_some() {
            self.tx_queue.retain(|packet| touch_write_type(packet).is_none());
            self.state.touch_sensor.write_status = TouchWriteStatus::Unconfirmed;
        }
        if self.state.protocol == ProtocolVersion::Unknown {
            self.handshake_deadline = Some(Instant::now() + Duration::from_secs(4));
        }
        self.state.multipoint.route_received = false;
        self.state.multipoint.source_switch_received = false;
        self.state.multipoint.music_hand_over_received = false;
        if secondary && (self.pending_route.is_some() || self.pending_le.is_some()) {
            self.reject_pending_route();
        }
        self.priority_request = None;
        self.mp_prompt = None;
        // A partially transmitted LE/Classic switch belongs to the old endpoint.
        let is_le_write = |packet: &OutgoingPacket| {
            packet.data_type == DataType::DataMdr
                && matches!(
                    packet.payload.as_slice(),
                    [
                        v2::t1::cmd::LEA_SET_PARAM,
                        v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING,
                        ..
                    ] | [v2::t1::cmd::AUDIO_SET_PARAM, 0x05, ..]
                        | [v2::t1::cmd::ALERT_SET_STATUS, v2::t1::alert::FIXED_MESSAGE, ..]
                        | [
                            v2::t1::cmd::ALERT_SET_PARAM,
                            v2::t1::alert::FIXED_MESSAGE | v2::t1::alert::FLEXIBLE_MESSAGE,
                            ..
                        ]
                )
        };
        let le_interrupted = self.le_switch.is_some()
            || self
                .in_flight
                .as_ref()
                .is_some_and(|f| is_le_write(&f.packet))
            || self.tx_queue.iter().any(is_le_write);
        if le_interrupted {
            self.tx_queue.retain(|p| !is_le_write(p));
            self.le_switch = None;
            if self.pending_le.is_none() && self.state.le_audio_pending.take().is_some() {
                self.state.le_audio_failed = true;
            }
        }
        // A partially transmitted switch/lock sequence belongs to the old
        // endpoint. Never finish it on a different bud with a different route.
        let is_route_write = |packet: &OutgoingPacket| {
            packet.data_type == DataType::DataMdrNo2
                && matches!(
                    packet.payload.as_slice(),
                    [
                        v2::t2::cmd::PERI_SET_PARAM | v2::t2::cmd::PERI_SET_EXTENDED_PARAM,
                        v2::t2::peri::SOURCE_SWITCH_CONTROL | v2::t2::peri::MUSIC_HAND_OVER_SETTING,
                        ..
                    ]
                )
        };
        let interrupted = self
            .in_flight
            .as_ref()
            .is_some_and(|f| is_route_write(&f.packet))
            || self.tx_queue.iter().any(is_route_write);
        if interrupted || (secondary && self.pending_lock_after_switch.is_some()) {
            self.tx_queue.retain(|p| !is_route_write(p));
            self.pending_switch_verify = None;
            self.pending_lock_after_switch = None;
            self.pending_lock_verify = None;
            self.last_lock_enforce = None;
            if self.pending_route.is_none() {
                self.state.multipoint.route_control = RouteControl::Unavailable;
            }
        }
        self.check_saved_lock = self.state.multipoint.locked_playback_mac.is_some()
            && self.pending_switch_verify.is_none()
            && self.pending_lock_after_switch.is_none();
        self.decoder.clear();
        self.tx_seq = 0;
        self.in_flight = None;
        self.last_rx_data = None;
        self.consecutive_ack_timeouts = 0;
        self.last_multipoint_poll = Instant::now();
        self.last_control_ack = self.last_multipoint_poll;
        self.discard_nc_writes();
        if secondary && self.pending_nc.take().is_some() {
            self.state.nc_asm.apply_status = NcApplyStatus::Unconfirmed;
        }
        if let Some(nc) = &mut self.pending_nc {
            nc.retried = true;
            nc.requested = Instant::now();
            self.tx_queue.push_front(nc.packet.clone());
        }
        self.tx_queue.push_front(OutgoingPacket {
            data_type: DataType::DataMdr,
            payload: vec![v2::t1::cmd::CONNECT_GET_PROTOCOL_INFO, 0x00],
        });
        self.pump_tx()
    }

    pub fn reject_pending_route(&mut self) {
        if self.pending_route.take().is_some() {
            self.state.multipoint.route_control = RouteControl::Unavailable;
        }
        if self.pending_le.take().is_some() {
            self.state.le_audio_pending = None;
            self.state.le_audio_failed = true;
        }
    }

    /// A secondary XM6 bud can acknowledge a lock for a different device than
    /// the primary. Encode the action only after reading the primary's route.
    fn resume_pending_route(&mut self) -> Vec<Vec<u8>> {
        let Some((_, started)) = self.pending_route.as_ref() else {
            return Vec::new();
        };
        if started.elapsed() >= Duration::from_secs(6) {
            self.reject_pending_route();
            return Vec::new();
        }
        let mp = &self.state.multipoint;
        if self.secondary_ble || !mp.route_received || !mp.lock_status_known() {
            return Vec::new();
        }
        let (action, _) = self.pending_route.take().unwrap();
        if let DeviceAction::MultipointSwitchPlayback(mac)
        | DeviceAction::SetLockedPlaybackDevice(Some(mac)) = &action
        {
            let Some(target) = mp.devices.iter().find(|d| d.connected && d.mac == *mac) else {
                self.state.multipoint.route_control = RouteControl::Unavailable;
                return Vec::new();
            };
            if target.is_playback_device
                && matches!(action, DeviceAction::MultipointSwitchPlayback(_))
            {
                self.state.multipoint.route_control = RouteControl::Ready;
                return Vec::new();
            }
        }
        self.apply_action(action)
    }

    /// Apply a user action. Only display confirmed XM6 sound settings.
    pub fn apply_action(&mut self, action: DeviceAction) -> Vec<Vec<u8>> {
        if matches!(action, DeviceAction::SetLockedPlaybackDevice(_)
            | DeviceAction::MultipointSwitchPlayback(_) | DeviceAction::MultipointForceSwitch { .. }
            | DeviceAction::MultipointDisconnect(_))
        {
            self.interrupted_lock = false;
            self.partial_lock = None;
            self.takeover_probe = None;
        }
        if matches!(&action, DeviceAction::SetTouchPresets(_)) && self.pending_touch.is_some() {
            return Vec::new();
        }
        if let DeviceAction::MultipointUnpair(mac) = &action {
            if !self.state.multipoint.can_unpair(mac) || self.pending_reconnect.is_some() {
                return Vec::new();
            }
        }
        if self.ble
            && self.state.model_name.eq_ignore_ascii_case("WF-1000XM6")
            && matches!(
                action,
                DeviceAction::MultipointSwitchPlayback(_)
                    | DeviceAction::MultipointUnpair(_)
                    | DeviceAction::SetLockedPlaybackDevice(_)
            )
        {
            if self.secondary_ble || self.pending_route.is_some() {
                self.pending_route = Some((action, Instant::now()));
                self.state.multipoint.route_control = RouteControl::Checking;
                return Vec::new();
            }
            self.state.multipoint.route_control = RouteControl::Ready;
        }
        // Encode wire packets BEFORE optimistic mutation so pre-action hardware flags
        // (e.g. source_switch_enabled / music_hand_over_enabled) are inspected accurately.
        let pkts = match self.state.protocol {
            ProtocolVersion::V1 => v1::encode_v1_action(&action, &self.state),
            ProtocolVersion::V2 | ProtocolVersion::Unknown => {
                v2::encode_v2_action(&action, &self.state)
            }
        };

        if let DeviceAction::SetConnectionPriority(target) = &action {
            if pkts.is_empty() || self.priority_request.is_some() || self.le_switch.is_some() {
                return Vec::new();
            }
            self.priority_request = Some((*target, Instant::now(), 0));
        }
        if let DeviceAction::SetLeAudio(target) = &action {
            if pkts.is_empty() || self.priority_request.is_some() {
                return Vec::new();
            }
            if self.ble && self.secondary_ble {
                self.pending_le = Some((*target, Instant::now()));
                self.state.le_audio_pending = Some(*target);
                self.state.le_audio_failed = false;
                return Vec::new();
            }
            self.state.le_audio_pending = Some(*target);
            self.state.le_audio_failed = false;
        }
        if matches!(&action, DeviceAction::StartLeAudioPairing) {
            if pkts.is_empty() || self.priority_request.is_some() {
                return Vec::new();
            }
            self.state.le_audio_pending = Some(true);
            self.state.le_audio_failed = false;
        }

        if self.is_xm6_ble() && matches!(action, DeviceAction::SetNcAsm { .. }) {
            if let Some(packet) = pkts.first() {
                // Coalesce slider changes, never replay superseded modes.
                self.discard_nc_writes();
                self.pending_nc = Some(PendingNc {
                    packet: packet.clone(),
                    requested: Instant::now(),
                    retried: false,
                });
                self.state.nc_asm.apply_status = NcApplyStatus::Applying;
                if !self.secondary_ble {
                    self.tx_queue.push_front(packet.clone());
                }
                return self.pump_tx();
            }
        }

        // Optimistic update for responsive UX
        match &action {
            DeviceAction::SetNcAsm {
                mode,
                ambient_level,
                focus_on_voice,
                auto_ambient,
                auto_ambient_sensitivity,
                wind_noise_reduction,
            } => {
                self.state.nc_asm.mode = *mode;
                self.state.nc_asm.ambient_level = *ambient_level;
                self.state.nc_asm.focus_on_voice = *focus_on_voice;
                self.state.nc_asm.auto_ambient = *auto_ambient;
                self.state.nc_asm.auto_ambient_sensitivity = *auto_ambient_sensitivity;
                self.state.nc_asm.wind_noise_reduction = *wind_noise_reduction;
                self.last_multipoint_poll = Instant::now();
            }
            DeviceAction::SetEqPreset(id) => {
                self.state.equalizer.preset_id = *id;
            }
            DeviceAction::SetEqBands { preset_id, bands } => {
                self.state.equalizer.preset_id = *preset_id;
                self.state.equalizer.bands = bands.clone();
            }
            DeviceAction::SetDsee(enabled) => {
                self.state.dsee_enabled = *enabled;
            }
            DeviceAction::SetVoiceGuidance(enabled) => {
                self.state.voice_guidance.enabled = *enabled;
            }
            DeviceAction::SetBatteryCare { enabled } => {
                self.state.battery_care.enabled = *enabled;
            }
            DeviceAction::SetSpeakToChatEnabled(enabled) => {
                self.state.speak_to_chat.enabled = *enabled;
            }
            DeviceAction::SetSpeakToChatConfig {
                sensitivity,
                timeout,
                voice_focus,
            } => {
                self.state.speak_to_chat.sensitivity = *sensitivity;
                self.state.speak_to_chat.timeout = *timeout;
                self.state.speak_to_chat.voice_focus = *voice_focus;
            }
            DeviceAction::SetPairingMode(enable) => {
                self.state.multipoint.pairing_mode = *enable;
            }
            DeviceAction::MultipointSwitchPlayback(mac) => {
                self.check_saved_lock = false;
                // Switching to another device releases any lock pinned to a different device.
                if self.state.multipoint.locked_playback_mac.as_deref() != Some(mac.as_str()) {
                    self.persisted_locked_mac = None;
                    self.state.multipoint.locked_playback_mac = None;
                }
                self.pending_lock_after_switch = None;
                let target_name = self
                    .state
                    .multipoint
                    .devices
                    .iter()
                    .find(|d| d.mac == *mac)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| mac.clone());
                self.pending_switch_verify = Some(PendingSwitchVerify {
                    target_mac: mac.clone(),
                    target_name: target_name.clone(),
                    sent_at: None,
                    query_sent: false,
                });
                self.state.multipoint.last_switch_notice = Some(if crate::i18n::is_ko() {
                    format!("{target_name} 기기로 전환을 확인하는 중...")
                } else {
                    format!("Confirming switch to {target_name}...")
                });
                self.state.multipoint.last_switch_error = false;
            }
            DeviceAction::MultipointDisconnect(_) => {
                self.pending_switch_verify = None;
                self.pending_reconnect = None;
                self.pending_lock_after_switch = None;
                self.state.multipoint.last_switch_notice = None;
                self.state.multipoint.last_switch_error = false;
            }
            DeviceAction::MultipointForceSwitch { blocking_mac } => {
                self.pending_switch_verify = None;
                self.pending_reconnect =
                    Some((blocking_mac.clone(), Instant::now() + Duration::from_secs(4)));
                self.state.multipoint.last_switch_error = false;
                self.state.multipoint.last_switch_notice = Some(
                    crate::i18n::tr(
                        "기존 재생 기기 연결을 잠시 해제해 전환 중입니다. 4초 후 자동으로 다시 연결됩니다.",
                        "Briefly disconnecting the active device to switch. It will reconnect automatically in 4s.",
                    )
                    .to_string(),
                );
            }
            DeviceAction::SetLockedPlaybackDevice(mac_opt) => {
                self.check_saved_lock = false;
                self.pending_switch_verify = None;
                self.pending_lock_after_switch = None;
                self.lock_switch_blocked_until = None;
                self.persisted_locked_mac = mac_opt.clone();
                self.state.multipoint.locked_playback_mac = mac_opt.clone();
                self.state.multipoint.last_switch_error = false;
                self.state.multipoint.last_switch_notice = None;
                match mac_opt {
                    Some(mac) => {
                        let already_active = self
                            .state
                            .multipoint
                            .devices
                            .iter()
                            .any(|d| d.mac == *mac && d.is_playback_device);
                        if already_active {
                            self.state.multipoint.source_switch_received = false;
                            self.state.multipoint.music_hand_over_received = false;
                            self.last_lock_enforce = Some(Instant::now());
                            self.pending_lock_verify =
                                Some(Instant::now() + Duration::from_millis(350));
                        } else {
                            // 2-stage switch-then-lock: v2::encode_v2_action unlocked SSC+MHO and sent 0x3C.
                            // Confirm the actual route before locking it.
                            let target_name = self
                                .state
                                .multipoint
                                .devices
                                .iter()
                                .find(|d| d.mac == *mac)
                                .map(|d| d.name.clone())
                                .unwrap_or_else(|| mac.clone());
                            self.state.multipoint.source_switch_received = false;
                            self.state.multipoint.music_hand_over_received = false;
                            self.pending_lock_after_switch =
                                Some((mac.clone(), Instant::now() + Duration::from_millis(1200)));
                            self.pending_switch_verify = Some(PendingSwitchVerify {
                                target_mac: mac.clone(),
                                target_name: target_name.clone(),
                                sent_at: None,
                                query_sent: false,
                            });
                            self.state.multipoint.last_switch_notice =
                                Some(if crate::i18n::is_ko() {
                                    format!("{target_name} 기기로 전환 후 잠금 적용 중...")
                                } else {
                                    format!("Switching to {target_name} and applying lock...")
                                });
                        }
                    }
                    None => {
                        self.state.multipoint.source_switch_received = false;
                        self.state.multipoint.music_hand_over_received = false;
                        self.last_lock_enforce = Some(Instant::now());
                        self.pending_lock_verify =
                            Some(Instant::now() + Duration::from_millis(350));
                    }
                }
            }
            DeviceAction::SetAutoPowerOff(opt) => {
                self.state.auto_power_off.current = *opt;
                if *opt != AutoPowerOffOption::Disable {
                    self.state.auto_power_off.last_selected = *opt;
                }
            }
            DeviceAction::SetWearingPause(enabled) => {
                self.state.wearing_pause_enabled = *enabled;
            }
            DeviceAction::SetTouchPresets(presets) => {
                if self.state.protocol == ProtocolVersion::V2 {
                    if presets.is_empty() || presets.len() != self.state.touch_sensor.presets.len() {
                        return Vec::new();
                    }
                    self.state.touch_sensor.write_status = TouchWriteStatus::Pending;
                    self.pending_touch = Some(PendingTouch {
                        presets: presets.clone(),
                        query: None,
                    });
                } else {
                    self.state.touch_sensor.presets = presets.clone();
                }
            }
            DeviceAction::SetAmbientCycleMode(mode) => {
                if pkts.is_empty() {
                    return Vec::new();
                }
                self.pending_ambient_cycle = Some((*mode, Instant::now()));
                self.state.touch_sensor.ambient_cycle = Some(*mode);
                self.state.touch_sensor.ambient_cycle_status = TouchWriteStatus::Pending;
            }
            DeviceAction::SetGeneralSettingBool { slot, enabled } => {
                if pkts.is_empty() { return Vec::new(); }
                if let Some(gs) = self
                    .state
                    .general_settings
                    .iter_mut()
                    .find(|g| g.slot == *slot)
                {
                    if let GeneralSettingValue::Bool(b) = &mut gs.value {
                        *b = *enabled;
                    }
                }
            }
            DeviceAction::SetGeneralSettingList { slot, index } => {
                if let Some(gs) = self
                    .state
                    .general_settings
                    .iter_mut()
                    .find(|g| g.slot == *slot)
                {
                    if let GeneralSettingValue::List { selected, .. } = &mut gs.value {
                        *selected = *index as usize;
                    }
                }
            }
            _ => {}
        }

        if matches!(
            &action,
            DeviceAction::MultipointSwitchPlayback(_) | DeviceAction::SetLockedPlaybackDevice(_)
        ) {
            self.enqueue_route_priority(pkts);
        } else {
            for p in pkts {
                self.enqueue(p);
            }
        }
        self.pump_tx()
    }

    /// Feed raw incoming bytes from Bluetooth RFCOMM/BLE. Returns wire frames to send back (ACKs + queued requests).
    pub fn on_bytes_received(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut to_send = Vec::new();
        for res in self.decoder.push(bytes) {
            match res {
                Ok(frame) => {
                    let replies = self.handle_frame(frame);
                    to_send.extend(replies);
                }
                Err(e) => {
                    log::warn!("MDR frame decode error: {e}");
                }
            }
        }
        to_send.extend(self.resume_pending_route());
        to_send.extend(self.pump_tx());
        to_send
    }

    /// Periodic tick to handle ARQ timeouts/retries, scheduled lock checks, and live multipoint sync.
    pub fn poll_timeout(&mut self) -> Vec<Vec<u8>> {
        if self
            .pending_touch
            .as_ref()
            .and_then(|pending| pending.query)
            .is_some_and(|(_, sent)| sent.is_some_and(|sent| sent.elapsed() >= Duration::from_secs(8)))
        {
            self.pending_touch = None;
        self.pending_ambient_cycle = None;
            self.state.touch_sensor.write_status = TouchWriteStatus::Unconfirmed;
        }
        if self
            .pending_ambient_cycle
            .is_some_and(|(_, sent)| sent.elapsed() >= Duration::from_secs(6))
        {
            self.pending_ambient_cycle = None;
            self.state.touch_sensor.ambient_cycle_status = TouchWriteStatus::Unconfirmed;
        }
        if self
            .pending_le
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(6))
        {
            self.pending_le = None;
            self.state.le_audio_pending = None;
            self.state.le_audio_failed = true;
        }
        if self.mp_prompt.is_some_and(|(_, sent)| sent.elapsed() >= Duration::from_secs(3)) {
            self.finish_mp_prompt(false);
        }
        if self.priority_request.is_some_and(|(_, sent, _)| sent.elapsed() >= Duration::from_secs(3)) {
            self.priority_request = None;
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![v2::t1::cmd::ALERT_SET_STATUS, v2::t1::alert::FIXED_MESSAGE, 1],
            });
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![v2::t1::cmd::AUDIO_GET_PARAM, 5],
            });
        }
        if let Some(change) = &mut self.le_switch {
            if change.sent.elapsed() >= Duration::from_secs(8) {
                self.finish_le_switch(false);
            } else if !change.queried && change.sent.elapsed() >= Duration::from_secs(3) {
                change.queried = true;
                change.awaiting_alert = false;
                self.tx_queue.push_front(v2::le_audio_query());
            }
        }
        if self
            .pending_route
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(6))
        {
            self.reject_pending_route();
        }
        if self
            .pending_nc
            .as_ref()
            .is_some_and(|nc| nc.requested.elapsed() >= Duration::from_secs(3))
        {
            self.pending_nc = None;
            self.discard_nc_writes();
            self.state.nc_asm.apply_status = NcApplyStatus::Unconfirmed;
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![
                    v2::t1::cmd::NCASM_GET_PARAM,
                    v2::t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA,
                ],
            });
        }
        if matches!(self.partial_lock, Some(PartialLock::RecheckAt(due)) if Instant::now() >= due)
            && self.check_saved_lock && !self.secondary_ble && self.is_idle()
            && self.state.multipoint.locked_playback_mac.is_some()
        {
            self.partial_lock = Some(PartialLock::Reading);
            let mp = &mut self.state.multipoint;
            mp.route_received = false;
            mp.source_switch_received = false;
            mp.music_hand_over_received = false;
            for p in v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state) {
                self.enqueue(p);
            }
            self.last_multipoint_poll = Instant::now();
        }
        if let Some((_, started, queried)) = &mut self.takeover_probe {
            if started.elapsed() >= Duration::from_secs(2) {
                self.takeover_probe = None;
            } else if !*queried && started.elapsed() >= Duration::from_millis(350) {
                *queried = true;
                let inq = if self.state.multipoint.with_cod {
                    v2::t2::peri::PAIRING_WITH_COD
                } else {
                    v2::t2::peri::PAIRING_CLASSIC_BT
                };
                self.enqueue(OutgoingPacket {
                    data_type: DataType::DataMdrNo2,
                    payload: vec![v2::t2::cmd::PERI_GET_PARAM, inq],
                });
            }
        }
        if let Some((mac, due)) = self.pending_lock_after_switch.clone() {
            if Instant::now() >= due {
                let target_active = self
                    .state
                    .multipoint
                    .devices
                    .iter()
                    .any(|d| d.mac == mac && d.is_playback_device);
                if target_active
                    && self.state.multipoint.locked_playback_mac.as_deref() == Some(mac.as_str())
                {
                    self.pending_lock_after_switch = None;
                    self.last_lock_enforce = Some(Instant::now());
                    self.enqueue_hw_lock(true);
                    self.pending_lock_verify =
                        Some(Instant::now() + Duration::from_millis(350));
                } else if self.pending_switch_verify.is_some() {
                    // Keep pending_lock_after_switch alive until switch verify completes
                    // so the temporary unlock used for 0x3C cannot erase the user's lock.
                    self.pending_lock_after_switch =
                        Some((mac, Instant::now() + Duration::from_millis(600)));
                } else {
                    self.pending_lock_after_switch = None;
                }
                let refresh = v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state);
                for p in refresh {
                    self.enqueue(p);
                }
                self.last_multipoint_poll = Instant::now();
            }
        }
        if let Some(due) = self.pending_lock_verify {
            if Instant::now() >= due {
                self.pending_lock_verify = None;
                let refresh = v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state);
                for p in refresh {
                    self.enqueue(p);
                }
                self.last_multipoint_poll = Instant::now();
            }
        }
        if let Some(ref mut verify) = self.pending_switch_verify {
            if !verify.query_sent
                && verify
                    .sent_at
                    .is_some_and(|t| t.elapsed() >= Duration::from_millis(700))
            {
                verify.query_sent = true;
                let refresh = v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state);
                for p in refresh {
                    self.enqueue(p);
                }
                self.last_multipoint_poll = Instant::now();
            }
        }
        if let Some((mac, due)) = &self.pending_reconnect {
            if Instant::now() >= *due {
                let mac = mac.clone();
                self.pending_reconnect = None;
                // If user has a locked device active right now, re-apply hardware lock BEFORE reconnecting the other device.
                if let Some(lock_mac) = self.state.multipoint.locked_playback_mac.clone() {
                    if lock_mac != mac
                        && self
                            .state
                            .multipoint
                            .devices
                            .iter()
                            .any(|d| d.mac == lock_mac && d.connected)
                    {
                        self.enqueue_hw_lock(true);
                    }
                }
                let pkts = v2::encode_v2_action(&DeviceAction::MultipointConnect(mac), &self.state);
                for p in pkts {
                    self.enqueue(p);
                }
                let refresh = v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state);
                for p in refresh {
                    self.enqueue(p);
                }
                self.state.multipoint.last_switch_notice = None;
                self.state.multipoint.last_switch_error = false;
                self.last_multipoint_poll = Instant::now();
            }
        }
        // A lost Table 2 reply must not leave the device permanently "unsupported".
        // Retry only this read while idle instead of restarting an audio connection.
        if self
            .table2_retry_at
            .is_some_and(|due| Instant::now() >= due)
            && !self.state.multipoint.capabilities_received
            && self.is_idle()
        {
            self.table2_retry_at = Some(Instant::now() + Duration::from_secs(12));
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdrNo2,
                payload: vec![v2::t2::cmd::CONNECT_GET_SUPPORT_FUNCTION, 0x00],
            });
        }
        // Lightweight periodic hardware sync (every 3s when idle):
        // LE Audio (LC3) devices like WF-1000XM6 do not always push PERI_NTFY_PARAM or NCASM_NTFY_PARAM
        // (e.g. when connected to a secondary TWS bud or after another host changes state).
        if !self.background
            && self.state.connected
            && self.state.protocol == ProtocolVersion::V2
            && (self.state.multipoint.supported || self.state.nc_asm.supported)
            && self.is_idle()
            && self.consecutive_ack_timeouts < self.ack_timeout_limit()
            && self.last_multipoint_poll.elapsed() >= IDLE_SYNC_INTERVAL
        {
            self.last_multipoint_poll = Instant::now();
            if self.state.nc_asm.supported {
                self.enqueue_nc_status();
            }
            if self.state.multipoint.supported {
                let refresh = v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state);
                for p in refresh {
                    self.enqueue(p);
                }
            }
        }
        // On a known XM6 route, try the next independent status read instead of
        // spending 3.6s repeating each poll. Writes retain the normal retry budget.
        let polling = !self.background
            && self.is_xm6_ble()
            && self.state.connected
            && self.state.protocol == ProtocolVersion::V2
            && self.pending_le.is_none()
            && self.pending_route.is_none()
            && self.priority_request.is_none()
            && self.state.multipoint.capabilities_received
            && !self.state.multipoint.devices.is_empty()
            && self.pending_nc.is_none()
            && self.pending_switch_verify.is_none();
        let ack_timeout = self.ack_timeout();
        if let Some(ref mut inflight) = self.in_flight {
            let status_read = polling && is_idle_status_read(&inflight.packet);
            let timeout = if status_read {
                XM6_STATUS_TIMEOUT
            } else {
                ack_timeout
            };
            if inflight.sent_at.elapsed() >= timeout {
                if !status_read && inflight.retries < MAX_RETRIES {
                    inflight.retries += 1;
                    inflight.sent_at = Instant::now();
                    let raw = pack_frame(
                        inflight.packet.data_type,
                        inflight.seq,
                        &inflight.packet.payload,
                    );
                    return vec![raw];
                } else {
                    self.consecutive_ack_timeouts = self.consecutive_ack_timeouts.saturating_add(1);
                    log::warn!(
                        "MDR ACK timeout ({}) for cmd 0x{:02X}, advancing queue",
                        self.consecutive_ack_timeouts,
                        inflight.packet.payload.first().copied().unwrap_or(0)
                    );
                    if self.pending_touch.is_some() && touch_write_type(&inflight.packet).is_some() {
                        self.pending_touch = None;
        self.pending_ambient_cycle = None;
                        self.state.touch_sensor.write_status = TouchWriteStatus::Unconfirmed;
                    }
                    self.in_flight = None;
                }
            }
        }
        if self.link_unresponsive() {
            // The backend will replace this transport. Leave unsent actions queued.
            return Vec::new();
        }
        // A takeover can leave GATT connected but silent. A matching ACK on
        // normal traffic already proves control. Otherwise probe with a single
        // read and confirm misses without waiting for the next full sync.
        if polling
            && self.is_idle()
            && (self.consecutive_ack_timeouts > 0
                || self.last_control_ack.elapsed() >= XM6_IDLE_INTERVAL)
        {
            self.enqueue_nc_status();
        }
        self.pump_tx()
    }

    fn enqueue_nc_status(&mut self) {
        if let Some(inq) = v2::ncasm_inquired_type(self.state.nc_asm.wire_variant) {
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![v2::t1::cmd::NCASM_GET_PARAM, inq],
            });
        }
    }

    fn is_le_switch_fixed_alert(target_le: bool, msg: u8) -> bool {
        if target_le {
            matches!(msg, 0x2D | 0x2F | 0x31 | 0x34..=0x39 | 0x40 | 0x41)
        } else {
            matches!(msg, 0x2C | 0x2E | 0x30 | 0x74 | 0x75)
        }
    }

    fn is_le_switch_flexible_alert(target_le: bool, msg: u8) -> bool {
        if target_le {
            matches!(msg, 0x0C | 0x0D | 0x0F..=0x11)
        } else {
            matches!(msg, 0x0E | 0x12 | 0x13)
        }
    }

    fn finish_le_switch(&mut self, verified: bool) {
        let restore = self.le_switch.take().is_some_and(|c| c.restore_alert);
        self.state.le_audio_pending = None;
        self.state.le_audio_failed = !verified;
        if restore {
            // Restore normal fixed-alert handling after the Classic/LE transition.
            self.tx_queue.push_front(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![
                    v2::t1::cmd::ALERT_SET_STATUS,
                    v2::t1::alert::FIXED_MESSAGE,
                    0x01,
                ],
            });
        }
    }

    fn finish_mp_prompt(&mut self, accept: bool) {
        let Some((inq, sent)) = self.mp_prompt.take() else { return };
        use v2::t1::{alert, cmd};
        for payload in [
            vec![cmd::GS_GET_PARAM, inq],
            vec![cmd::ALERT_SET_STATUS, alert::FIXED_MESSAGE, 1],
        ] {
            self.tx_queue.push_front(OutgoingPacket { data_type: DataType::DataMdr, payload });
        }
        if accept && sent.elapsed() < Duration::from_secs(3) {
            self.mp_restart = Some(Instant::now());
            self.tx_queue.push_front(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![cmd::ALERT_SET_PARAM, alert::FIXED_MESSAGE, 7, 1],
            });
        }
    }

    fn handle_priority_alert(&mut self, payload: &[u8]) {
        let Some((target, sent, step)) = self.priority_request else { return };
        let [v2::t1::cmd::ALERT_NTFY_PARAM, v2::t1::alert::FIXED_MESSAGE, msg, 1 | 2] = payload else {
            return;
        };
        // Only acknowledge the matching disconnect prompt. The multipoint warning
        // is valid only after the sound-quality prompt on this same control link.
        let expected = matches!((target, step, *msg),
            (ConnectionPriority::Sound, 0, 0x76)
                | (ConnectionPriority::Reliability, 0, 0x77)
                | (ConnectionPriority::Sound, 1, 0x71));
        if expected && sent.elapsed() < Duration::from_secs(3) {
            self.priority_request = Some((target, sent, step + 1));
            self.tx_queue.push_front(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![v2::t1::cmd::ALERT_SET_PARAM, v2::t1::alert::FIXED_MESSAGE, *msg, 1],
            });
        }
    }

    fn handle_le_switch(&mut self, payload: &[u8]) {
        let Some(target) = self.state.le_audio_pending else {
            return;
        };
        let Some(change) = &mut self.le_switch else {
            return;
        };
        match payload {
            // Confirm only the direction-matched Classic/LE disconnect alert for our own request.
            [v2::t1::cmd::ALERT_NTFY_PARAM, v2::t1::alert::FIXED_MESSAGE, msg, act]
                if change.awaiting_alert
                    && change.sent.elapsed() < Duration::from_secs(3)
                    && Self::is_le_switch_fixed_alert(target, *msg)
                    && matches!(*act, 1 | 2) =>
            {
                change.awaiting_alert = false;
                change.sent = Instant::now();
                self.tx_queue.push_front(OutgoingPacket {
                    data_type: DataType::DataMdr,
                    payload: vec![
                        v2::t1::cmd::ALERT_SET_PARAM,
                        v2::t1::alert::FIXED_MESSAGE,
                        *msg,
                        0x01,
                    ],
                });
            }
            [v2::t1::cmd::ALERT_NTFY_PARAM, v2::t1::alert::FLEXIBLE_MESSAGE, msg, count, rest @ ..]
                if change.awaiting_alert
                    && change.sent.elapsed() < Duration::from_secs(3)
                    && Self::is_le_switch_flexible_alert(target, *msg)
                    && rest.len() == (*count as usize) + 1
                    && matches!(rest[*count as usize], 1 | 2) =>
            {
                change.awaiting_alert = false;
                change.sent = Instant::now();
                self.tx_queue.push_front(OutgoingPacket {
                    data_type: DataType::DataMdr,
                    payload: vec![
                        v2::t1::cmd::ALERT_SET_PARAM,
                        v2::t1::alert::FLEXIBLE_MESSAGE,
                        *msg,
                        0x01,
                    ],
                });
            }
            [v2::t1::cmd::LEA_RET_PARAM, v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING, 0 | 1]
                if change.queried =>
            {
                self.finish_le_switch(self.state.le_audio == self.state.le_audio_pending);
            }
            [v2::t1::cmd::LEA_NTFY_EXTENDED_PARAM, v2::t1::lea::TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD, 0x00] =>
            {
                // Earbud confirmed WILL_DISCONNECT to enter LE Audio pairing mode.
                self.le_switch = None;
                self.state.le_audio_pending = None;
                self.state.le_audio_failed = false;
                self.state.le_audio = Some(true);
            }
            _ => {}
        }
    }

    fn enqueue_route_priority(&mut self, pkts: Vec<OutgoingPacket>) {
        // Drop queued background status polls so user switch/lock actions transmit immediately.
        self.tx_queue.retain(|p| !is_idle_status_read(p));
        for p in pkts.into_iter().rev() {
            self.tx_queue.push_front(p);
        }
    }

    fn enqueue(&mut self, packet: OutgoingPacket) {
        self.tx_queue.push_back(packet);
    }

    fn pump_tx(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        if self.in_flight.is_none() {
            if let Some(packet) = self.tx_queue.pop_front() {
                if let [v2::t1::cmd::GS_SET_PARAM, inq @ 0xd1..=0xd4, 0, val @ (0 | 1)] = packet.payload.as_slice() {
                    let allowed = *val == 1 || self.state.le_audio == Some(false);
                    if packet.data_type == DataType::DataMdr
                        && self.state.model_name.eq_ignore_ascii_case("WF-1000XM4")
                        && allowed
                        && self.state.general_settings.iter().any(|g| g.slot == *inq - 0xd1 && g.title == "MULTIPOINT_SETTING")
                    {
                        self.mp_prompt = Some((*inq, Instant::now()));
                    }
                }
                if let Some((inq, sent @ None)) = self
                    .pending_touch
                    .as_mut()
                    .and_then(|pending| pending.query.as_mut())
                {
                    if packet.data_type == DataType::DataMdr
                        && packet.payload == [v2::t1::cmd::SYSTEM_GET_PARAM, *inq]
                    {
                        *sent = Some(Instant::now());
                    }
                }
                if packet.data_type == DataType::DataMdr
                    && packet.payload.len() >= 4
                    && packet.payload[0] == v2::t1::cmd::LEA_SET_PARAM
                    && packet.payload[1] == v2::t1::lea::CLASSIC_ONLY_LE_CLASSIC_SETTING
                    && self.state.le_audio_pending.is_some()
                {
                    let needs_alert = packet.payload[3] == 0x00;
                    self.le_switch = Some(LeSwitch {
                        sent: Instant::now(),
                        awaiting_alert: needs_alert,
                        restore_alert: needs_alert,
                        queried: false,
                    });
                }
                if packet.data_type == DataType::DataMdr
                    && packet.payload
                        == [
                            v2::t1::cmd::LEA_SET_EXTENDED_PARAM,
                            v2::t1::lea::TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD,
                            0x02,
                        ]
                    && self.state.le_audio_pending.is_some()
                {
                    self.le_switch = Some(LeSwitch {
                        sent: Instant::now(),
                        awaiting_alert: true,
                        restore_alert: false,
                        queried: false,
                    });
                }
                let seq = self.tx_seq;
                let cmd = packet.payload.first().copied().unwrap_or(0);
                if packet.data_type == DataType::DataMdr && cmd == v2::t1::cmd::NCASM_SET_PARAM {
                    log::info!("MDR TX NCASM_SET seq={} hex={:02X?}", seq, packet.payload);
                } else if packet.data_type == DataType::DataMdrNo2
                    && cmd == v2::t2::cmd::PERI_SET_PARAM
                {
                    log::info!("MDR TX PERI_SET seq={} hex={:02X?}", seq, packet.payload);
                }
                if packet.data_type == DataType::DataMdrNo2
                    && packet.payload.starts_with(&[
                        v2::t2::cmd::PERI_SET_EXTENDED_PARAM,
                        v2::t2::peri::SOURCE_SWITCH_CONTROL,
                    ])
                {
                    if let Some(pending) = &mut self.pending_switch_verify {
                        if packet.payload[2..] == *pending.target_mac.as_bytes() {
                            pending.sent_at = Some(Instant::now());
                        }
                    }
                }
                let raw = pack_frame(packet.data_type, seq, &packet.payload);
                self.in_flight = Some(InFlight {
                    packet,
                    seq,
                    sent_at: Instant::now(),
                    retries: 0,
                });
                out.push(raw);
            }
        }
        out
    }

    fn handle_frame(&mut self, frame: Frame) -> Vec<Vec<u8>> {
        let mut immediate_tx = Vec::new();
        match frame.data_type {
            DataType::Ack => {
                // An idle or stale ACK does not advance our stop-and-wait sequence.
                let Some(tx) = &self.in_flight else {
                    return immediate_tx;
                };
                let expected = tx.seq ^ 1;
                if frame.seq == expected {
                    let touch_type = touch_write_type(&tx.packet);
                    self.consecutive_ack_timeouts = 0;
                    self.last_control_ack = Instant::now();
                    self.tx_seq = expected;
                    self.in_flight = None;
                    if let (Some(pending), Some(inq)) = (&mut self.pending_touch, touch_type) {
                        pending.query = Some((inq, None));
                        self.tx_queue.push_front(OutgoingPacket {
                            data_type: DataType::DataMdr,
                            payload: vec![v2::t1::cmd::SYSTEM_GET_PARAM, inq],
                        });
                    }
                } else {
                    // Some devices echo or resync seq after reconnect
                    log::warn!(
                        "Unexpected ACK seq={}, expected={} (tx_seq={})",
                        frame.seq,
                        expected,
                        self.tx_seq
                    );
                }
            }
            DataType::DataMdr => {
                immediate_tx.push(pack_ack(frame.seq));
                let key = (frame.data_type.as_u8(), frame.seq, frame.payload.clone());
                if self.last_rx_data.as_ref() == Some(&key) {
                    return immediate_tx;
                }
                self.last_rx_data = Some(key);
                if matches!(
                    frame.payload.first().copied(),
                    Some(v2::t1::cmd::NCASM_NTFY_PARAM)
                ) {
                    log::info!("MDR RX NCASM_NTFY hex={:02X?}", frame.payload);
                }
                if let [cmd, v2::t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA, ..] =
                    frame.payload.as_slice()
                {
                    let notify = *cmd == v2::t1::cmd::NCASM_NTFY_PARAM;
                    if let Some(nc) = &self.pending_nc {
                        // ACKs, stale notifications and GET echoes cannot confirm a write.
                        if notify && nc.packet.payload[1..] == frame.payload[1..] {
                            self.pending_nc = None;
                            self.discard_nc_writes();
                            self.state.nc_asm.apply_status = NcApplyStatus::Ready;
                        } else if notify || *cmd == v2::t1::cmd::NCASM_RET_PARAM {
                            return immediate_tx;
                        }
                    } else if notify && frame.payload.len() >= 9 {
                        self.state.nc_asm.apply_status = NcApplyStatus::Ready;
                    }
                }
                if frame.payload.first().copied() == Some(v2::t1::cmd::CONNECT_RET_PROTOCOL_INFO) {
                    self.handle_protocol_info(&frame.payload);
                } else {
                    let followups = match self.state.protocol {
                        ProtocolVersion::V1 => {
                            v1::handle_v1_payload(&frame.payload, &mut self.state, &mut self.support_v1)
                        }
                        ProtocolVersion::V2 => {
                            let packets = v2::handle_v2_t1_payload(
                                &frame.payload,
                                &mut self.state,
                                &mut self.support_v2_t1,
                            );
                            self.handle_priority_alert(&frame.payload);
                            if frame.payload == [v2::t1::cmd::ALERT_NTFY_PARAM, 0, 7, 1] {
                                self.finish_mp_prompt(true);
                            }
                            if v2::can_use_le_audio(&self.state) {
                                self.handle_le_switch(&frame.payload);
                            }
                            packets
                        }
                        ProtocolVersion::Unknown => Vec::new(),
                    };
                    // Front-load XM4 LE Audio queries ahead of battery/NC/EQ polls so mode readback
                    // and LE MACs finish before competing apps (e.g. Sound Connect) hijack ch.9.
                    if frame.payload.first().copied() == Some(v2::t1::cmd::CONNECT_RET_DEVICE_INFO)
                        && followups
                            .first()
                            .is_some_and(|p| {
                                p.data_type == DataType::DataMdr
                                    && p.payload.first().copied() == Some(v2::t1::cmd::LEA_GET_PARAM)
                            })
                    {
                        for p in followups.into_iter().rev() {
                            self.tx_queue.push_front(p);
                        }
                    } else {
                        for p in followups {
                            self.enqueue(p);
                        }
                    }
                    if let [v2::t1::cmd::SYSTEM_RET_EXT_PARAM | v2::t1::cmd::SYSTEM_NTFY_EXT_PARAM, inq, ..] =
                        frame.payload.as_slice()
                    {
                        if matches!(
                            *inq,
                            v2::t1::system::ASSIGNABLE_SETTINGS
                                | v2::t1::system::ASSIGNABLE_SETTINGS_WITH_LIMITATION
                        ) {
                            if let Some((target, _)) = self.pending_ambient_cycle.take() {
                                self.state.touch_sensor.ambient_cycle_status =
                                    if self.state.touch_sensor.ambient_cycle == Some(target) {
                                        TouchWriteStatus::Ready
                                    } else {
                                        TouchWriteStatus::Rejected
                                    };
                            }
                        }
                    }
                    if let [v2::t1::cmd::SYSTEM_RET_PARAM, inq, count, presets @ ..] =
                        frame.payload.as_slice()
                    {
                        let matches_query = self.pending_touch.as_ref().is_some_and(|pending| {
                            pending.query.is_some_and(|(expected, sent)| expected == *inq && sent.is_some())
                                && pending.presets.len() == usize::from(*count)
                                && presets.len() == usize::from(*count)
                        });
                        if matches_query {
                            let pending = self.pending_touch.take().unwrap();
                            self.state.touch_sensor.write_status =
                                if self.state.touch_sensor.presets == pending.presets {
                                    TouchWriteStatus::Ready
                                } else {
                                    TouchWriteStatus::Rejected
                                };
                        }
                    }
                }
            }
            DataType::DataMdrNo2 => {
                immediate_tx.push(pack_ack(frame.seq));
                let key = (frame.data_type.as_u8(), frame.seq, frame.payload.clone());
                if self.last_rx_data.as_ref() == Some(&key) {
                    return immediate_tx;
                }
                self.last_rx_data = Some(key);
                if self.state.protocol == ProtocolVersion::V2 {
                    if frame.payload.first().copied() == Some(v2::t2::cmd::PERI_NTFY_PARAM)
                        && matches!(
                            frame.payload.get(1).copied(),
                            Some(
                                v2::t2::peri::SOURCE_SWITCH_CONTROL
                                    | v2::t2::peri::MUSIC_HAND_OVER_SETTING
                            )
                        )
                    {
                        log::info!("MDR RX PERI_NTFY hex={:02X?}", frame.payload);
                    }
                    let is_peri_list = matches!(
                        frame.payload.first().copied(),
                        Some(v2::t2::cmd::PERI_RET_PARAM | v2::t2::cmd::PERI_NTFY_PARAM)
                    ) && matches!(
                        frame.payload.get(1).copied(),
                        Some(v2::t2::peri::PAIRING_CLASSIC_BT | v2::t2::peri::PAIRING_WITH_COD)
                    );
                    let is_src_switch_param = matches!(
                        frame.payload.first().copied(),
                        Some(v2::t2::cmd::PERI_RET_PARAM | v2::t2::cmd::PERI_NTFY_PARAM)
                    ) && matches!(
                        frame.payload.get(1).copied(),
                        Some(
                            v2::t2::peri::SOURCE_SWITCH_CONTROL
                                | v2::t2::peri::MUSIC_HAND_OVER_SETTING
                        )
                    );
                    let switch_ext_result = if frame.payload.first().copied()
                        == Some(v2::t2::cmd::PERI_NTFY_EXTENDED_PARAM)
                        && frame.payload.get(1).copied()
                            == Some(v2::t2::peri::SOURCE_SWITCH_CONTROL)
                        && frame.payload.len() >= 20
                    {
                        Some((
                            frame.payload[2],
                            String::from_utf8_lossy(&frame.payload[3..20]).into_owned(),
                        ))
                    } else {
                        None
                    };
                    let mut auto_force_handoff_mac: Option<(String, String, String)> = None;

                    if let Some((res_code, ref target_mac)) = switch_ext_result {
                        let requested =
                            self.pending_switch_verify.as_ref().is_some_and(|pending| {
                                pending.target_mac == *target_mac
                                    && pending
                                        .sent_at
                                        .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
                            });
                        let restoring = self
                            .pending_lock_after_switch
                            .as_ref()
                            .is_some_and(|(mac, _)| mac == target_mac);
                        if self.is_xm6() {
                            log::info!("XM6 source reply code={res_code} requested={requested} restoring={restoring}");
                        }
                        if !requested && !restoring {
                            // A delayed or peer-initiated result can only trigger a read.
                            // Never pause or disconnect the current playback device for it.
                            if self.is_idle() {
                                for p in v2::encode_v2_action(
                                    &DeviceAction::RefreshMultipoint,
                                    &self.state,
                                ) {
                                    self.enqueue(p);
                                }
                            }
                            return immediate_tx;
                        }
                        if res_code == 0x00 {
                            self.lock_switch_blocked_until = None;
                            // Earbud confirmed switch success — query immediately instead of waiting 700ms.
                            if let Some(verify) = self.pending_switch_verify.as_mut() {
                                verify.query_sent = true;
                            }
                            let refresh =
                                v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state);
                            self.enqueue_route_priority(refresh);
                            self.last_multipoint_poll = Instant::now();
                        } else {
                            self.pending_lock_after_switch = None;
                            // Legacy models may still use the throttled handoff on 0x03.
                            // Classic XM4 can report the ACL before the target A2DP profile is ready.
                            // Disconnecting the current host here also risks losing MDR control.
                            let xm4_lock = self.state.model_name.eq_ignore_ascii_case("WF-1000XM4")
                                && self.state.multipoint.locked_playback_mac.as_ref() == Some(target_mac);
                            // On XM6 a rejected source selection must never silently
                            // tear down the second host. Force switch is a separate action.
                            let can_force = requested && !xm4_lock && !self.is_xm6()
                                && res_code == 0x03
                                && self
                                    .state
                                    .multipoint
                                    .devices
                                    .iter()
                                    .any(|d| d.connected && d.mac == *target_mac)
                                && self.pending_reconnect.is_none()
                                && self
                                    .last_force_handoff
                                    .map(|t| t.elapsed() >= Duration::from_secs(12))
                                    .unwrap_or(true);
                            if can_force {
                                if let Some(blk) = self
                                    .state
                                    .multipoint
                                    .devices
                                    .iter()
                                    .find(|d| d.connected && d.is_playback_device && d.mac != *target_mac)
                                {
                                    let tgt_name = self
                                        .state
                                        .multipoint
                                        .devices
                                        .iter()
                                        .find(|d| d.mac == *target_mac)
                                        .map(|d| d.name.clone())
                                        .unwrap_or_else(|| target_mac.clone());
                                    auto_force_handoff_mac =
                                        Some((blk.mac.clone(), blk.name.clone(), tgt_name));
                                }
                            }
                            self.pending_switch_verify = None;
                            if requested && xm4_lock && res_code == 0x03 {
                                let due = Instant::now() + Duration::from_secs(1);
                                self.lock_switch_blocked_until = Some(due);
                                self.pending_lock_verify = Some(due);
                                self.last_lock_enforce = None;
                                log::info!("XM4 lock: A2DP not ready, rechecking without disconnect");
                            } else if auto_force_handoff_mac.is_none() {
                                self.lock_switch_blocked_until =
                                    Some(Instant::now() + Duration::from_secs(15));
                            }
                        }
                    }

                    let was_locked_connected = self
                        .state
                        .multipoint
                        .locked_playback_mac
                        .as_deref()
                        .map(|lm| {
                            self.state
                                .multipoint
                                .devices
                                .iter()
                                .any(|d| d.mac == lm && d.connected)
                        })
                        .unwrap_or(false);

                    let lock_snapshot = |mp: &crate::protocol::MultipointState| {
                        (
                            mp.devices.iter().position(|d| d.connected && d.is_playback_device),
                            mp.source_switch_received.then_some(mp.source_switch_enabled),
                            mp.music_hand_over_received.then_some(mp.music_hand_over_enabled),
                        )
                    };
                    let previous_lock = lock_snapshot(&self.state.multipoint);
                    let had_route = self.state.multipoint.route_received;
                    if is_peri_list {
                        self.state.multipoint.route_received = false;
                    }
                    let followups = v2::handle_v2_t2_payload(
                        &frame.payload,
                        &mut self.state,
                        &mut self.support_v2_t2,
                    );
                    if is_peri_list && !self.state.multipoint.route_received {
                        // A truncated list must not confirm the previous cached route.
                        self.state.multipoint.route_received = had_route;
                        return immediate_tx;
                    }
                    // Correlate fresh XM6 replies with the independent Fast Pair
                    // switch events. Never log device names or addresses.
                    if option_env!("SONY_XM6_TRACE").is_some() && self.is_xm6()
                        && (is_peri_list || is_src_switch_param)
                    {
                        let mp = &self.state.multipoint;
                        let (active, _, _) = lock_snapshot(mp);
                        log::info!(
                            "XM6 PERI {:02x}/{:02x} value={:?} active={active:?} saved={:?} primary={}",
                            frame.payload[0], frame.payload[1],
                            if is_peri_list { frame.payload.last() } else { frame.payload.get(2) },
                            active.map(|i| Some(&mp.devices[i].mac) == mp.locked_playback_mac.as_ref()),
                            !self.secondary_ble,
                        );
                    }
                    if self.state.multipoint.capabilities_received
                        && self.table2_retry_at.take().is_some()
                    {
                        log::info!(
                            "MDR Table 2 received, multipoint={}",
                            self.state.multipoint.supported
                        );
                    }
                    if (is_peri_list || is_src_switch_param)
                        && previous_lock != lock_snapshot(&self.state.multipoint)
                    {
                        let mp = &self.state.multipoint;
                        let (active_index, switch, handover) = lock_snapshot(mp);
                        log::info!("Playback lock flags: secondary={}, active_index={active_index:?}, switch={switch:?}, handover={handover:?}, matches_saved={}",
                            self.secondary_ble, active_index.is_some_and(|i| Some(&mp.devices[i].mac) == mp.locked_playback_mac.as_ref()));
                    }
                    // Respect explicit unlock/lock triggered by another host (e.g. phone <-> PC app)
                    // via unsolicited PERI_NTFY_PARAM(SOURCE_SWITCH_CONTROL), so two Sony Light
                    // instances never fight over hardware lock state.
                    if self.pending_route.is_none()
                        && !(self.secondary_ble && self.is_xm6())
                        && frame.payload.first().copied() == Some(v2::t2::cmd::PERI_NTFY_PARAM)
                        && frame.payload.get(1).copied() == Some(v2::t2::peri::SOURCE_SWITCH_CONTROL)
                        && matches!(frame.payload.get(2), Some(0 | 1))
                        && frame.payload.get(3).copied().unwrap_or(0) == 0
                        && self.pending_lock_after_switch.is_none()
                        && self.pending_switch_verify.is_none()
                        && self
                            .last_lock_enforce
                            .map(|t| t.elapsed() >= Duration::from_secs(2))
                            .unwrap_or(true)
                    {
                        if self.state.multipoint.source_switch_enabled {
                            if self.state.multipoint.locked_playback_mac.is_some()
                                && was_locked_connected
                            {
                                if self.is_xm6() && self.state.multipoint.music_hand_over_supported {
                                    self.interrupted_lock = false;
                                    // The same notification also occurs when only source
                                    // keeping resets. Check handover before forgetting the lock.
                                    self.check_saved_lock = true;
                                } else {
                                    self.set_persisted_locked_mac(None);
                                }
                            }
                        } else if self.state.multipoint.locked_playback_mac.is_none() {
                            if let Some(active) = self
                                .state
                                .multipoint
                                .devices
                                .iter()
                                .find(|d| d.connected && d.is_playback_device)
                            {
                                log::info!(
                                    "External host locked playback to {} — syncing local lock",
                                    active.mac
                                );
                                self.persisted_locked_mac = Some(active.mac.clone());
                                self.state.multipoint.locked_playback_mac =
                                    Some(active.mac.clone());
                            }
                        }
                    }
                    if let Some((blk_mac, blk_name, tgt_name)) = auto_force_handoff_mac {
                        self.last_force_handoff = Some(Instant::now());
                        self.pending_switch_verify = None;
                        self.pending_lock_after_switch = None;
                        self.pending_reconnect = Some((
                            blk_mac.clone(),
                            Instant::now() + Duration::from_millis(3500),
                        ));
                        self.state.multipoint.last_switch_error = false;
                        self.state.multipoint.last_switch_notice = Some(if crate::i18n::is_ko() {
                            format!(
                                "{blk_name} 연결을 잠시 해제해 {tgt_name}(으)로 전환 중... (3초 후 자동 재연결)"
                            )
                        } else {
                            format!(
                                "Briefly disconnecting {blk_name} to switch to {tgt_name}... (auto-reconnects in 3s)"
                            )
                        });
                        let disc_pkts = v2::encode_v2_action(
                            &DeviceAction::MultipointForceSwitch {
                                blocking_mac: blk_mac,
                            },
                            &self.state,
                        );
                        for p in disc_pkts {
                            self.enqueue(p);
                        }
                    }
                    if is_peri_list {
                        if let Some(pv) = self.pending_switch_verify.as_ref() {
                            let switched = self
                                .state
                                .multipoint
                                .devices
                                .iter()
                                .any(|d| d.mac == pv.target_mac && d.is_playback_device);
                            if switched && pv.sent_at.is_some() {
                                let pv = self.pending_switch_verify.take().unwrap();
                                self.state.multipoint.last_switch_error = false;
                                self.state.multipoint.last_switch_notice =
                                    Some(if crate::i18n::is_ko() {
                                        format!("이어폰이 {} 기기를 선택했습니다.", pv.target_name)
                                    } else {
                                        format!("Headset selected {}.", pv.target_name)
                                    });
                            } else if pv.query_sent {
                                let pv = self.pending_switch_verify.take().unwrap();
                                let holder = self
                                    .state
                                    .multipoint
                                    .devices
                                    .iter()
                                    .find(|d| d.connected && d.is_playback_device)
                                    .map(|d| d.name.as_str())
                                    .unwrap_or(crate::i18n::tr("기존 기기", "previous device"));
                                self.state.multipoint.last_switch_error = true;
                                self.state.multipoint.last_switch_notice =
                                    Some(if crate::i18n::is_ko() {
                                        format!(
                                            "이어폰에서 {holder} 기기가 계속 선택되어 있습니다. {} 선택을 확인하지 못했습니다.",
                                            pv.target_name
                                        )
                                    } else {
                                        format!(
                                            "Headset is still on {holder}. Could not confirm switch to {}.",
                                            pv.target_name
                                        )
                                    });
                            }
                        }

                        // If the locked device just reconnected (disconnected -> connected), bypass cooldown to re-lock right away!
                        let now_locked_connected = self
                            .state
                            .multipoint
                            .locked_playback_mac
                            .as_deref()
                            .map(|lm| {
                                self.state
                                    .multipoint
                                    .devices
                                    .iter()
                                    .any(|d| d.mac == lm && d.connected)
                            })
                            .unwrap_or(false);
                        if !was_locked_connected && now_locked_connected {
                            self.last_lock_enforce = None;
                            self.lock_switch_blocked_until = None;
                        }
                        // If a scheduled switch-then-lock succeeded and hardware now confirms playback is on target, lock immediately!
                        if let Some((target_mac, _)) = self.pending_lock_after_switch.clone() {
                            if self.state.multipoint.locked_playback_mac.as_deref()
                                == Some(target_mac.as_str())
                                && self
                                    .state
                                    .multipoint
                                    .devices
                                    .iter()
                                    .any(|d| d.mac == target_mac && d.connected && d.is_playback_device)
                            {
                                self.pending_lock_after_switch = None;
                                self.partial_lock = None;
                                self.check_saved_lock = false;
                                self.last_lock_enforce = Some(Instant::now());
                                self.enqueue_hw_lock(true);
                                self.pending_lock_verify =
                                    Some(Instant::now() + Duration::from_millis(350));
                            }
                        }
                    }
                    if frame.payload.first().copied() == Some(v2::t2::cmd::CONNECT_RET_SUPPORT_FUNCTION) {
                        // Prioritize Table 2 multipoint queries ahead of slow Table 1 extras (EQ/GS/Touch)
                        // while preserving any pending device-info / battery queries first.
                        let insert_at = self
                            .tx_queue
                            .iter()
                            .position(|q| {
                                !(q.data_type == DataType::DataMdr
                                    && matches!(
                                        q.payload.first().copied(),
                                        Some(
                                            v2::t1::cmd::CONNECT_GET_CAPABILITY_INFO
                                                | v2::t1::cmd::CONNECT_GET_DEVICE_INFO
                                                | v2::t1::cmd::COMMON_GET_STATUS
                                                | v2::t1::cmd::POWER_GET_STATUS
                                        )
                                    ))
                            })
                            .unwrap_or(self.tx_queue.len());
                        for (offset, p) in followups.into_iter().enumerate() {
                            self.tx_queue.insert(insert_at + offset, p);
                        }
                    } else {
                        for p in followups {
                            self.enqueue(p);
                        }
                    }
        if is_src_switch_param && self.pending_lock_verify.is_some() {
            let want_locked = self.state.multipoint.locked_playback_mac.is_some();
            if self.state.multipoint.lock_status_known()
                && self.state.multipoint.hardware_locked() == want_locked
            {
                self.pending_lock_verify = None;
            }
        }
        if is_peri_list || is_src_switch_param {
            self.enforce_locked_device_if_needed(is_peri_list && frame.payload[0] == v2::t2::cmd::PERI_RET_PARAM);
        }
                }
            }
            _ => {}
        }
        immediate_tx
    }

    fn enforce_locked_device_if_needed(&mut self, route_reply: bool) {
        let mp = &self.state.multipoint;
        let active = mp.devices.iter().find(|d| d.connected && d.is_playback_device);
        if self.takeover_probe.as_ref().is_some_and(|(other, _, _)| {
            !mp.hardware_locked() || self.pending_route.is_some()
                || self.pending_switch_verify.is_some() || self.pending_reconnect.is_some()
                || active.map(|d| &d.mac) != Some(other)
                || !mp.devices.iter().any(|d| d.connected && !d.is_playback_device
                    && Some(&d.mac) == mp.locked_playback_mac.as_ref())
        }) {
            self.takeover_probe = None;
        }
        let xm6 = self.is_xm6();
        if self.pending_route.is_some() || (self.secondary_ble && xm6) {
            return;
        }
        let Some(lock_mac) = self.state.multipoint.locked_playback_mac.clone() else {
            return;
        };
        if !self.state.multipoint.lock_status_known()
            || !self.state.multipoint.route_received
            || self.state.multipoint.devices.is_empty()
            || self.pending_switch_verify.is_some()
            || self.pending_reconnect.is_some()
            || self.pending_lock_after_switch.is_some()
        {
            return;
        }
        if let Some(last) = self.last_lock_enforce {
            if last.elapsed() < Duration::from_secs(6) {
                return;
            }
        }
        let mp = &self.state.multipoint;
        // XM6 can reset source keeping on reconnect while handover remains
        // blocked. Rule out a peer mid-unlock with a second complete read.
        if xm6 && mp.music_hand_over_supported && mp.source_switch_enabled
            && !mp.music_hand_over_enabled && self.pending_lock_verify.is_none()
        {
            self.check_saved_lock = true;
        }
        // A confirmed link timeout can reset both flags. On manual re-entry
        // restore only an already active target, never switch away from a peer.
        if self.check_saved_lock && std::mem::take(&mut self.interrupted_lock)
            && xm6 && mp.music_hand_over_supported && mp.source_switch_enabled
            && mp.music_hand_over_enabled && active.is_some_and(|d| d.mac == lock_mac)
        {
            log::info!("XM6: restoring active target after LE timeout");
            self.check_saved_lock = false;
        }
        if self.check_saved_lock && xm6 && mp.music_hand_over_supported && !mp.hardware_locked() {
            if mp.source_switch_enabled && mp.music_hand_over_enabled {
                self.check_saved_lock = false;
                self.set_persisted_locked_mac(None);
                log::info!("XM6: primary confirmed unlock, cleared saved lock");
                return;
            }
            if !mp.source_switch_enabled || !mp.devices.iter().any(|d| d.connected && d.mac == lock_mac) {
                self.partial_lock = None;
                return;
            }
            match self.partial_lock {
                None => {
                    self.partial_lock = Some(PartialLock::RecheckAt(
                        Instant::now() + Duration::from_millis(750),
                    ));
                    return;
                }
                Some(PartialLock::RecheckAt(_)) => return,
                Some(PartialLock::Reading | PartialLock::AwaitTarget) => {
                    let Some(current) = active else { return };
                    if current.mac != lock_mac {
                        // Try once, without opening handover or disconnecting the
                        // other host. LE Audio may require playback on the target.
                        if matches!(self.partial_lock, Some(PartialLock::Reading)) {
                            self.partial_lock = Some(PartialLock::AwaitTarget);
                            log::info!("XM6: partial lock confirmed, requesting saved route once");
                            self.request_saved_route(lock_mac);
                        }
                        return;
                    }
                    self.partial_lock = None;
                    log::info!("XM6: saved route active, restoring source keeping");
                }
            }
        }
        // A reconnect can initially list just the phone. Do not pin that
        // provisional route while the desktop is still negotiating A2DP.
        if self.check_saved_lock && self.state.model_name.eq_ignore_ascii_case("WF-1000XM4")
            && mp.devices.iter().filter(|d| d.connected).count() < 2
        {
            return;
        }
        if self.check_saved_lock && mp.hardware_locked() {
            self.partial_lock = None;
            // The old host might already have been unpaired.
            let Some(active) = mp
                .devices
                .iter()
                .find(|d| d.connected && d.is_playback_device)
            else {
                return;
            };
            self.check_saved_lock = false;
            if active.mac != lock_mac {
                self.set_persisted_locked_mac(Some(active.mac.clone()));
            }
            return;
        }
        let Some(dev) = self
            .state
            .multipoint
            .devices
            .iter()
            .find(|d| d.mac == lock_mac)
            .cloned()
        else {
            return;
        };
        if !dev.connected {
            return;
        }

        self.check_saved_lock = false;
        if dev.is_playback_device {
            let needs_ssc_lock = self.state.multipoint.source_switch_enabled;
            let needs_mho_lock = self.state.multipoint.music_hand_over_supported
                && self.state.multipoint.music_hand_over_enabled;
            if needs_ssc_lock || needs_mho_lock {
                // Target locked device is playing, but hardware lock/handover was reset -> re-lock both!
                self.last_lock_enforce = Some(Instant::now());
                self.enqueue_hw_lock(true);
                self.pending_lock_verify = Some(Instant::now() + Duration::from_millis(350));
            }
        } else {
            // A momentary empty playback ID is not a takeover.
            if !self
                .state
                .multipoint
                .devices
                .iter()
                .any(|d| d.connected && d.is_playback_device)
            {
                return;
            }
            // Do not loop-spam 0x3C when LE Audio previously rejected source switch (which resets SSC to 0x01).
            if let Some(until) = self.lock_switch_blocked_until {
                if Instant::now() < until {
                    return;
                }
            }
            // Keep both hardware locks intact until a fresh read confirms the other
            // source persisted. Notifications and lock flag replies are insufficient.
            if xm6 && mp.hardware_locked() {
                let Some(other) = active else { return };
                let (_, started, queried) = self.takeover_probe
                    .get_or_insert_with(|| (other.mac.clone(), Instant::now(), false));
                if !route_reply || !*queried || started.elapsed() >= Duration::from_secs(2) {
                    return;
                }
                self.takeover_probe = None;
            }
            // On XM6 a route request works with handover blocked. Never open
            // automatic handover during a background recovery.
            self.last_lock_enforce = Some(Instant::now());
            let needs_unlock = !self.state.multipoint.source_switch_enabled
                || (self.state.multipoint.music_hand_over_supported
                    && !self.state.multipoint.music_hand_over_enabled);
            if xm6 && !mp.source_switch_enabled {
                self.enqueue(OutgoingPacket {
                    data_type: DataType::DataMdrNo2,
                    payload: vec![v2::t2::cmd::PERI_SET_PARAM, v2::t2::peri::SOURCE_SWITCH_CONTROL, 1],
                });
            } else if !xm6 && needs_unlock {
                self.enqueue_hw_lock(false);
            }
            self.request_saved_route(lock_mac);
        }
    }

    fn request_saved_route(&mut self, lock_mac: String) {
        let mut payload = vec![
            v2::t2::cmd::PERI_SET_EXTENDED_PARAM,
            v2::t2::peri::SOURCE_SWITCH_CONTROL,
        ];
        payload.extend_from_slice(&v2::mac_to_17_bytes(&lock_mac));
        self.enqueue(OutgoingPacket { data_type: DataType::DataMdrNo2, payload });
        self.pending_lock_after_switch =
            Some((lock_mac, Instant::now() + Duration::from_millis(900)));
    }

    #[cfg(test)]
    pub(crate) fn force_partial_lock_recheck_due_for_test(&mut self) {
        assert!(matches!(self.partial_lock, Some(PartialLock::RecheckAt(_))));
        self.partial_lock = Some(PartialLock::RecheckAt(Instant::now()));
    }

    #[cfg(test)]
    pub(crate) fn force_le_readback_due_for_test(&mut self) {
        if let Some(change) = &mut self.le_switch {
            change.sent -= Duration::from_secs(4);
        }
    }

    fn handle_protocol_info(&mut self, payload: &[u8]) {
        self.handshake_deadline = None;
        // ConnectRetProtocolInfo:
        // [0x01, 0x00, ver_b0, ver_b1, ver_b2, ver_b3, (optional V2: t1_en, t2_en)]
        let version_u32 = if payload.len() >= 6 {
            u32::from_be_bytes([payload[2], payload[3], payload[4], payload[5]])
        } else if payload.len() >= 4 {
            u16::from_be_bytes([payload[2], payload[3]]) as u32
        } else {
            0x0002_0000
        };

        let is_v2 = payload.len() >= 8 || (version_u32 >> 16) >= 2 || version_u32 == 2;
        if is_v2 {
            self.state.protocol = ProtocolVersion::V2;
            let t1_en = payload.get(6).copied().unwrap_or(0x00) == 0x00;
            let t2_en = payload.get(7).copied().unwrap_or(0x01) == 0x00;
            self.state.has_table2 = t2_en;
            self.state.status_message =
                crate::i18n::tr("연결됨 (MDR v2)", "Connected (MDR v2)").to_string();

            self.table2_retry_at = (t2_en && !self.state.multipoint.capabilities_received)
                .then(|| Instant::now() + Duration::from_secs(3));
            let mut resumed_le = false;
            if !self.secondary_ble {
                if let Some((target, started)) = self.pending_le.take() {
                    if started.elapsed() < Duration::from_secs(6)
                        && self.state.le_audio == Some(!target)
                        && self.state.le_audio_changeable
                    {
                        self.state.le_audio_pending = None;
                        let pkts = v2::encode_v2_action(
                            &DeviceAction::SetLeAudio(target),
                            &self.state,
                        );
                        if pkts.is_empty() {
                            self.state.le_audio_failed = true;
                        } else {
                            self.state.le_audio_pending = Some(target);
                            self.state.le_audio_failed = false;
                            resumed_le = true;
                            for p in pkts {
                                self.enqueue(p);
                            }
                        }
                    } else {
                        self.state.le_audio_pending = None;
                        self.state.le_audio_failed = true;
                    }
                }
            }
            if self.is_xm6_ble() && (!t2_en || self.state.multipoint.capabilities_received) {
                if !self.secondary_ble
                    && !resumed_le
                    && v2::can_use_le_audio(&self.state)
                    && self.state.le_audio_pending.is_none()
                {
                    self.enqueue(v2::le_audio_query());
                    self.enqueue(v2::le_audio_status_query());
                }
                // Refresh both sound and routing after changing the GATT endpoint.
                if self.state.multipoint.supported {
                    for p in v2::encode_v2_action(&DeviceAction::RefreshMultipoint, &self.state) {
                        self.enqueue(p);
                    }
                }
                self.enqueue(OutgoingPacket {
                    data_type: DataType::DataMdr,
                    payload: vec![
                        v2::t1::cmd::NCASM_GET_PARAM,
                        v2::t1::ncasm::MODE_NC_ASM_DUAL_SEAMLESS_NA,
                    ],
                });
                return;
            }
            if t1_en {
                self.enqueue(OutgoingPacket {
                    data_type: DataType::DataMdr,
                    payload: vec![v2::t1::cmd::CONNECT_GET_SUPPORT_FUNCTION, 0x00],
                });
            }
            if t2_en {
                self.enqueue(OutgoingPacket {
                    data_type: DataType::DataMdrNo2,
                    payload: vec![v2::t2::cmd::CONNECT_GET_SUPPORT_FUNCTION, 0x00],
                });
            }
        } else {
            self.state.protocol = ProtocolVersion::V1;
            self.state.has_table2 = false;
            self.state.status_message =
                crate::i18n::tr("연결됨 (MDR v1)", "Connected (MDR v1)").to_string();
            self.enqueue(OutgoingPacket {
                data_type: DataType::DataMdr,
                payload: vec![v1::cmd::CONNECT_GET_SUPPORT_FUNCTION, 0x00],
            });
        }
    }
}

#[cfg(test)]
mod xm6_tests {
    use super::*;

    #[test]
    fn established_classic_and_ble_sessions_yield_control() {
        let mut s = MdrSession::new();
        s.start_handshake("Windows RFCOMM v2");
        s.state.model_name = "WF-1000XM4".into();
        assert!(!s.yield_on_control_loss());
        s.state.protocol = ProtocolVersion::V2;
        assert!(s.yield_on_control_loss());
        s.state.model_name = "WF-1000XM6".into();
        assert!(s.yield_on_control_loss());
        assert!(connected(false).yield_on_control_loss());
        assert!(connected(true).yield_on_control_loss());
    }

    fn connected(secondary: bool) -> MdrSession {
        let mut session = MdrSession::new();
        session.start_handshake("Android BLE GATT");
        session.in_flight = None;
        session.state.model_name = "WF-1000XM6".into();
        session.state.protocol = ProtocolVersion::V2;
        session.state.nc_asm.supported = true;
        session.state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamlessNa;
        session.state.nc_asm.max_ambient_level = 20;
        session.state.nc_asm.mode = NcAsmMode::NoiseCancelling;
        session.set_secondary_ble(secondary);
        session
    }

    fn set(mode: NcAsmMode) -> DeviceAction {
        DeviceAction::SetNcAsm {
            mode,
            ambient_level: 20,
            focus_on_voice: false,
            auto_ambient: false,
            auto_ambient_sensitivity: AutoAmbientSensitivity::Low,
            wind_noise_reduction: false,
        }
    }

    #[test]
    fn secondary_waits_for_primary_and_keeps_lock_and_latest_request() {
        let mut s = connected(true);
        s.state.multipoint.locked_playback_mac = Some("phone".into());
        assert!(!s.needs_primary_control());
        assert!(s.apply_action(set(NcAsmMode::Off)).is_empty());
        assert!(s.apply_action(set(NcAsmMode::AmbientSound)).is_empty());
        assert!(s.needs_primary_control());
        assert_eq!(s.state.nc_asm.mode, NcAsmMode::NoiseCancelling);
        let init = s.rebind_xm6(false);
        assert_eq!(init.len(), 1);
        assert_eq!(
            s.state.multipoint.locked_playback_mac.as_deref(),
            Some("phone")
        );
        assert!(!s.needs_primary_control());
        let tx = s.on_bytes_received(&pack_ack(0));
        assert_eq!(
            tx,
            vec![pack_frame(
                DataType::DataMdr,
                1,
                &[0x68, 0x19, 1, 1, 1, 0, 20, 0, 2]
            )]
        );
        assert!(s.on_bytes_received(&pack_ack(1)).is_empty());
        assert_eq!(s.state.nc_asm.apply_status, NcApplyStatus::Applying);
        let echo = [0x67, 0x19, 1, 1, 1, 0, 20, 0, 2];
        let stale = [0x69, 0x19, 1, 0, 0, 0, 20, 0, 2];
        let applied = [0x69, 0x19, 1, 1, 1, 0, 20, 0, 2];
        for payload in [echo, stale] {
            s.on_bytes_received(&pack_frame(DataType::DataMdr, 0, &payload));
            assert_eq!(s.state.nc_asm.mode, NcAsmMode::NoiseCancelling);
            assert_eq!(s.state.nc_asm.apply_status, NcApplyStatus::Applying);
        }
        s.on_bytes_received(&pack_frame(DataType::DataMdr, 1, &applied));
        assert_eq!(s.state.nc_asm.mode, NcAsmMode::AmbientSound);
        assert_eq!(s.state.nc_asm.ambient_level, 20);
        assert_eq!(s.state.nc_asm.apply_status, NcApplyStatus::Ready);
        assert!(s.pending_nc.is_none());
    }

    #[test]
    fn missing_notification_allows_only_one_reconnect_then_readback() {
        let mut s = connected(false);
        s.consecutive_ack_timeouts = 3;
        s.apply_action(set(NcAsmMode::Off));
        assert!(!s.link_unresponsive());
        assert!(!s.needs_primary_control());
        s.pending_nc.as_mut().unwrap().requested -= Duration::from_secs(2);
        assert!(s.needs_primary_control());
        s.rebind_xm6(false);
        s.on_bytes_received(&pack_ack(0));
        s.pending_nc.as_mut().unwrap().requested -= Duration::from_secs(4);
        s.in_flight.as_mut().unwrap().sent_at -= Duration::from_secs(4);
        assert!(!s.needs_primary_control());
        assert_eq!(
            s.poll_timeout(),
            vec![pack_frame(DataType::DataMdr, 1, &[0x66, 0x19])]
        );
        assert_eq!(s.state.nc_asm.mode, NcAsmMode::NoiseCancelling);
        assert_eq!(s.state.nc_asm.apply_status, NcApplyStatus::Unconfirmed);
        assert!(s.pending_nc.is_none());
    }

    #[test]
    fn rapid_changes_do_not_retry_or_queue_superseded_modes() {
        let mut s = connected(false);
        s.apply_action(set(NcAsmMode::Off));
        s.apply_action(set(NcAsmMode::NoiseCancelling));
        s.apply_action(set(NcAsmMode::AmbientSound));
        s.in_flight.as_mut().unwrap().sent_at -= ACK_TIMEOUT;
        assert_eq!(
            s.poll_timeout(),
            vec![pack_frame(
                DataType::DataMdr,
                0,
                &[0x68, 0x19, 1, 1, 1, 0, 20, 0, 2]
            )]
        );
        assert!(s.tx_queue.is_empty());
    }

    #[test]
    fn failover_drops_unfinished_lock_sequence_before_next_bud() {
        let mut s = connected(false);
        s.state.multipoint.source_switch_supported = true;
        s.state.multipoint.music_hand_over_supported = true;
        s.enqueue_hw_lock(true);
        assert_eq!(s.pump_tx().len(), 1);
        assert_eq!(s.tx_queue.len(), 1);
        s.rebind_xm6(true);
        assert!(s.on_bytes_received(&pack_ack(0)).is_empty());
        assert_eq!(s.state.multipoint.route_control, RouteControl::Unavailable);
    }

    #[test]
    fn failed_primary_recovery_never_writes_to_secondary() {
        let mut s = connected(true);
        s.apply_action(set(NcAsmMode::AmbientSound));
        s.rebind_xm6(true);
        assert!(s.on_bytes_received(&pack_ack(0)).is_empty());
        assert_eq!(s.state.nc_asm.apply_status, NcApplyStatus::Unconfirmed);
        assert!(!s.needs_primary_control());
    }

    #[test]
    fn missing_table_two_retries_without_resetting_audio_or_lock() {
        let mut s = connected(false);
        s.state.multipoint.locked_playback_mac = Some("desktop".into());
        s.handle_protocol_info(&[1, 0, 0, 2, 0, 0, 0, 0]);
        s.tx_queue.clear();
        s.table2_retry_at = Some(Instant::now());
        let packet = s.poll_timeout();
        assert_eq!(packet, vec![pack_frame(DataType::DataMdrNo2, 0, &[6, 0])]);
        s.on_bytes_received(&pack_ack(0));
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[7, 0, 2, 1]));
        assert!(!s.state.multipoint.capabilities_received);
        assert!(s.table2_retry_at.is_some());
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 1, &[7, 0, 0]));
        assert!(s.state.multipoint.capabilities_received);
        assert!(s.table2_retry_at.is_none());
        assert_eq!(
            s.state.multipoint.locked_playback_mac.as_deref(),
            Some("desktop")
        );
        assert_eq!(s.state.nc_asm.mode, NcAsmMode::NoiseCancelling);
    }

    #[test]
    fn stale_acks_do_not_hide_a_failed_link_or_change_idle_sequence() {
        let mut s = connected(false);
        s.consecutive_ack_timeouts = 2;
        s.on_bytes_received(&pack_ack(0));
        assert_eq!(s.tx_seq, 0);
        s.apply_action(DeviceAction::RefreshMultipoint);
        s.on_bytes_received(&pack_ack(1));
        assert_eq!(s.consecutive_ack_timeouts, 2);
        let tx = s.in_flight.as_mut().unwrap();
        tx.retries = MAX_RETRIES;
        tx.sent_at -= ACK_TIMEOUT;
        assert!(s.poll_timeout().is_empty());
        assert!(s.link_unresponsive());
    }

    #[test]
    fn xm4_lock_waits_for_a2dp_without_disconnecting_the_other_host() {
        let mut s = connected(false);
        s.state.model_name = "WF-1000XM4".into();
        let target = "AA:BB:CC:11:22:33".to_string();
        s.state.multipoint.devices = vec![
            PairedDevice {
                mac: target.clone(), name: "PC".into(), connected: true, is_playback_device: false,
            },
            PairedDevice {
                mac: "DD:EE:FF:44:55:66".into(), name: "phone".into(), connected: true, is_playback_device: true,
            },
        ];
        s.apply_action(DeviceAction::SetLockedPlaybackDevice(Some(target.clone())));
        s.pending_switch_verify.as_mut().unwrap().sent_at = Some(Instant::now());
        let mut reject = vec![0x3D, 1, 3];
        reject.extend_from_slice(target.as_bytes());
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &reject));
        assert!(s.pending_reconnect.is_none());
        assert!(s.pending_lock_verify.is_some());
        assert_eq!(s.state.multipoint.locked_playback_mac, Some(target));
        assert!(!s.tx_queue.iter().any(|p| p.payload.starts_with(&[0x3C, 2, 0])));
    }

    #[test]
    fn rejected_switch_before_send_cannot_disconnect_the_current_device() {
        let mut s = connected(false);
        s.state.multipoint.devices = vec![
            PairedDevice {
                mac: "AA:BB:CC:11:22:33".into(),
                name: "PC".into(),
                connected: true,
                is_playback_device: true,
            },
            PairedDevice {
                mac: "DD:EE:FF:44:55:66".into(),
                name: "phone".into(),
                connected: true,
                is_playback_device: false,
            },
        ];
        s.apply_action(DeviceAction::RefreshMultipoint);
        s.apply_action(DeviceAction::MultipointSwitchPlayback(
            "DD:EE:FF:44:55:66".into(),
        ));
        let mut stale = vec![0x3D, 1, 3];
        stale.extend_from_slice(b"DD:EE:FF:44:55:66");
        let reply = s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &stale));
        assert_eq!(reply, vec![pack_ack(0)]);
        assert!(s.pending_reconnect.is_none());
        assert!(s.pending_switch_verify.is_some());
    }

    #[test]
    fn android_status_wait_covers_two_peripheral_wake_intervals() {
        let wake = Duration::from_millis(50 * (5 + 1));
        assert!(xm6_status_timeout(true) > wake * 2);
        assert!(xm6_status_timeout(true) < ACK_TIMEOUT);
        assert_eq!(xm6_status_timeout(false), Duration::from_millis(240));
    }

    fn polled_xm6() -> MdrSession {
        let mut s = connected(false);
        s.state.multipoint.capabilities_received = true;
        s.state.multipoint.devices.push(PairedDevice {
            mac: "pc".into(),
            name: "PC".into(),
            connected: true,
            is_playback_device: true,
        });
        s.state.multipoint.source_switch_supported = true;
        s
    }

    #[test]
    fn xm6_idle_probes_confirm_three_misses_before_yielding() {
        let mut s = polled_xm6();
        assert!(s.poll_timeout().is_empty());
        s.last_control_ack -= XM6_IDLE_INTERVAL;
        let probe = vec![pack_frame(DataType::DataMdr, 0, &[0x66, 0x19])];
        assert_eq!(s.poll_timeout(), probe);
        for count in 1..=3 {
            s.in_flight.as_mut().unwrap().sent_at -= XM6_STATUS_TIMEOUT;
            let next = s.poll_timeout();
            assert_eq!(s.consecutive_ack_timeouts, count);
            assert_eq!(s.link_unresponsive(), count == 3);
            if count < 3 {
                assert_eq!(next, probe);
            } else {
                assert!(next.is_empty());
            }
        }
    }

    #[test]
    fn xm6_valid_ack_after_two_misses_restarts_idle_window() {
        let mut s = polled_xm6();
        s.last_control_ack -= XM6_IDLE_INTERVAL;
        s.poll_timeout();
        for _ in 0..2 {
            s.in_flight.as_mut().unwrap().sent_at -= XM6_STATUS_TIMEOUT;
            s.poll_timeout();
        }
        s.on_bytes_received(&pack_ack(1));
        assert_eq!(s.consecutive_ack_timeouts, 2);
        s.on_bytes_received(&pack_ack(0));
        assert_eq!(s.consecutive_ack_timeouts, 0);
        assert!(s.poll_timeout().is_empty());
        assert!(!s.link_unresponsive());
    }

    #[test]
    fn xm6_probes_require_an_established_ble_route() {
        let mut rfcomm = polled_xm6();
        rfcomm.ble = false;
        for mut s in [rfcomm, connected(false)] {
            s.last_control_ack -= XM6_IDLE_INTERVAL;
            assert!(s.poll_timeout().is_empty());
        }
    }

    #[test]
    fn lost_xm6_status_reads_advance_without_shortening_write_retries() {
        let mut s = polled_xm6();
        s.apply_action(DeviceAction::RefreshMultipoint);
        s.in_flight.as_mut().unwrap().sent_at -= ACK_TIMEOUT;
        s.poll_timeout();
        assert_eq!(s.consecutive_ack_timeouts, 1);
        assert_eq!(s.in_flight.as_ref().unwrap().packet.payload, [0x36, 1]);
        s.on_bytes_received(&pack_ack(0));
        let write = s.apply_action(DeviceAction::SetLockedPlaybackDevice(Some("pc".into())));
        s.in_flight.as_mut().unwrap().sent_at -= XM6_STATUS_TIMEOUT;
        assert!(s.poll_timeout().is_empty());
        s.in_flight.as_mut().unwrap().sent_at -= ACK_TIMEOUT - XM6_STATUS_TIMEOUT;
        assert_eq!(s.poll_timeout(), write);
        assert_eq!(s.in_flight.as_ref().unwrap().retries, 1);
    }

    #[test]
    fn missing_protocol_packet_triggers_recovery_after_last_retry() {
        let mut s = MdrSession::new();
        let init = s.start_handshake("Android BLE GATT");
        for _ in 0..MAX_RETRIES {
            s.in_flight.as_mut().unwrap().sent_at -= ACK_TIMEOUT;
            assert_eq!(s.poll_timeout(), init);
            assert!(!s.link_unresponsive());
        }
        s.in_flight.as_mut().unwrap().sent_at -= ACK_TIMEOUT;
        assert!(s.poll_timeout().is_empty());
        assert!(s.link_unresponsive());
        s.rebind_xm6(true);
        assert!(!s.link_unresponsive());
        assert_eq!(s.in_flight.as_ref().unwrap().packet.payload, [0, 0]);
    }

    #[test]
    fn ack_without_protocol_reply_does_not_wait_forever() {
        let mut s = MdrSession::new();
        s.start_handshake("Windows BLE GATT");
        s.on_bytes_received(&pack_ack(0));
        assert!(s.is_idle());
        assert!(!s.link_unresponsive());
        s.handshake_deadline = Some(Instant::now());
        assert!(s.link_unresponsive());
        s.start_handshake("Windows BLE GATT");
        s.on_bytes_received(&pack_frame(DataType::DataMdr, 0, &[1, 0, 0, 2, 0, 0, 0, 0]));
        assert!(s.handshake_deadline.is_none());
        assert!(!s.link_unresponsive());
    }

    #[test]
    fn no_lock_write_before_fresh_primary_device_list() {
        let mut s = connected(true);
        let phone = "DD:EE:FF:44:55:66".to_string();
        s.apply_action(DeviceAction::SetLockedPlaybackDevice(Some(phone)));
        s.rebind_xm6(false);
        s.on_bytes_received(&pack_ack(0));
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[0x37, 1, 0]));
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 1, &[0x37, 3, 1]));
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[0x37, 2, 1, 0]));
        assert_eq!(s.state.multipoint.route_control, RouteControl::Checking);
        assert!(s.is_idle());
        s.pending_route.as_mut().unwrap().1 -= Duration::from_secs(7);
        s.poll_timeout();
        assert_eq!(s.state.multipoint.route_control, RouteControl::Unavailable);
        assert!(s.state.multipoint.locked_playback_mac.is_none());
        assert!(s.pending_route.is_none());
    }

    fn locked_xm6_gap() -> MdrSession {
        let mut s = connected(false);
        let mp = &mut s.state.multipoint;
        mp.source_switch_supported = true;
        mp.music_hand_over_supported = true;
        mp.source_switch_received = true;
        mp.music_hand_over_received = true;
        mp.source_switch_enabled = false;
        mp.music_hand_over_enabled = false;
        mp.route_received = true;
        mp.locked_playback_mac = Some("phone".into());
        mp.devices = vec![
            PairedDevice { mac: "pc".into(), name: "PC".into(), connected: true, is_playback_device: true },
            PairedDevice { mac: "phone".into(), name: "Phone".into(), connected: true, is_playback_device: false },
        ];
        s.enforce_locked_device_if_needed(false);
        s
    }

    #[test]
    fn xm6_video_gap_preserves_hardware_locks() {
        let mut s = locked_xm6_gap();
        assert!(s.takeover_probe.is_some());
        assert!(s.tx_queue.is_empty());
        s.state.multipoint.devices[0].is_playback_device = false;
        s.state.multipoint.devices[1].is_playback_device = true;
        s.enforce_locked_device_if_needed(false);
        assert!(s.takeover_probe.is_none());
        assert!(s.tx_queue.is_empty());
    }

    #[test]
    fn xm6_persistent_takeover_requires_delayed_route_reply() {
        let mut s = locked_xm6_gap();
        s.enforce_locked_device_if_needed(true);
        assert!(s.pending_lock_after_switch.is_none());
        s.takeover_probe.as_mut().unwrap().1 -= Duration::from_millis(400);
        s.poll_timeout();
        assert!(s.takeover_probe.as_ref().unwrap().2);
        s.enforce_locked_device_if_needed(false);
        assert!(s.pending_lock_after_switch.is_none());
        s.enforce_locked_device_if_needed(true);
        assert!(s.pending_lock_after_switch.is_some());
        assert!(!s.tx_queue.iter().any(|p| p.payload == [0x38, 3, 0]));
    }

    fn partial_xm6() -> MdrSession {
        let mut s = locked_xm6_gap();
        s.check_saved_lock = true;
        s.state.multipoint.source_switch_enabled = true;
        s.enforce_locked_device_if_needed(false);
        assert!(matches!(s.partial_lock, Some(PartialLock::RecheckAt(_))));
        assert!(s.is_idle());
        s.partial_lock = Some(PartialLock::RecheckAt(Instant::now()));
        let reads = s.poll_timeout();
        assert!(!reads.is_empty());
        assert!(!s.state.multipoint.route_received);
        assert!(!s.state.multipoint.lock_status_known());
        s.in_flight = None;
        s.tx_queue.clear();
        s.state.multipoint.source_switch_received = true;
        s.state.multipoint.music_hand_over_received = true;
        s.enforce_locked_device_if_needed(false);
        assert!(s.is_idle());
        s.state.multipoint.route_received = true;
        s
    }

    #[test]
    fn xm6_partial_lock_requests_route_once_without_interrupting_pc() {
        let mut s = partial_xm6();
        s.enforce_locked_device_if_needed(true);
        assert_eq!(s.tx_queue.len(), 1);
        assert_eq!(&s.tx_queue.pop_front().unwrap().payload[..2], &[0x3c, 1]);
        assert!(s.pending_switch_verify.is_none());
        assert!(s.pending_reconnect.is_none());
        s.pending_lock_after_switch = None; // No answer from the earbuds.
        s.enforce_locked_device_if_needed(true);
        assert!(s.is_idle());
        s.state.multipoint.devices[0].is_playback_device = false;
        s.state.multipoint.devices[1].is_playback_device = true;
        s.enforce_locked_device_if_needed(true);
        assert_eq!(s.tx_queue.pop_front().unwrap().payload, [0x38, 1, 0]);
        assert_eq!(s.tx_queue.pop_front().unwrap().payload, [0x38, 3, 1]);
        assert!(!s.check_saved_lock);
    }

    #[test]
    fn xm6_partial_lock_respects_peer_unlock_and_secondary_bud() {
        let mut s = partial_xm6();
        s.state.multipoint.music_hand_over_enabled = true;
        s.enforce_locked_device_if_needed(true);
        assert!(s.state.multipoint.locked_playback_mac.is_none());
        assert!(s.is_idle());
        let mut s = partial_xm6();
        s.set_secondary_ble(true);
        s.enforce_locked_device_if_needed(true);
        assert!(s.partial_lock.is_none());
        assert!(s.is_idle());
    }

    #[test]
    fn xm6_live_source_reset_waits_for_handover_before_clearing_target() {
        let mut s = locked_xm6_gap();
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[0x39, 1, 1, 0]));
        assert!(s.state.multipoint.locked_playback_mac.is_some());
        assert!(matches!(s.partial_lock, Some(PartialLock::RecheckAt(_))));
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 1, &[0x39, 3, 0]));
        assert!(s.state.multipoint.locked_playback_mac.is_none());
        assert!(s.is_idle());
    }

    #[test]
    fn xm6_switch_then_lock_keeps_lock_on_temporary_unlock_readback() {
        let mut s = connected(false);
        let pc = "AA:BB:CC:11:22:33".to_string();
        let phone = "DD:EE:FF:44:55:66".to_string();
        s.state.multipoint.supported = true;
        s.state.multipoint.source_switch_supported = true;
        s.state.multipoint.music_hand_over_supported = true;
        s.state.multipoint.source_switch_enabled = false;
        s.state.multipoint.music_hand_over_enabled = false;
        s.state.multipoint.source_switch_received = true;
        s.state.multipoint.music_hand_over_received = true;
        s.state.multipoint.route_received = true;
        s.state.multipoint.devices = vec![
            PairedDevice { mac: pc.clone(), name: "PC".into(), connected: true, is_playback_device: true },
            PairedDevice { mac: phone.clone(), name: "Phone".into(), connected: true, is_playback_device: false },
        ];

        let _ = s.apply_action(DeviceAction::SetLockedPlaybackDevice(Some(phone.clone())));
        assert_eq!(s.state.multipoint.locked_playback_mac.as_deref(), Some(phone.as_str()));

        // Simulate reading temporary unlock flags (SSC=1, MHO=0) before switch completes.
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[0x37, 1, 1]));
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 1, &[0x37, 3, 0]));
        assert_eq!(
            s.state.multipoint.locked_playback_mac.as_deref(),
            Some(phone.as_str())
        );
        assert!(s.pending_lock_after_switch.is_some());
    }

    #[test]
    fn xm6_switch_success_0x3d_triggers_immediate_refresh() {
        let mut s = connected(false);
        let target = "DD:EE:FF:44:55:66".to_string();
        s.state.multipoint.supported = true;
        s.state.multipoint.source_switch_supported = true;
        s.state.multipoint.devices = vec![
            PairedDevice { mac: "AA:BB:CC:11:22:33".into(), name: "PC".into(), connected: true, is_playback_device: true },
            PairedDevice { mac: target.clone(), name: "Phone".into(), connected: true, is_playback_device: false },
        ];
        let _ = s.apply_action(DeviceAction::MultipointSwitchPlayback(target.clone()));
        s.pending_switch_verify.as_mut().unwrap().sent_at = Some(Instant::now());
        s.in_flight = None;

        let mut ok = vec![0x3D, 1, 0];
        ok.extend_from_slice(target.as_bytes());
        let tx = s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &ok));
        assert!(tx.len() >= 2, "expected ACK + immediate RefreshMultipoint");
        assert!(s.pending_switch_verify.as_ref().unwrap().query_sent);
    }

    #[test]
    fn xm6_switch_action_skips_queued_idle_polls() {
        let mut s = connected(false);
        s.state.multipoint.supported = true;
        s.state.multipoint.source_switch_supported = true;
        s.state.multipoint.source_switch_enabled = true;
        s.state.multipoint.devices = vec![
            PairedDevice { mac: "AA:BB:CC:11:22:33".into(), name: "PC".into(), connected: true, is_playback_device: true },
            PairedDevice { mac: "DD:EE:FF:44:55:66".into(), name: "Phone".into(), connected: true, is_playback_device: false },
        ];
        s.enqueue(OutgoingPacket {
            data_type: DataType::DataMdr,
            payload: vec![v2::t1::cmd::NCASM_GET_PARAM, 0x17],
        });
        s.enqueue(OutgoingPacket {
            data_type: DataType::DataMdrNo2,
            payload: vec![v2::t2::cmd::PERI_GET_PARAM, v2::t2::peri::PAIRING_WITH_COD],
        });

        let tx = s.apply_action(DeviceAction::MultipointSwitchPlayback(
            "DD:EE:FF:44:55:66".into(),
        ));
        assert_eq!(tx.len(), 1);
        assert!(s.in_flight.as_ref().unwrap().packet.payload.starts_with(&[0x3C, 0x01]));
        assert!(s.tx_queue.iter().all(|p| !is_idle_status_read(p)));
    }

    #[test]
    fn xm6_background_lock_has_short_deadlines_only_during_verification() {
        let mut s = locked_xm6_gap();
        s.state.multipoint.supported = true;
        s.set_background(true);
        assert!(s.monitors_xm6_lock());
        assert!(s.is_idle() && s.lock_timer_pending());
        s.takeover_probe.as_mut().unwrap().1 -= Duration::from_millis(400);
        assert_eq!(s.poll_timeout().len(), 1);
        assert_eq!(s.in_flight.as_ref().unwrap().packet.payload[0], 0x36);
        s.state.multipoint.devices[0].is_playback_device = false;
        s.state.multipoint.devices[1].is_playback_device = true;
        s.enforce_locked_device_if_needed(true);
        assert!(!s.lock_timer_pending());
        assert!(s.tx_queue.is_empty());
        s.set_secondary_ble(true);
        assert!(!s.monitors_xm6_lock());
        s.set_secondary_ble(false);
        s.set_persisted_locked_mac(None);
        assert!(!s.monitors_xm6_lock());
    }

    #[test]
    fn xm6_background_pauses_idle_ble_polling_and_refreshes_on_resume() {
        let mut s = polled_xm6();
        s.state.multipoint.supported = true;
        assert!(s.set_background(true).is_empty());
        s.last_control_ack -= XM6_IDLE_INTERVAL * 4;
        s.last_multipoint_poll -= IDLE_SYNC_INTERVAL * 2;
        assert!(s.poll_timeout().is_empty());
        assert!(s.is_idle());

        let resume = s.set_background(false);
        assert_eq!(resume.len(), 1);
        assert!(!s.is_idle());
    }
}

#[cfg(test)]
mod xm4_le_tests {
    use super::*;
    use crate::frame::unpack_frame;

    fn xm4() -> MdrSession {
        let mut s = MdrSession::new();
        s.state.connected = true;
        s.state.protocol = ProtocolVersion::V2;
        s.state.model_name = "WF-1000XM4".into();
        s.state.fw_version = "2.1.0".into();
        s
    }

    fn rx(s: &mut MdrSession, seq: u8, data: &[u8]) -> Vec<Vec<u8>> {
        s.on_bytes_received(&pack_frame(DataType::DataMdr, seq, data))
    }

    fn check(tx: Vec<Vec<u8>>, payload: &[u8]) {
        let frame = unpack_frame(tx.last().unwrap()).unwrap();
        assert_eq!(frame.data_type, DataType::DataMdr);
        assert_eq!(frame.payload, payload);
    }

    #[test]
    fn xm4_multipoint_confirms_only_its_own_prompt() {
        let mut s = xm4();
        s.state.fw_version = "2.3.1".into();
        s.state.general_settings.push(GeneralSetting {
            slot: 1, title: "MULTIPOINT_SETTING".into(), subtitle: String::new(),
            value: GeneralSettingValue::Bool(false),
        });
        let enable = DeviceAction::SetGeneralSettingBool { slot: 1, enabled: true };
        s.state.le_audio = Some(true);
        assert!(s.apply_action(enable.clone()).is_empty());
        s.state.le_audio = Some(false);
        check(s.apply_action(enable), &[0x94, 0, 0]);
        check(s.on_bytes_received(&pack_ack(0)), &[0xd8, 0xd2, 0, 0]);
        s.on_bytes_received(&pack_ack(1));
        assert_eq!(rx(&mut s, 0, &[0x99, 0, 0x2c, 1]).len(), 1);
        check(rx(&mut s, 1, &[0x99, 0, 7, 1]), &[0x98, 0, 7, 1]);
        check(s.on_bytes_received(&pack_ack(0)), &[0x94, 0, 1]);
        check(s.on_bytes_received(&pack_ack(1)), &[0xd6, 0xd2]);
        s.on_bytes_received(&pack_ack(0));
        assert_eq!(rx(&mut s, 0, &[0x99, 0, 7, 1]).len(), 1);
    }

    #[test]
    fn xm4_multipoint_disable_confirms_alert_in_le_audio_and_prep_actions_cover_dsee() {
        let mut s = xm4();
        s.state.fw_version = "2.3.1".into();
        s.state.le_audio = Some(true);
        s.state.dsee_enabled = true;
        s.state.general_settings.push(GeneralSetting {
            slot: 1, title: "MULTIPOINT_SETTING".into(), subtitle: String::new(),
            value: GeneralSettingValue::Bool(true),
        });
        let prep = v2::xm4_le_prep_actions(&s.state);
        assert_eq!(prep.len(), 2);
        assert!(matches!(prep[0], DeviceAction::SetDsee(false)));
        assert!(matches!(prep[1], DeviceAction::SetGeneralSettingBool { slot: 1, enabled: false }));

        check(s.apply_action(prep[1].clone()), &[0x94, 0, 0]);
        check(s.on_bytes_received(&pack_ack(0)), &[0xd8, 0xd2, 0, 1]);
        assert!(s.has_pending_mp_prompt());
        s.on_bytes_received(&pack_ack(1));
        check(rx(&mut s, 0, &[0x99, 0, 7, 1]), &[0x98, 0, 7, 1]);
        assert!(!s.has_pending_mp_prompt());
        check(s.on_bytes_received(&pack_ack(0)), &[0x94, 0, 1]);
        check(s.on_bytes_received(&pack_ack(1)), &[0xd6, 0xd2]);
    }

    #[test]
    fn query_requires_model_firmware_and_valid_table_one_reply() {
        let mut s = xm4();
        s.state.model_name.clear();
        s.state.fw_version.clear();
        assert_eq!(rx(&mut s, 0, b"\x05\x02\x052.1.0").len(), 1);
        check(rx(&mut s, 1, b"\x05\x01\x0aWF-1000XM4"), &[0x46, 12]);
        s.on_bytes_received(&pack_ack(0));
        s.on_bytes_received(&pack_frame(DataType::DataMdrNo2, 0, &[0x47, 12, 0]));
        rx(&mut s, 0, &[0x47, 12, 2]);
        assert_eq!(s.state.le_audio, None);
        assert!(s.apply_action(DeviceAction::SetLeAudio(true)).is_empty());
        rx(&mut s, 1, &[0x47, 12, 1]);
        assert_eq!(s.state.le_audio, Some(false));
        s.state.fw_version = "2.3.0".into();
        assert!(s.apply_action(DeviceAction::SetLeAudio(true)).is_empty());
        s.state.fw_version = "2.1.0".into();
        s.state.model_name = "WH-1000XM4".into();
        assert!(s.apply_action(DeviceAction::SetLeAudio(true)).is_empty());
    }

    #[test]
    fn xm4_231_reads_current_mode_and_status_before_enabling() {
        let mut s = xm4();
        s.state.fw_version.clear();
        check(rx(&mut s, 0, b"\x05\x02\x052.3.1"), &[0x46, 12]);
        check(s.on_bytes_received(&pack_ack(0)), &[0x42, 12]);
        check(s.on_bytes_received(&pack_ack(1)), &[0x40, 0]);
        s.on_bytes_received(&pack_ack(0));
        rx(&mut s, 1, &[0x47, 12, 1]);
        assert_eq!(s.state.le_audio, Some(false));
        assert!(!s.state.le_audio_changeable);
        assert!(s.apply_action(DeviceAction::SetLeAudio(true)).is_empty());
        rx(&mut s, 0, &[0x43, 12, 1]);
        assert!(s.apply_action(DeviceAction::SetLeAudio(true)).is_empty());
        rx(&mut s, 1, &[0x43, 12, 0]);
        check(s.apply_action(DeviceAction::SetLeAudio(true)), &[0x48, 12, 0, 1]);
    }

    #[test]
    fn enable_waits_for_readback_even_after_notification() {
        let mut s = xm4();
        rx(&mut s, 0, &[0x47, 12, 1]);
        check(s.apply_action(DeviceAction::SetLeAudio(true)), &[0x48, 12, 0, 1]);
        s.on_bytes_received(&pack_ack(0));
        rx(&mut s, 1, &[0x49, 12, 0]);
        assert!(s.apply_action(DeviceAction::SetLeAudio(true)).is_empty());
        assert_eq!(s.state.le_audio, Some(false));
        s.le_switch.as_mut().unwrap().sent -= Duration::from_secs(4);
        check(s.poll_timeout(), &[0x46, 12]);
        s.on_bytes_received(&pack_ack(1));
        rx(&mut s, 0, &[0x47, 12, 0]);
        assert_eq!(s.state.le_audio, Some(true));
        assert_eq!(s.state.le_audio_pending, None);
        assert!(!s.state.le_audio_failed);
    }

    #[test]
    fn disable_confirms_only_the_requested_classic_transition_once() {
        let mut s = xm4();
        rx(&mut s, 0, &[0x47, 12, 0]);
        check(s.apply_action(DeviceAction::SetLeAudio(false)), &[0x94, 0, 0]);
        check(s.on_bytes_received(&pack_ack(0)), &[0x48, 12, 1, 0]);
        s.on_bytes_received(&pack_ack(1));
        assert_eq!(rx(&mut s, 1, &[0x99, 0, 0x2d, 1]).len(), 1);
        check(rx(&mut s, 0, &[0x99, 0, 0x2c, 1]), &[0x98, 0, 0x2c, 1]);
        s.on_bytes_received(&pack_ack(0));
        assert_eq!(rx(&mut s, 1, &[0x99, 0, 0x2c, 1]).len(), 1);
        s.le_switch.as_mut().unwrap().sent -= Duration::from_secs(4);
        check(s.poll_timeout(), &[0x46, 12]);
        s.on_bytes_received(&pack_ack(1));
        check(rx(&mut s, 0, &[0x47, 12, 1]), &[0x94, 0, 1]);
        assert_eq!(s.state.le_audio, Some(false));
        assert!(!s.state.le_audio_failed);
    }

    #[test]
    fn timeout_and_disconnect_never_imply_success() {
        let mut s = xm4();
        s.state.le_audio = Some(false);
        s.apply_action(DeviceAction::SetLeAudio(true));
        s.on_bytes_received(&pack_ack(0));
        s.le_switch.as_mut().unwrap().sent -= Duration::from_secs(9);
        s.poll_timeout();
        assert!(s.state.le_audio_failed);
        assert_eq!(s.state.le_audio, Some(false));
        s.reset();
        assert_eq!(s.state.le_audio, None);
        assert_eq!(s.state.le_audio_pending, None);
        assert!(!s.state.le_audio_failed);
    }

    fn xm6_official(secondary_ble: bool) -> MdrSession {
        let mut s = MdrSession::new();
        s.start_handshake("Android BLE GATT");
        s.in_flight = None;
        s.state.model_name = "WF-1000XM6".into();
        s.state.fw_version = "2.1.0".into();
        s.state.protocol = ProtocolVersion::V2;
        s.state.nc_asm.wire_variant = NcAsmWireVariant::V2DualNcSeamlessNa;
        s.state.multipoint.capabilities_received = true;
        s.state.le_audio_supported = true;
        s.state.le_audio_changeable = true;
        s.set_secondary_ble(secondary_ble);
        s
    }

    #[test]
    fn official_support_function_discovers_and_switches_both_directions_with_flexible_alerts() {
        let mut s = MdrSession::new();
        s.state.connected = true;
        s.state.protocol = ProtocolVersion::V2;
        // SupportFunction advertises CLASSIC_ONLY_LE_CLASSIC_SETTING (0x42)
        rx(&mut s, 0, &[0x07, 0x00, 0x01, 0x42, 0x00]);
        assert!(s.state.le_audio_supported);
        assert!(s.state.le_audio_changeable);

        // Model info for WF-1000XM6 does not clear official LE Audio support
        rx(&mut s, 1, b"\x05\x01\x0aWF-1000XM6");
        rx(&mut s, 0, &[0x47, 0x0c, 0x01]); // Classic only
        assert_eq!(s.state.le_audio, Some(false));

        // Unsolicited notification updates state when idle
        rx(&mut s, 1, &[0x49, 0x0c, 0x00]);
        assert_eq!(s.state.le_audio, Some(true));
        rx(&mut s, 0, &[0x49, 0x0c, 0x01]);
        assert_eq!(s.state.le_audio, Some(false));

        // Status lock (e.g., bud in case) blocks switching until unlocked
        rx(&mut s, 1, &[0x45, 0x0c, 0x01]);
        assert!(!s.state.le_audio_changeable);
        assert!(s.apply_action(DeviceAction::SetLeAudio(true)).is_empty());
        rx(&mut s, 0, &[0x45, 0x0c, 0x00]);
        assert!(s.state.le_audio_changeable);

        // Drain initial handshake queries before switching
        s.tx_queue.clear();
        s.in_flight = None;

        // Classic -> LE Audio sends ALERT_SET_STATUS(enable) + LEA_SET_PARAM(ON, SETTING_AND_CONNECTION_METHOD_CHANGE)
        check(s.apply_action(DeviceAction::SetLeAudio(true)), &[0x94, 0, 0]);
        check(s.on_bytes_received(&pack_ack(0)), &[0x48, 0x0c, 0x00, 0x00]);
        s.on_bytes_received(&pack_ack(1));

        // Wrong-direction flexible alert (0x0E = Classic-only) is ignored
        assert_eq!(rx(&mut s, 1, &[0x99, 0x06, 0x0e, 0x00, 0x01]).len(), 1);
        // Right-direction flexible alert (0x0F = LE Audio + Classic, 1 exclusive item, POSITIVE_NEGATIVE=1) is confirmed
        check(
            rx(&mut s, 0, &[0x99, 0x06, 0x0f, 0x01, 0x04, 0x01]),
            &[0x98, 0x06, 0x0f, 0x01],
        );
        s.on_bytes_received(&pack_ack(0));

        // Readback confirms LE Audio ON and restores alert status
        s.le_switch.as_mut().unwrap().sent -= Duration::from_secs(4);
        check(s.poll_timeout(), &[0x46, 0x0c]);
        s.on_bytes_received(&pack_ack(1));
        check(rx(&mut s, 1, &[0x47, 0x0c, 0x00]), &[0x94, 0, 1]);
        assert_eq!(s.state.le_audio, Some(true));
        assert_eq!(s.state.le_audio_pending, None);
        assert!(!s.state.le_audio_failed);
    }

    #[test]
    fn xm6_secondary_ble_rebinds_to_primary_for_le_audio_toggle() {
        let mut s = xm6_official(true);
        s.state.le_audio = Some(true);

        // User toggles to Classic Audio while on secondary BLE bud
        assert!(s.apply_action(DeviceAction::SetLeAudio(false)).is_empty());
        assert_eq!(s.state.le_audio_pending, Some(false));
        assert!(s.needs_primary_control());

        // Backend reclaims primary GATT endpoint
        let rebind = s.rebind_xm6(false);
        check(rebind, &[0x00, 0x00]);
        s.on_bytes_received(&pack_ack(0));

        // Primary answers CONNECT_RET_PROTOCOL_INFO -> session immediately starts Classic switch
        let after = rx(&mut s, 0, &[0x01, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00]);
        check(after, &[0x94, 0, 0]);
        check(s.on_bytes_received(&pack_ack(1)), &[0x48, 0x0c, 0x01, 0x00]);
    }

    #[test]
    fn classic_rfcomm_uses_wider_ack_timeout_and_prioritizes_multipoint_queries() {
        let mut s = MdrSession::new();
        let init = s.start_handshake("Windows RFCOMM v2");
        assert!(!init.is_empty());

        // 1200ms is NOT yet an ACK timeout on Classic RFCOMM (normal multipoint RTT can be ~1.8s).
        s.in_flight.as_mut().unwrap().sent_at -= ACK_TIMEOUT;
        assert!(s.poll_timeout().is_empty());
        // Reaching 2500ms retries the in-flight frame.
        s.in_flight.as_mut().unwrap().sent_at -= ACK_TIMEOUT_RFCOMM - ACK_TIMEOUT;
        assert_eq!(s.poll_timeout(), init);

        // Complete protocol info -> support T1 (with EQEBB + GS) -> support T2 (with multipoint 0x30).
        s.on_bytes_received(&pack_ack(0));
        s.on_bytes_received(&pack_frame(DataType::DataMdr, 0, &[0x01, 0x00, 0x03, 0x00, 0x00, 0x04, 0x00, 0x00]));
        s.on_bytes_received(&pack_ack(1)); // ack T1 support query
        s.on_bytes_received(&pack_frame(
            DataType::DataMdr,
            1,
            &[0x07, 0x00, 0x03, 0x50, 0x09, 0x68, 0x03, 0xD2, 0x11],
        ));
        s.on_bytes_received(&pack_ack(0)); // ack T2 support query
        s.on_bytes_received(&pack_frame(
            DataType::DataMdrNo2,
            0,
            &[0x07, 0x00, 0x02, 0x30, 0x02, 0x31, 0xFF],
        ));

        let mp_pos = s
            .tx_queue
            .iter()
            .position(|p| p.data_type == DataType::DataMdrNo2 && p.payload == [0x36, 0x00])
            .expect("multipoint device-list query queued");
        let eq_pos = s
            .tx_queue
            .iter()
            .position(|p| p.data_type == DataType::DataMdr && p.payload.first() == Some(&0x50))
            .expect("EQ capability query queued");
        assert!(mp_pos < eq_pos, "multipoint query ({mp_pos}) must precede EQ query ({eq_pos})");
    }

    #[test]
    fn xm4_start_le_audio_pairing_sends_4c0002_and_confirms_2f() {
        let mut s = MdrSession::new();
        s.state.connected = true;
        s.state.protocol = ProtocolVersion::V2;
        s.state.model_name = "WF-1000XM4".into();
        s.state.fw_version = "2.3.1".into();
        s.state.le_audio = Some(false);
        s.state.le_audio_changeable = true;

        let check = |frames: Vec<Vec<u8>>, expected: &[u8]| {
            let decoded = frames
                .iter()
                .filter_map(|f| {
                    let mut d = FrameDecoder::new();
                    d.push(f).into_iter().next()?.ok()
                })
                .find(|f| f.data_type == DataType::DataMdr);
            assert_eq!(decoded.map(|f| f.payload), Some(expected.to_vec()));
        };

        let tx1 = s.apply_action(DeviceAction::StartLeAudioPairing);
        check(tx1, &[0x94, 0x00, 0x00]);
        assert_eq!(s.state.le_audio_pending, Some(true));

        let tx2 = s.on_bytes_received(&pack_ack(0));
        check(tx2, &[0x4C, 0x00, 0x02]);
        assert!(s.le_switch.is_some());
        assert!(!s.le_switch.as_ref().unwrap().restore_alert);

        let _ = s.on_bytes_received(&pack_ack(1));
        let tx3 = s.on_bytes_received(&pack_frame(DataType::DataMdr, 0, &[0x99, 0x00, 0x2F, 0x01]));
        check(tx3, &[0x98, 0x00, 0x2F, 0x01]);

        let _ = s.on_bytes_received(&pack_frame(DataType::DataMdr, 1, &[0x4D, 0x00, 0x00]));
        assert_eq!(s.state.le_audio_pending, None);
        assert!(!s.state.le_audio_failed);
        assert_eq!(s.state.le_audio, Some(true));
    }

    #[test]
    fn xm4_lea_capability_parses_le_macs() {
        let mut s = MdrSession::new();
        s.state.connected = true;
        s.state.protocol = ProtocolVersion::V2;
        s.state.model_name = "WF-1000XM4".into();
        s.state.fw_version = "2.3.1".into();
        let mut payload = vec![0x41, 0x00];
        payload.extend_from_slice(b"02:00:00:00:00:0102:00:00:00:00:0202:00:00:00:00:03");
        let _ = s.on_bytes_received(&pack_frame(DataType::DataMdr, 0, &payload));
        assert_eq!(
            s.state.xm4_le_macs,
            Some(("02:00:00:00:00:03".into(), "02:00:00:00:00:02".into()))
        );
    }

    #[test]
    fn xm4_device_info_front_loads_le_audio_queries() {
        let mut s = MdrSession::new();
        s.state.connected = true;
        s.state.protocol = ProtocolVersion::V2;
        s.state.model_name = "WF-1000XM4".into();
        s.state.le_audio_supported = false;
        s.enqueue(OutgoingPacket {
            data_type: DataType::DataMdr,
            payload: vec![v2::t1::cmd::POWER_GET_STATUS, v2::t1::power::LEFT_RIGHT_BATTERY],
        });
        // CONNECT_RET_DEVICE_INFO (0x05), type=0x02 (FW version), len=5, "2.3.1"
        let payload = [0x05, 0x02, 0x05, b'2', b'.', b'3', b'.', b'1'];
        let _ = s.on_bytes_received(&pack_frame(DataType::DataMdr, 0, &payload));
        let in_flight_cmd = s.in_flight.as_ref().map(|f| f.packet.payload.first().copied());
        assert_eq!(in_flight_cmd, Some(Some(v2::t1::cmd::LEA_GET_PARAM)));
        let queued: Vec<Option<u8>> = s.tx_queue.iter().map(|p| p.payload.first().copied()).collect();
        assert_eq!(
            queued,
            vec![
                Some(v2::t1::cmd::LEA_GET_STATUS),
                Some(v2::t1::cmd::LEA_GET_CAPABILITY),
                Some(v2::t1::cmd::POWER_GET_STATUS),
            ]
        );
    }

    #[test]
    fn xm4_ambient_cycle_parses_live_bytes_and_writes_fc() {
        let mut s = MdrSession::new();
        s.state.connected = true;
        s.state.protocol = ProtocolVersion::V2;
        s.state.touch_sensor.supported = true;
        s.state.touch_sensor.with_limitation = false;

        // Live F1 03 capability from WF-1000XM4 2.3.1 (trimmed? No, exact bytes from probe).
        let cap: &[u8] = &[
            0xF1, 0x03, 0x02, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01, 0x01, 0x22, 0x10, 0x00, 0x02,
            0x04, 0x01, 0x02, 0x03, 0x04, 0x20, 0x04, 0x00, 0x00, 0x20, 0x01, 0x21, 0x02, 0x22,
            0x21, 0x30, 0x10, 0x02, 0x00, 0x00, 0x23, 0x22, 0x24, 0xFF, 0x01, 0x00, 0x00, 0x00,
            0x01, 0x00, 0x20, 0x04, 0x00, 0x01, 0x01, 0x22, 0x10, 0x00, 0x02, 0x04, 0x01, 0x02,
            0x03, 0x04, 0x20, 0x04, 0x00, 0x00, 0x20, 0x01, 0x21, 0x02, 0x22, 0x21, 0x30, 0x10,
            0x02, 0x00, 0x00, 0x23, 0x22, 0x24, 0xFF, 0x01, 0x00, 0x00, 0x00,
        ];
        // Note: 0x00 in live hex above was 0x00..0x02? Check exact live hex:
        // f1030200000004000101221000020401020304...
        let _ = s.on_bytes_received(&pack_frame(DataType::DataMdr, 0, cap));
        assert!(s.state.touch_sensor.ambient_cycle_supported);
        assert_eq!(s.state.touch_sensor.ambient_cycle_action, 0x00);
        assert_eq!(
            s.state.touch_sensor.ambient_cycle_options,
            vec![
                AmbientCycleMode::NcAsmOff,
                AmbientCycleMode::NcAsm,
                AmbientCycleMode::NcOff,
                AmbientCycleMode::AsmOff,
            ]
        );

        // Live FB 03 01 00 01 00 02 (NC + Ambient only).
        let _ = s.on_bytes_received(&pack_frame(
            DataType::DataMdr,
            1,
            &[0xFB, 0x03, 0x01, 0x00, 0x01, 0x00, 0x02],
        ));
        assert_eq!(s.state.touch_sensor.ambient_cycle, Some(AmbientCycleMode::NcAsm));

        // Write NC + Ambient + OFF (0x01).
        let tx = s.apply_action(DeviceAction::SetAmbientCycleMode(AmbientCycleMode::NcAsmOff));
        let mut d = FrameDecoder::new();
        let sent = d
            .push(&tx[0])
            .into_iter()
            .filter_map(Result::ok)
            .find(|f| f.data_type == DataType::DataMdr)
            .unwrap();
        assert_eq!(sent.payload, vec![0xFC, 0x03, 0x01, 0x00, 0x01, 0x00, 0x01]);
        assert_eq!(s.state.touch_sensor.ambient_cycle_status, TouchWriteStatus::Pending);

        // Earbud echoes FD 03 01 00 01 00 01.
        let _ = s.on_bytes_received(&pack_frame(
            DataType::DataMdr,
            0,
            &[0xFD, 0x03, 0x01, 0x00, 0x01, 0x00, 0x01],
        ));
        assert_eq!(s.state.touch_sensor.ambient_cycle, Some(AmbientCycleMode::NcAsmOff));
        assert_eq!(s.state.touch_sensor.ambient_cycle_status, TouchWriteStatus::Ready);

        // Live F1 0E (with extra limitationType byte = 0x02).
        let mut cap_e = vec![0xF1, 0x0E, 0x02];
        cap_e.extend_from_slice(&cap[2..]);
        let mut s2 = MdrSession::new();
        s2.state.connected = true;
        s2.state.protocol = ProtocolVersion::V2;
        s2.state.touch_sensor.supported = true;
        s2.state.touch_sensor.with_limitation = true;
        let _ = s2.on_bytes_received(&pack_frame(DataType::DataMdr, 0, &cap_e));
        assert!(s2.state.touch_sensor.ambient_cycle_supported);
        assert_eq!(s2.state.touch_sensor.ambient_cycle_options.len(), 4);
    }
}
