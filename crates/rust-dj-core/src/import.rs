//! Playlists of other programs: M3U files and the collection that rekordbox exports to XML.

use crate::Result;
use crate::deck::{Bounds, HOT_CUES, LOOPS};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

pub const EXTENSIONS: [&str; 3] = ["m3u", "m3u8", "xml"];

/// Hot cues and loops of a track.
#[derive(Debug, Default, PartialEq)]
pub struct Marks {
    /// Slot, seconds and name.
    pub cues: Vec<(usize, f64, String)>,
    pub loops: Vec<Bounds>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Import {
    pub tracks: Vec<(PathBuf, Marks)>,
    /// Name and tracks of each playlist.
    pub lists: Vec<(String, Vec<PathBuf>)>,
}

pub fn is_playlist(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    EXTENSIONS.iter().any(|e| extension.eq_ignore_ascii_case(e))
}

pub fn read(path: &Path) -> Result<Import> {
    let bytes = std::fs::read(path)?;
    // The old ones are in the letters of Windows, close to Latin-1.
    let text = String::from_utf8(bytes).unwrap_or_else(|e| e.as_bytes().iter().map(|b| char::from(*b)).collect());
    let text = text.trim_start_matches('\u{feff}');
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")) {
        return rekordbox(text);
    }
    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    Ok(m3u(text, name, path.parent().unwrap_or(path)))
}

fn m3u(text: &str, name: String, folder: &Path) -> Import {
    let lines = text.lines().map(str::trim);
    let files = lines.filter(|l| !l.is_empty() && !l.starts_with('#'));
    let files: Vec<_> = files.map(|l| tidy(&folder.join(location(l)))).collect();
    Import {
        tracks: files.iter().map(|f| (f.clone(), Marks::default())).collect(),
        lists: vec![(name, files)],
    }
}

/// Path of a file written as a path or as a `file://` address.
fn location(text: &str) -> PathBuf {
    let Some(address) = text.strip_prefix("file://") else {
        // Lists made on Windows, read somewhere else.
        return if cfg!(windows) {
            text.into()
        } else {
            text.replace('\\', "/").into()
        };
    };
    let path = decode(address.strip_prefix("localhost").unwrap_or(address));
    // /C:/Music
    let drive = path.as_bytes().get(2) == Some(&b':');
    path[usize::from(drive)..].into()
}

/// Undoes the `%20` of an address.
fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let hex = tail.get(..2).filter(|_| *first == b'%');
        let code = hex.and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &tail[2..] } else { tail };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Without `..`, and with the separators of the system: the library knows the tracks by their path.
fn tidy(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => _ = clean.pop(),
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    clean
}

