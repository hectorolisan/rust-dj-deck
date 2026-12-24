use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Es,
    En,
}

/// Choices of the language setting: empty follows the OS.
pub fn choices() -> [(&'static str, &'static str); 3] {
    [("", t("Sistema", "System")), ("es", "Español"), ("en", "English")]
}

static LANG: AtomicU8 = AtomicU8::new(0);

/// Spanish for `es-*` or an unknown locale, English for anything else.
pub fn from_locale(tag: Option<&str>) -> Lang {
    match tag {
        Some(t) if !t.to_ascii_lowercase().starts_with("es") => Lang::En,
        _ => Lang::Es,
    }
}

pub fn resolve(choice: &str) -> Lang {
    match choice {
        "es" => Lang::Es,
        "en" => Lang::En,
        _ => from_locale(sys_locale::get_locale().as_deref()),
    }
}

pub fn set(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::En as u8 {
        Lang::En
    } else {
        Lang::Es
    }
}

/// Picks the string for the current language.
pub fn t(es: &'static str, en: &'static str) -> &'static str {
    match lang() {
        Lang::Es => es,
        Lang::En => en,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_language_from_locale() {
        assert_eq!(from_locale(Some("es-ES")), Lang::Es);
        assert_eq!(from_locale(Some("ES")), Lang::Es);
        assert_eq!(from_locale(Some("en-US")), Lang::En);
        assert_eq!(from_locale(Some("de-DE")), Lang::En);
        assert_eq!(from_locale(None), Lang::Es);
        assert_eq!(resolve("en"), Lang::En);
        assert_eq!(resolve("es"), Lang::Es);
    }
}
