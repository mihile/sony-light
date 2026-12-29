//! Sony Light — Lightweight native Rust controller for Sony headphones/earbuds on Windows.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bt_windows;
#[cfg(windows)]
mod hotkeys;
mod prefs;
#[cfg(windows)]
mod win_audio;
#[cfg(windows)]
mod win_codec;
#[cfg(windows)]
mod route_log;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use bt_windows::{send_tray_nc_mode, SharedEguiCtx, TrayActionSender, WindowsBackend};
use sony_mdr_core::{tr, NcAsmMode};
use sony_ui::{SonyLightApp, WindowCommand};

#[cfg(windows)]
pub(crate) struct TrayMenuItems {
    open: tray_icon::menu::MenuItem,
    anc: tray_icon::menu::MenuItem,
    amb: tray_icon::menu::MenuItem,
    off: tray_icon::menu::MenuItem,
    quit: tray_icon::menu::MenuItem,
}

#[cfg(windows)]
impl TrayMenuItems {
    pub(crate) fn refresh_labels(&self) {
        self.open.set_text(tr("창 열기", "Open Window"));
        self.anc.set_text(tr("노이즈 캔슬링 (ANC)", "Noise Cancelling (ANC)"));
        self.amb.set_text(tr("주변 사운드", "Ambient Sound"));
        self.off.set_text(tr("주변 사운드 제어 끄기", "Ambient Sound Control Off"));
        self.quit.set_text(tr("Sony Light 종료", "Quit Sony Light"));
    }
}