fn rekordbox(text: &str) -> Result<Import> {
    let doc = roxmltree::Document::parse(text)?;
    let root = doc.root_element();
    if !root.has_tag_name("DJ_PLAYLISTS") {
        return Err("not a rekordbox collection".into());
    }
    let mut import = Import::default();
    let mut by_id = HashMap::new();
    let collection = root.children().filter(|n| n.has_tag_name("COLLECTION"));
    for track in collection.flat_map(|c| c.children().filter(|n| n.has_tag_name("TRACK"))) {
        let Some(place) = track.attribute("Location") else {
            continue;
        };
        let path = tidy(&location(place));
        by_id.insert(track.attribute("TrackID").unwrap_or_default(), path.clone());
        by_id.insert(place, path.clone());
        let mut marks = Marks::default();
        for mark in track.children().filter(|n| n.has_tag_name("POSITION_MARK")) {
            let number = |name| mark.attribute(name).and_then(|v| v.parse::<f64>().ok());
            let Some(start) = number("Start").filter(|s| s.is_finite() && *s >= 0.0) else {
                continue;
            };
            match (mark.attribute("Type"), number("Num")) {
                // The memory cues are -1: they have no pad.
                (Some("0"), Some(slot)) if (0.0..HOT_CUES as f64).contains(&slot) => {
                    let name = mark.attribute("Name").unwrap_or_default();
                    marks.cues.push((slot as usize, start, name.into()));
                }
                (Some("4"), _) if marks.loops.len() < LOOPS => {
                    let end = number("End").filter(|end| end.is_finite() && *end > start);
                    marks.loops.extend(end.map(|end| (start, end)));
                }
                _ => {}
            }
        }
        import.tracks.push((path, marks));
    }
    let lists = root.children().filter(|n| n.has_tag_name("PLAYLISTS"));
    // The other nodes are folders of playlists.
    for list in lists.flat_map(|l| l.descendants().filter(|n| n.attribute("Type") == Some("1"))) {
        let keys = list.children().filter_map(|n| n.attribute("Key"));
        let files = keys.filter_map(|k| by_id.get(k).cloned()).collect();
        let name = list.attribute("Name").unwrap_or("rekordbox");
        import.lists.push((name.into(), files));
    }
    Ok(import)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_m3u() {
        let text = "#EXTM3U\r\n#EXTINF:12,Ana - Uno\r\nuno.mp3\r\n\r\n../other/dos 2.mp3\r\n";
        let folder = Path::new("/music/lists");
        let import = m3u(text, "Friday".into(), folder);
        let files = [
            PathBuf::from_iter(["/", "music", "lists", "uno.mp3"]),
            PathBuf::from_iter(["/", "music", "other", "dos 2.mp3"]),
        ];
        assert_eq!(import.lists, [("Friday".into(), files.to_vec())]);
        assert_eq!(import.tracks.len(), 2);
    }

    #[test]
    fn reads_addresses() {
        let read = |text| tidy(&location(text));
        assert_eq!(
            read("file://localhost/C:/M%C3%BAsica/a%20b.mp3"),
            PathBuf::from_iter(["C:/", "Música", "a b.mp3"])
        );
        assert_eq!(
            read("file:///home/ana/100%.mp3"),
            PathBuf::from_iter(["/", "home", "ana", "100%.mp3"])
        );
        assert!(is_playlist(Path::new("a.M3U8")) && !is_playlist(Path::new("a.mp3")));
    }

    #[test]
    fn reads_rekordbox() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0">
  <COLLECTION Entries="2">
    <TRACK TrackID="7" Name="Uno" Location="file://localhost/music/uno.mp3">
      <TEMPO Inizio="0.1" Bpm="128.00"/>
      <POSITION_MARK Name="Drop" Type="0" Start="1.5" Num="2"/>
      <POSITION_MARK Name="" Type="0" Start="9.5" Num="-1"/>
      <POSITION_MARK Name="" Type="4" Start="10" End="12" Num="3"/>
      <POSITION_MARK Name="" Type="4" Start="10" End="4" Num="3"/>
    </TRACK>
    <TRACK TrackID="8" Name="Dos" Location="file://localhost/music/dos.mp3"/>
  </COLLECTION>
  <PLAYLISTS><NODE Type="0" Name="ROOT"><NODE Type="0" Name="Folder">
    <NODE Name="Friday" Type="1" KeyType="0"><TRACK Key="8"/><TRACK Key="7"/><TRACK Key="99"/></NODE>
  </NODE></NODE></PLAYLISTS>
</DJ_PLAYLISTS>"#;
        let import = rekordbox(text).unwrap();
        let file = |name| PathBuf::from_iter(["/", "music", name]);
        let marks = Marks {
            cues: vec![(2, 1.5, "Drop".into())],
            loops: vec![(10.0, 12.0)],
        };
        let tracks = [(file("uno.mp3"), marks), (file("dos.mp3"), Marks::default())];
        assert_eq!(import.tracks, tracks);
        assert_eq!(
            import.lists,
            [("Friday".into(), vec![file("dos.mp3"), file("uno.mp3")])]
        );
        assert!(rekordbox("<plist/>").is_err() && rekordbox("nothing").is_err());
    }
}
