//! Saves the mix to WAV files. The callback leaves the frames in a queue and a thread takes them to the disk.

use crate::Result;
use crate::dsp::Frame;
use crate::engine::{Command, Remote};
use rtrb::{Consumer, RingBuffer};
use std::fs::{self, File};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const HEADER: u32 = 44;
const FRAME_BYTES: u32 = 6;
/// A WAV cannot pass 4 GB, some four hours: the set goes on in another file.
const MAX_FRAMES: u32 = (u32::MAX - HEADER) / FRAME_BYTES;
/// What the disk may take to answer without losing sound.
const QUEUE_SECONDS: usize = 8;
const WRITE_EVERY: Duration = Duration::from_millis(50);

/// 24 bits, stereo.
struct Wav {
    file: BufWriter<File>,
    rate: u32,
    frames: u32,
}

impl Wav {
    fn create(path: &Path, rate: u32) -> std::io::Result<Self> {
        let mut wav = Self {
            file: BufWriter::new(File::create_new(path)?),
            rate,
            frames: 0,
        };
        wav.header()?;
        Ok(wav)
    }

    /// Written again as the file grows, so it can be played even if the app never closes it.
    fn header(&mut self) -> std::io::Result<()> {
        let data = self.frames * FRAME_BYTES;
        let mut h = Vec::with_capacity(HEADER as usize);
        h.extend(b"RIFF");
        h.extend((data + HEADER - 8).to_le_bytes());
        h.extend(b"WAVEfmt ");
        h.extend(16u32.to_le_bytes());
        h.extend(1u16.to_le_bytes());
        h.extend(2u16.to_le_bytes());
        h.extend(self.rate.to_le_bytes());
        h.extend((self.rate * FRAME_BYTES).to_le_bytes());
        h.extend((FRAME_BYTES as u16).to_le_bytes());
        h.extend(24u16.to_le_bytes());
        h.extend(b"data");
        h.extend(data.to_le_bytes());
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&h)?;
        self.file.seek(SeekFrom::End(0))?;
        self.file.flush()
    }

    fn push(&mut self, frame: Frame) -> std::io::Result<()> {
        for x in frame {
            let x = (x.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
            self.file.write_all(&x.to_le_bytes()[..3])?;
        }
        self.frames += 1;
        Ok(())
    }
}

/// The path of a set, with a number if there is one already.
fn free(folder: &Path, name: &str) -> PathBuf {
    let mut path = folder.join(format!("{name}.wav"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{name} ({n}).wav"));
        n += 1;
    }
    path
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    frames: AtomicU64,
    error: Mutex<Option<String>>,
}

fn write(mut queue: Consumer<Frame>, mut wav: Wav, next: impl Fn() -> PathBuf, max: u32, s: &Shared) -> Result<()> {
    let mut saved = 0;
    loop {
        // Read before the queue is emptied, so what came until now is not lost.
        let last = s.stop.load(Relaxed) || queue.is_abandoned();
        while let Ok(frame) = queue.pop() {
            if wav.frames == max {
                wav.header()?;
                wav = Wav::create(&next(), wav.rate)?;
                saved = 0;
            }
            wav.push(frame)?;
            s.frames.fetch_add(1, Relaxed);
        }
        if last || wav.frames - saved > wav.rate {
            wav.header()?;
            saved = wav.frames;
        }
        if last {
            return Ok(());
        }
        thread::sleep(WRITE_EVERY);
    }
}

/// A set being recorded, until it is dropped.
pub struct Recorder {
    remote: Arc<Remote>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    pub path: PathBuf,
}

impl Recorder {
    pub fn start(remote: Arc<Remote>, folder: &Path, name: &str) -> Result<Self> {
        Self::with_limit(remote, folder, name, MAX_FRAMES)
    }

    fn with_limit(remote: Arc<Remote>, folder: &Path, name: &str, max: u32) -> Result<Self> {
        fs::create_dir_all(folder)?;
        let path = free(folder, name);
        let wav = Wav::create(&path, remote.rate)?;
        let (tx, rx) = RingBuffer::new(QUEUE_SECONDS * remote.rate as usize);
        let shared = Arc::new(Shared::default());
        let (s, folder, name) = (shared.clone(), folder.to_owned(), name.to_owned());
        let thread = thread::spawn(move || {
            if let Err(e) = write(rx, wav, || free(&folder, &name), max, &s) {
                *s.error.lock().unwrap() = Some(e.to_string());
            }
        });
        remote.state.record_gap.set(false);
        remote.send(Command::Record(Some(tx)));
        Ok(Self {
            remote,
            shared,
            thread: Some(thread),
            path,
        })
    }

    pub fn seconds(&self) -> u64 {
        self.shared.frames.load(Relaxed) / u64::from(self.remote.rate)
    }

    /// Why it stopped by itself, like a full disk.
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.remote.send(Command::Record(None));
        self.shared.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deck::Audio;
    use crate::decode::decode;
    use crate::engine::Engine;

    const RATE: u32 = 44_100;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("rust-dj-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    /// Two seconds of a sample through the engine.
    fn play(engine: &mut Engine, remote: &Remote) {
        let sound = Audio {
            rate: RATE,
            frames: (0..2 * RATE).map(|i| [(i as f32 * 0.05).sin() * 0.5, 0.25]).collect(),
        };
        remote.send(Command::LoadSample(0, Some(Arc::new(sound))));
        remote.send(Command::PlaySample(0));
        let mut out = vec![0.0; 441 * 2];
        for _ in 0..200 {
            engine.process(&mut out, 2);
        }
    }

    #[test]
    fn set_is_saved_as_it_sounds() {
        let (mut engine, remote) = Engine::new(RATE);
        let folder = folder("record");
        let recorder = Recorder::start(remote.clone(), &folder, "Set").unwrap();
        play(&mut engine, &remote);
        let path = recorder.path.clone();
        drop(recorder);
        let audio = decode(&path).unwrap();
        assert_eq!((audio.rate, audio.frames.len()), (RATE, 2 * RATE as usize));
        for i in [100, 30_000, 80_000] {
            let [l, r] = audio.frames[i];
            assert!((l - (i as f32 * 0.05).sin() * 0.5).abs() < 1e-3 && (r - 0.25).abs() < 1e-3);
        }
        // The next one does not write over it.
        let second = Recorder::start(remote, &folder, "Set").unwrap();
        assert_eq!(second.path, folder.join("Set (2).wav"));
        drop(second);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn long_set_goes_on_in_another_file() {
        let (mut engine, remote) = Engine::new(RATE);
        let folder = folder("record-long");
        let recorder = Recorder::with_limit(remote.clone(), &folder, "Set", RATE).unwrap();
        play(&mut engine, &remote);
        drop(recorder);
        for name in ["Set.wav", "Set (2).wav"] {
            assert_eq!(decode(&folder.join(name)).unwrap().frames.len(), RATE as usize);
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