#[cfg(windows)]
fn detect_system_korean() -> bool {
    use windows::Win32::Globalization::{
        GetGeoInfoW, GetUserDefaultLocaleName, GetUserDefaultUILanguage, GetUserGeoID,
        GEOCLASS_NATION, GEO_ISO2,
    };

    unsafe {
        if (GetUserDefaultUILanguage() & 0x3FF) == 0x12 {
            return true;
        }
        let mut locale_buf = [0u16; 85];
        let n = GetUserDefaultLocaleName(&mut locale_buf);
        if n > 1 {
            let tag = String::from_utf16_lossy(&locale_buf[..(n as usize - 1)]);
            if sony_mdr_core::i18n::is_korean_locale_tag(&tag) {
                return true;
            }
        }
        let geo = GetUserGeoID(GEOCLASS_NATION);
        if geo != -1 {
            let mut iso_buf = [0u16; 8];
            let m = GetGeoInfoW(geo, GEO_ISO2, Some(&mut iso_buf), 0);
            if m > 1 {
                let iso = String::from_utf16_lossy(&iso_buf[..(m as usize - 1)]);
                if iso.eq_ignore_ascii_case("KR") {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(not(windows))]
fn detect_system_korean() -> bool {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            if !val.trim().is_empty() {
                return sony_mdr_core::i18n::is_korean_locale_tag(&val);
            }
        }
    }
    false
}

const APP_ICON_64_RGBA: &[u8] = include_bytes!("../assets/icon_64.rgba");

#[cfg(windows)]
fn downsample_icon_64_to_32() -> Vec<u8> {
    let mut out = vec![0u8; 32 * 32 * 4];
    for y in 0..32 {
        for x in 0..32 {
            let mut sum = [0u32; 4];
            for dy in 0..2 {
                for dx in 0..2 {
                    let src = (((y * 2 + dy) * 64 + (x * 2 + dx)) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += APP_ICON_64_RGBA[src + c] as u32;
                    }
                }
            }
            let dst = (y * 32 + x) * 4;
            for c in 0..4 {
                out[dst + c] = (sum[c] / 4) as u8;
            }
        }
    }
    out
}

#[cfg(windows)]
fn show_main_window_win32(
    win_tx: &Sender<WindowCommand>,
    shared_ctx: &SharedEguiCtx,
    in_tray: &Arc<AtomicBool>,
) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    in_tray.store(false, Ordering::SeqCst);
    let _ = win_tx.send(WindowCommand::Show);

    // Show the Win32 HWND BEFORE requesting an egui repaint so WM_PAINT / RedrawRequested
    // is actually delivered (requesting repaint while WS_VISIBLE=0 stalls eframe in Poll).
    let title: Vec<u16> = "Sony Light".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) {
            if !hwnd.is_invalid() {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    if let Ok(guard) = shared_ctx.lock() {
        if let Some(ctx) = guard.as_ref() {
            ctx.request_repaint();
        }
    }
}

#[cfg(windows)]
fn setup_tray(
    shared_tx: TrayActionSender,
    win_tx: Sender<WindowCommand>,
    shared_ctx: SharedEguiCtx,
    in_tray: Arc<AtomicBool>,
) -> Option<(tray_icon::TrayIcon, TrayMenuItems)> {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let menu = Menu::new();
    let item_open = MenuItem::new(tr("창 열기", "Open Window"), true, None);
    let item_anc = MenuItem::new(tr("노이즈 캔슬링 (ANC)", "Noise Cancelling (ANC)"), true, None);
    let item_amb = MenuItem::new(tr("주변 사운드", "Ambient Sound"), true, None);
    let item_off = MenuItem::new(tr("주변 사운드 제어 끄기", "Ambient Sound Control Off"), true, None);
    let item_quit = MenuItem::new(tr("Sony Light 종료", "Quit Sony Light"), true, None);

    let id_open = item_open.id().clone();
    let id_anc = item_anc.id().clone();
    let id_amb = item_amb.id().clone();
    let id_off = item_off.id().clone();
    let id_quit = item_quit.id().clone();

    let _ = menu.append(&item_open);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_anc);
    let _ = menu.append(&item_amb);
    let _ = menu.append(&item_off);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&item_quit);

    let items = TrayMenuItems {
        open: item_open,
        anc: item_anc,
        amb: item_amb,
        off: item_off,
        quit: item_quit,
    };

    let rgba = downsample_icon_64_to_32();
    let icon = Icon::from_rgba(rgba, 32, 32).ok()?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("Sony Light")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .build()
        .ok()?;

    // Handle tray icon left-click / double-click -> restore window
    let win_tx_click = win_tx.clone();
    let ctx_click = shared_ctx.clone();
    let tray_click = in_tray.clone();
    std::thread::spawn(move || loop {
        if let Ok(evt) = TrayIconEvent::receiver().recv() {
            let should_open = matches!(
                evt,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if should_open {
                show_main_window_win32(&win_tx_click, &ctx_click, &tray_click);
            }
        }
    });

    // Handle tray context menu items
    std::thread::spawn(move || loop {
        if let Ok(evt) = MenuEvent::receiver().recv() {
            if evt.id == id_open {
                show_main_window_win32(&win_tx, &shared_ctx, &in_tray);
            } else if evt.id == id_anc {
                send_tray_nc_mode(&shared_tx, NcAsmMode::NoiseCancelling);
            } else if evt.id == id_amb {
                send_tray_nc_mode(&shared_tx, NcAsmMode::AmbientSound);
            } else if evt.id == id_off {
                send_tray_nc_mode(&shared_tx, NcAsmMode::Off);
            } else if evt.id == id_quit {
                let _ = win_tx.send(WindowCommand::Quit);
                if let Ok(guard) = shared_ctx.lock() {
                    if let Some(ctx) = guard.as_ref() {
                        ctx.request_repaint();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(120));
                std::process::exit(0);
            }
        }
    });

    Some((tray, items))
}

fn main() -> eframe::Result<()> {
    env_logger::init();
    sony_mdr_core::i18n::set_system_korean(detect_system_korean());
    sony_mdr_core::i18n::set_language_pref(prefs::load_language_pref());

    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == "--test-live" {
        bt_windows::live_self_test(&args[2]);
        return Ok(());
    }
    if args.len() >= 3 && (args[1] == "--probe" || args[1] == "--probe-ble") {
        let target = args.get(3).map(|s| s.as_str());
        bt_windows::probe_mac(&args[2], args[1] == "--probe-ble", target);
        return Ok(());
    }
    let start_in_tray = args.iter().any(|a| a == "--tray");
    #[cfg(windows)]
    let single_instance = match single_instance::acquire(start_in_tray) {
        Some(guard) => guard,
        None => return Ok(()),
    };
    #[cfg(windows)]
    route_log::start();

    let shared_tx: TrayActionSender = Arc::new(Mutex::new(None));
    let shared_ctx: SharedEguiCtx = Arc::new(Mutex::new(None));
    let shared_in_tray = Arc::new(AtomicBool::new(start_in_tray));
    let (win_cmd_tx, win_cmd_rx) = mpsc::channel::<WindowCommand>();

    #[cfg(windows)]
    single_instance.listen_for_show(win_cmd_tx.clone(), shared_ctx.clone(), shared_in_tray.clone());

    #[cfg(windows)]
    let (tray_icon, tray_menu) = match setup_tray(
        shared_tx.clone(),
        win_cmd_tx,
        shared_ctx.clone(),
        shared_in_tray.clone(),
    ) {
        Some((icon, items)) => (Some(icon), Some(items)),
        None => (None, None),
    };

    let icon_data = egui::IconData {
        rgba: APP_ICON_64_RGBA.to_vec(),
        width: 64,
        height: 64,
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Sony Light")
            .with_icon(std::sync::Arc::new(icon_data))
            .with_inner_size([456.0, 740.0])
            .with_min_inner_size([380.0, 560.0])
            .with_visible(!start_in_tray),
        ..Default::default()
    };

    eframe::run_native(
        "Sony Light",
        native_options,
        Box::new(move |cc| {
            if let Ok(mut ctx) = shared_ctx.lock() {
                *ctx = Some(cc.egui_ctx.clone());
            }
            let backend = WindowsBackend::new(
                shared_tx,
                shared_ctx,
                win_cmd_rx,
                start_in_tray,
                shared_in_tray,
                #[cfg(windows)]
                tray_icon,
                #[cfg(windows)]
                tray_menu,
            );
            Ok(Box::new(SonyLightApp::new_with_hidden(
                backend,
                0.0,
                start_in_tray,
            )))
        }),
    )
}

#[cfg(windows)]
mod single_instance {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0},
        System::Threading::{CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE},
        UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY},
    };

    const MUTEX_NAME: &str = "Local\\SonyLightDesktopInstance";
    const EVENT_NAME: &str = "Local\\SonyLightDesktopShowEvent";

    pub(super) struct Guard {
        mutex: HANDLE,
        event: HANDLE,
    }

    // Kernel handles may be waited on from a dedicated listener thread.
    unsafe impl Send for Guard {}

    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.event);
                let _ = CloseHandle(self.mutex);
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn acquire_named(mutex_name: &str, event_name: &str, signal_if_exists: bool) -> Option<Guard> {
        unsafe {
            let m = wide(mutex_name);
            let e = wide(event_name);
            let Ok(mutex) = CreateMutexW(None, false, PCWSTR(m.as_ptr())) else {
                return None;
            };
            let already = GetLastError() == ERROR_ALREADY_EXISTS;
            let Ok(event) = CreateEventW(None, false, false, PCWSTR(e.as_ptr())) else {
                let _ = CloseHandle(mutex);
                return None;
            };
            if already {
                if signal_if_exists {
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    let _ = SetEvent(event);
                }
                let _ = CloseHandle(event);
                let _ = CloseHandle(mutex);
                return None;
            }
            Some(Guard { mutex, event })
        }
    }

    pub(super) fn acquire(start_in_tray: bool) -> Option<Guard> {
        acquire_named(MUTEX_NAME, EVENT_NAME, !start_in_tray)
    }

    impl Guard {
        pub(super) fn listen_for_show(
            &self,
            win_tx: Sender<WindowCommand>,
            shared_ctx: SharedEguiCtx,
            in_tray: Arc<AtomicBool>,
        ) {
            let raw_event = self.event.0 as usize;
            std::thread::spawn(move || {
                let event = HANDLE(raw_event as *mut core::ffi::c_void);
                loop {
                    let wait = unsafe { WaitForSingleObject(event, INFINITE) };
                    if wait != WAIT_OBJECT_0 {
                        break;
                    }
                    show_main_window_win32(&win_tx, &shared_ctx, &in_tray);
                }
            });
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn second_instance_signals_existing_event_instead_of_acquiring() {
            let pid = std::process::id();
            let mutex_name = format!("Local\\SonyLightTestMutex-{pid}");
            let event_name = format!("Local\\SonyLightTestEvent-{pid}");
            let first = acquire_named(&mutex_name, &event_name, true)
                .expect("first instance should acquire");
            // Duplicate --tray launch must exit without signaling.
            assert!(acquire_named(&mutex_name, &event_name, false).is_none());
            assert_ne!(
                unsafe { WaitForSingleObject(first.event, 0) },
                WAIT_OBJECT_0
            );
            // Normal duplicate launch must exit and signal the first instance.
            assert!(acquire_named(&mutex_name, &event_name, true).is_none());
            assert_eq!(
                unsafe { WaitForSingleObject(first.event, 0) },
                WAIT_OBJECT_0
            );
        }
    }
}
