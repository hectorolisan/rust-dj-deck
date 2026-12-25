//! Reads whole files into memory, so nothing touches the disk while a track plays.

use crate::deck::Audio;
use crate::{Result, guard, video};
use std::fs::File;
use std::path::Path;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataRevision, RawValue, StandardTag, StandardVisualKey, Tag};

const EXTENSIONS: [&str; 8] = ["mp3", "wav", "flac", "ogg", "m4a", "aac", "aif", "aiff"];

/// Files that can be opened. The videos need ffmpeg.
pub fn extensions() -> Vec<&'static str> {
    let videos = if video::available() {
        &video::EXTENSIONS[..]
    } else {
        &[]
    };
    [&EXTENSIONS[..], videos].concat()
}

/// Longest track, so a broken or huge file cannot fill the memory.
const MAX_SECONDS: usize = 3 * 3600;

fn open(path: &Path) -> Result<Box<dyn FormatReader>> {
    let source = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    Ok(symphonia::default::get_probe().probe(&hint, source, Default::default(), Default::default())?)
}

pub fn decode(path: &Path) -> Result<Audio> {
    guard(|| decode_file(path))
}

fn decode_file(path: &Path) -> Result<Audio> {
    if video::is_video(path) {
        return video::sound(path, MAX_SECONDS);
    }
    let mut format = open(path)?;
    let track = format.default_track(TrackType::Audio).ok_or("no audio track")?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("unknown codec")?;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(params, &Default::default())?;
    let mut audio = Audio::new(0, []);
    audio
        .frames
        .reserve_exact(track.num_frames.unwrap_or(0).min(20 * 60 * 48_000) as usize);
    let mut samples: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // A file cut short still plays up to there.
            Err(Error::IoError(_)) if !audio.frames.is_empty() => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id != id {
            continue;
        }
        let buffer = match decoder.decode(&packet) {
            Ok(buffer) => buffer,
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let channels = buffer.spec().channels().count();
        if channels == 0 {
            continue;
        }
        audio.rate = buffer.spec().rate();
        buffer.copy_to_vec_interleaved(&mut samples);
        let frames = samples.chunks_exact(channels);
        // Mono goes to both sides, surround keeps the front pair.
        audio.extend(frames.map(|f| [f[0], f[1.min(channels - 1)]]));
        if audio.frames.len() > MAX_SECONDS * audio.rate as usize {
            return Err("track too long".into());
        }
    }
    if audio.frames.is_empty() || audio.rate == 0 {
        return Err("no sound".into());
    }
    audio.frames.shrink_to_fit();
    Ok(audio)
}

#[derive(Debug, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub genre: String,
    pub year: Option<u16>,
    /// Stars, up to 5. 0 when it has none.
    pub rating: u8,
}

fn collect(revision: &MetadataRevision, tags: &mut Tags) {
    let per_track = revision.per_track.iter().flat_map(|t| &t.metadata.tags);
    for tag in revision.media.tags.iter().chain(per_track) {
        if tags.rating == 0 {
            tags.rating = stars(tag);
        }
        match &tag.std {
            Some(StandardTag::TrackTitle(v)) if tags.title.is_empty() => tags.title = v.trim().to_owned(),
            Some(StandardTag::Artist(v)) if tags.artist.is_empty() => tags.artist = v.trim().to_owned(),
            Some(StandardTag::Genre(v)) if tags.genre.is_empty() => tags.genre = v.trim().to_owned(),
            Some(StandardTag::RecordingYear(y) | StandardTag::ReleaseYear(y)) if tags.year.is_none() => {
                tags.year = Some(*y);
            }
            Some(StandardTag::RecordingDate(v) | StandardTag::ReleaseDate(v)) if tags.year.is_none() => {
                tags.year = v.get(..4).and_then(|y| y.parse().ok());
            }
            _ => {}
        }
    }
}

/// Stars of a rating tag.
fn stars(tag: &Tag) -> u8 {
    if let Some(StandardTag::Rating(ppm)) = tag.std {
        return (f64::from(ppm) / 200_000.0).round().min(5.0) as u8;
    }
    // The one of the MP3 files goes from 0 to 255, and each program has its own steps: these are the ones of Windows.
    match tag.raw.value {
        RawValue::UnsignedInt(n @ 1..) if tag.raw.key == "POPM" => {
            [32, 96, 160, 224].iter().filter(|step| n >= **step).count() as u8 + 1
        }
        _ => 0,
    }
}

