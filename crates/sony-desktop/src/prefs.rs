//! Windows desktop preferences persistence (`%APPDATA%\SonyLight\settings.ini`)
//! and Windows startup registry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).

use std::path::PathBuf;

use sony_mdr_core::{is_ko, LanguagePref};
use sony_ui::{DesktopPrefs, NoticePrefs, Shortcuts};

fn settings_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("SonyLight")
            .join("settings.ini"),
    )
}

pub fn load_prefs() -> DesktopPrefs {
    let text = settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    parse_prefs(&text, is_startup_enabled())
}

fn parse_prefs(text: &str, start_with_windows: bool) -> DesktopPrefs {
    let mut prefs = DesktopPrefs {
        start_with_windows,
        ..Default::default()
    };
    for (k, v) in text.lines().filter_map(|line| line.split_once('=')) {
        match k.trim() {
            "close_to_tray" => prefs.close_to_tray = !matches!(v.trim(), "false" | "0"),
            "keyboard_shortcuts" => {
                prefs.shortcuts = Shortcuts::decode(v.trim()).unwrap_or_default()
            }
            _ => {}
        }
    }
    prefs
}

fn lock_key(headset: &str) -> String {
    format!("locked_playback_mac_{}", headset.to_ascii_uppercase())
}

pub fn load_locked_playback_mac(headset: &str) -> Option<String> {
    let path = settings_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let key = lock_key(headset);
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn updated_ini(text: &str, key: &str, value: Option<&str>) -> String {
    let mut body = String::new();
    for line in text.lines() {
        if !line.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        body.push_str(&format!("{key}={v}\n"));
    }
    body
}

fn write_ini(update: impl FnOnce(&str) -> String) -> Result<(), String> {
    static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = settings_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        let body = update(&text);
        std::fs::write(&path, body).map_err(|e| {
            if is_ko() {
                format!("설정 파일 저장 실패: {e}")
            } else {
                format!("Failed to save settings file: {e}")
            }
        })?;
    }
    Ok(())
}

pub fn save_locked_playback_mac(headset: &str, mac: Option<&str>) {
    if let Err(e) = write_ini(|text| updated_ini(text, &lock_key(headset), mac)) {
        log::warn!("Cannot persist headset lock: {e}");
    }
}

fn le_bridge_cache_path(mac: &str) -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    let hex: String = mac
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_uppercase();
    if hex.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(appdata)
            .join("SonyLight")
            .join(format!("le_bridge_{hex}.ini")),
    )
}

pub fn load_le_bridge_cache(mac: &str) -> Option<String> {
    let path = le_bridge_cache_path(mac)?;
    std::fs::read_to_string(path).ok()
}

pub fn save_le_bridge_cache(mac: &str, body: &str) {
    let Some(path) = le_bridge_cache_path(mac) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(&path, body) {
        log::warn!("Cannot persist LE Audio bridge cache: {e}");
    }
}

fn with_prefs(text: &str, prefs: DesktopPrefs) -> String {
    let text = updated_ini(
        text,
        "close_to_tray",
        Some(if prefs.close_to_tray { "true" } else { "false" }),
    );
    updated_ini(&text, "keyboard_shortcuts", Some(&prefs.shortcuts.encode()))
}

pub fn load_notice_prefs() -> NoticePrefs {
    let text = settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    parse_notice_prefs(&text)
}

fn parse_notice_prefs(text: &str) -> NoticePrefs {
    let mut prefs = NoticePrefs::default();
    for (k, v) in text.lines().filter_map(|line| line.split_once('=')) {
        let on = matches!(v.trim(), "true" | "1");
        match k.trim() {
            "hide_xm4_le_pairing" => prefs.hide_xm4_le_pairing = on,
            "hide_xm4_le_switch" => prefs.hide_xm4_le_switch = on,
            _ => {}
        }
    }
    prefs
}

fn with_notice_prefs(text: &str, prefs: NoticePrefs) -> String {
    let text = updated_ini(
        text,
        "hide_xm4_le_pairing",
        Some(if prefs.hide_xm4_le_pairing { "true" } else { "false" }),
    );
    updated_ini(
        &text,
        "hide_xm4_le_switch",
        Some(if prefs.hide_xm4_le_switch { "true" } else { "false" }),
    )
}

pub fn save_notice_prefs(prefs: NoticePrefs) {
    if let Err(e) = write_ini(|text| with_notice_prefs(text, prefs)) {
        log::warn!("Cannot persist notice preferences: {e}");
    }
}

pub fn load_language_pref() -> LanguagePref {
    let text = settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    parse_language_pref(&text)
}

fn parse_language_pref(text: &str) -> LanguagePref {
    for (k, v) in text.lines().filter_map(|line| line.split_once('=')) {
        if k.trim() == "language" {
            return LanguagePref::decode(v);
        }
    }
    LanguagePref::Auto
}

pub fn save_language_pref(pref: LanguagePref) {
    if let Err(e) = write_ini(|text| updated_ini(text, "language", Some(pref.encode()))) {
        log::warn!("Cannot persist language preference: {e}");
    }
}

