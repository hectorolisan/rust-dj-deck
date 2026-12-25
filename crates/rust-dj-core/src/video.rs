//! Pictures of a track. The ffmpeg of the system decodes them: it is not part of the app, and without it there is no video.

use crate::Result;
use crate::deck::Audio;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::Duration;

pub const EXTENSIONS: [&str; 5] = ["mp4", "mkv", "mov", "webm", "avi"];
/// Pixels of a picture. Any other shape gets black bars.
pub const SIZE: [usize; 2] = [1280, 720];
const FPS: f64 = 30.0;
const RATE: u32 = 44_100;

fn ffmpeg() -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a console would flash over the decks.
        command.creation_flags(0x0800_0000);
    }
    command
}

pub fn available() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let mut command = ffmpeg();
        let run = command.arg("-version").stdin(Stdio::null()).stdout(Stdio::null());
        run.stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    })
}

pub fn is_video(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    EXTENSIONS.iter().any(|e| extension.eq_ignore_ascii_case(e))
}

/// Video of a track: itself, or the one next to it with the same name.
pub fn of(track: &Path) -> Option<PathBuf> {
    if is_video(track) {
        return Some(track.to_owned());
    }
    let mut beside = EXTENSIONS.iter().map(|e| track.with_extension(e));
    beside.find(|p| p.is_file())
}

fn spawn(before: &[&str], path: &Path, after: &[&str]) -> std::io::Result<(Child, BufReader<ChildStdout>)> {
    let mut command = ffmpeg();
    command.args(["-v", "error", "-nostdin"]).args(before);
    command.arg("-i").arg(path).args(after).arg("-");
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let out = child.stdout.take().ok_or(std::io::ErrorKind::BrokenPipe)?;
    Ok((child, BufReader::with_capacity(1 << 16, out)))
}

/// Sound of a video, up to `longest` seconds.
pub fn sound(path: &Path, longest: usize) -> Result<Audio> {
    let rate = RATE.to_string();
    let format = ["-vn", "-ac", "2", "-ar", &rate, "-f", "f32le"];
    let (mut child, mut out) = spawn(&[], path, &format).map_err(|_| "ffmpeg is needed to open videos")?;
    let mut audio = Audio::new(RATE, []);
    let mut bytes = [0; 8];
    let most = longest * RATE as usize;
    while audio.frames.len() <= most && out.read_exact(&mut bytes).is_ok() {
        let [a, b, c, d, e, f, g, h] = bytes;
        audio.extend([[f32::from_le_bytes([a, b, c, d]), f32::from_le_bytes([e, f, g, h])]]);
    }
    let _ = child.kill();
    child.wait()?;
    if audio.frames.len() > most {
        return Err("track too long".into());
    }
    if audio.frames.is_empty() {
        return Err("no sound".into());
    }
    audio.frames.shrink_to_fit();
    Ok(audio)
}

/// Reads the pictures of a file in order from a second.
struct Reader {
    path: PathBuf,
    /// Second of the next picture.
    at: f64,
    /// None at the end of the file, or when it could not be opened.
    source: Option<(Child, BufReader<ChildStdout>)>,
}

impl Reader {
    fn open(path: &Path, at: f64) -> Self {
        let [w, h] = SIZE;
        let filter = format!("fps={FPS},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:-1:-1,setsar=1");
        let after = ["-an", "-vf", &filter, "-pix_fmt", "rgb24", "-f", "rawvideo"];
        Self {
            path: path.to_owned(),
            at,
            source: spawn(&["-ss", &format!("{at:.3}")], path, &after).ok(),
        }
    }

    fn read(&mut self) -> Option<Vec<u8>> {
        let mut picture = vec![0; SIZE[0] * SIZE[1] * 3];
        if self.source.as_mut()?.1.read_exact(&mut picture).is_err() {
            self.close();
            return None;
        }
        self.at += 1.0 / FPS;
        Some(picture)
    }

    /// The track went where reading on takes longer than starting there.
    fn lost(&self, want: f64) -> bool {
        want < self.at - 0.5 || (self.source.is_some() && want > self.at + 2.0)
    }

    fn close(&mut self) {
        if let Some((mut child, _)) = self.source.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Default)]