/// Picture inside of a file, as a JPEG or a PNG: the front cover or, without it, the first one.
pub fn cover(path: &Path) -> Result<Option<Vec<u8>>> {
    if video::is_video(path) {
        return Ok(None);
    }
    guard(|| {
        let mut format = open(path)?;
        let mut metadata = format.metadata();
        let Some(revision) = metadata.skip_to_latest() else {
            return Ok(None);
        };
        let all = &revision.media.visuals;
        let front = all.iter().find(|v| v.usage == Some(StandardVisualKey::FrontCover));
        Ok(front.or(all.first()).map(|v| v.data.to_vec()))
    })
}

/// What the file says of itself. The file name stands in for a missing title.
pub fn tags(path: &Path) -> Result<Tags> {
    guard(|| read_tags(path))
}

fn read_tags(path: &Path) -> Result<Tags> {
    let mut tags = Tags::default();
    if !video::is_video(path)
        && let Some(revision) = open(path)?.metadata().skip_to_latest()
    {
        collect(revision, &mut tags);
    }
    if tags.title.is_empty() {
        tags.title = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    }
    Ok(tags)
}

/// Writes 16 bit stereo WAV.
pub fn write_wav(path: &Path, rate: u32, frames: &[[i16; 2]]) -> std::io::Result<()> {
    let size = u32::try_from(frames.len() * 4).map_err(std::io::Error::other)?;
    let mut bytes = Vec::with_capacity(44 + size as usize);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    // PCM, stereo.
    bytes.extend([1, 0, 2, 0]);
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 4).to_le_bytes());
    bytes.extend([4, 0, 16, 0]);
    bytes.extend(b"data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(frames.iter().flatten().flat_map(|v| v.to_le_bytes()));
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trip() {
        let path = std::env::temp_dir().join(format!("rust-dj-{}.wav", std::process::id()));
        let frames: Vec<[i16; 2]> = (0..5000).map(|i| [i * 3, -i]).collect();
        write_wav(&path, 48_000, &frames).unwrap();
        let audio = decode(&path).unwrap();
        let tags = tags(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((audio.rate, audio.frames.len()), (48_000, 5000));
        assert_eq!(audio.frames, frames);
        assert_eq!(tags.title, path.file_stem().unwrap().to_str().unwrap());
    }

    #[test]
    fn reads_aiff() {
        // 16 bits, stereo, 44100 Hz as an 80 bit float.
        let frames: Vec<[i16; 2]> = (0..500).map(|i| [i * 3, -i]).collect();
        let sound: Vec<u8> = frames.iter().flatten().flat_map(|v| v.to_be_bytes()).collect();
        let mut file = b"FORM".to_vec();
        file.extend((46 + sound.len() as u32).to_be_bytes());
        file.extend(b"AIFFCOMM\0\0\0\x12\0\x02");
        file.extend(500u32.to_be_bytes());
        file.extend(b"\0\x10\x40\x0e\xac\x44\0\0\0\0\0\0SSND");
        file.extend((8 + sound.len() as u32).to_be_bytes());
        file.extend([0; 8]);
        file.extend(sound);
        let path = std::env::temp_dir().join(format!("rust-dj-{}.aiff", std::process::id()));
        std::fs::write(&path, file).unwrap();
        let audio = decode(&path);
        std::fs::remove_file(&path).unwrap();
        let audio = audio.unwrap();
        assert_eq!((audio.rate, audio.frames), (44_100, frames));
    }

    #[test]
    fn ratings_become_stars() {
        use symphonia::core::meta::RawTag;
        let raw = |n: u64| Tag::new(RawTag::new("POPM", RawValue::UnsignedInt(n)));
        assert_eq!([0, 1, 64, 128, 196, 255].map(|n| stars(&raw(n))), [0, 1, 2, 3, 4, 5]);
        let other = RawTag::new("TBPM", RawValue::UnsignedInt(128));
        assert_eq!(stars(&Tag::new(other)), 0);
        let ppm = Tag::new_std(RawTag::new("RATING", "60"), StandardTag::Rating(600_000));
        assert_eq!(stars(&ppm), 3);
    }

    #[test]
    fn rejects_what_is_not_sound() {
        let path = std::env::temp_dir().join(format!("rust-dj-{}.mp3", std::process::id()));
        std::fs::write(&path, b"not a song").unwrap();
        let result = decode(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(result.is_err());
        assert!(decode(Path::new("missing.flac")).is_err());
    }
}