pub fn save_prefs(prefs: DesktopPrefs) -> Result<(), String> {
    write_ini(|text| with_prefs(text, prefs))?;
    if prefs.start_with_windows != is_startup_enabled() {
        set_startup_enabled(prefs.start_with_windows)?;
    }
    Ok(())
}

#[test]
fn shortcut_preferences_survive_restarts_and_lock_updates() {
    let lock = "locked_playback_mac_AA=phone\n";
    let mut prefs = parse_prefs("close_to_tray=false\n", true);
    assert_eq!(prefs.shortcuts, Shortcuts::default());
    prefs.shortcuts =
        Shortcuts::decode("false,true:Ctrl+Alt+F3,false:2,true:3,true:Shift+R").unwrap();
    let text = with_prefs(lock, prefs);
    assert!(text.contains(lock));
    assert_eq!(
        parse_prefs(&updated_ini(&text, &lock_key("BB"), Some("pc")), true),
        prefs
    );
}

#[test]
fn notice_preferences_roundtrip_and_preserve_other_settings() {
    let base = "close_to_tray=false\nlocked_playback_mac_AA=phone\n";
    let p = NoticePrefs {
        hide_xm4_le_pairing: true,
        hide_xm4_le_switch: false,
    };
    let saved = with_notice_prefs(base, p);
    assert!(saved.contains("close_to_tray=false\n"));
    assert!(saved.contains("locked_playback_mac_AA=phone\n"));
    assert_eq!(parse_notice_prefs(&saved), p);
    let p2 = NoticePrefs {
        hide_xm4_le_pairing: true,
        hide_xm4_le_switch: true,
    };
    assert_eq!(parse_notice_prefs(&with_notice_prefs(&saved, p2)), p2);
}

#[test]
fn language_preference_roundtrip_and_preserves_other_settings() {
    let base = "close_to_tray=false\nlocked_playback_mac_AA=phone\n";
    assert_eq!(parse_language_pref(base), LanguagePref::Auto);
    for pref in LanguagePref::ALL {
        let saved = updated_ini(base, "language", Some(pref.encode()));
        assert!(saved.contains("close_to_tray=false\n"));
        assert!(saved.contains("locked_playback_mac_AA=phone\n"));
        assert_eq!(parse_language_pref(&saved), pref);
    }
}

#[test]
fn changing_one_headset_lock_preserves_the_other_and_tray_settings() {
    let a = updated_ini("close_to_tray=true\n", &lock_key("aa"), Some("pc"));
    let b = updated_ini(&a, &lock_key("bb"), Some("phone"));
    assert_eq!(updated_ini(&b, &lock_key("BB"), None), a);
    assert_eq!(
        updated_ini(&b, &lock_key("AA"), None),
        "close_to_tray=true\nlocked_playback_mac_BB=phone\n"
    );
}

#[cfg(windows)]
mod win_reg {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
    };

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "SonyLight";

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn is_enabled() -> bool {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(VALUE_NAME);
        unsafe {
            let mut hkey = Default::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
            .is_err()
            {
                return false;
            }
            let mut data_len: u32 = 0;
            let exists = RegQueryValueExW(
                hkey,
                PCWSTR(name.as_ptr()),
                None,
                None,
                None,
                Some(&mut data_len),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            exists && data_len > 0
        }
    }

    pub fn set_enabled(enable: bool) -> Result<(), String> {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(VALUE_NAME);
        unsafe {
            let mut hkey = Default::default();
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_SET_VALUE,
                &mut hkey,
            )
            .ok()
            .map_err(|e| {
                if sony_mdr_core::is_ko() {
                    format!("시작프로그램 레지스트리 열기 실패: {e}")
                } else {
                    format!("Failed to open startup registry key: {e}")
                }
            })?;

            let res = if enable {
                let exe = std::env::current_exe().map_err(|e| {
                    if sony_mdr_core::is_ko() {
                        format!("실행 파일 경로 확인 실패: {e}")
                    } else {
                        format!("Failed to resolve executable path: {e}")
                    }
                })?;
                let cmd = format!("\"{}\" --tray", exe.display());
                let wide = to_wide(&cmd);
                let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                RegSetValueExW(hkey, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes))
                    .ok()
                    .map_err(|e| {
                        if sony_mdr_core::is_ko() {
                            format!("시작프로그램 등록 실패: {e}")
                        } else {
                            format!("Failed to register startup entry: {e}")
                        }
                    })
            } else {
                // Ignore ERROR_FILE_NOT_FOUND when deleting an already-absent value
                let _ = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
                Ok(())
            };

            let _ = RegCloseKey(hkey);
            res
        }
    }
}

pub fn is_startup_enabled() -> bool {
    #[cfg(windows)]
    {
        win_reg::is_enabled()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn set_startup_enabled(enable: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_reg::set_enabled(enable)
    }
    #[cfg(not(windows))]
    {
        let _ = enable;
        Ok(())
    }
}
