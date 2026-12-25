//! Headless DJ engine. It knows nothing about the interface.

pub mod analysis;
pub mod controller;
pub mod deck;
pub mod decode;
mod dsp;
pub mod engine;
pub mod import;
pub mod jobs;
pub mod library;
pub mod output;
pub mod recorder;
pub mod sounds;
pub mod stems;
mod stretch;
pub mod video;

pub use dsp::{ECHO_BEATS, FX_AMOUNT, FX_NAMES};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// Turns a panic into an error: a broken file must not stop the music.
fn guard<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<&str>().map(|s| (*s).to_owned());
        let text = text.or_else(|| panic.downcast_ref::<String>().cloned());
        Err(format!("internal error: {}", text.unwrap_or_default()).into())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn panics_become_errors() {
        assert_eq!(super::guard(|| Ok(3)).unwrap(), 3);
        let failed = super::guard::<()>(|| panic!("bad {}", "file"));
        assert_eq!(failed.unwrap_err().to_string(), "internal error: bad file");
    }
}
