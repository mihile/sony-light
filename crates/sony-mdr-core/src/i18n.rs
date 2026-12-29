//! Lightweight Korean/English localization state shared across core, UI, desktop, and Android.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// User language preference. `Auto` selects Korean when the OS language or region is Korea (`ko` / `KR`),
/// and English everywhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LanguagePref {
    #[default]
    Auto,
    Korean,
    English,
}

impl LanguagePref {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Korean, Self::English];

    pub fn encode(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Korean => "ko",
            Self::English => "en",
        }
    }

    pub fn decode(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "ko" | "kr" | "korean" => Self::Korean,
            "en" | "english" => Self::English,
            _ => Self::Auto,
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::Korean => 1,
            Self::English => 2,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Korean,
            2 => Self::English,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Ko,
    En,
}

// Default to Korean before platform startup initializes OS locale so existing unit tests stay deterministic.
static SYSTEM_IS_KOREAN: AtomicBool = AtomicBool::new(true);
static LANGUAGE_PREF: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static THREAD_LANG_OVERRIDE: Cell<Option<Lang>> = const { Cell::new(None) };
}

#[doc(hidden)]
pub fn with_thread_lang<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<Lang>);
    impl Drop for Reset {
        fn drop(&mut self) {
            THREAD_LANG_OVERRIDE.with(|c| c.set(self.0));
        }
    }
    let prev = THREAD_LANG_OVERRIDE.with(|c| c.replace(Some(lang)));
    let _reset = Reset(prev);
    f()
}

/// Record whether the host OS language or region is Korea (`ko` or `KR`).
pub fn set_system_korean(is_korean: bool) {
    SYSTEM_IS_KOREAN.store(is_korean, Ordering::Relaxed);
}

pub fn system_is_korean() -> bool {
    SYSTEM_IS_KOREAN.load(Ordering::Relaxed)
}

pub fn set_language_pref(pref: LanguagePref) {
    LANGUAGE_PREF.store(pref.to_u8(), Ordering::Relaxed);
}

pub fn language_pref() -> LanguagePref {
    LanguagePref::from_u8(LANGUAGE_PREF.load(Ordering::Relaxed))
}

#[inline]
pub fn current_lang() -> Lang {
    if let Some(lang) = THREAD_LANG_OVERRIDE.with(|c| c.get()) {
        return lang;
    }
    match language_pref() {
        LanguagePref::Korean => Lang::Ko,
        LanguagePref::English => Lang::En,
        LanguagePref::Auto => {
            if system_is_korean() {
                Lang::Ko
            } else {
                Lang::En
            }
        }
    }
}

#[inline]
pub fn is_ko() -> bool {
    current_lang() == Lang::Ko
}

#[inline]
pub fn tr<'a>(ko: &'a str, en: &'a str) -> &'a str {
    if is_ko() {
        ko
    } else {
        en
    }
}

/// Returns true if a BCP-47 or POSIX locale tag represents Korean language (`ko`) or Korea region (`KR`).
pub fn is_korean_locale_tag(tag: &str) -> bool {
    let trimmed = tag.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Strip POSIX encoding/variant suffixes (e.g. "ko_KR.UTF-8@euro")
    let base = trimmed
        .split(['.', '@'])
        .next()
        .unwrap_or(trimmed);
    let mut parts = base.split(['-', '_']).filter(|p| !p.is_empty());
    let Some(lang) = parts.next() else {
        return false;
    };
    if lang.eq_ignore_ascii_case("ko") || lang.eq_ignore_ascii_case("kor") {
        return true;
    }
    // Region subtag is 2 ASCII letters (ISO 3166-1 alpha-2, e.g. "KR") or 3 digits ("410").
    // Skip script subtag (4 letters like "Latn") and check subsequent region subtags.
    for part in parts {
        if (part.len() == 2 && part.eq_ignore_ascii_case("kr")) || part == "410" {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_korean_language_or_korea_region_tags() {
        for ko_tag in [
            "ko",
            "ko-KR",
            "ko_KR",
            "ko_KR.UTF-8",
            "ko-Hang-KR",
            "KO-US",
            "en-KR",
            "en_KR",
            "en-Latn-KR",
            "ja-KR",
            "en-410",
        ] {
            assert!(is_korean_locale_tag(ko_tag), "expected Korean for {ko_tag}");
        }
        for en_tag in [
            "",
            "en",
            "en-US",
            "en_GB.UTF-8",
            "ja-JP",
            "zh-CN",
            "de-DE",
            "fr-FR",
            "es-ES",
            "C",
            "POSIX",
        ] {
            assert!(!is_korean_locale_tag(en_tag), "expected English for {en_tag}");
        }
    }

    #[test]
    fn language_pref_roundtrips_and_overrides_auto() {
        assert_eq!(LanguagePref::decode("auto"), LanguagePref::Auto);
        assert_eq!(LanguagePref::decode("ko"), LanguagePref::Korean);
        assert_eq!(LanguagePref::decode("EN"), LanguagePref::English);
        assert_eq!(LanguagePref::decode("unknown"), LanguagePref::Auto);
        for pref in LanguagePref::ALL {
            assert_eq!(LanguagePref::decode(pref.encode()), pref);
        }

        let prev_sys = system_is_korean();
        let prev_pref = language_pref();

        set_system_korean(false);
        set_language_pref(LanguagePref::Auto);
        assert_eq!(current_lang(), Lang::En);
        assert_eq!(tr("안녕", "Hello"), "Hello");

        set_language_pref(LanguagePref::Korean);
        assert_eq!(current_lang(), Lang::Ko);
        assert_eq!(tr("안녕", "Hello"), "안녕");

        set_system_korean(true);
        set_language_pref(LanguagePref::English);
        assert_eq!(current_lang(), Lang::En);

        set_language_pref(LanguagePref::Auto);
        assert_eq!(current_lang(), Lang::Ko);

        set_system_korean(prev_sys);
        set_language_pref(prev_pref);
    }
}
