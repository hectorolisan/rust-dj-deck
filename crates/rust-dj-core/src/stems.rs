//! Splits a track into drums, bass, melody and vocals with Demucs.

use crate::Result;
use crate::deck::{Audio, STEMS, Stems};
use crate::decode;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::thread::available_parallelism;

/// HT-Demucs, MIT, pinned: the hash fails if the file changes.
const MODEL_URL: &str = "https://huggingface.co/StemSplitio/htdemucs-onnx/resolve/d54ed9eb60e258ea82131c6ee14578628816456a/htdemucs_fp16weights.onnx";
const MODEL_SHA256: &str = "d05c269d0178d2a72ad484b10b11dd370193fc923201c3b27a99f848745db70a";
pub const MODEL_BYTES: u64 = 165_612_636;

/// What the model takes: fixed when it was exported.
const RATE: u32 = 44_100;
const CHUNK: usize = 343_980;
/// Chunks overlap a quarter to hide the seams.
const STEP: usize = CHUNK / 4 * 3;
/// In the order of the model.
const FILES: [&str; STEMS] = ["drums.wav", "bass.wav", "melody.wav", "vocals.wav"];

/// Weight of a sample in its chunk: the middle is the most reliable.
fn weight(i: usize) -> f32 {
    (i + 1).min(CHUNK - i) as f32
}

fn resample(audio: &Audio, i: usize) -> [f32; 2] {
    if audio.rate == RATE {
        return audio.frame(i).unwrap_or_default();
    }
    let at = i as f64 * f64::from(audio.rate) / f64::from(RATE);
    let (n, part) = (at as usize, at.fract() as f32);
    let a = audio.frame(n).unwrap_or_default();
    let b = audio.frame(n + 1).unwrap_or(a);
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * part)
}

/// Runs `model` over the whole track. It gets left then right, and gives the same for each stem in `out`.
fn separate(
    audio: &Audio,
    mut model: impl FnMut(&[f32], &mut Vec<f32>) -> Result<()>,
    progress: impl Fn(f32),
) -> Result<Stems> {
    let total = (audio.seconds() * f64::from(RATE)).round() as usize;
    let mut stems = Stems {
        rate: RATE,
        parts: std::array::from_fn(|_| Vec::with_capacity(total + STEP)),
    };
    let mut input = vec![0.0; CHUNK * 2];
    let mut output = Vec::new();
    let mut sums = vec![[0.0f32; STEMS * 2]; CHUNK];
    let mut weights = vec![0.0f32; CHUNK];
    let mut start = 0;
    while start < total {
        let (left, right) = input.split_at_mut(CHUNK);
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            [*l, *r] = resample(audio, start + i);
        }
        output.clear();
        model(&input, &mut output)?;
        if output.len() != CHUNK * STEMS * 2 {
            return Err("unexpected answer from the model".into());
        }
        for (i, (sum, total)) in sums.iter_mut().zip(&mut weights).enumerate() {
            let w = weight(i);
            *total += w;
            for (channel, s) in sum.iter_mut().enumerate() {
                *s += output[channel * CHUNK + i] * w;
            }
        }
        // Nothing else will add to these.
        let ready = if start + STEP >= total { total - start } else { STEP };
        for (sum, w) in sums.iter().zip(&weights).take(ready) {
            for (stem, part) in stems.parts.iter_mut().enumerate() {
                part.push([0, 1].map(|c| (sum[stem * 2 + c] / w * 32_767.0) as i16));
            }
        }
        sums.copy_within(STEP.., 0);
        sums[CHUNK - STEP..].fill(Default::default());
        weights.copy_within(STEP.., 0);
        weights[CHUNK - STEP..].fill(0.0);
        start += STEP;
        progress((start as f32 / total as f32).min(1.0));
    }
    Ok(stems)
}

/// The model file, downloaded the first time.
fn model(dir: &Path, progress: impl Fn(f32)) -> Result<PathBuf> {
    let path = dir.join("htdemucs.onnx");
    if path.exists() {
        return Ok(path);
    }
    fs::create_dir_all(dir)?;
    let part = dir.join("htdemucs.part");
    let mut response = ureq::get(MODEL_URL).call()?;
    let mut body = response.body_mut().as_reader();
    let mut file = fs::File::create(&part)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    let mut done = 0;
    loop {
        let n = body.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        done += n as u64;
        progress(done as f32 / MODEL_BYTES as f32);
    }
    file.sync_all()?;
    drop(file);
    let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if hash != MODEL_SHA256 {
        fs::remove_file(&part)?;
        return Err("the stem model was not downloaded well, try again".into());
    }
    fs::rename(part, &path)?;
    Ok(path)
}

// shortcut: processor only, DirectML runs out of memory with this model on 8 GB. Try a GPU when a smaller one exists.
fn session(environment: &Environment, model: &Path) -> ort::Result<Session> {
    // Half of the processor stays free for the sound.
    let threads = available_parallelism().map_or(1, |n| n.get() / 2).max(1);
    Session::builder(environment)?
        .with_intra_threads(threads)?
        .commit_from_file(model)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    Waiting,
    Downloading(f32),
    Separating(f32),
}

/// Keeps the model in memory between tracks.
pub struct Separator {
    dir: PathBuf,
    environment: Environment,
    session: Option<Session>,
}

impl Separator {
    /// Only one can exist: the runtime allows a single environment.
    pub fn new(dir: &Path) -> Result<Self> {
        Ok(Self {
            dir: dir.to_owned(),
            environment: ort::init().with_telemetry(false).build()?,
            session: None,
        })
    }

