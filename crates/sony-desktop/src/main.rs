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

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use bt_windows::{send_tray_nc_mode, SharedEguiCtx, TrayActionSender, WindowsBackend};
use sony_mdr_core::NcAsmMode;
use sony_ui::{SonyLightApp, WindowCommand};

fn generate_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let half = s * 0.5;
    let outer_r = s * 0.46;
    let ring_r = s * 0.43;
    let band_outer = s * 0.30;
    let band_inner = s * 0.22;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - half;
            let dy = y as f32 + 0.5 - half;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * size + x) * 4) as usize;
            if dist <= outer_r {
                let arch = dist >= band_inner && dist <= band_outer && dy <= s * 0.05;
                let left_cup =
                    dx >= -s * 0.32 && dx <= -s * 0.18 && dy >= -s * 0.02 && dy <= s * 0.21;
                let right_cup =
                    dx >= s * 0.18 && dx <= s * 0.32 && dy >= -s * 0.02 && dy <= s * 0.21;
                let rim = dist >= ring_r;
                if arch || left_cup || right_cup {
                    rgba[idx..idx + 4].copy_from_slice(&[197, 164, 109, 255]);
                } else if rim {
                    rgba[idx..idx + 4].copy_from_slice(&[58, 58, 62, 255]);
                } else {
                    rgba[idx..idx + 4].copy_from_slice(&[22, 22, 24, 255]);
                }
            }
        }
    }
    rgba
}

#[cfg(windows)]
fn show_main_window_win32(win_tx: &Sender<WindowCommand>, shared_ctx: &SharedEguiCtx) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    let _ = win_tx.send(WindowCommand::Show);
    if let Ok(guard) = shared_ctx.lock() {
        if let Some(ctx) = guard.as_ref() {
            ctx.request_repaint();
        }
    }

    // Belt-and-suspenders Win32 restore so a hidden window (--tray / closed-to-tray) always wakes up immediately.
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
}

#[cfg(windows)]
fn setup_tray(
    shared_tx: TrayActionSender,
    win_tx: Sender<WindowCommand>,
    shared_ctx: SharedEguiCtx,
) -> Option<tray_icon::TrayIcon> {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let menu = Menu::new();
    let item_open = MenuItem::new("창 열기", true, None);
    let item_anc = MenuItem::new("노이즈 캔슬링 (ANC)", true, None);
    let item_amb = MenuItem::new("주변 사운드", true, None);
    let item_off = MenuItem::new("주변 사운드 제어 끄기", true, None);
    let item_quit = MenuItem::new("Sony Light 종료", true, None);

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

    let rgba = generate_icon_rgba(32);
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
                show_main_window_win32(&win_tx_click, &ctx_click);
            }
        }
    });

    // Handle tray context menu items
    std::thread::spawn(move || loop {
        if let Ok(evt) = MenuEvent::receiver().recv() {
            if evt.id == id_open {
                show_main_window_win32(&win_tx, &shared_ctx);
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

    Some(tray)
}

fn main() -> eframe::Result<()> {
    env_logger::init();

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

    let shared_tx: TrayActionSender = Arc::new(Mutex::new(None));
    let shared_ctx: SharedEguiCtx = Arc::new(Mutex::new(None));
    let (win_cmd_tx, win_cmd_rx) = mpsc::channel::<WindowCommand>();

    #[cfg(windows)]
    let tray_icon = setup_tray(shared_tx.clone(), win_cmd_tx, shared_ctx.clone());

    let icon_data = egui::IconData {
        rgba: generate_icon_rgba(64),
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
                #[cfg(windows)]
                tray_icon,
            );
            Ok(Box::new(SonyLightApp::new_with_hidden(
                backend,
                0.0,
                start_in_tray,
            )))
        }),
    )
}
