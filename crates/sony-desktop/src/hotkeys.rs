use crate::bt_windows::WorkerCmd;
use egui::{Key, KeyboardShortcut};
use sony_mdr_core::DeviceState;
use sony_ui::Shortcuts;
use windows::Win32::UI::{
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY},
};

fn binding(shortcut: KeyboardShortcut) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = MOD_NOREPEAT;
    let m = shortcut.modifiers;
    if m.ctrl {
        mods |= MOD_CONTROL;
    }
    if m.alt {
        mods |= MOD_ALT;
    }
    if m.shift {
        mods |= MOD_SHIFT;
    }
    let key = shortcut.logical_key;
    let vk = match key {
        Key::ArrowDown => VK_DOWN.0,
        Key::ArrowLeft => VK_LEFT.0,
        Key::ArrowRight => VK_RIGHT.0,
        Key::ArrowUp => VK_UP.0,
        Key::Tab => VK_TAB.0,
        Key::Backspace => VK_BACK.0,
        Key::Enter => VK_RETURN.0,
        Key::Space => VK_SPACE.0,
        Key::Insert => VK_INSERT.0,
        Key::Delete => VK_DELETE.0,
        Key::Home => VK_HOME.0,
        Key::End => VK_END.0,
        Key::PageUp => VK_PRIOR.0,
        Key::PageDown => VK_NEXT.0,
        _ => {
            let name = key.name();
            if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
                name.as_bytes()[0] as u16
            } else if let Some(f) = name.strip_prefix('F').and_then(|s| s.parse::<u16>().ok()) {
                if !(1..=24).contains(&f) {
                    return None;
                }
                VK_F1.0 + f - 1
            } else {
                let symbol = key.symbol_or_name();
                if !symbol.is_ascii() || symbol.len() != 1 {
                    return None;
                }
                let mapped = unsafe { VkKeyScanW(symbol.as_bytes()[0] as u16) };
                if mapped == -1 {
                    return None;
                }
                if mapped & 0x100 != 0 {
                    mods |= MOD_SHIFT;
                }
                if mapped & 0x200 != 0 {
                    mods |= MOD_CONTROL;
                }
                if mapped & 0x400 != 0 {
                    mods |= MOD_ALT;
                }
                mapped as u16 & 0xff
            }
        }
    };
    Some((mods, vk as u32))
}

// Owned and polled by the same Bluetooth worker, even when egui stops painting.
#[derive(Default)]
pub struct TrayKeys {
    keys: Shortcuts,
    registered: Vec<i32>,
}

impl TrayKeys {
    pub fn configure(&mut self, keys: Shortcuts, errors: std::sync::mpsc::Sender<String>) {
        let failed = self.update(keys);
        if !failed.is_empty() {
            let msg = if sony_mdr_core::is_ko() {
                format!("트레이 단축키 등록 실패 · {}", failed.join(", "))
            } else {
                format!("Failed to register tray shortcut · {}", failed.join(", "))
            };
            let _ = errors.send(msg);
        }
    }

    pub fn update(&mut self, keys: Shortcuts) -> Vec<String> {
        self.clear();
        self.keys = keys;
        let mut failed = Vec::new();
        for (index, shortcut) in self.keys.enabled_keys() {
            let id = 0x5340 + index as i32;
            if binding(shortcut)
                .is_some_and(|(mods, vk)| unsafe { RegisterHotKey(None, id, mods, vk).is_ok() })
            {
                self.registered.push(id);
            } else {
                failed.push(shortcut.format(&egui::ModifierNames::NAMES, false));
            }
        }
        failed
    }

    fn message() -> Option<i32> {
        let mut msg = MSG::default();
        unsafe { PeekMessageW(&mut msg, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }
            .as_bool()
            .then_some(msg.wParam.0 as i32)
    }

    pub fn next(&self, state: &DeviceState) -> Option<WorkerCmd> {
        if self.registered.is_empty() {
            return None;
        }
        while let Some(id) = Self::message() {
            if self.registered.contains(&id) {
                if let Some((action, _)) = self.keys.action_for((id - 0x5340) as usize, state) {
                    return Some(WorkerCmd::Action(action));
                }
            }
        }
        None
    }

    fn clear(&mut self) {
        if self.registered.is_empty() {
            return;
        }
        for id in self.registered.drain(..) {
            let _ = unsafe { UnregisterHotKey(None, id) };
        }
        while Self::message().is_some() {}
    }
}

impl Drop for TrayKeys {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sony_mdr_core::{DeviceAction, NcAsmMode};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

    #[test]
    fn tray_handles_registered_messages_without_a_window_and_releases_keys() {
        let keys = Shortcuts::decode(
            "true,true:Ctrl+Alt+Shift+F19,true:Ctrl+Alt+Shift+F20,false:,true:Ctrl+Alt+Shift+F21",
        )
        .unwrap();
        let mut state = DeviceState::default();
        state.nc_asm.supported = true;
        let mut tray = TrayKeys::default();
        assert!(tray.update(keys).is_empty());
        assert_eq!(tray.registered.len(), 3);
        let send = |id: usize| unsafe {
            PostMessageW(None, WM_HOTKEY, WPARAM(0x5340 + id), LPARAM(0)).unwrap();
        };
        send(0);
        assert!(matches!(
            tray.next(&state),
            Some(WorkerCmd::Action(DeviceAction::SetNcAsm {
                mode: NcAsmMode::NoiseCancelling,
                ..
            }))
        ));
        send(1);
        assert!(matches!(
            tray.next(&state),
            Some(WorkerCmd::Action(DeviceAction::SetNcAsm {
                mode: NcAsmMode::AmbientSound,
                ..
            }))
        ));
        send(2);
        assert!(tray.next(&state).is_none());
        send(3);
        assert!(matches!(
            tray.next(&state),
            Some(WorkerCmd::Action(DeviceAction::RefreshBattery))
        ));
        send(0);
        tray.update(Shortcuts::default());
        assert!(tray.registered.is_empty());
        assert!(TrayKeys::message().is_none());
        assert!(tray.update(keys).is_empty());
        drop(tray);
        assert!(TrayKeys::default().update(keys).is_empty());
    }
}