    pub fn run(&mut self, audio: &Audio, progress: impl Fn(Progress)) -> Result<Stems> {
        if self.session.is_none() {
            let model = model(&self.dir, |p| progress(Progress::Downloading(p)))?;
            progress(Progress::Separating(0.0));
            self.session = Some(session(&self.environment, &model)?);
        }
        let session = self.session.as_mut().unwrap();
        let run = |input: &[f32], out: &mut Vec<f32>| {
            let outputs = session.run(ort::inputs![TensorRef::from_array_view(([1, 2, CHUNK], input))?])?;
            out.extend_from_slice(outputs[0].try_extract_tensor::<f32>()?.1);
            Ok(())
        };
        separate(audio, run, |p| progress(Progress::Separating(p)))
    }

    /// Gives back the memory of the model.
    pub fn rest(&mut self) {
        self.session = None;
    }
}

/// Stems already separated, one folder for each track.
// shortcut: 16 bit WAV takes 40 MB a minute, move to a compressed format when the disk use hurts.
pub struct Cache(pub PathBuf);

impl Cache {
    /// By path: ids of the library are used again after a track is removed.
    fn dir(&self, track: &Path) -> PathBuf {
        let hash = Sha256::digest(track.to_string_lossy().as_bytes());
        let name: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
        self.0.join(name)
    }

    pub fn contains(&self, track: &Path) -> bool {
        self.dir(track).exists()
    }

    pub fn save(&self, track: &Path, stems: &Stems) -> Result<()> {
        let dir = self.dir(track);
        let part = dir.with_extension("part");
        fs::create_dir_all(&part)?;
        for (name, frames) in FILES.iter().zip(&stems.parts) {
            decode::write_wav(&part.join(name), stems.rate, frames)?;
        }
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        Ok(fs::rename(part, dir)?)
    }

    /// `None` if they were never made, or are of an older version of the file.
    pub fn read(&self, track: &Path, seconds: f64) -> Result<Option<Stems>> {
        let dir = self.dir(track);
        if !dir.exists() {
            return Ok(None);
        }
        let mut stems = Stems {
            rate: RATE,
            parts: Default::default(),
        };
        for (name, part) in FILES.iter().zip(&mut stems.parts) {
            let audio = decode::decode(&dir.join(name))?;
            if (audio.seconds() - seconds).abs() > 0.1 {
                return Ok(None);
            }
            *part = audio.frames;
        }
        Ok(Some(stems))
    }

    /// The file is in another place now.
    pub fn relocate(&self, from: &Path, to: &Path) -> Result<()> {
        let (from, to) = (self.dir(from), self.dir(to));
        if from.exists() && !to.exists() {
            fs::rename(from, to)?;
        }
        Ok(())
    }

    pub fn remove(&self, track: &Path) -> Result<()> {
        let dir = self.dir(track);
        if dir.exists() {
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn tone(rate: u32, seconds: f64) -> Audio {
        let frames = (0..(f64::from(rate) * seconds) as usize).map(|i| {
            let v = (i as f64 / f64::from(rate) * 200.0 * std::f64::consts::TAU).sin() as f32;
            [v * 0.8, v * 0.4]
        });
        Audio::new(rate, frames)
    }

    /// Gives stem n the input times (n + 1) / 10.
    fn fake(input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        for n in 1..=STEMS {
            out.extend(input.iter().map(|v| v * n as f32 / 10.0));
        }
        Ok(())
    }

    #[test]
    fn chunks_join_without_seams() {
        for (rate, seconds) in [(44_100, 20.0), (48_000, 9.0), (44_100, 0.5)] {
            let audio = tone(rate, seconds);
            let last = Cell::new(0.0);
            let stems = separate(&audio, fake, |p| last.set(p)).unwrap();
            assert_eq!(last.get(), 1.0);
            for (n, part) in stems.parts.iter().enumerate() {
                assert_eq!(part.len(), (f64::from(RATE) * seconds) as usize);
                for (i, frame) in part.iter().enumerate() {
                    let wanted = resample(&audio, i).map(|v| v * (n + 1) as f32 / 10.0 * 32_767.0);
                    for c in 0..2 {
                        assert!((f32::from(frame[c]) - wanted[c]).abs() < 3.0, "{rate} {n} {i}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_wrong_model_is_an_error() {
        let answer = |_: &[f32], out: &mut Vec<f32>| {
            out.push(1.0);
            Ok(())
        };
        assert!(separate(&tone(44_100, 1.0), answer, |_| {}).is_err());
    }

    #[test]
    fn cache_round_trip() {
        let cache = Cache(std::env::temp_dir().join(format!("rust-dj-stems-{}", std::process::id())));
        let track = Path::new("song.mp3");
        let audio = tone(44_100, 1.0);
        assert!(cache.read(track, 1.0).unwrap().is_none());
        let stems = separate(&audio, fake, |_| {}).unwrap();
        cache.save(track, &stems).unwrap();
        cache.save(track, &stems).unwrap();
        let read = cache.read(track, 1.0).unwrap().unwrap();
        assert!(cache.contains(track));
        assert_eq!(read.parts, stems.parts);
        // The file was replaced by a longer one.
        assert!(cache.read(track, 5.0).unwrap().is_none());
        cache.remove(track).unwrap();
        assert!(!cache.contains(track));
        fs::remove_dir_all(&cache.0).unwrap();
    }
}
