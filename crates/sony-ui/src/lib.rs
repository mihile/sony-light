//! Shared Rust egui application (`SonyLightApp`) in authentic Sony | Sound Connect style.

pub mod panels;
mod shortcuts;
pub mod theme;

pub use shortcuts::Shortcuts;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CornerRadius, RichText, Stroke, Vec2};
use sony_mdr_core::*;

use crate::panels::ActiveTab;
use crate::theme::{
    action_button, card, centered_button, draw_device_emblem, hairline, sony_checkbox, spec_tag,
    BG_CANVAS, DIVIDER, SONY_BLUE, SONY_BRONZE, SONY_LOW_RED, SURFACE_CARD, SURFACE_CONTROL,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

fn xm4_le_limit_header() -> &'static str {
    tr(
        "LE 오디오를 켜면 다음 기능이 제한됩니다.",
        "Enabling LE Audio limits the following features:",
    )
}

fn xm4_le_limit_items() -> [&'static str; 2] {
    [
        tr(
            "2대 기기 동시 연결(멀티포인트) 사용 불가",
            "Multipoint (2 simultaneous devices) is unavailable",
        ),
        tr(
            "LE 오디오 연결 중에는 노이즈 캔슬링, EQ 등 설정 변경 불가",
            "Noise Cancelling, EQ, and other settings cannot be changed while connected via LE Audio",
        ),
    ]
}

fn list_item_row(
    ui: &mut egui::Ui,
    marker: &str,
    marker_w: f32,
    text: &str,
    size: f32,
    color: Color32,
) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (marker_rect, _) =
            ui.allocate_exact_size(Vec2::new(marker_w, size * 1.3), egui::Sense::hover());
        ui.painter().text(
            egui::pos2(marker_rect.left(), marker_rect.center().y),
            egui::Align2::LEFT_CENTER,
            marker,
            egui::FontId::proportional(size),
            color,
        );
        let text_w = ui.available_width().max(80.0);
        ui.allocate_ui_with_layout(
            Vec2::new(text_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(text_w);
                ui.add(egui::Label::new(RichText::new(text).size(size).color(color)).wrap());
            },
        );
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoticePrefs {
    pub hide_xm4_le_pairing: bool,
    pub hide_xm4_le_switch: bool,
}

impl NoticePrefs {
    pub fn any_hidden(self) -> bool {
        self.hide_xm4_le_pairing || self.hide_xm4_le_switch
    }

    pub fn to_bitmask(self) -> u32 {
        (self.hide_xm4_le_pairing as u32) | ((self.hide_xm4_le_switch as u32) << 1)
    }

