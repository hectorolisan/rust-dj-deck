//! Headless DJ engine. It knows nothing about the interface.

pub mod analysis;
pub mod controller;
pub mod deck;
pub mod decode;
mod dsp;
pub mod engine;
pub mod jobs;
pub mod library;
pub mod output;
pub mod recorder;
pub mod sounds;
pub mod stems;
mod stretch;
pub mod video;

pub use dsp::FX_NAMES;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
