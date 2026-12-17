use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLanguage {
    #[default]
    Auto,
    Ru,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Ru,
    En,
}

static ACTIVE_LANG: AtomicU8 = AtomicU8::new(0); // 0 = Ru, 1 = En

#[cfg(windows)]
pub fn detect_system_lang() -> Lang {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;

    // Primary language IDs for Russian & CIS locales default to Russian; all others default to English.
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03FF;
    match primary {
        0x19 | 0x22 | 0x23 | 0x3F => Lang::Ru,
        _ => Lang::En,
    }
}

#[cfg(not(windows))]
pub fn detect_system_lang() -> Lang {
    if let Ok(val) = std::env::var("LANG") {
        let lower = val.to_ascii_lowercase();
        if lower.starts_with("ru") || lower.starts_with("uk") || lower.starts_with("be") || lower.starts_with("kk") {
            return Lang::Ru;
        }
        if lower.starts_with("en") {
            return Lang::En;
        }
    }
    Lang::Ru
}

pub fn resolve_lang(pref: AppLanguage) -> Lang {
    match pref {
        AppLanguage::Auto => detect_system_lang(),
        AppLanguage::Ru => Lang::Ru,
        AppLanguage::En => Lang::En,
    }
}

pub fn apply_language_pref(pref: AppLanguage) -> Lang {
    let lang = resolve_lang(pref);
    ACTIVE_LANG.store(if lang == Lang::En { 1 } else { 0 }, Ordering::Relaxed);
    lang
}

pub fn current_lang() -> Lang {
    if ACTIVE_LANG.load(Ordering::Relaxed) == 1 {
        Lang::En
    } else {
        Lang::Ru
    }
}

#[inline]
pub fn tr(lang: Lang, ru: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Ru => ru,
        Lang::En => en,
    }
}

#[inline]
pub fn t(ru: &'static str, en: &'static str) -> &'static str {
    tr(current_lang(), ru, en)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_lang_respects_explicit_choices() {
        assert_eq!(resolve_lang(AppLanguage::Ru), Lang::Ru);
        assert_eq!(resolve_lang(AppLanguage::En), Lang::En);
        assert_eq!(tr(Lang::Ru, "Привет", "Hello"), "Привет");
        assert_eq!(tr(Lang::En, "Привет", "Hello"), "Hello");
    }
}