    pub fn from_bitmask(mask: u32) -> Self {
        Self {
            hide_xm4_le_pairing: (mask & 1) != 0,
            hide_xm4_le_switch: (mask & 2) != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopPrefs {
    pub close_to_tray: bool,
    pub start_with_windows: bool,
    pub shortcuts: Shortcuts,
}

impl Default for DesktopPrefs {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            start_with_windows: false,
            shortcuts: Shortcuts::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Show,
    Quit,
}

/// Wake the UI after queuing data unless repaints are suppressed (e.g. hidden tray window).
pub struct UiSender<T> {
    tx: std::sync::mpsc::Sender<T>,
    ctx: Option<egui::Context>,
    suppressed: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl<T> UiSender<T> {
    pub fn channel(ctx: Option<egui::Context>) -> (Self, std::sync::mpsc::Receiver<T>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (Self { tx, ctx, suppressed: None }, rx)
    }

    pub fn with_suppressed(mut self, suppressed: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.suppressed = Some(suppressed);
        self
    }

    pub fn send(&self, event: T) -> Result<(), std::sync::mpsc::SendError<T>> {
        self.tx.send(event)?;
        let hidden = self
            .suppressed
            .as_ref()
            .is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed));
        if !hidden {
            if let Some(ctx) = &self.ctx {
                ctx.request_repaint();
            }
        }
        Ok(())
    }
}

/// Bluetooth may keep polling for hours while the tray window or phone UI
/// is asleep. Keep one snapshot, not a queue of every intermediate reading.
pub enum DeviceEvent {
    Updated(Arc<DeviceState>),
    Disconnected(Option<String>),
}

#[derive(Clone, Default)]
pub struct DeviceReceiver(Arc<Mutex<Option<DeviceEvent>>>);

impl DeviceReceiver {
    pub fn take(&self) -> Option<DeviceEvent> {
        self.0.lock().unwrap().take()
    }
}

pub struct DeviceSender {
    slot: DeviceReceiver,
    last: Option<Arc<DeviceState>>,
    ctx: Option<egui::Context>,
    suppressed: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl DeviceSender {
    pub fn channel(ctx: Option<egui::Context>) -> (Self, DeviceReceiver) {
        let slot = DeviceReceiver::default();
        (
            Self {
                slot: slot.clone(),
                last: None,
                ctx,
                suppressed: None,
            },
            slot,
        )
    }

    pub fn with_suppressed(mut self, suppressed: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.suppressed = Some(suppressed);
        self
    }

    pub fn publish(&mut self, state: &DeviceState) {
        if self.last.as_deref() == Some(state) {
            return;
        }
        let snapshot = Arc::new(state.clone());
        self.last = Some(snapshot.clone());
        self.replace(DeviceEvent::Updated(snapshot));
    }

    // Disconnect is terminal and supersedes any unread state.
    pub fn disconnect(self, error: Option<String>) {
        self.replace(DeviceEvent::Disconnected(error));
    }

    fn replace(&self, event: DeviceEvent) {
        let wake = self.slot.0.lock().unwrap().replace(event).is_none();
        let hidden = self
            .suppressed
            .as_ref()
            .is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed));
        if wake && !hidden {
            if let Some(ctx) = &self.ctx {
                ctx.request_repaint();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioRoute {
    Auto,
    /// Change the audio transport without changing the stored LE setting.
    Classic,
    DisableLe,
    LePairing,
    Lc3,
}

struct HeaderCodec<'a> {
    active: &'a str,
}

impl<'a> HeaderCodec<'a> {
    fn from_state(state: &'a DeviceState) -> Option<Self> {
        if !state.connected {
            return None;
        }
        let active = state.audio_codec.split_whitespace().next()?;
        Some(Self { active })
    }

    fn width(&self) -> f32 { theme::CODEC_SLOT }

    fn draw(&self, ui: &mut egui::Ui) {
        theme::spec_tag(ui, self.active);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamRecoveryState {
    pub supported: bool,
    pub has_diagnostics: bool,
    pub pair_ready: bool,
    pub left_associated: bool,
    pub right_associated: bool,
    pub left_mac: String,
    pub right_mac: String,
    pub auto_enabled: bool,
    pub status: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShizukuState {
    pub supported: bool,
    pub user_enabled: bool,
    pub installed: bool,
    pub binder_alive: bool,
    pub permission_granted: bool,
    pub xm4_75ms_enabled: bool,
    pub xm4_75ms_live: bool,
}

impl ShizukuState {
    pub fn is_ready(self) -> bool {
        self.supported && self.user_enabled && self.binder_alive && self.permission_granted
    }
}

pub trait SonyBackend {
    fn refresh_devices(&mut self);
    fn is_refreshing(&self) -> bool {
        false
    }
    fn devices(&self) -> &[BluetoothDeviceEntry];
    fn connect(&mut self, device: &BluetoothDeviceEntry);
    fn connect_route(&mut self, device: &BluetoothDeviceEntry, _route: AudioRoute) {
        self.connect(device);
    }
    fn disconnect(&mut self);
    fn send_action(&mut self, action: DeviceAction);
    fn poll(&mut self) -> bool;
    fn state(&self) -> &DeviceState;
    fn is_connecting(&self) -> bool;
    fn last_error(&self) -> Option<&str>;
    fn xm4_route_issue(&self) -> Option<&'static str> { None }
    fn clear_error(&mut self);
    fn shizuku_state(&self) -> ShizukuState { ShizukuState::default() }
    fn set_shizuku_enabled(&mut self, _enabled: bool) {}
    fn request_shizuku_permission(&mut self) {}
    fn set_xm4_75ms_codec(&mut self, _enabled: bool) {}
    fn take_ui_toast(&mut self) -> Option<String> { None }
    fn stream_recovery_state(&self) -> Option<StreamRecoveryState> { None }
    fn set_stream_recovery_auto(&mut self, _enabled: bool) {}
    fn associate_stream_recovery(&mut self) {}
    fn reconnect_stream_bud(&mut self, _mac: String) {}
    fn xm6_speaker_route(&self) -> bool { false }
    fn xm6_stream_status(&self) -> String { String::new() }
    fn take_open_stream_recovery(&mut self) -> bool { false }
    fn xm4_needs_pairing(&self) -> bool { false }
    fn take_xm4_pairing_notice(&mut self) -> bool { false }
    fn open_bluetooth_settings(&self) {}
    fn set_egui_ctx(&mut self, _ctx: egui::Context) {}
    fn desktop_prefs(&self) -> Option<DesktopPrefs> {
        None
    }
    fn update_desktop_prefs(&mut self, _prefs: DesktopPrefs) {}
    fn notice_prefs(&self) -> NoticePrefs {
        NoticePrefs::default()
    }
    fn update_notice_prefs(&mut self, _prefs: NoticePrefs) {}
    fn language_pref(&self) -> LanguagePref {
        sony_mdr_core::i18n::language_pref()
    }
    fn update_language_pref(&mut self, pref: LanguagePref) {
        sony_mdr_core::i18n::set_language_pref(pref);
    }
    fn set_in_tray(&mut self, _hidden: bool) {}
    fn is_backgrounded(&self) -> bool {
        false
    }
    /// Hide the OS window directly after the current frame returns `EventResult::Wait`,
    /// avoiding `ViewportCommand::Visible(false)` whose implicit `request_repaint()` traps
    /// `eframe 0.31` in `ControlFlow::Poll` (100% CPU) on a hidden Win32 window.
    fn hide_window(&self) {}
    fn take_window_command(&mut self) -> Option<WindowCommand> {
        None
    }
}

/// Track the request separately from the source actually reported by the headset.
struct PlaybackRequest {
    target: String,
    started: Instant,
    previous_error: bool,
}

impl PlaybackRequest {
    fn update(&mut self, mp: &MultipointState, elapsed: Duration) -> Option<String> {
        let Some(dev) = mp
            .devices
            .iter()
            .find(|d| d.mac == self.target && d.connected)
        else {
            return Some(tr("전환할 기기의 연결이 끊겼습니다.", "Target device disconnected.").into());
        };
        if dev.is_playback_device {
            return Some(if is_ko() {
                format!("{} 기기를 재생 대상으로 선택했습니다.", dev.name)
            } else {
                format!("Switched playback to {}.", dev.name)
            });
        }
        // On a retry the first UI frame can still contain the preceding failure.
        if mp.last_switch_error && !self.previous_error {
            return Some(tr("재생을 전환하지 못했습니다.", "Failed to switch playback.").into());
        }
        self.previous_error = mp.last_switch_error;
        if elapsed >= Duration::from_secs(6) {
            return Some(tr("재생 전환을 확인하지 못했습니다.", "Could not confirm playback switch.").into());
        }
        None
    }
}

/// Smooth Android-style kinetic fling inertia for egui ScrollArea.
#[derive(Default)]
struct MobileFling {
    dragging: bool,
    last_y: Option<f32>,
    last_move_t: f64,
    track_vel: f32,
    glide_vel: f32,
}

impl MobileFling {
    fn reset(&mut self) {
        self.dragging = false;
        self.last_y = None;
        self.track_vel = 0.0;
        self.glide_vel = 0.0;
    }

    fn update(&mut self, ctx: &egui::Context, viewport: egui::Rect) -> f32 {
        let (down, pressed, released, pos, now, dt) = ctx.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.interact_pos(),
                i.time,
                i.stable_dt.clamp(0.001, 0.05),
            )
        });

        if pressed {
            self.glide_vel = 0.0;
            if pos.is_some_and(|p| viewport.contains(p)) {
                self.dragging = true;
                self.last_y = pos.map(|p| p.y);
                self.last_move_t = now;
                self.track_vel = 0.0;
            }
        }

        if down && self.dragging {
            if let Some(p) = pos {
                if let Some(prev_y) = self.last_y {
                    let dy = p.y - prev_y;
                    let move_dt = (now - self.last_move_t) as f32;
                    if dy.abs() > 0.25 && move_dt > 0.0005 {
                        let inst_vel = (dy / move_dt).clamp(-3600.0, 3600.0);
                        self.track_vel = self.track_vel * 0.45 + inst_vel * 0.55;
                        self.last_y = Some(p.y);
                        self.last_move_t = now;
                    } else if (now - self.last_move_t) > 0.09 {
                        self.track_vel = 0.0;
                    }
                } else {
                    self.last_y = Some(p.y);
                    self.last_move_t = now;
                }
            }
            return 0.0;
        }

        if released && self.dragging {
            self.dragging = false;
            self.last_y = None;
            if (now - self.last_move_t) < 0.09 && self.track_vel.abs() > 90.0 {
                self.glide_vel = self.track_vel;
            }
            self.track_vel = 0.0;
        }

        if self.glide_vel.abs() > 12.0 {
            let delta = self.glide_vel * dt;
            // Smooth ~0.9s deceleration curve similar to Android OverScroller.
            self.glide_vel *= 0.04_f32.powf(dt);
            ctx.request_repaint();
            delta
        } else {
            self.glide_vel = 0.0;
            0.0
        }
    }
}

pub struct SonyLightApp<B: SonyBackend> {
    backend: B,
    active_tab: ActiveTab,
    tab_changed_at: Option<f64>,
    mobile_fling: MobileFling,
    playback_request: Option<PlaybackRequest>,
    show_app_settings: bool,
    show_stream_recovery: bool,
    confirm_reconnect_bud: Option<(String, String)>,
    recording: Option<usize>,
    confirm_power_off: bool,
    confirm_unpair: Option<PairedDevice>,
    show_xm4_pairing_notice: bool,
    xm4_setup_device: Option<BluetoothDeviceEntry>,
    xm4_first_setup: bool,
    xm4_pairing_dont_show: bool,
    confirm_xm4_le_switch: bool,
    xm4_le_switch_dont_show: bool,
    prev_le_audio_pending: Option<bool>,
    removing: Option<(String, Instant, bool)>,
    force_quit: bool,
    initialized: bool,
    next_scan: Option<Instant>,
    hide_on_boot_frames: u8,
    pending_hide_to_tray: bool,
    mobile_top_inset: f32,
    toast: Option<(String, Instant)>,
}

impl<B: SonyBackend> SonyLightApp<B> {
    pub fn new(backend: B, mobile_top_inset: f32) -> Self {
        Self::new_with_hidden(backend, mobile_top_inset, false)
    }

    pub fn new_with_hidden(backend: B, mobile_top_inset: f32, start_hidden: bool) -> Self {
        Self {
            backend,
            active_tab: ActiveTab::Sound,
            tab_changed_at: None,
            mobile_fling: MobileFling::default(),
            playback_request: None,
            show_app_settings: false,
            show_stream_recovery: false,
            confirm_reconnect_bud: None,
            recording: None,
            confirm_power_off: false,
            confirm_unpair: None,
            show_xm4_pairing_notice: false,
            xm4_setup_device: None,
            xm4_first_setup: false,
            xm4_pairing_dont_show: false,
            confirm_xm4_le_switch: false,
            xm4_le_switch_dont_show: false,
            prev_le_audio_pending: None,
            removing: None,
            force_quit: false,
            initialized: false,
            next_scan: None,
            hide_on_boot_frames: if start_hidden { 3 } else { 0 },
            pending_hide_to_tray: false,
            mobile_top_inset,
            toast: None,
        }
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }
}

impl<B: SonyBackend> eframe::App for SonyLightApp<B> {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render(ctx);
    }
}

impl<B: SonyBackend> SonyLightApp<B> {
    pub fn render(&mut self, ctx: &egui::Context) {
        if !self.initialized {
            self.backend.set_egui_ctx(ctx.clone());
            if !self.backend.is_backgrounded() {
                theme::setup_fonts_and_style(ctx);
                if !self.backend.is_connecting() {
                    self.backend.refresh_devices();
                    self.next_scan = Some(Instant::now() + Duration::from_secs(4));
                }
                self.initialized = true;
            }
        }

        // Handle commands coming from the Windows system tray
        let mut woke_window = false;
        while let Some(wcmd) = self.backend.take_window_command() {
            match wcmd {
                WindowCommand::Show => {
                    woke_window = true;
                    self.backend.set_in_tray(false);
                    self.hide_on_boot_frames = 0;
                    self.pending_hide_to_tray = false;
                    self.next_scan = None;
                    if !self.backend.is_connecting() {
                        self.backend.refresh_devices();
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    ctx.request_repaint();
                }
                WindowCommand::Quit => {
                    self.force_quit = true;
                    self.backend.disconnect();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        // Complete a hide-to-tray drain: egui's send_viewport_cmd(CancelClose) sets
        // repaint.outstanding = 1, so we wait until `!ctx.has_requested_repaint()`
        // while the window is still visible. Only on the exact frame where
        // repaint_delay == Duration::MAX do we hide the Win32 HWND directly via
        // ShowWindow(SW_HIDE), leaving eframe parked in ControlFlow::Wait (0% CPU).
        if self.pending_hide_to_tray {
            if !ctx.has_requested_repaint() {
                self.pending_hide_to_tray = false;
                self.backend.hide_window();
            }
            return;
        }

        // Never use ViewportCommand::Visible(false): egui's send_viewport_cmd unconditionally
        // calls request_repaint(), which traps eframe in ControlFlow::Poll once hidden.
        if self.hide_on_boot_frames > 0 && !ctx.has_requested_repaint() {
            self.hide_on_boot_frames = 0;
            self.backend.hide_window();
        }

        // Intercept X button close -> minimize cleanly to system tray when enabled
        if ctx.input(|i| i.viewport().close_requested()) && !self.force_quit {
            if self
                .backend
                .desktop_prefs()
                .is_some_and(|p| p.close_to_tray)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.recording = None;
                self.confirm_unpair = None;
                self.next_scan = None;
                self.backend.set_in_tray(true);
                self.pending_hide_to_tray = true;
                return;
            }
        }

        let had_control = self.backend.state().connected && !self.backend.state().audio_only;
        self.backend.poll();
        if let Some(msg) = self.backend.take_ui_toast() {
            self.show_toast(&msg);
        }
        if self.backend.take_open_stream_recovery() {
            self.show_stream_recovery = true;
            self.confirm_reconnect_bud = None;
        }
        if self.backend.take_xm4_pairing_notice() {
            self.xm4_first_setup = false;
            self.xm4_pairing_dont_show = false;
            self.show_xm4_pairing_notice = !self.backend.notice_prefs().hide_xm4_le_pairing;
            if !self.show_xm4_pairing_notice {
                self.show_toast(tr(
                    "LE 오디오가 켜졌습니다. 블루투스 설정에서 오른쪽(R)부터 등록하세요.",
                    "LE Audio enabled. Pair the Right (R) earbud first in Bluetooth settings.",
                ));
            }
        }
        let standby = !self.backend.state().connected || self.backend.state().audio_only;
        if standby {
            self.confirm_unpair = None;
            if self.xm4_setup_device.is_none() {
                self.confirm_xm4_le_switch = false;
            }
            self.prev_le_audio_pending = None;
            self.removing = None;
            self.playback_request = None;
        } else {
            let (le_pending, le_failed, le_audio, is_xm4) = {
                let st = self.backend.state();
                (
                    st.le_audio_pending,
                    st.le_audio_failed,
                    st.le_audio,
                    normalize_sony_name(&st.model_name).eq_ignore_ascii_case("WF-1000XM4"),
                )
            };
            if let Some(prev_target) = self.prev_le_audio_pending {
                if le_pending.is_none() && !le_failed && le_audio == Some(prev_target)
                    && !self.backend.state().model_name.eq_ignore_ascii_case("WF-1000XM6") {
                    self.show_toast(if prev_target {
                        tr("LE 오디오가 켜졌습니다.", "LE Audio enabled.")
                    } else {
                        tr("LE 오디오가 꺼졌습니다.", "LE Audio disabled.")
                    });
                }
            }
            self.prev_le_audio_pending = le_pending;

            if is_xm4 && le_pending.is_none() && !le_failed && le_audio == Some(true) {
                if self.backend.state().le_audio_bridge {
                    // Auto-pairing already succeeded and LE Audio is live; never show manual pairing guide.
                    self.xm4_first_setup = false;
                    self.show_xm4_pairing_notice = false;
                } else if self.xm4_first_setup && self.backend.xm4_needs_pairing() {
                    self.xm4_first_setup = false;
                    self.show_xm4_pairing_notice = !self.backend.notice_prefs().hide_xm4_le_pairing;
                }
            }

            if let Some(request) = &mut self.playback_request {
                let elapsed = request.started.elapsed();
                if let Some(message) = request.update(&self.backend.state().multipoint, elapsed) {
                    self.playback_request = None;
                    self.show_toast(message);
                } else {
                    ctx.request_repaint_after(Duration::from_secs(6).saturating_sub(elapsed));
                }
            }
        }

        let backgrounded = !woke_window
            && (self.backend.is_backgrounded()
                || ctx.input(|i| i.viewport().minimized.unwrap_or(false)));
        if backgrounded {
            // Window is hidden in tray or minimized: skip painting widgets/spinners/animations
            // because Windows SwapBuffers does not VSync-wait while hidden, turning any
            // continuous request_repaint() (such as ui.spinner()) into a 100% CPU busy loop.
            return;
        }
        // Discovery only observes the OS. A host must explicitly ask for MDR
        // control each time, even when music remains connected.
        if !self.force_quit && standby && !self.backend.is_connecting() {
            if had_control || self.next_scan.is_none_or(|next| next <= Instant::now()) {
                self.backend.refresh_devices();
                self.next_scan = Some(Instant::now() + Duration::from_secs(4));
            }
            if let Some(next) = self.next_scan {
                ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
            }
        }

        if let Some((_, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(2) {
                self.toast = None;
            }
        }

        // Workers wake egui immediately on state change. Keep only a slow safety poll while visible.
        if self.backend.is_connecting() || self.backend.is_refreshing() {
            ctx.request_repaint_after(Duration::from_secs(1));
        } else if self.backend.state().connected {
            ctx.request_repaint_after(Duration::from_secs(5));
        }

        let mut pending_actions = Vec::new();
        let mut new_toast: Option<String> = None;
        let shizuku_state = self.backend.shizuku_state();
        let mut next_shizuku_enabled: Option<bool> = None;
        let mut req_shizuku_permission = false;
        let mut next_xm4_75ms_codec: Option<bool> = None;
        let mut open_xm6_settings = false;
        if let Some((mac, started, refreshed)) = self.removing.as_mut() {
            let mp = &self.backend.state().multipoint;
            if mp.route_received && !mp.devices.iter().any(|d| d.mac == *mac) {
                self.removing = None;
                new_toast = Some(tr("페어링을 삭제했습니다.", "Pairing removed.").into());
            } else if started.elapsed() >= Duration::from_secs(8) {
                self.removing = None;
                new_toast = Some(tr("페어링 삭제를 확인하지 못했습니다.", "Could not confirm pairing removal.").into());
            } else if !*refreshed && started.elapsed() >= Duration::from_secs(2) {
                *refreshed = true;
                pending_actions.push(DeviceAction::RefreshMultipoint);
            }
        }

        let le_audio_locked =
            self.backend.state().le_audio_bridge && !self.backend.state().le_audio_live;
        let modal_open = self.confirm_unpair.is_some()
            || self.confirm_xm4_le_switch
            || self.show_xm4_pairing_notice;
        let mut updated_prefs = None;
        if let Some(mut prefs) = self.backend.desktop_prefs() {
            if let Some(index) = self.recording {
                if !self.show_app_settings || !ctx.input(|i| i.focused) {
                    self.recording = None;
                } else if let Some(key) = shortcuts::capture(ctx) {
                    self.recording = None;
                    prefs.shortcuts.assign(index, key);
                    updated_prefs = Some(prefs);
                }
            } else if !modal_open && !self.show_app_settings && self.backend.state().connected
                && !self.backend.state().audio_only && !ctx.wants_keyboard_input() {
                if let Some((action, message)) = prefs.shortcuts.action(ctx, self.backend.state()) {
                    if le_audio_locked {
                        new_toast = Some(
                            tr(
                                "LE 오디오 상태에서는 설정을 변경할 수 없습니다.",
                                "Settings cannot be changed while connected via LE Audio.",
                            )
                            .into(),
                        );
                    } else {
                        pending_actions.push(action);
                        new_toast = Some(message.to_owned());
                    }
                }
            }
        }

        if let Some(error) = self.backend.last_error().map(str::to_owned) {
            self.backend.clear_error();
            new_toast = Some(error);
        }

        let mut settings_anchor = egui::Pos2::ZERO;
        let mut req_disconnect = false;
        let mut req_refresh = false;
        let mut req_connect = None;
        let mut requested_route = None;
        let mut request_xm4_le_switch = false;
        let mut reset_notices = false;
        let current_notice_prefs = self.backend.notice_prefs();
        let current_language_pref = self.backend.language_pref();
        let mut updated_language_pref: Option<LanguagePref> = None;

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG_CANVAS)
                    .inner_margin(egui::Margin::symmetric(16, 14)),
            )
            .show(ctx, |ui| {
                if self.mobile_top_inset > 0.0 {
                    ui.add_space(self.mobile_top_inset);
                }

                // Sony minimalist device header
                ui.horizontal(|ui| {
                    if self.backend.state().connected && ui.available_width() >= 320.0 {
                        let is_tws = self
                            .backend
                            .state()
                            .model_name
                            .to_ascii_uppercase()
                            .starts_with("WF-")
                            || self.backend.state().battery.left.is_some();
                        draw_device_emblem(ui, is_tws);
                        ui.add_space(4.0);
                    }

                    let controls_w = if is_ko() { 136.0 } else { 148.0 };
                    let title_w = (ui.available_width() - controls_w).max(80.0);
                    let compact = title_w < 210.0;
                    let codec = HeaderCodec::from_state(self.backend.state());
                    let codec_space = codec.as_ref().map_or(0.0, |c| c.width() + ui.spacing().item_spacing.x);
                    let inline = title_w >= codec_space + if compact { 98.0 } else { 110.0 };
                    ui.vertical(|ui| {
                        ui.set_max_width(title_w);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().interact_size.y = 0.0;
                            if self.backend.state().connected {
                                let title = if self.backend.state().model_name.is_empty() {
                                    "Sony Audio"
                                } else {
                                    self.backend.state().model_name.as_str()
                                };
                                ui.set_max_width(title_w);
                                let label_w = if inline { title_w - codec_space } else { title_w };
                                ui.scope(|ui| {
                                    ui.set_max_width(label_w);
                                    let name = RichText::new(title)
                                        .size(if compact { 16.0 } else { 18.5 })
                                        .strong()
                                        .color(Color32::WHITE);
                                    ui.add(egui::Label::new(name).truncate())
                                        .on_hover_text(title);
                                });
                                if let Some(c) = codec.as_ref().filter(|_| inline) {
                                    c.draw(ui);
                                }
                            } else {
                                ui.label(
                                    RichText::new("SONY")
                                        .size(18.0)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                                ui.label(RichText::new("LIGHT").size(18.0).color(SONY_BRONZE));
                            }
                        });

                        if self.backend.state().connected {
                            let control = if self.backend.state().audio_only {
                                tr("제어 대기", "Standby")
                            } else {
                                tr("제어 중", "Controlling")
                            };
                            let subtitle = if !self.backend.state().fw_version.is_empty() {
                                format!("{} · v{}", control, self.backend.state().fw_version)
                            } else {
                                control.to_string()
                            };
                            ui.add(
                                egui::Label::new(RichText::new(subtitle).size(11.5).color(TEXT_MUTED))
                                    .truncate(),
                            );
                            if let Some(c) = codec.as_ref().filter(|_| !inline) {
                                c.draw(ui);
                            }
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let settings = centered_button(
                            ui,
                            tr("설정", "Settings"),
                            Vec2::new(if is_ko() { 52.0 } else { 64.0 }, 28.0),
                            self.show_app_settings,
                            SONY_BLUE,
                            SURFACE_CONTROL,
                            7.0,
                            12.0,
                        );
                        settings_anchor = settings.rect.right_bottom();
                        if settings.clicked() {
                            self.show_app_settings = !self.show_app_settings;
                            self.recording = None;
                        }

                        if self.backend.state().connected && !self.backend.state().audio_only {
                            if centered_button(
                                ui,
                                tr("제어 해제", "Release"),
                                Vec2::new(if is_ko() { 68.0 } else { 72.0 }, 28.0),
                                false,
                                SONY_BLUE,
                                SURFACE_CONTROL,
                                7.0,
                                12.0,
                            )
                            .clicked()
                            {
                                req_disconnect = true;
                            }
                        } else if centered_button(
                            ui,
                            if self.backend.is_refreshing() {
                                tr("검색 중", "Scanning")
                            } else {
                                tr("새로고침", "Refresh")
                            },
                            Vec2::new(if is_ko() { 68.0 } else { 72.0 }, 28.0),
                            false,
                            SONY_BLUE,
                            SURFACE_CONTROL,
                            7.0,
                            12.0,
                        )
                        .clicked()
                            && !self.backend.is_refreshing()
                        {
                            req_refresh = true;
                        }
                    });
                });

                ui.add_space(if self.backend.state().audio_only { 4.0 } else { 12.0 });


                if !self.backend.state().connected || self.backend.state().audio_only {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .animated(!cfg!(target_os = "android"))
                        .show(ui, |ui| {
                            self.draw_device_picker(ui, &mut req_connect);
                        });
                } else {
                    panels::draw_battery_strip(
                        ui,
                        self.backend.state(),
                        &mut pending_actions,
                        &mut new_toast,
                    );
                    if self.backend.state().le_audio_bridge && self.backend.state().le_audio_syncing {
                        ui.add_space(6.0);
                        egui::Frame::NONE
                            .fill(Color32::from_rgb(20, 30, 44))
                            .stroke(Stroke::new(1.0, Color32::from_rgb(46, 86, 138)))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        RichText::new(tr("LE 오디오 끄는 중…", "Disabling LE Audio…"))
                                            .size(12.0)
                                            .color(SONY_BLUE),
                                    );
                                });
                            });
                    }
                    ui.add_space(8.0);
                    let previous = self.active_tab;
                    panels::draw_tab_bar(ui, &mut self.active_tab);
                    if previous != self.active_tab {
                        self.tab_changed_at = Some(ctx.input(|i| i.time));
                        self.mobile_fling.reset();
                    }
                    ui.add_space(12.0);

                    let scroll_viewport = ui.available_rect_before_wrap();
                    let fling_delta = if cfg!(target_os = "android") {
                        self.mobile_fling.update(ctx, scroll_viewport)
                    } else {
                        0.0
                    };

                    egui::ScrollArea::vertical()
                        .id_salt(("panel", self.active_tab as u8))
                        .auto_shrink([false, false])
                        .animated(!cfg!(target_os = "android"))
                        .show(ui, |ui| {
                            if fling_delta != 0.0 {
                                ui.scroll_with_delta(egui::vec2(0.0, fling_delta));
                            }
                            if let Some(start) = self.tab_changed_at {
                                let t =
                                    ((ctx.input(|i| i.time) - start) / 0.15).clamp(0.0, 1.0) as f32;
                                if t < 1.0 {
                                    ui.multiply_opacity(1.0 - 0.38 * (1.0 - t).powi(3));
                                    ctx.request_repaint();
                                } else {
                                    self.tab_changed_at = None;
                                }
                            }
                            let st = self.backend.state();
                            ui.add_enabled_ui(!st.le_audio_syncing, |ui| {
                                ui.push_id(self.active_tab as u8, |ui| match self.active_tab {
                                    ActiveTab::Sound => {
                                        panels::draw_sound_tab(
                                            ui,
                                            st,
                                            le_audio_locked,
                                            &mut pending_actions,
                                        );
                                    }
                                    ActiveTab::Connect => {
                                        let speaker = self.backend.xm6_speaker_route();
                                        if normalize_sony_name(&st.model_name).eq_ignore_ascii_case("WF-1000XM6")
                                            && !speaker
                                        {
                                            let status = self.backend.xm6_stream_status();
                                            if !status.is_empty() {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{} · {status}",
                                                            tr("휴대폰", "Phone")
                                                        ))
                                                        .size(12.5),
                                                    );
                                                    if ui.link(tr("연결 복구", "Recovery")).clicked() {
                                                        self.show_stream_recovery = true;
                                                    }
                                                });
                                                ui.add_space(8.0);
                                            }
                                        }
                                        panels::draw_connect_tab(
                                            ui,
                                            self.playback_request
                                                .as_ref()
                                                .map(|r| r.target.as_str()),
                                            &mut self.confirm_unpair,
                                            self.removing.as_ref().map(|(mac, _, _)| mac.as_str()),
                                            st,
                                            le_audio_locked,
                                            &mut request_xm4_le_switch,
                                            &mut requested_route,
                                            shizuku_state,
                                            &mut next_xm4_75ms_codec,
                                            speaker,
                                            &mut open_xm6_settings,
                                            &mut pending_actions,
                                            &mut new_toast,
                                        );
                                    }
                                    ActiveTab::System => {
                                        panels::draw_system_tab(
                                            ui,
                                            st,
                                            le_audio_locked,
                                            &mut self.confirm_power_off,
                                            &mut pending_actions,
                                        );
                                    }
                                });
                            });
                            ui.add_space(if self.mobile_top_inset > 0.0 {
                                48.0
                            } else {
                                10.0
                            });
                        });
                }
            });

        // Keep the underlying tab mounted. The modal backdrop absorbs outside
        // clicks so dismissing the popover cannot change a device setting.
        let id = egui::Id::new("app_settings_popover");
        let progress = ctx.animate_bool_with_time_and_easing(
            id.with("open"), self.show_app_settings, 0.18, egui::emath::easing::quadratic_out,
        );
        if self.show_app_settings || progress > 0.0 {
            let screen = ctx.screen_rect();
            let width = (screen.width() - 32.0).min(324.0);
            let top = settings_anchor.y + 9.0;
            let height = (screen.bottom() - top - 54.0).max(80.0);
            let offset = Vec2::new(
                settings_anchor.x - screen.right(),
                top - screen.top() - 12.0 * (1.0 - progress),
            );
            let area = egui::Modal::default_area(id)
                .anchor(Align2::RIGHT_TOP, offset)
                .default_size(Vec2::new(width, height))
                .fade_in(false);
            let popup = egui::Modal::new(id)
                .area(area)
                .backdrop_color(Color32::from_black_alpha((86.0 * progress) as u8))
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.set_opacity(progress);
                    ui.set_width(width);
                    egui::Frame::NONE
                        .fill(SURFACE_CARD)
                        .corner_radius(CornerRadius::same(18))
                        .stroke(Stroke::new(1.0, Color32::from_gray(64)))
                        .shadow(egui::Shadow {
                            offset: [0, 7], blur: 22, spread: 0,
                            color: Color32::from_black_alpha(125),
                        })
                        .inner_margin(egui::Margin::symmetric(16, 14))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, true])
                                .max_height(height)
                                .show(ui, |ui| {
                                    ui.label(RichText::new(tr("앱 설정", "App Settings")).size(15.0).strong());
                                    ui.add_space(10.0);
                                    if let Some(prefs) = self.backend.desktop_prefs() {
                                        let mut next = updated_prefs.unwrap_or(prefs);
                                        panels::draw_desktop_options(ui, &mut next);
                                        shortcuts::draw(ui, &mut next.shortcuts, &mut self.recording);
                                        if next != prefs {
                                            updated_prefs = Some(next);
                                        }
                                        ui.add_space(8.0);
                                        hairline(ui);
                                        ui.add_space(10.0);
                                    }
                                    panels::draw_notice_reset_row(ui, current_notice_prefs, &mut reset_notices);
                                    ui.add_space(10.0);
                                    hairline(ui);
                                    ui.add_space(10.0);
                                    panels::draw_language_row(
                                        ui,
                                        updated_language_pref.unwrap_or(current_language_pref),
                                        &mut updated_language_pref,
                                    );
                                    if shizuku_state.supported {
                                        ui.add_space(10.0);
                                        hairline(ui);
                                        ui.add_space(10.0);
                                        panels::draw_shizuku_settings_row(
                                            ui,
                                            shizuku_state,
                                            &mut next_shizuku_enabled,
                                            &mut req_shizuku_permission,
                                        );
                                    }
                                    if cfg!(target_os = "android") && (
                                        self.backend.state().model_name.eq_ignore_ascii_case("WF-1000XM6")
                                        || self.backend.devices().iter().any(|d| d.name.eq_ignore_ascii_case("WF-1000XM6"))
                                    ) {
                                        ui.add_space(10.0);
                                        hairline(ui);
                                        ui.add_space(10.0);
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.set_max_width((ui.available_width() - 72.0).max(90.0));
                                                ui.label(RichText::new(tr("연결 오류 복구", "Connection Recovery")).size(15.0).strong());
                                                ui.label(
                                                    RichText::new(tr(
                                                        "한쪽 소리 끊김을 감지해 재연결합니다.",
                                                        "Detects one-sided audio drops and reconnects.",
                                                    ))
                                                        .size(11.5)
                                                        .color(TEXT_MUTED),
                                                );
                                            });
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if action_button(ui, tr("설정", "Open"), false) {
                                                    self.show_app_settings = false;
                                                    self.show_stream_recovery = true;
                                                    self.confirm_reconnect_bud = None;
                                                }
                                            });
                                        });
                                    }
                                });
                        });
                });
            if popup.should_close() {
                self.show_app_settings = false;
                self.recording = None;
                ctx.request_repaint();
            }
        }

        if let Some(en) = next_shizuku_enabled {
            self.backend.set_shizuku_enabled(en);
            ctx.request_repaint();
        }
        if req_shizuku_permission {
            self.backend.request_shizuku_permission();
            ctx.request_repaint();
        }
        if open_xm6_settings {
            self.backend.open_bluetooth_settings();
        }
        if let Some(en) = next_xm4_75ms_codec {
            self.backend.set_xm4_75ms_codec(en);
            new_toast = Some(if en {
                tr("7.5ms 왜곡 방지 코덱 적용 중…", "Applying 7.5ms anti-distortion codec…").into()
            } else {
                tr("기본 코덱(10ms)으로 복원 중…", "Restoring default codec (10ms)…").into()
            });
        }
        if self.show_stream_recovery {
            let rec = self.backend.stream_recovery_state().unwrap_or_default();
            let mut close = false;
            let mut toggle_auto: Option<bool> = None;
            let mut do_assoc = false;
            let mut do_reconnect: Option<String> = None;
            let mut open_bt = false;
            let width = (ctx.screen_rect().width() - 32.0).clamp(240.0, 380.0);
            let modal = egui::Modal::new(egui::Id::new("stream_recovery_modal"))
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    ui.set_width(width);
                    egui::Frame::new()
                        .fill(SURFACE_CARD)
                        .corner_radius(egui::CornerRadius::same(16))
                        .stroke(egui::Stroke::new(1.0, Color32::from_gray(64)))
                        .shadow(egui::Shadow {
                            offset: [0, 10],
                            blur: 28,
                            spread: 0,
                            color: Color32::from_black_alpha(125),
                        })
                        .inner_margin(egui::Margin::symmetric(16, 14))
                        .show(ui, |ui| {
                            ui.label(RichText::new(tr("연결 오류 복구", "Connection Recovery")).size(15.5).strong());
                            ui.add_space(4.0);
                            let summary = if !rec.has_diagnostics {
                                tr(
                                    "진단 권한이 없어 기본 복구만 동작합니다.",
                                    "Diagnostics permission missing; only basic recovery is active.",
                                )
                            } else if !rec.supported {
                                tr(
                                    "수동 재연결은 Android 17 이상에서 지원합니다.",
                                    "Manual reconnection requires Android 17 or higher.",
                                )
                            } else if !rec.pair_ready {
                                tr(
                                    "양쪽 이어버드를 연결하고 재생하면 상태를 표시합니다.",
                                    "Connect both earbuds and start playback to inspect status.",
                                )
                            } else if !rec.status.is_empty() {
                                rec.status.as_str()
                            } else {
                                tr("휴대폰 연결 확인 대기 중", "Waiting to verify phone connection")
                            };
                            ui.label(RichText::new(summary).size(12.0).color(TEXT_MUTED));
                            if let Some((side, mac)) = self.confirm_reconnect_bud.clone() {
                                ui.add_space(12.0);
                                hairline(ui);
                                ui.add_space(10.0);
                                let question = if mac.starts_with("pair|") {
                                    tr(
                                        "휴대폰에서 XM6 양쪽을 끊고 다시 연결할까요? 재생을 먼저 멈춰 주세요. 휴대폰 스피커로 소리가 나올 수 있습니다.",
                                        "Disconnect and reconnect both XM6 earbuds on this phone? Pause playback first — audio may play through the phone speaker.",
                                    )
                                    .to_string()
                                } else if is_ko() {
                                    format!("{side} 이어버드를 재연결할까요? 양쪽 연결과 재생이 잠시 끊길 수 있습니다.")
                                } else {
                                    format!("Reconnect the {side} earbud? Both earbuds and playback may pause briefly.")
                                };
                                ui.label(
                                    RichText::new(question)
                                        .size(12.5)
                                        .color(TEXT_PRIMARY),
                                );
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if action_button(ui, tr("취소", "Cancel"), false) {
                                        self.confirm_reconnect_bud = None;
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if action_button(ui, tr("재연결", "Reconnect"), true) {
                                            do_reconnect = Some(mac);
                                            self.confirm_reconnect_bud = None;
                                        }
                                    });
                                });
                            } else {
                                if rec.supported && rec.pair_ready {
                                    let assoc_count = rec.left_associated as u8 + rec.right_associated as u8;
                                    ui.add_space(10.0);
                                    hairline(ui);
                                    ui.add_space(10.0);
                                    let mut auto_on = rec.auto_enabled;
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(tr("자동 복구", "Auto Recovery")).size(14.0).strong());
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if theme::toggle_switch(ui, &mut auto_on).changed() {
                                                toggle_auto = Some(auto_on);
                                            }
                                        });
                                    });
                                    if assoc_count < 2 {
                                        ui.add_space(8.0);
                                        if action_button(
                                            ui,
                                            &if is_ko() {
                                                format!("기기 연동 승인 ({assoc_count}/2)")
                                            } else {
                                                format!("Approve Device Association ({assoc_count}/2)")
                                            },
                                            true,
                                        ) {
                                            do_assoc = true;
                                        }
                                    } else {
                                        ui.add_space(8.0);
                                        ui.columns(2, |cols| {
                                            if action_button(&mut cols[0], tr("왼쪽 재연결", "Reconnect Left"), false) {
                                                self.confirm_reconnect_bud = Some((tr("왼쪽", "Left").into(), rec.left_mac.clone()));
                                            }
                                            if action_button(&mut cols[1], tr("오른쪽 재연결", "Reconnect Right"), false) {
                                                self.confirm_reconnect_bud = Some((tr("오른쪽", "Right").into(), rec.right_mac.clone()));
                                            }
                                        });
                                        ui.add_space(8.0);
                                        if action_button(
                                            ui,
                                            tr("한쪽만 들릴 때 양쪽 재연결", "Reconnect Both (One-Sided Sound)"),
                                            false,
                                        ) {
                                            // Bind consent to this exact pair, including left/right order.
                                            self.confirm_reconnect_bud = Some((
                                                tr("양쪽", "Both").into(),
                                                format!("pair|{}|{}", rec.left_mac, rec.right_mac),
                                            ));
                                        }
                                    }
                                }
                                ui.add_space(12.0);
                                ui.horizontal(|ui| {
                                    if action_button(ui, tr("블루투스 설정", "Bluetooth Settings"), false) {
                                        open_bt = true;
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if action_button(ui, tr("닫기", "Close"), false) {
                                            close = true;
                                        }
                                    });
                                });
                            }
                        });
                });
            if let Some(en) = toggle_auto {
                self.backend.set_stream_recovery_auto(en);
                new_toast = Some(if en {
                    tr("자동 복구 켜짐", "Auto recovery enabled").into()
                } else {
                    tr("자동 복구 꺼짐", "Auto recovery disabled").into()
                });
            }
            if do_assoc {
                self.backend.associate_stream_recovery();
                new_toast = Some(tr("안드로이드 연동 승인 창을 엽니다.", "Opening Android device association prompt.").into());
            }
            if let Some(mac) = do_reconnect {
                self.backend.reconnect_stream_bud(mac);
                new_toast = Some(tr("이어버드 재연결 요청됨", "Earbud reconnection requested").into());
            }
            if open_bt {
                self.backend.open_bluetooth_settings();
            }
            if close || modal.should_close() {
                self.show_stream_recovery = false;
                self.confirm_reconnect_bud = None;
            }
        }
        if matches!(req_connect, Some((_, AudioRoute::Lc3)))
            && self.backend.xm4_needs_pairing() && !self.backend.notice_prefs().hide_xm4_le_switch {
            self.xm4_setup_device = req_connect.take().map(|(dev, _)| dev);
            request_xm4_le_switch = true;
        }
        if request_xm4_le_switch {
            self.xm4_first_setup = self.backend.xm4_needs_pairing();
            if self.xm4_first_setup && self.xm4_setup_device.is_none() {
                self.xm4_setup_device = self
                    .backend
                    .devices()
                    .iter()
                    .find(|d| normalize_sony_name(&d.name).eq_ignore_ascii_case("WF-1000XM4"))
                    .cloned();
            }
            if self.backend.notice_prefs().hide_xm4_le_switch {
                if let Some(device) = self.xm4_setup_device.take() {
                    req_connect = Some((device, AudioRoute::Lc3));
                } else {
                    pending_actions.push(DeviceAction::SetLeAudio(true));
                }
                new_toast = Some(tr("LE 오디오를 켭니다.", "Enabling LE Audio.").to_string());
            } else {
                self.xm4_le_switch_dont_show = false;
                self.confirm_xm4_le_switch = true;
            }
        }

        let mut updated_notice_prefs: Option<NoticePrefs> = None;
        if reset_notices {
            updated_notice_prefs = Some(NoticePrefs::default());
            new_toast = Some(tr("숨긴 안내 팝업을 초기화했습니다.", "Hidden notices have been reset.").to_string());
        }

        if self.confirm_xm4_le_switch {
            let mut cancel = false;
            let mut proceed = false;
            let modal_w = (ctx.screen_rect().width() - 48.0).clamp(250.0, 310.0);
            let modal = egui::Modal::new(egui::Id::new("confirm_xm4_le_switch"))
                .frame(
                    egui::Frame::NONE
                        .fill(SURFACE_CARD)
                        .stroke(Stroke::new(1.0, DIVIDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(egui::Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.set_width(modal_w);
                    ui.label(RichText::new(tr("LE 오디오를 켤까요?", "Enable LE Audio?")).size(15.5).strong());
                    ui.add_space(10.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(if self.xm4_first_setup {
                                tr(
                                    "연결이 잠시 끊긴 뒤 오른쪽·왼쪽 등록 확인 창이 순서대로 뜹니다. 모두 ‘등록’을 눌러 주세요.",
                                    "The connection will drop briefly, then Right and Left pairing prompts will appear in order. Accept both.",
                                )
                            } else {
                                tr(
                                    "설정이 바뀌는 동안 연결이 잠시 끊길 수 있습니다.",
                                    "The connection may drop briefly while switching.",
                                )
                            })
                            .size(12.5)
                            .color(TEXT_SECONDARY),
                        )
                        .wrap(),
                    );
                    ui.add_space(10.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(xm4_le_limit_header())
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                        )
                        .wrap(),
                    );
                    ui.add_space(6.0);
                    for (idx, item) in xm4_le_limit_items().into_iter().enumerate() {
                        if idx > 0 {
                            ui.add_space(4.0);
                        }
                        list_item_row(ui, "•", 10.0, item, 12.5, TEXT_SECONDARY);
                    }
                    ui.add_space(14.0);
                    sony_checkbox(ui, &mut self.xm4_le_switch_dont_show, tr("다시 보지 않기", "Don't show again"));
                    ui.add_space(14.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        proceed = centered_button(
                            ui,
                            tr("켜기", "Enable"),
                            Vec2::new(76.0, 32.0),
                            true,
                            SONY_BLUE,
                            SURFACE_CONTROL,
                            8.0,
                            13.0,
                        )
                        .clicked();
                        cancel = action_button(ui, tr("취소", "Cancel"), false);
                    });
                });
            if proceed {
                if self.xm4_le_switch_dont_show {
                    let mut p = self.backend.notice_prefs();
                    p.hide_xm4_le_switch = true;
                    updated_notice_prefs = Some(p);
                }
                if let Some(device) = self.xm4_setup_device.take() {
                    req_connect = Some((device, AudioRoute::Lc3));
                } else {
                    pending_actions.push(DeviceAction::SetLeAudio(true));
                }
                new_toast = Some(tr("LE 오디오를 켭니다.", "Enabling LE Audio.").to_string());
            }
            if proceed || cancel || modal.should_close() {
                if !proceed { self.xm4_first_setup = false; }
                self.xm4_setup_device = None;
                self.confirm_xm4_le_switch = false;
            }
        } else if self.show_xm4_pairing_notice {
            let mut open_settings = false;
            let mut dismiss = false;
            let modal_w = (ctx.screen_rect().width() - 48.0).clamp(250.0, 310.0);
            let modal = egui::Modal::new(egui::Id::new("xm4_pairing_notice"))
                .frame(
                    egui::Frame::NONE
                        .fill(SURFACE_CARD)
                        .stroke(Stroke::new(1.0, DIVIDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(egui::Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.set_width(modal_w);
                    ui.label(RichText::new(tr("LE 오디오 페어링 모드 켜짐", "LE Audio Pairing Mode On")).size(15.5).strong());
                    ui.add_space(10.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr(
                                "이어버드를 자동으로 LE 오디오 페어링 모드로 전환했습니다.",
                                "Earbuds were automatically placed into LE Audio pairing mode.",
                            ))
                                .size(12.5)
                                .color(TEXT_PRIMARY),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    for (idx, (num, step)) in [
                        (
                            "1.",
                            tr(
                                "블루투스 설정에서 ‘WF-1000XM4(LE Audio)_R’을 먼저 등록하세요.",
                                "Pair 'WF-1000XM4(LE Audio)_R' first in Bluetooth settings.",
                            ),
                        ),
                        (
                            "2.",
                            tr(
                                "왼쪽이 자동으로 등록되지 않으면 ‘_L’도 등록하세요.",
                                "If Left does not pair automatically, pair '_L' as well.",
                            ),
                        ),
                        (
                            "3.",
                            tr(
                                "Sony Light로 돌아와 ‘제어하기’를 누른 뒤 연결 탭에서 LE 오디오를 켜세요.",
                                "Return to Sony Light, tap Control, then enable LE Audio in the Connect tab.",
                            ),
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if idx > 0 {
                            ui.add_space(5.0);
                        }
                        list_item_row(ui, num, 16.0, step, 12.5, TEXT_SECONDARY);
                    }
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(if cfg!(target_os = "android") {
                                tr(
                                    "한쪽만 등록되고 다른 쪽이 계속 실패하면 휴대폰 블루투스를 껐다 켠 뒤 다시 시도하세요. 목록에 안 보이면 양쪽 터치 센서를 약 5초간 누르세요.",
                                    "If only one side pairs and the other keeps failing, toggle phone Bluetooth off/on and retry. If not listed, hold both touch sensors for 5 seconds.",
                                )
                            } else {
                                tr(
                                    "한쪽만 등록되고 다른 쪽이 계속 실패하면 Windows 블루투스를 껐다 켠 뒤 다시 시도하세요. 목록에 안 보이면 양쪽 터치 센서를 약 5초간 누르세요.",
                                    "If only one side pairs and the other keeps failing, toggle Windows Bluetooth off/on and retry. If not listed, hold both touch sensors for 5 seconds.",
                                )
                            })
                            .size(11.5)
                            .color(TEXT_MUTED),
                        )
                        .wrap(),
                    );
                    ui.add_space(16.0);
                    sony_checkbox(ui, &mut self.xm4_pairing_dont_show, tr("다시 보지 않기", "Don't show again"));
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        open_settings = centered_button(
                            ui,
                            tr("블루투스 설정", "Bluetooth Settings"),
                            Vec2::new(if is_ko() { 112.0 } else { 132.0 }, 32.0),
                            true,
                            SONY_BLUE,
                            SURFACE_CONTROL,
                            8.0,
                            13.0,
                        )
                        .clicked();
                        dismiss = action_button(ui, tr("닫기", "Close"), false);
                    });
                });
            if open_settings || dismiss || modal.should_close() {
                if open_settings { self.backend.open_bluetooth_settings(); }
                if self.xm4_pairing_dont_show {
                    let mut p = self.backend.notice_prefs();
                    p.hide_xm4_le_pairing = true;
                    updated_notice_prefs = Some(p);
                }
                self.show_xm4_pairing_notice = false;
            }
        }

        if let Some(device) = self.confirm_unpair.as_ref() {
            let mp = &self.backend.state().multipoint;
            if !mp.can_unpair(&device.mac) || !mp.devices.contains(device) {
                self.confirm_unpair = None;
            } else {
                let mut cancel = false;
                let mut delete = false;
                let modal = egui::Modal::new(egui::Id::new("confirm_unpair")).show(ctx, |ui| {
                    ui.set_width(260.0);
                    ui.label(RichText::new(tr("이어폰에서 페어링을 삭제할까요?", "Remove pairing from headset?")).size(15.0).strong());
                    ui.add_space(10.0);
                    ui.label(RichText::new(&device.name).size(14.0));
                    ui.label(RichText::new(&device.mac).size(12.0).color(TEXT_MUTED));
                    ui.add_space(14.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        delete = centered_button(ui, tr("삭제", "Remove"), Vec2::new(80.0, 32.0), true,
                            SONY_LOW_RED, SURFACE_CONTROL, 7.0, 13.0).clicked();
                        cancel = action_button(ui, tr("취소", "Cancel"), false);
                    });
                });
                if delete {
                    self.removing = Some((device.mac.clone(), Instant::now(), false));
                    pending_actions.push(DeviceAction::MultipointUnpair(device.mac.clone()));
                }
                if delete || cancel || modal.should_close() {
                    self.confirm_unpair = None;
                }
            }
        }

        // Floating bottom toast overlay (zero layout shift — never resizes CentralPanel)
        if let Some((msg, at)) = &self.toast {
            let elapsed = at.elapsed().as_secs_f32();
            let enter = 1.0 - (1.0 - elapsed / 0.155).clamp(0.0, 1.0).powi(3);
            let leave = ((elapsed - 1.75) / 0.25).clamp(0.0, 1.0).powi(2);
            let alpha = enter * (1.0 - leave);
            if enter < 1.0 || elapsed >= 1.75 {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_secs_f32(1.75 - elapsed));
            }
            if alpha > 0.02 {
                let a_bg = (alpha * 238.0).round() as u8;
                let a_brd = (alpha * 220.0).round() as u8;
                let a_txt = (alpha * 255.0).round() as u8;
                let max_toast_w = (ctx.screen_rect().width() - 48.0).clamp(160.0, 360.0);
                let bottom_pad = if self.mobile_top_inset > 0.0 {
                    -28.0
                } else {
                    -14.0
                };
                egui::Area::new(egui::Id::new("floating_toast_overlay"))
                    .anchor(
                        Align2::CENTER_BOTTOM,
                        egui::vec2(0.0, bottom_pad + 7.0 * (1.0 - alpha)),
                    )
                    .interactable(false)
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(
                                SURFACE_CARD.r(),
                                SURFACE_CARD.g(),
                                SURFACE_CARD.b(),
                                a_bg,
                            ))
                            .stroke(Stroke::new(
                                1.0,
                                Color32::from_rgba_unmultiplied(
                                    DIVIDER.r(),
                                    DIVIDER.g(),
                                    DIVIDER.b(),
                                    a_brd,
                                ),
                            ))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(14, 8))
                            .show(ui, |ui| {
                                ui.set_max_width(max_toast_w);
                                ui.add(
                                    egui::Label::new(RichText::new(msg).size(12.0).color(
                                        Color32::from_rgba_unmultiplied(
                                            TEXT_PRIMARY.r(),
                                            TEXT_PRIMARY.g(),
                                            TEXT_PRIMARY.b(),
                                            a_txt,
                                        ),
                                    ))
                                    .wrap(),
                                );
                            });
                    });
            }
        }

        if updated_prefs.is_some()
            || updated_notice_prefs.is_some()
            || updated_language_pref.is_some()
            || new_toast.is_some()
            || req_disconnect
            || req_refresh
            || req_connect.is_some()
            || !pending_actions.is_empty()
        {
            ctx.request_repaint();
        }
        if let Some(prefs) = updated_prefs {
            self.backend.update_desktop_prefs(prefs);
        }
        if let Some(prefs) = updated_notice_prefs {
            self.backend.update_notice_prefs(prefs);
        }
        if let Some(lang_pref) = updated_language_pref {
            sony_mdr_core::i18n::set_language_pref(lang_pref);
            self.backend.update_language_pref(lang_pref);
        }

        if let Some(m) = new_toast {
            self.show_toast(m);
        }
        if req_disconnect {
            self.confirm_power_off = false;
            self.backend.disconnect();
            self.backend.refresh_devices();
            self.show_toast(tr("제어를 해제했습니다.", "Released headset control."));
        }
        if req_refresh {
            self.backend.refresh_devices();
        }
        if let Some(route) = requested_route {
            let model = normalize_sony_name(&self.backend.state().model_name);
            if let Some(dev) = self.backend.devices().iter().find(|d| {
                normalize_sony_name(&d.name).eq_ignore_ascii_case(&model)
            }).cloned() {
                if route == AudioRoute::LePairing {
                    self.show_toast(tr("LE 오디오 페어링 모드로 전환합니다.", "Entering LE Audio pairing mode."));
                }
                req_connect = Some((dev, route));
            } else {
                self.backend.refresh_devices();
                self.show_toast(tr("기기 목록을 새로고침한 뒤 다시 시도해 주세요.", "Please refresh the device list and try again."));
            }
        }
        if let Some((dev, route)) = req_connect {
            self.backend.connect_route(&dev, route);
        }
        for act in pending_actions {
            match &act {
                DeviceAction::MultipointSwitchPlayback(target) => {
                    self.toast = None;
                    self.playback_request = Some(PlaybackRequest {
                        target: target.clone(),
                        started: Instant::now(),
                        previous_error: self.backend.state().multipoint.last_switch_error,
                    });
                }
                DeviceAction::SetLockedPlaybackDevice(_)
                | DeviceAction::MultipointDisconnect(_)
                | DeviceAction::MultipointForceSwitch { .. } => self.playback_request = None,
                _ => {}
            }
            self.backend.send_action(act);
        }
    }
}