struct Shared {
    want: Mutex<Option<(PathBuf, f64)>>,
    picture: Mutex<Option<Vec<u8>>>,
    closed: AtomicBool,
}

/// Without a new position there is nothing to do.
const REST: Duration = Duration::from_secs(1);

fn run(shared: &Shared, wake: impl Fn()) {
    let mut reader: Option<Reader> = None;
    while !shared.closed.load(Relaxed) {
        let want = shared.want.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let Some((path, at)) = want else {
            reader = None;
            std::thread::park_timeout(REST);
            continue;
        };
        // shortcut: a jump starts ffmpeg again and holds the last picture meanwhile, keep the pictures of short loops if it shows.
        if reader.as_ref().is_none_or(|r| r.path != path || r.lost(at)) {
            reader = Some(Reader::open(&path, at.max(0.0)));
        }
        let next = reader.as_mut().filter(|r| r.source.is_some() && r.at <= at);
        let Some(next) = next else {
            std::thread::park_timeout(REST);
            continue;
        };
        let picture = next.read();
        // The late ones are skipped.
        if picture.is_some() && next.at > at - 1.0 / FPS {
            *shared.picture.lock().unwrap_or_else(PoisonError::into_inner) = picture;
            wake();
        }
    }
}

/// Follows the position of a deck in its own thread.
pub struct Player(Arc<Shared>, Thread);

impl Player {
    /// `wake` is called when there is a new picture.
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let thread = std::thread::spawn(move || run(&theirs, wake));
        Self(shared, thread.thread().clone())
    }

    pub fn follow(&self, video: Option<(&Path, f64)>) {
        let video = video.map(|(path, at)| (path.to_owned(), at));
        let mut want = self.0.want.lock().unwrap_or_else(PoisonError::into_inner);
        if *want != video {
            *want = video;
            self.1.unpark();
        }
    }

    /// RGB pixels, when there is a new picture.
    pub fn picture(&self) -> Option<Vec<u8>> {
        self.0.picture.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.0.closed.store(true, Relaxed);
        self.1.unpark();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn starts_again_only_when_it_is_far() {
        let mut reader = Reader {
            path: PathBuf::new(),
            at: 10.0,
            source: None,
        };
        assert!(reader.lost(9.0) && !reader.lost(9.8));
        // Past the end there is nothing to read.
        assert!(!reader.lost(60.0));
        assert!(reader.read().is_none());
    }

    #[test]
    fn finds_the_video_next_to_a_track() {
        let folder = std::env::temp_dir().join(format!("rust-dj-video-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let song = folder.join("song.mp3");
        assert_eq!(of(&song), None);
        std::fs::write(folder.join("song.mp4"), b"").unwrap();
        assert_eq!(of(&song), Some(folder.join("song.mp4")));
        assert_eq!(of(Path::new("clip.MKV")), Some("clip.MKV".into()));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Only where there is an ffmpeg.
    #[test]
    fn plays_sound_and_pictures() {
        if !available() {
            return;
        }
        let path = std::env::temp_dir().join(format!("rust-dj-{}.mkv", std::process::id()));
        // Red for two seconds and then blue.
        let made = ffmpeg()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=red:s=320x180:r=30:d=2"])
            .args(["-f", "lavfi", "-i", "color=blue:s=320x180:r=30:d=2"])
            .args(["-f", "lavfi", "-i", "sine=440:r=44100:d=4"])
            .args(["-filter_complex", "[0][1]concat[v]", "-map", "[v]", "-map", "2"])
            .args(["-c:v", "ffv1", "-c:a", "pcm_s16le"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        let audio = sound(&path, 60).unwrap();
        assert!((audio.frames.len() as f64 / f64::from(RATE) - 4.0).abs() < 0.1);
        assert!(sound(&path, 1).is_err());
        let player = Player::new(|| ());
        for (at, channel) in [(0.5, 0), (3.0, 2), (1.0, 0)] {
            player.follow(Some((&path, at)));
            let start = Instant::now();
            loop {
                if let Some(picture) = player.picture()
                    && picture[channel] > 200
                {
                    break;
                }
                assert!(start.elapsed().as_secs() < 20, "no picture at {at}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        player.follow(None);
        drop(player);
        std::thread::sleep(Duration::from_millis(300));
        std::fs::remove_file(&path).unwrap();
    }
}
