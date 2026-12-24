//! Sound card. The engine survives a change of device, with its decks loaded.

use crate::Result;
use crate::engine::{Engine, Remote};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, I24, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Sound cards with the master on channels 1-2 and headphones on 3-4, preferred over the default one.
const CONTROLLERS: [&str; 1] = ["DJControl Inpulse 200"];

/// Frames asked to the engine at a time.
const BLOCK: usize = 1024;

pub struct Output {
    engine: Arc<Mutex<Engine>>,
    pub remote: Arc<Remote>,
    rate: u32,
    stream: Option<Stream>,
    lost: Arc<AtomicBool>,
    pub name: String,
    pub channels: usize,
}

fn name(device: &Device) -> String {
    device.description().map(|d| d.name().to_owned()).unwrap_or_default()
}

/// Names of the outputs.
pub fn devices() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .map(|all| all.map(|d| name(&d)).collect())
        .unwrap_or_default()
}

/// The device with this name, else a known controller, else the default one.
fn choose(names: &[String], wanted: &str) -> Option<usize> {
    let find = |f: &dyn Fn(&str) -> bool| names.iter().position(|n| f(n));
    find(&|n| !wanted.is_empty() && n == wanted).or_else(|| find(&|n| CONTROLLERS.iter().any(|c| n.contains(c))))
}

fn pick(wanted: &str) -> Result<Device> {
    let host = cpal::default_host();
    let mut all: Vec<Device> = host.output_devices()?.collect();
    let names: Vec<String> = all.iter().map(name).collect();
    match choose(&names, wanted) {
        Some(i) => Ok(all.swap_remove(i)),
        None => host.default_output_device().ok_or_else(|| "no audio output".into()),
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    engine: Arc<Mutex<Engine>>,
    lost: Arc<AtomicBool>,
) -> Result<Stream> {
    let channels = usize::from(config.channels);
    let mut block = vec![0.0f32; BLOCK * channels];
    let stream = device.build_output_stream(
        config,
        move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            // Never contended: only one stream lives at a time.
            let Ok(mut engine) = engine.try_lock() else {
                out.fill(T::EQUILIBRIUM);
                return;
            };
            for out in out.chunks_mut(BLOCK * channels) {
                let block = &mut block[..out.len()];
                engine.process(block, channels);
                for (o, x) in out.iter_mut().zip(block) {
                    *o = T::from_sample(*x);
                }
            }
        },
        move |e| {
            if !matches!(
                e.kind(),
                ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
            ) {
                lost.store(true, Relaxed);
            }
        },
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

impl Output {
    /// Without a working device it stays silent until `switch` finds one.
    pub fn open(wanted: &str) -> Self {
        let rate = pick(wanted)
            .and_then(|d| Ok(d.default_output_config()?.sample_rate()))
            .unwrap_or(44_100);
        let (engine, remote) = Engine::new(rate);
        let mut output = Self {
            engine: Arc::new(Mutex::new(engine)),
            remote,
            rate,
            stream: None,
            lost: Default::default(),
            name: String::new(),
            channels: 0,
        };
        // `lost` tells the failure.
        let _ = output.switch(wanted);
        output
    }

    /// Moves the sound to another device.
    pub fn switch(&mut self, wanted: &str) -> Result<()> {
        self.stream = None;
        self.lost = Default::default();
        self.name.clear();
        let device = pick(wanted)?;
        let default = device.default_output_config()?;
        let mut config: StreamConfig = default.config();
        config.sample_rate = self.rate;
        let (engine, lost) = (self.engine.clone(), self.lost.clone());
        let stream = match default.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, engine, lost),
            SampleFormat::I16 => build::<i16>(&device, config, engine, lost),
            SampleFormat::I24 => build::<I24>(&device, config, engine, lost),
            SampleFormat::I32 => build::<i32>(&device, config, engine, lost),
            other => Err(format!("unsupported sample format {other}").into()),
        }?;
        self.stream = Some(stream);
        self.channels = usize::from(config.channels);
        self.name = name(&device);
        Ok(())
    }

    /// The device was unplugged or failed: `switch` again.
    pub fn lost(&self) -> bool {
        self.stream.is_none() || self.lost.load(Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_the_choice_then_the_controller() {
        let names = ["Realtek", "Speakers (DJControl Inpulse 200 Mk2)"].map(String::from);
        assert_eq!(choose(&names, ""), Some(1));
        assert_eq!(choose(&names, "Realtek"), Some(0));
        assert_eq!(choose(&names, "Unplugged"), Some(1));
        assert_eq!(choose(&names[..1], "Unplugged"), None);
    }
}