impl<B: SonyBackend> SonyLightApp<B> {
    fn draw_device_picker(
        &self,
        ui: &mut egui::Ui,
        req_connect: &mut Option<(BluetoothDeviceEntry, AudioRoute)>,
    ) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("페어링된 기기", "Paired Devices")).size(15.0).strong());
                if self.backend.is_connecting() || self.backend.is_refreshing() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spinner();
                        if self.backend.is_connecting() {
                            ui.label(RichText::new(tr("연결 중...", "Connecting...")).size(11.5).color(SONY_BLUE));
                        }
                    });
                }
            });
            ui.add_space(10.0);

            let devices = self.backend.devices();
            if devices.is_empty() {
                ui.label(
                    RichText::new(if self.backend.is_refreshing() {
                        tr("기기 목록을 불러오는 중...", "Loading devices...")
                    } else {
                        tr("페어링된 기기 없음", "No paired devices")
                    })
                    .size(12.5)
                    .color(TEXT_MUTED),
                );
            } else {
                for (idx, dev) in devices.iter().enumerate() {
                    if idx > 0 {
                        ui.add_space(8.0);
                        hairline(ui);
                        ui.add_space(8.0);
                    }
                    let standby = dev.connected || (self.backend.state().audio_only
                        && dev.name.eq_ignore_ascii_case(&self.backend.state().model_name));
                    let xm4 = normalize_sony_name(&dev.name).eq_ignore_ascii_case("WF-1000XM4");
                    let on_lc3 = standby
                        && self.backend.state().model_name.eq_ignore_ascii_case("WF-1000XM4")
                        && self
                            .backend
                            .state()
                            .audio_codec
                            .split_whitespace()
                            .next()
                            .is_some_and(|c| c.eq_ignore_ascii_case("LC3"));
                    let show_lc3 = xm4
                        && !on_lc3
                        && !self.backend.xm4_needs_pairing();
                    let buttons = if show_lc3 { 150.0 } else { 88.0 };
                    let row_text_w = (ui.available_width() - buttons).max(94.0);
                    ui.horizontal(|ui| {
                        let dot_col = if standby {
                            SONY_BLUE
                        } else {
                            Color32::from_rgb(76, 76, 82)
                        };
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(8.0, 28.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot_rect.center(), 3.8, dot_col);

                        ui.vertical(|ui| {
                            ui.set_max_width(row_text_w);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&dev.name).strong().size(14.0));
                                if dev.is_ble {
                                    spec_tag(ui, "BLE");
                                }
                            });
                            let connection = if self.backend.state().audio_only
                                && dev.name.eq_ignore_ascii_case(&self.backend.state().model_name)
                            {
                                tr("오디오 연결됨", "Audio connected")
                            } else if standby {
                                tr("블루투스 연결됨", "Bluetooth connected")
                            } else {
                                tr("블루투스 연결 안 됨", "Bluetooth disconnected")
                            };
                            ui.label(RichText::new(connection).size(11.0).color(TEXT_MUTED));
                            if xm4 && !self.backend.is_connecting() {
                                if let Some(issue) = self.backend.xm4_route_issue() {
                                    ui.label(RichText::new(issue).size(11.0).color(egui::Color32::from_rgb(224, 169, 86)));
                                }
                            }
                            let dup_name = devices.iter().filter(|d| d.name == dev.name).count() > 1;
                            ui.label(RichText::new(tr("제어 대기", "Standby")).size(11.0).color(SONY_BLUE))
                                .on_hover_text(&dev.mac);
                            if dup_name {
                                ui.label(RichText::new(&dev.mac).size(11.0).color(TEXT_MUTED));
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let label = if standby {
                                tr("제어하기", "Control")
                            } else if xm4 {
                                tr("일반 연결", "Classic")
                            } else {
                                tr("연결", "Connect")
                            };
                            if !self.backend.is_connecting() {
                                if action_button(ui, label, true) {
                                    let route = if xm4 && !standby { AudioRoute::Classic } else { AudioRoute::Auto };
                                    *req_connect = Some((dev.clone(), route));
                                }
                                if show_lc3 && panels::gold_button(ui, "LC3", 56.0) {
                                    *req_connect = Some((dev.clone(), AudioRoute::Lc3));
                                }
                            }
                        });
                    });
                }
            }
        });
    }
}

