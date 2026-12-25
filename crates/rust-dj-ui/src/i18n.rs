//! Texts in the chosen language. What is printed on the board stays as it is.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static SPANISH: AtomicBool = AtomicBool::new(false);

/// Code and name of each language.
pub fn languages() -> [(&'static str, &'static str); 2] {
    [("en", t("English", "Inglés")), ("es", t("Spanish", "Español"))]
}

/// English for anything unknown.
pub fn set(code: &str) {
    SPANISH.store(code == "es", Relaxed);
}

pub fn language() -> &'static str {
    t("en", "es")
}

pub fn t(english: &'static str, spanish: &'static str) -> &'static str {
    if SPANISH.load(Relaxed) { spanish } else { english }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_changes_the_texts() {
        for (code, text) in [("es", "Tono"), ("en", "Key"), ("es", "Tono"), ("", "Key")] {
            set(code);
            assert_eq!(t("Key", "Tono"), text);
        }
        assert_eq!(languages().map(|l| l.1), ["English", "Spanish"]);
        assert_eq!(language(), "en");
    }
}