pub fn normalize_sony_name(name: &str) -> String {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    let no_prefix = if lower.starts_with("le_") || lower.starts_with("le-") {
        trimmed[3..].trim()
    } else {
        trimmed
    };
    let lower_np = no_prefix.to_ascii_lowercase();
    for suffix in ["(le audio)_l", "(le audio)_r", "(le audio)"] {
        if lower_np.ends_with(suffix) {
            return no_prefix[..no_prefix.len() - suffix.len()].trim().to_string();
        }
    }
    no_prefix.to_string()
}

pub fn is_likely_sony(name: &str) -> bool {
    let normalized = normalize_sony_name(name).to_ascii_uppercase();
    let model = normalized
        .trim_start_matches("SONY ")
        .trim_start_matches("LE_")
        .trim_start_matches("LE-")
        .trim_start_matches("SONY ");
    ["WH-", "WF-", "WI-", "MDR-", "LINKBUDS", "ULT WEAR", "INZONE", "FLOAT RUN"]
        .iter()
        .any(|prefix| model.starts_with(prefix))
}

#[cfg(test)]
mod update_tests {
    use super::*;

    #[test]
    fn picker_only_accepts_headphone_models() {
        for name in [
            "LE_WF-1000XM6",
            "WF-1000XM4",
            "WF-1000XM4(LE Audio)_L",
            "WF-1000XM4(LE Audio)_R",
            "Sony WH-1000XM5",
            "LinkBuds S",
            "ULT WEAR",
        ] {
            assert!(is_likely_sony(name));
        }
        for name in ["REDMI Watch 6 Active 2BB9", "Sony TV", "Multi Mouse", "Galaxy Watch"] {
            assert!(!is_likely_sony(name));
        }
        assert_eq!(normalize_sony_name("WF-1000XM4(LE Audio)_L"), "WF-1000XM4");
        assert_eq!(normalize_sony_name("WF-1000XM4(LE Audio)_R"), "WF-1000XM4");
        assert_eq!(normalize_sony_name("WF-1000XM4 (LE Audio)"), "WF-1000XM4");
        assert_eq!(normalize_sony_name("LE_WF-1000XM6"), "WF-1000XM6");
    }

    fn earbud(model: &str, connected: bool) -> BluetoothDeviceEntry {
        BluetoothDeviceEntry {
            name: format!("WF-1000{model}"),
            mac: model.into(),
            connected,
            is_ble: model == "XM6",
        }
    }

    #[test]
    fn discovery_and_control_loss_wait_for_an_explicit_click() {
        struct Picker {
            state: DeviceState,
            devices: Vec<BluetoothDeviceEntry>,
            scans: usize,
            refreshing: bool,
            claims: Vec<String>,
            lose_control: bool,
        }
        impl SonyBackend for Picker {
            fn refresh_devices(&mut self) { self.scans += 1; self.refreshing = true; }
            fn is_refreshing(&self) -> bool { self.refreshing }
            fn devices(&self) -> &[BluetoothDeviceEntry] { &self.devices }
            fn connect(&mut self, device: &BluetoothDeviceEntry) {
                self.claims.push(device.mac.clone());
                self.state = DeviceState::default();
                self.state.connected = true;
                self.state.model_name = device.name.clone();
                self.state.protocol = ProtocolVersion::V2;
            }
            fn disconnect(&mut self) { self.state = DeviceState::default(); }
            fn send_action(&mut self, _: DeviceAction) {}
            fn poll(&mut self) -> bool {
                if self.lose_control {self.disconnect(); self.lose_control = false;}
                std::mem::take(&mut self.refreshing)
            }
            fn state(&self) -> &DeviceState { &self.state }
            fn is_connecting(&self) -> bool {false}
            fn last_error(&self) -> Option<&str> {None}
            fn clear_error(&mut self) {}
        }
        for model in ["XM4", "XM6"] {
            let mut app = SonyLightApp::new(Picker {
                state: DeviceState::default(), devices: vec![earbud(model,true)],
                scans: 0, refreshing: false, claims: vec![], lose_control: false,
            }, 0.0);
            let ctx = egui::Context::default();
            let frame = |app: &mut SonyLightApp<Picker>, events| {
                ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(378.,800.))),
                    events, ..Default::default()
                }, |ctx| app.render(ctx))
            };
            frame(&mut app, vec![]);
            app.next_scan = None;
            let output = frame(&mut app, vec![]);
            assert!(app.backend.scans >= 2);
            assert!(app.backend.claims.is_empty());
            let button = |output: &egui::FullOutput, label: &str| {
                output.shapes.iter().find_map(|item| match &item.shape {
                    egui::Shape::Text(text) if text.galley.text() == label =>
                        Some(text.visual_bounding_rect().center()),
                    _ => None,
                }).unwrap_or_else(|| panic!("missing {label}"))
            };
            button(&output, "제어하기");
            app.backend.state = DeviceState {
                connected: true,
                audio_only: true,
                model_name: format!("WF-1000{model}"),
                audio_codec: "AAC".into(),
                ..Default::default()
            };
            for label in ["AAC", "제어하기"] {
                let pos = button(&frame(&mut app, vec![]), label);
                assert!(app.backend.claims.is_empty());
                for pressed in [true, false] {
                    frame(&mut app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                        pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
                    }]);
                }
            }
            assert_eq!(app.backend.claims, [model]);
            app.backend.lose_control = true;
            frame(&mut app, vec![]);
            app.next_scan = None;
            frame(&mut app, vec![]);
            assert!(!app.backend.state.connected);
            assert_eq!(app.backend.claims, [model]);
        }
    }

    #[test]
    fn sleeping_ui_receives_only_latest_state_and_skips_unchanged_polls() {
        let (mut tx, rx) = DeviceSender::channel(None);
        let mut state = DeviceState::default();
        for level in 1..=20 {
            state.nc_asm.ambient_level = level;
            tx.publish(&state);
        }
        let Some(DeviceEvent::Updated(latest)) = rx.take() else {
            panic!()
        };
        assert_eq!(latest.nc_asm.ambient_level, 20);
        tx.publish(&state);
        assert!(rx.take().is_none());
        state.multipoint.locked_playback_mac = Some("pc".into());
        tx.publish(&state);
        assert!(matches!(rx.take(), Some(DeviceEvent::Updated(s)) if *s == state));
    }

    #[test]
    fn disconnect_replaces_unread_state_and_preserves_error() {
        let (mut tx, rx) = DeviceSender::channel(None);
        tx.publish(&DeviceState::default());
        tx.disconnect(Some("lost".into()));
        assert!(matches!(rx.take(), Some(DeviceEvent::Disconnected(Some(e))) if e == "lost"));
        assert!(rx.take().is_none());
    }

    #[test]
    fn notice_prefs_bitmask_roundtrip() {
        for pairing in [false, true] {
            for switch in [false, true] {
                let p = NoticePrefs {
                    hide_xm4_le_pairing: pairing,
                    hide_xm4_le_switch: switch,
                };
                assert_eq!(p.any_hidden(), pairing || switch);
                assert_eq!(NoticePrefs::from_bitmask(p.to_bitmask()), p);
            }
        }
    }

    struct MockBackend {
        state: DeviceState,
        notice: NoticePrefs,
        actions: Vec<DeviceAction>,
    }

    impl SonyBackend for MockBackend {
        fn refresh_devices(&mut self) {}
        fn devices(&self) -> &[BluetoothDeviceEntry] {
            &[]
        }
        fn connect(&mut self, _device: &BluetoothDeviceEntry) {}
        fn disconnect(&mut self) {}
        fn send_action(&mut self, action: DeviceAction) {
            self.actions.push(action);
        }
        fn poll(&mut self) -> bool {
            false
        }
        fn state(&self) -> &DeviceState {
            &self.state
        }
        fn is_connecting(&self) -> bool {
            false
        }
        fn last_error(&self) -> Option<&str> {
            None
        }
        fn clear_error(&mut self) {}
        fn notice_prefs(&self) -> NoticePrefs {
            self.notice
        }
        fn update_notice_prefs(&mut self, prefs: NoticePrefs) {
            self.notice = prefs;
        }
    }

    #[test]
    fn header_reports_only_the_current_codec() {
        let mut state = DeviceState { connected: true, ..Default::default() };
        for codec in ["AAC", "SBC", "LDAC", "LC3 (LE Audio)"] {
            state.audio_codec = codec.into();
            assert_eq!(HeaderCodec::from_state(&state).unwrap().active, codec.split_whitespace().next().unwrap());
        }
        state.connected = false;
        assert!(HeaderCodec::from_state(&state).is_none());
    }

    #[test]
    fn audio_standby_keeps_the_codec_header_without_stale_settings() {
        let mut app = SonyLightApp::new(MockBackend {
            state: DeviceState {
                connected: true, audio_only: true, model_name: "WF-1000XM6".into(),
                audio_codec: "AAC".into(),
                ..Default::default()
            },
            notice: NoticePrefs::default(), actions: vec![],
        }, 0.0);
        let ctx = egui::Context::default();
        let output = ctx.run(Default::default(), |ctx| app.render(ctx));
        let labels: Vec<_> = output.shapes.iter().filter_map(|item| match &item.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        }).collect();
        assert!(!labels.contains(&"LDAC"));
        for label in ["AAC", "제어 대기", "페어링된 기기", "설정"] {
            assert!(labels.contains(&label), "{labels:?}");
        }
        assert!(!labels.contains(&"사운드"));
        assert!(!labels.contains(&"앱 설정"));
    }

    #[test]
    fn app_preferences_only_appear_in_header_settings() {
        let mut app = SonyLightApp::new(MockBackend {
            state: DeviceState {
                connected: true,
                model_name: "WF-1000XM6".into(),
                ..Default::default()
            },
            notice: NoticePrefs::default(),
            actions: vec![],
        }, 36.0);
        app.active_tab = ActiveTab::System;
        let ctx = egui::Context::default();
        for open in [false, true, false] {
            app.show_app_settings = open;
            let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
            let output = ctx.run(egui::RawInput {
                time: Some(ctx.input(|i| i.time) + 0.3),
                ..Default::default()
            }, |ctx| app.render(ctx));
            let labels: Vec<_> = output.shapes.iter().filter_map(|item| match &item.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            }).collect();
            assert_eq!(labels.contains(&"앱 설정"), open);
            assert_eq!(labels.contains(&"안내 팝업 초기화"), open);
            assert!(labels.contains(&"시스템"));
            assert!(labels.contains(&"설정"));
            assert!(!labels.iter().any(|s| s.contains("Windows 시작")));
        }
    }

    #[test]
    fn settings_popover_anchors_and_dismisses_without_changing_tabs() {
        struct Desktop(DeviceState);
        impl SonyBackend for Desktop {
            fn refresh_devices(&mut self) {}
            fn devices(&self) -> &[BluetoothDeviceEntry] { &[] }
            fn connect(&mut self, _: &BluetoothDeviceEntry) { panic!("unexpected connect") }
            fn disconnect(&mut self) { panic!("unexpected disconnect") }
            fn send_action(&mut self, _: DeviceAction) { panic!("click reached device") }
            fn poll(&mut self) -> bool { false }
            fn state(&self) -> &DeviceState { &self.0 }
            fn is_connecting(&self) -> bool { false }
            fn last_error(&self) -> Option<&str> { None }
            fn clear_error(&mut self) {}
            fn desktop_prefs(&self) -> Option<DesktopPrefs> { Some(DesktopPrefs::default()) }
        }

        let ctx = egui::Context::default();
        let mut app = SonyLightApp::new(Desktop(DeviceState {
            connected: true, model_name: "WF-1000XM6".into(), ..Default::default()
        }), 0.0);
        app.active_tab = ActiveTab::System;
        let mut frame = |events| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(456., 740.))),
                time: Some(ctx.input(|i| i.time) + 0.25),
                events,
                ..Default::default()
            }, |ctx| app.render(ctx))
        };
        let bounds = |out: &egui::FullOutput, label: &str| {
            out.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                _ => None,
            })
        };
        let click = |pos, pressed| vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
        }];
        let first = frame(vec![]);
        let button = bounds(&first, "설정").unwrap();
        for pressed in [true, false] { frame(click(button.center(), pressed)); }
        frame(vec![]);
        let open = frame(vec![]);
        let title = bounds(&open, "앱 설정").unwrap();
        assert!(title.top() > button.bottom() && title.left() > 100.);
        assert!(bounds(&open, "Windows 시작 시 트레이로 자동 실행").is_some());
        assert!(bounds(&open, "안내 팝업 초기화").unwrap().bottom() < 400.);
        let other_tab = bounds(&open, "사운드").unwrap();
        for pressed in [true, false] { frame(click(other_tab.center(), pressed)); }
        frame(vec![]);
        assert!(bounds(&frame(vec![]), "앱 설정").is_none());
        assert!(app.active_tab == ActiveTab::System);
    }

    #[test]
    fn codec_header_fits_compact_and_regular_screens() {
        for width in [320.0, 378.0, 480.0] {
            let mut app = SonyLightApp::new(MockBackend {
                state: DeviceState {
                    connected: true,
                    model_name: "WF-1000XM6".into(),
                    audio_codec: "LDAC".into(),
                    ..Default::default()
                },
                notice: NoticePrefs::default(),
                actions: vec![],
            }, 0.0);
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO, Vec2::new(width, 800.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| app.render(ctx));
            let bounds = |label: &str| output.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.visual_bounding_rect()),
                _ => None,
            }).unwrap_or_else(|| panic!("missing {label} at {width}"));
            let ldac = bounds("LDAC");
            assert!(ldac.right() < width - 16.0);
            assert!(!bounds("제어 해제").intersects(ldac));
            assert!(bounds("제어 해제").right() < bounds("설정").left());
            assert!(bounds("설정").right() <= width - 16.0);
            assert!(!bounds("WF-1000XM6").intersects(ldac));
        }
    }

    #[test]
    fn xm4_disabled_multipoint_is_not_unsupported() {
        let mut state = DeviceState {
            connected: true,
            protocol: ProtocolVersion::V2,
            model_name: "WF-1000XM4".into(),
            le_audio: Some(false),
            audio_codec: "AAC".into(),
            has_table2: true,
            ..Default::default()
        };
        state.multipoint.capabilities_received = true;
        state.general_settings.push(GeneralSetting {
            slot: 0,
            title: "MULTIPOINT_SETTING".into(),
            subtitle: String::new(),
            value: GeneralSettingValue::Bool(false),
        });
        let mut app = SonyLightApp::new(MockBackend {
            state, notice: NoticePrefs::default(), actions: vec![],
        }, 0.0);
        app.active_tab = ActiveTab::Connect;
        let output = egui::Context::default().run(Default::default(), |ctx| app.render(ctx));
        let labels: Vec<_> = output.shapes.iter().filter_map(|item| match &item.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        }).collect();
        assert!(labels.contains(&"2대 기기 동시 연결"));
        assert!(!labels.contains(&"멀티포인트 미지원 기기"));
        assert!(app.backend.actions.is_empty());
    }

    #[test]
    fn xm4_classic_aac_stays_visible_after_le_permission_readback() {
        use sony_mdr_core::{frame::pack_frame, DataType, MdrSession};

        let mut session = MdrSession::new();
        session.state.connected = true;
        session.state.protocol = ProtocolVersion::V2;
        session.state.model_name = "WF-1000XM4".into();
        session.state.fw_version = "2.3.1".into();
        for (seq, payload) in [
            (0, [0x13, 0x02, 0x02]), // current codec AAC
            (1, [0x47, 0x0c, 0x00]), // LE connection allowed
            (0, [0x43, 0x0c, 0x00]), // permission can be changed
        ] {
            session.on_bytes_received(&pack_frame(DataType::DataMdr, seq, &payload));
        }
        assert_eq!(session.state.le_audio, Some(true));
        let mut app = SonyLightApp::new(
            MockBackend {
                state: session.state,
                notice: NoticePrefs {
                    hide_xm4_le_pairing: true,
                    ..Default::default()
                },
                actions: Vec::new(),
            },
            0.0,
        );
        app.active_tab = ActiveTab::Connect;
        let ctx = egui::Context::default();
        let output = ctx.run(Default::default(), |ctx| app.render(ctx));
        let labels: Vec<_> = output.shapes.iter().filter_map(|item| match &item.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        }).collect();
        assert!(labels.contains(&"LE 오디오 (LC3)"), "{labels:?}");
        assert!(labels.contains(&"AAC") && !labels.contains(&"현재 연결"), "{labels:?}");
        assert!(labels.contains(&"LE 오디오로 연결"), "{labels:?}");
        assert!(labels.contains(&"2대 기기 동시 연결"), "{labels:?}");
        assert!(!labels.contains(&"멀티포인트를 사용하려면 LE 오디오를 꺼 주세요."));
        assert!(!labels.contains(&"LE 오디오가 활성화되어 있어 멀티포인트가 비활성화됩니다."));
        assert!(labels.contains(&"연결된 기기"), "{labels:?}");
        assert!(!labels.contains(&"멀티포인트 미지원 기기"));
        assert!(!panels::xm4_le_active(&app.backend.state));
        assert!(!labels.iter().any(|s| s.contains("LE 오디오 사용 중")));
        assert!(app.backend.actions.is_empty());
    }

    #[test]
    fn xm4_le_session_offers_classic_without_writing_the_toggle() {
        let mut app = SonyLightApp::new(
            MockBackend {
                state: sony_mdr_core::le_bridge::default_xm4_le_bridge_state("WF-1000XM4", "2.3.1"),
                notice: NoticePrefs { hide_xm4_le_pairing: true, ..Default::default() },
                actions: Vec::new(),
            },
            0.0,
        );
        app.active_tab = ActiveTab::Connect;
        let output = egui::Context::default().run(Default::default(), |ctx| app.render(ctx));
        let labels: Vec<_> = output.shapes.iter().filter_map(|item| match &item.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        }).collect();
        assert!(labels.contains(&"일반 블루투스로 연결") && !labels.contains(&"현재 연결"), "{labels:?}");
        assert!(labels.contains(&"2대 기기 동시 연결"), "{labels:?}");
        assert!(!labels.contains(&"멀티포인트를 사용하려면 LE 오디오를 꺼 주세요."));
        assert!(!labels.contains(&"LE 오디오가 활성화되어 있어 멀티포인트가 비활성화됩니다."));
        assert!(labels.contains(&"연결된 기기"), "{labels:?}");
        assert!(app.backend.actions.is_empty());
    }

    #[test]
    fn setup_guide_survives_control_disconnect_and_lists_right_first() {
        struct Setup(bool, DeviceState);
        impl SonyBackend for Setup {
            fn refresh_devices(&mut self) {}
            fn devices(&self) -> &[BluetoothDeviceEntry] { &[] }
            fn connect(&mut self, _: &BluetoothDeviceEntry) { unreachable!() }
            fn disconnect(&mut self) { unreachable!() }
            fn send_action(&mut self, _: DeviceAction) { unreachable!() }
            fn poll(&mut self) -> bool { false }
            fn state(&self) -> &DeviceState { &self.1 }
            fn is_connecting(&self) -> bool { false }
            fn last_error(&self) -> Option<&str> { None }
            fn clear_error(&mut self) {}
            fn take_xm4_pairing_notice(&mut self) -> bool { std::mem::take(&mut self.0) }
            fn xm4_needs_pairing(&self) -> bool { true }
        }
        let ctx = egui::Context::default();
        let mut app = SonyLightApp::new(Setup(true, DeviceState::default()), 0.0);
        let frame = |app: &mut SonyLightApp<Setup>| ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(360., 780.))),
            ..Default::default()
        }, |ctx| app.render(ctx));
        frame(&mut app);
        let output = frame(&mut app);
        let labels = output.shapes.iter().filter_map(|item| match &item.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        }).collect::<Vec<_>>().join(" ");
        assert!(labels.contains("5초") && labels.contains("블루투스 설정"), "{labels}");
        assert!(labels.find("_R").unwrap() < labels.find("_L").unwrap());
        assert!(!labels.contains("멀티포인트"));
    }

    #[test]
    fn xm4_pairing_notice_does_not_open_on_control_connection() {
        let ctx = egui::Context::default();
        let xm4_state = DeviceState {
            connected: true,
            model_name: "WF-1000XM4".into(),
            protocol: ProtocolVersion::V2,
            ..Default::default()
        };
        let mut app = SonyLightApp::new(
            MockBackend {
                state: xm4_state.clone(),
                notice: NoticePrefs::default(),
                actions: Vec::new(),
            },
            0.0,
        );
        let _ = ctx.run(Default::default(), |ctx| {
            app.render(ctx);
        });
        assert!(!app.show_xm4_pairing_notice);

        // When already hidden via preference, it must never open.
        let mut hidden_app = SonyLightApp::new(
            MockBackend {
                state: xm4_state,
                notice: NoticePrefs {
                    hide_xm4_le_pairing: true,
                    hide_xm4_le_switch: false,
                },
                actions: Vec::new(),
            },
            0.0,
        );
        let _ = ctx.run(Default::default(), |ctx| {
            hidden_app.render(ctx);
        });
        assert!(!hidden_app.show_xm4_pairing_notice);

        // XM6 never triggers the XM4 pairing notice.
        let mut xm6_app = SonyLightApp::new(
            MockBackend {
                state: DeviceState {
                    connected: true,
                    model_name: "WF-1000XM6".into(),
                    protocol: ProtocolVersion::V2,
                    ..Default::default()
                },
                notice: NoticePrefs::default(),
                actions: Vec::new(),
            },
            0.0,
        );
        let _ = ctx.run(Default::default(), |ctx| {
            xm6_app.render(ctx);
        });
        assert!(!xm6_app.show_xm4_pairing_notice);
    }

    #[test]
    fn le_audio_completion_emits_short_toast() {
        let ctx = egui::Context::default();
        let mut app = SonyLightApp::new(
            MockBackend {
                state: DeviceState {
                    connected: true,
                    model_name: "WF-1000XM4".into(),
                    protocol: ProtocolVersion::V2,
                    le_audio: Some(false),
                    le_audio_pending: Some(true),
                    ..Default::default()
                },
                notice: NoticePrefs {
                    hide_xm4_le_pairing: true,
                    hide_xm4_le_switch: false,
                },
                actions: Vec::new(),
            },
            0.0,
        );
        let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
        assert!(app.toast.is_none());

        app.backend.state.le_audio_pending = None;
        app.backend.state.le_audio = Some(true);
        let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
        assert_eq!(
            app.toast.as_ref().map(|(m, _)| m.as_str()),
            Some("LE 오디오가 켜졌습니다.")
        );
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    fn request() -> (PlaybackRequest, MultipointState) {
        let request = PlaybackRequest {
            target: "phone".into(),
            started: Instant::now(),
            previous_error: false,
        };
        let mp = MultipointState {
            devices: vec![PairedDevice {
                mac: "phone".into(),
                name: "Phone".into(),
                connected: true,
                is_playback_device: false,
            }],
            ..Default::default()
        };
        (request, mp)
    }

    #[test]
    fn playback_waits_for_confirmation_and_ends_on_disconnect_or_timeout() {
        let (mut request, mut mp) = request();
        assert!(request.update(&mp, Duration::from_secs(4)).is_none());
        assert!(request
            .update(&mp, Duration::from_secs(6))
            .unwrap()
            .contains("확인하지 못"));
        mp.devices[0].is_playback_device = true;
        assert!(request
            .update(&mp, Duration::ZERO)
            .unwrap()
            .contains("Phone"));
        mp.devices[0].connected = false;
        assert!(request
            .update(&mp, Duration::ZERO)
            .unwrap()
            .contains("끊겼"));
    }

    #[test]
    fn retry_ignores_old_failure_until_the_worker_starts_the_new_switch() {
        let (mut request, mut mp) = request();
        request.previous_error = true;
        mp.last_switch_error = true;
        assert!(request.update(&mp, Duration::ZERO).is_none());
        mp.last_switch_error = false;
        assert!(request.update(&mp, Duration::ZERO).is_none());
        mp.last_switch_error = true;
        assert!(request
            .update(&mp, Duration::ZERO)
            .unwrap()
            .contains("전환하지 못"));
    }

    #[test]
    fn slider_previews_every_frame_and_commits_release_before_device_echo() {
        let ctx = egui::Context::default();
        let mut sent = vec![];
        let mut previews = vec![];
        for (frame, x) in [18.0, 18.0, 70.0, 100.0, 130.0, 180.0, 210.0]
            .into_iter()
            .enumerate()
        {
            let pos = egui::pos2(x, 20.0);
            let mut input = egui::RawInput {
                time: Some(frame as f64 / 120.0),
                ..Default::default()
            };
            input.events.push(egui::Event::PointerMoved(pos));
            if frame == 1 || frame == 6 {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: frame == 1,
                    modifiers: Default::default(),
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut level = 1;
                    if theme::sony_slider(ui, &mut level, 1, 20, 210.0).changed() {
                        sent.push(level);
                    }
                    previews.push(level);
                });
            });
        }
        assert!(previews[2..].windows(2).all(|w| w[1] > w[0]));
        assert_eq!(sent, [previews[2], 20]);
    }

    #[test]
    fn playback_button_rejects_repeated_taps_during_handoff_then_allows_lock() {
        let ctx = egui::Context::default();
        let mut clicks = vec![];
        for frame in 0..32 {
            let mut input = egui::RawInput {
                time: Some(frame as f64 / 60.0),
                ..Default::default()
            };
            let pos = egui::pos2(36.0, 20.0);
            input.events.push(egui::Event::PointerMoved(pos));
            if matches!(frame, 1 | 2 | 4 | 5 | 8 | 9 | 28 | 29) {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: matches!(frame, 1 | 4 | 8 | 28),
                    modifiers: Default::default(),
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if theme::playback_button(ui, frame >= 7, false, (3..7).contains(&frame)) {
                        clicks.push(frame);
                    }
                });
            });
        }
        assert_eq!(clicks, [2, 29]);
    }

    #[test]
    fn backgrounded_tray_skips_spinners_and_stops_repaint_loop() {
        struct TraySpinBackend {
            state: DeviceState,
            in_tray: bool,
        }
        impl SonyBackend for TraySpinBackend {
            fn refresh_devices(&mut self) {}
            fn is_refreshing(&self) -> bool { true }
            fn devices(&self) -> &[BluetoothDeviceEntry] { &[] }
            fn connect(&mut self, _: &BluetoothDeviceEntry) {}
            fn disconnect(&mut self) {}
            fn send_action(&mut self, _: DeviceAction) {}
            fn poll(&mut self) -> bool { false }
            fn state(&self) -> &DeviceState { &self.state }
            fn is_connecting(&self) -> bool { true }
            fn last_error(&self) -> Option<&str> { None }
            fn clear_error(&mut self) {}
            fn set_in_tray(&mut self, hidden: bool) { self.in_tray = hidden; }
            fn is_backgrounded(&self) -> bool { self.in_tray }
        }

        let ctx = egui::Context::default();
        let mut app = SonyLightApp::new_with_hidden(
            TraySpinBackend { state: DeviceState::default(), in_tray: true },
            0.0,
            true,
        );
        // Drain egui's initial context pass (outstanding=1 on frame 0); once settled,
        // hidden tray must never schedule another repaint or send Visible(false).
        let mut last_delay = Duration::ZERO;
        for frame in 0..4 {
            let out = ctx.run(
                egui::RawInput {
                    time: Some(frame as f64 / 60.0),
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            );
            let cmds = &out.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(!cmds.contains(&egui::ViewportCommand::Visible(false)));
            last_delay = out
                .viewport_output
                .values()
                .map(|v| v.repaint_delay)
                .min()
                .unwrap_or(Duration::MAX);
        }
        assert_eq!(last_delay, Duration::MAX);
    }

    #[test]
    fn close_to_tray_drains_pending_repaint_before_hiding_window() {
        struct CloseToTrayBackend {
            state: DeviceState,
            in_tray: bool,
            hid_count: std::cell::Cell<u32>,
        }
        impl SonyBackend for CloseToTrayBackend {
            fn refresh_devices(&mut self) {}
            fn is_refreshing(&self) -> bool { false }
            fn devices(&self) -> &[BluetoothDeviceEntry] { &[] }
            fn connect(&mut self, _: &BluetoothDeviceEntry) {}
            fn disconnect(&mut self) {}
            fn send_action(&mut self, _: DeviceAction) {}
            fn poll(&mut self) -> bool { false }
            fn state(&self) -> &DeviceState { &self.state }
            fn is_connecting(&self) -> bool { false }
            fn last_error(&self) -> Option<&str> { None }
            fn clear_error(&mut self) {}
            fn desktop_prefs(&self) -> Option<DesktopPrefs> {
                Some(DesktopPrefs { close_to_tray: true, ..Default::default() })
            }
            fn set_in_tray(&mut self, hidden: bool) { self.in_tray = hidden; }
            fn is_backgrounded(&self) -> bool { self.in_tray }
            fn hide_window(&self) { self.hid_count.set(self.hid_count.get() + 1); }
        }

        let ctx = egui::Context::default();
        let mut app = SonyLightApp::new_with_hidden(
            CloseToTrayBackend {
                state: DeviceState::default(),
                in_tray: false,
                hid_count: std::cell::Cell::new(0),
            },
            0.0,
            false,
        );
        // Frame 0..3 (visible): let egui finish initial font/layout warmup, scheduling 4s scan repaint.
        for f in 0..3 {
            let _ = ctx.run(egui::RawInput { time: Some(f as f64 * 0.02), ..Default::default() }, |ctx| app.render(ctx));
        }

        // Next frame (CloseRequested): cancels close, does NOT hide yet while outstanding repaint drains.
        let mut close_input = egui::RawInput { time: Some(0.1), ..Default::default() };
        close_input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        let out1 = ctx.run(close_input, |ctx| app.render(ctx));
        let cmds1 = &out1.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(cmds1.contains(&egui::ViewportCommand::CancelClose));
        assert!(!cmds1.contains(&egui::ViewportCommand::Visible(false)));
        assert_eq!(app.backend.hid_count.get(), 0);

        // Pump drain passes until hide_window() fires; on the exact hide frame, repaint_delay MUST be MAX.
        let mut hide_delay = Duration::ZERO;
        for step in 1..=4 {
            let out = ctx.run(egui::RawInput { time: Some(0.1 + step as f64 * 0.02), ..Default::default() }, |ctx| app.render(ctx));
            let cmds = &out.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(cmds.is_empty());
            if app.backend.hid_count.get() == 1 {
                hide_delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                break;
            }
        }
        assert_eq!(app.backend.hid_count.get(), 1);
        assert_eq!(hide_delay, Duration::MAX);
    }

    #[test]
    fn xm4_connected_le_bridge_never_opens_manual_pairing_modal() {
        struct StalePairingBackend {
            state: DeviceState,
        }
        impl SonyBackend for StalePairingBackend {
            fn refresh_devices(&mut self) {}
            fn is_refreshing(&self) -> bool { false }
            fn devices(&self) -> &[BluetoothDeviceEntry] { &[] }
            fn connect(&mut self, _: &BluetoothDeviceEntry) {}
            fn disconnect(&mut self) {}
            fn send_action(&mut self, _: DeviceAction) {}
            fn poll(&mut self) -> bool { false }
            fn state(&self) -> &DeviceState { &self.state }
            fn is_connecting(&self) -> bool { false }
            fn last_error(&self) -> Option<&str> { None }
            fn clear_error(&mut self) {}
            fn xm4_needs_pairing(&self) -> bool { true }
        }
        let mut st = sony_mdr_core::le_bridge::default_xm4_le_bridge_state("WF-1000XM4", "2.3.1");
        st.audio_codec = "LC3 (LE Audio)".into();
        let mut app = SonyLightApp::new(StalePairingBackend { state: st }, 0.0);
        app.xm4_first_setup = true;
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| app.render(ctx));
        assert!(!app.show_xm4_pairing_notice);
        assert!(!app.xm4_first_setup);
    }

    #[test]
    fn shizuku_settings_gate_xm4_75ms_codec_block_on_connect_tab() {
        struct ShizukuMock {
            state: DeviceState,
            shizuku: ShizukuState,
            codec_calls: Vec<bool>,
        }
        impl SonyBackend for ShizukuMock {
            fn refresh_devices(&mut self) {}
            fn devices(&self) -> &[BluetoothDeviceEntry] { &[] }
            fn connect(&mut self, _: &BluetoothDeviceEntry) {}
            fn disconnect(&mut self) {}
            fn send_action(&mut self, _: DeviceAction) {}
            fn poll(&mut self) -> bool { false }
            fn state(&self) -> &DeviceState { &self.state }
            fn is_connecting(&self) -> bool { false }
            fn last_error(&self) -> Option<&str> { None }
            fn clear_error(&mut self) {}
            fn shizuku_state(&self) -> ShizukuState { self.shizuku }
            fn set_shizuku_enabled(&mut self, enabled: bool) {
                self.shizuku.user_enabled = enabled;
            }
            fn set_xm4_75ms_codec(&mut self, enabled: bool) {
                self.codec_calls.push(enabled);
                self.shizuku.xm4_75ms_enabled = enabled;
            }
        }

        let mut app = SonyLightApp::new(
            ShizukuMock {
                state: sony_mdr_core::le_bridge::default_xm4_le_bridge_state("WF-1000XM4", "2.3.1"),
                shizuku: ShizukuState {
                    supported: true,
                    user_enabled: false,
                    installed: true,
                    binder_alive: true,
                    permission_granted: true,
                    xm4_75ms_enabled: false,
                    xm4_75ms_live: false,
                },
                codec_calls: Vec::new(),
            },
            0.0,
        );
        app.active_tab = ActiveTab::Connect;
        let ctx = egui::Context::default();
        let frame = |app: &mut SonyLightApp<ShizukuMock>, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(378.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            )
        };
        let labels_of = |out: &egui::FullOutput| -> Vec<String> {
            out.shapes
                .iter()
                .filter_map(|item| match &item.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect()
        };
        let bounds = |out: &egui::FullOutput, label: &str| {
            out.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                _ => None,
            })
        };

        // 1. While Shizuku toggle is OFF, Connect tab shows disabled "Shizuku 꺼짐" card
        //    and clicking the right-side switch area must NOT trigger set_xm4_75ms_codec.
        let out_disabled = frame(&mut app, vec![]);
        let labels = labels_of(&out_disabled);
        assert!(labels.contains(&"7.5ms 왜곡 방지 코덱".to_string()), "{labels:?}");
        assert!(labels.contains(&"Shizuku 꺼짐".to_string()), "{labels:?}");
        assert!(!labels.iter().any(|s| s == "프로파일" || s.contains("L→R") || s.contains("고신뢰도")));
        let click_codec = |app: &mut SonyLightApp<ShizukuMock>| {
            let out = frame(app, vec![]);
            let title = bounds(&out, "7.5ms 왜곡 방지 코덱").unwrap();
            let pos = out.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Rect(r) if r.rect.size() == Vec2::new(44.0, 24.0)
                    && r.rect.left() > title.right()
                    && (r.rect.center().y - title.center().y).abs() < 40.0 =>
                    Some(r.rect.center()),
                _ => None,
            }).expect("codec switch");
            for pressed in [true, false] {
                frame(app, vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]);
            }
        };
        click_codec(&mut app);
        assert!(app.backend.codec_calls.is_empty());

        // 2. App Settings popover shows "Shizuku 사용".
        app.show_app_settings = true;
        let _ = frame(&mut app, vec![]);
        let out_settings = frame(&mut app, vec![]);
        assert!(labels_of(&out_settings).contains(&"Shizuku 사용".to_string()));
        app.show_app_settings = false;

        // 3. Both a live service and permission are required, including after service loss.
        app.backend.shizuku.user_enabled = true;
        app.backend.shizuku.permission_granted = false;
        click_codec(&mut app);
        assert!(app.backend.codec_calls.is_empty());
        app.backend.shizuku.permission_granted = true;
        let out_ready = frame(&mut app, vec![]);
        let labels_ready = labels_of(&out_ready);
        assert!(labels_ready.contains(&"Shizuku 연동".to_string()), "{labels_ready:?}");
        click_codec(&mut app);
        assert_eq!(app.backend.codec_calls, [true]);
        app.backend.shizuku.binder_alive = false;
        click_codec(&mut app);
        assert_eq!(app.backend.codec_calls, [true]);
        app.backend.shizuku.binder_alive = true;
        click_codec(&mut app);
        assert_eq!(app.backend.codec_calls, [true, false]);
    }

    #[test]
    fn english_locale_renders_english_ui_and_language_selector() {
        struct LangBackend {
            state: DeviceState,
            pref: LanguagePref,
            updated: Vec<LanguagePref>,
        }
        impl SonyBackend for LangBackend {
            fn poll(&mut self) -> bool { false }
            fn refresh_devices(&mut self) {}
            fn devices(&self) -> &[BluetoothDeviceEntry] { &[] }
            fn connect(&mut self, _: &BluetoothDeviceEntry) {}
            fn disconnect(&mut self) {}
            fn send_action(&mut self, _: DeviceAction) {}
            fn state(&self) -> &DeviceState { &self.state }
            fn is_connecting(&self) -> bool { false }
            fn last_error(&self) -> Option<&str> { None }
            fn clear_error(&mut self) {}
            fn language_pref(&self) -> LanguagePref { self.pref }
            fn update_language_pref(&mut self, pref: LanguagePref) {
                self.pref = pref;
                self.updated.push(pref);
            }
        }

        sony_mdr_core::i18n::with_thread_lang(Lang::En, || {
            let mut app = SonyLightApp::new(
                LangBackend {
                    state: DeviceState {
                        connected: true,
                        model_name: "WF-1000XM6".into(),
                        nc_asm: NcAsmState { supported: true, ..Default::default() },
                        ..Default::default()
                    },
                    pref: LanguagePref::Auto,
                    updated: Vec::new(),
                },
                0.0,
            );
            app.show_app_settings = true;
            let ctx = egui::Context::default();
            let mut run = || {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::pos2(0.0, 0.0),
                        Vec2::new(456.0, 740.0),
                    )),
                    ..Default::default()
                };
                ctx.run(raw, |ctx| app.render(ctx))
            };
            let _ = run();
            let out = run();
            let labels: Vec<String> = out
                .shapes
                .iter()
                .filter_map(|item| match &item.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            for expected in ["Settings", "Release", "Sound", "Connect", "System", "App Settings", "Language", "Auto", "한국어", "English"] {
                assert!(labels.iter().any(|s| s == expected), "missing {expected} in {labels:?}");
            }
            for unexpected in ["앱 설정", "사운드", "연결", "시스템", "제어 해제"] {
                assert!(!labels.iter().any(|s| s == unexpected), "unexpected Korean label {unexpected} in {labels:?}");
            }
        });
    }
}
