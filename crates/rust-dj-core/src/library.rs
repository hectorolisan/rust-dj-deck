//! Tracks, hot cues, playlists and settings, kept in SQLite.

use crate::Result;
use crate::analysis::{Analysis, Column, Key};
use crate::deck::{Bounds, Grid, HOT_CUES, LOOPS, Leap};
use crate::decode::{Tags, extensions};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

const SCHEMA: &str = "
CREATE TABLE tracks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    -- NULL until analyzed, 0 when the file cannot be read.
    seconds REAL,
    bpm REAL,
    first_beat REAL,
    key INTEGER,
    wave BLOB
);
CREATE TABLE cues (
    track INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    slot INTEGER NOT NULL,
    position REAL NOT NULL,
    PRIMARY KEY (track, slot)
);
CREATE TABLE playlists (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE playlist_tracks (
    id INTEGER PRIMARY KEY,
    playlist INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    UNIQUE (playlist, track)
);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

/// Changes since the first version, in order: each one takes the library a version further.
const CHANGES: [&str; 5] = [
    "CREATE TABLE loops (
    track INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    slot INTEGER NOT NULL,
    start REAL NOT NULL,
    end REAL NOT NULL,
    PRIMARY KEY (track, slot)
);",
    "CREATE TABLE flips (
    track INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    -- Pairs of seconds, from and to.
    leaps TEXT NOT NULL,
    auto INTEGER NOT NULL
);",
    // In LUFS.
    "ALTER TABLE tracks ADD COLUMN loudness REAL;",
    // The genre is NULL until the tags are read.
    "ALTER TABLE tracks ADD COLUMN genre TEXT;
ALTER TABLE tracks ADD COLUMN year INTEGER;
ALTER TABLE tracks ADD COLUMN rating INTEGER NOT NULL DEFAULT 0;
CREATE TABLE plays (
    track INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    -- Seconds since 1970.
    at INTEGER NOT NULL
);
CREATE INDEX plays_of_track ON plays (track, at);
CREATE TABLE folders (path TEXT PRIMARY KEY);",
    "ALTER TABLE cues ADD COLUMN name TEXT NOT NULL DEFAULT '';",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: i64,
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    /// `None` until analyzed, 0 when the file cannot be read.
    pub seconds: Option<f64>,
    pub grid: Option<Grid>,
    pub key: Option<Key>,
    /// In LUFS, `None` until it is measured.
    pub loudness: Option<f32>,
    /// `None` until the tags are read.
    pub genre: Option<String>,
    pub year: Option<u16>,
    /// Stars, up to 5.
    pub rating: u8,
    /// Last time that it was played, in seconds since 1970.
    pub played: Option<i64>,
}

pub struct Playlist {
    pub id: i64,
    pub name: String,
}

pub struct Library(Mutex<Connection>);

const COLUMNS: &str = "id, path, title, artist, seconds, bpm, first_beat, key, loudness, genre, year, rating,
    (SELECT max(at) FROM plays WHERE track = tracks.id)";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let (bpm, first): (Option<f64>, Option<f64>) = (r.get(5)?, r.get(6)?);
    Ok(Row {
        id: r.get(0)?,
        path: r.get::<_, String>(1)?.into(),
        title: r.get(2)?,
        artist: r.get(3)?,
        seconds: r.get(4)?,
        grid: bpm.zip(first).map(|(bpm, first)| Grid { bpm, first }),
        key: r.get::<_, Option<u8>>(7)?.and_then(Key::new),
        loudness: r.get(8)?,
        genre: r.get(9)?,
        year: r.get(10)?,
        rating: r.get(11)?,
        played: r.get(12)?,
    })
}

impl Library {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::new(Connection::open(path)?)
    }

    fn new(db: Connection) -> Result<Self> {
        db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
        let version: u32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let version = version as usize;
        if version > CHANGES.len() + 1 {
            return Err("the library was made by a newer version".into());
        }
        let steps = std::iter::once(SCHEMA).chain(CHANGES);
        for (i, step) in steps.enumerate().skip(version) {
            db.execute_batch(&format!("BEGIN; {step} PRAGMA user_version = {}; COMMIT;", i + 1))?;
        }
        Ok(Self(Mutex::new(db)))
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap()
    }

    pub fn contains(&self, path: &Path) -> Result<bool> {
        let path = path.to_str().ok_or("path is not UTF-8")?;
        Ok(self
            .db()
            .query_row("SELECT 1 FROM tracks WHERE path = ?", [path], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// Adds a file, or finds the one already there.
    pub fn add(&self, path: &Path, tags: &Tags) -> Result<i64> {
        let path = path.to_str().ok_or("path is not UTF-8")?;
        let db = self.db();
        db.execute(
            "INSERT INTO tracks (path, title, artist, genre, year, rating) VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (path) DO NOTHING",
            params![path, tags.title, tags.artist, tags.genre, tags.year, tags.rating],
        )?;
        Ok(db.query_row("SELECT id FROM tracks WHERE path = ?", [path], |r| r.get(0))?)
    }

    /// A track of before the genre, the year and the rating were read.
    pub fn save_tags(&self, id: i64, tags: &Tags) -> Result<()> {
        self.db().execute(
            "UPDATE tracks SET genre = ?, year = ?, rating = max(rating, ?) WHERE id = ?",
            params![tags.genre, tags.year, tags.rating, id],
        )?;
        Ok(())
    }

    pub fn set_rating(&self, id: i64, stars: u8) -> Result<()> {
        let sql = "UPDATE tracks SET rating = ? WHERE id = ?";
        self.db().execute(sql, params![stars, id])?;
        Ok(())
    }

    /// The file of a track is somewhere else. If the library had it there as another track, both become one.
    pub fn relocate(&self, id: i64, path: &Path) -> Result<()> {
        let path = path.to_str().ok_or("path is not UTF-8")?;
        let mut db = self.db();
        let db = db.transaction()?;
        let twin: Option<i64> = db
            .query_row(
                "SELECT id FROM tracks WHERE path = ? AND id <> ?",
                params![path, id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(twin) = twin {
            for table in ["playlist_tracks", "cues", "loops", "flips", "plays"] {
                let sql = format!("UPDATE OR IGNORE {table} SET track = ? WHERE track = ?");
                db.execute(&sql, [id, twin])?;
            }
            db.execute("DELETE FROM tracks WHERE id = ?", [twin])?;
        }
        // One that could not be read gets another chance.
        let sql = "UPDATE tracks SET path = ?, seconds = nullif(seconds, 0) WHERE id = ?";
        db.execute(sql, params![path, id])?;
        Ok(db.commit()?)
    }

    pub fn add_play(&self, id: i64) -> Result<()> {
        let sql = "INSERT INTO plays (track, at) VALUES (?, unixepoch())";
        self.db().execute(sql, [id])?;
        Ok(())
    }

    /// Every track that was played, the last one first.
    pub fn history(&self) -> Result<Vec<i64>> {
        let db = self.db();
        let mut query = db.prepare("SELECT track FROM plays GROUP BY track ORDER BY max(at) DESC, max(rowid) DESC")?;
        let ids = query.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    pub fn add_folder(&self, path: &Path) -> Result<()> {
        let path = path.to_str().ok_or("path is not UTF-8")?;
        self.db().execute("INSERT OR IGNORE INTO folders VALUES (?)", [path])?;
        Ok(())
    }

    /// Folders that the user added, to look for new files in them.
    pub fn folders(&self) -> Result<Vec<PathBuf>> {
        let db = self.db();
        let mut query = db.prepare("SELECT path FROM folders ORDER BY path")?;
        let rows = query.query_map([], |r| Ok(r.get::<_, String>(0)?.into()))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forgets a track. The file stays.
    pub fn remove(&self, id: i64) -> Result<()> {
        self.db().execute("DELETE FROM tracks WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn tracks(&self) -> Result<Vec<Row>> {
        let db = self.db();
        let mut query = db.prepare(&format!(
            "SELECT {COLUMNS} FROM tracks ORDER BY artist COLLATE NOCASE, title COLLATE NOCASE"
        ))?;
        let rows = query.query_map([], row)?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn track(&self, id: i64) -> Result<Row> {
        let sql = format!("SELECT {COLUMNS} FROM tracks WHERE id = ?");
        Ok(self.db().query_row(&sql, [id], row)?)
    }

    /// The next one after the track `after`, in the order they were added.
    pub fn next_unanalyzed(&self, after: i64) -> Result<Option<Row>> {
        let sql = format!("SELECT {COLUMNS} FROM tracks WHERE seconds IS NULL AND id > ? ORDER BY id LIMIT 1");
        Ok(self.db().query_row(&sql, [after], row).optional()?)
    }

    pub fn save_analysis(&self, id: i64, seconds: f64, analysis: &Analysis) -> Result<()> {
        self.db().execute(
            "UPDATE tracks SET seconds = ?, bpm = ?, first_beat = ?, key = ?, wave = ?, loudness = ? WHERE id = ?",
            params![
                seconds,
                analysis.grid.map(|g| g.bpm),
                analysis.grid.map(|g| g.first),
                analysis.key.map(|k| k.0),
                analysis.wave.as_flattened(),
                analysis.loudness,
                id
            ],
        )?;
        Ok(())
    }

    pub fn set_loudness(&self, id: i64, loudness: f32) -> Result<()> {
        let sql = "UPDATE tracks SET loudness = ? WHERE id = ?";
        self.db().execute(sql, params![loudness, id])?;
        Ok(())
    }

    /// Leaves a file that cannot be decoded out of the queue.
    pub fn mark_unreadable(&self, id: i64) -> Result<()> {
        self.db().execute("UPDATE tracks SET seconds = 0 WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn set_grid(&self, id: i64, grid: Grid) -> Result<()> {
        self.db().execute(
            "UPDATE tracks SET bpm = ?, first_beat = ? WHERE id = ?",
            params![grid.bpm, grid.first, id],
        )?;
        Ok(())
    }

    pub fn wave(&self, id: i64) -> Result<Vec<Column>> {
        let bytes: Option<Vec<u8>> = self
            .db()
            .query_row("SELECT wave FROM tracks WHERE id = ?", [id], |r| r.get(0))?;
        Ok(bytes.unwrap_or_default().as_chunks::<3>().0.to_vec())
    }

    pub fn cues(&self, id: i64) -> Result<[Option<f64>; HOT_CUES]> {
        let db = self.db();
        let mut query = db.prepare("SELECT slot, position FROM cues WHERE track = ?")?;
        let mut cues = [None; HOT_CUES];
        let rows = query.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))?;
        for cue in rows {
            let (slot, position) = cue?;
            if let Some(cue) = usize::try_from(slot).ok().and_then(|s| cues.get_mut(s)) {
                *cue = Some(position);
            }
        }
        Ok(cues)
    }

    pub fn set_cue(&self, id: i64, slot: usize, position: Option<f64>) -> Result<()> {
        let slot = slot as i64;
        let db = self.db();
        match position {
            // It keeps its name when it moves.
            Some(at) => db.execute(
                "INSERT INTO cues (track, slot, position) VALUES (?, ?, ?)
                 ON CONFLICT (track, slot) DO UPDATE SET position = excluded.position",
                params![id, slot, at],
            )?,
            None => db.execute("DELETE FROM cues WHERE track = ? AND slot = ?", params![id, slot])?,
        };
        Ok(())
    }

    pub fn cue_names(&self, id: i64) -> Result<[String; HOT_CUES]> {
        let db = self.db();
        let mut query = db.prepare("SELECT slot, name FROM cues WHERE track = ?")?;
        let mut names: [String; HOT_CUES] = Default::default();
        for row in query.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))? {
            let (slot, name) = row?;
            if let Some(place) = usize::try_from(slot).ok().and_then(|s| names.get_mut(s)) {
                *place = name;
            }
        }
        Ok(names)
    }

    /// Only for a cue that is set.
    pub fn name_cue(&self, id: i64, slot: usize, name: &str) -> Result<()> {
        let sql = "UPDATE cues SET name = ? WHERE track = ? AND slot = ?";
        self.db().execute(sql, params![name, id, slot as i64])?;
        Ok(())
    }

    pub fn loops(&self, id: i64) -> Result<[Option<Bounds>; LOOPS]> {
        let db = self.db();
        let mut query = db.prepare("SELECT slot, start, end FROM loops WHERE track = ?")?;
        let mut loops = [None; LOOPS];
        let rows = query.query_map([id], |r| Ok((r.get::<_, i64>(0)?, (r.get(1)?, r.get(2)?))))?;
        for row in rows {
            let (slot, bounds) = row?;
            if let Some(place) = usize::try_from(slot).ok().and_then(|s| loops.get_mut(s)) {
                *place = Some(bounds);
            }
        }
        Ok(loops)
    }

    pub fn set_loop(&self, id: i64, slot: usize, bounds: Option<Bounds>) -> Result<()> {
        let slot = slot as i64;
        let db = self.db();
        match bounds {
            Some((start, end)) => db.execute(
                "INSERT OR REPLACE INTO loops VALUES (?, ?, ?, ?)",
                params![id, slot, start, end],
            )?,
            None => db.execute("DELETE FROM loops WHERE track = ? AND slot = ?", params![id, slot])?,
        };
        Ok(())
    }

    /// Jumps of a track, and whether they start with it.
    pub fn flip(&self, id: i64) -> Result<(Vec<Leap>, bool)> {
        let sql = "SELECT leaps, auto FROM flips WHERE track = ?";
        let found: Option<(String, bool)> = self
            .db()
            .query_row(sql, [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((text, auto)) = found else {
            return Ok((vec![], false));
        };
        let leap = |pair: &str| {
            let (at, to) = pair.split_once(' ')?;
            Some((at.parse().ok()?, to.parse().ok()?))
        };
        Ok((text.split(';').filter_map(leap).collect(), auto))
    }

    pub fn set_flip(&self, id: i64, leaps: &[Leap], auto: bool) -> Result<()> {
        let db = self.db();
        if leaps.is_empty() {
            db.execute("DELETE FROM flips WHERE track = ?", [id])?;
        } else {
            let pairs: Vec<_> = leaps.iter().map(|(at, to)| format!("{at} {to}")).collect();
            let sql = "INSERT OR REPLACE INTO flips VALUES (?, ?, ?)";
            db.execute(sql, params![id, pairs.join(";"), auto])?;
        }
        Ok(())
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let db = self.db();
        let mut query = db.prepare("SELECT id, name FROM playlists ORDER BY name COLLATE NOCASE")?;
        let all = query.query_map([], |r| {
            Ok(Playlist {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?;
        Ok(all.collect::<rusqlite::Result<_>>()?)
    }

    pub fn create_playlist(&self, name: &str) -> Result<i64> {
        let db = self.db();
        db.execute("INSERT INTO playlists (name) VALUES (?)", [name])?;
        Ok(db.last_insert_rowid())
    }

    pub fn delete_playlist(&self, id: i64) -> Result<()> {
        self.db().execute("DELETE FROM playlists WHERE id = ?", [id])?;
        Ok(())
    }

    /// The one with this name, new if there is none.
    pub fn playlist_named(&self, name: &str) -> Result<i64> {
        let sql = "SELECT id FROM playlists WHERE name = ?";
        let found = self.db().query_row(sql, [name], |r| r.get(0)).optional()?;
        found.map_or_else(|| self.create_playlist(name), Ok)
    }

    /// Changes the tracks of a playlist and their order.
    pub fn set_playlist(&self, id: i64, tracks: &[i64]) -> Result<()> {
        let mut db = self.db();
        let db = db.transaction()?;
        db.execute("DELETE FROM playlist_tracks WHERE playlist = ?", [id])?;
        for track in tracks {
            let sql = "INSERT INTO playlist_tracks (playlist, track) VALUES (?, ?)";
            db.execute(sql, [id, *track])?;
        }
        Ok(db.commit()?)
    }

    /// Ids in their order.
    pub fn playlist(&self, id: i64) -> Result<Vec<i64>> {
        let db = self.db();
        let mut query = db.prepare("SELECT track FROM playlist_tracks WHERE playlist = ? ORDER BY id")?;
        let ids = query.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    pub fn add_to_playlist(&self, playlist: i64, track: i64) -> Result<()> {
        self.db().execute(
            "INSERT OR IGNORE INTO playlist_tracks (playlist, track) VALUES (?, ?)",
            [playlist, track],
        )?;
        Ok(())
    }

    pub fn remove_from_playlist(&self, playlist: i64, track: i64) -> Result<()> {
        self.db().execute(
            "DELETE FROM playlist_tracks WHERE playlist = ? AND track = ?",
            [playlist, track],
        )?;
        Ok(())
    }

    /// Local date and time, for the name of a file.
    pub fn now(&self) -> Result<String> {
        let sql = "SELECT strftime('%Y-%m-%d %H.%M', 'now', 'localtime')";
        Ok(self.db().query_row(sql, [], |r| r.get(0))?)
    }

    /// Empty when it was never set.
    pub fn setting(&self, key: &str) -> String {
        self.saved(key).unwrap_or_default()
    }

    /// Tells a setting that was never saved from an empty one.
    pub fn saved(&self, key: &str) -> Option<String> {
        self.db()
            .query_row("SELECT value FROM settings WHERE key = ?", [key], |r| r.get(0))
            .ok()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.db()
            .execute("INSERT OR REPLACE INTO settings VALUES (?, ?)", [key, value])?;
        Ok(())
    }
}

/// Sound files in a folder and the ones inside it. Links to folders are not followed: they can loop.
pub fn files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                pending.push(path);
            } else if is_sound(&path) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

pub fn is_sound(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    // macOS leaves `._song.mp3` files that are not sound.
    let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("._"));
    !hidden && extensions().iter().any(|e| extension.eq_ignore_ascii_case(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> Library {
        Library::new(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn add(l: &Library, name: &str) -> i64 {
        let tags = Tags {
            title: name.into(),
            ..Default::default()
        };
        l.add(Path::new(&format!("/music/{name}.mp3")), &tags).unwrap()
    }

    #[test]
    fn loops_are_kept_and_old_libraries_get_them() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!("{SCHEMA} PRAGMA user_version = 1;")).unwrap();
        let l = Library::new(db).unwrap();
        let id = add(&l, "a");
        l.set_loop(id, 1, Some((1.0, 3.0))).unwrap();
        l.set_loop(id, 2, Some((4.0, 5.0))).unwrap();
        l.set_loop(id, 2, None).unwrap();
        assert_eq!(l.loops(id).unwrap(), [None, Some((1.0, 3.0)), None, None]);
        let version: u32 = l.db().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version as usize, CHANGES.len() + 1);
        let leaps = vec![(1.5, 0.1 + 0.2), (7.0, 3.25)];
        l.set_flip(id, &leaps, true).unwrap();
        assert_eq!(l.flip(id).unwrap(), (leaps, true));
        l.set_flip(id, &[], true).unwrap();
        assert_eq!(l.flip(id).unwrap(), (vec![], false));
        // One from the future is left alone.
        l.db().execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(Library::new(l.0.into_inner().unwrap()).is_err());
    }

    #[test]
    fn analysis_round_trip() {
        let l = library();
        let id = add(&l, "a");
        assert_eq!(add(&l, "a"), id);
        assert!(l.contains(Path::new("/music/a.mp3")).unwrap());
        assert_eq!(l.next_unanalyzed(0).unwrap().unwrap().id, id);
        let analysis = Analysis {
            grid: Some(Grid {
                bpm: 128.0,
                first: 0.25,
            }),
            key: Key::new(21),
            wave: vec![[1, 2, 3], [4, 5, 6]],
            loudness: Some(-9.5),
        };
        l.save_analysis(id, 180.0, &analysis).unwrap();
        let row = l.track(id).unwrap();
        assert_eq!(
            (row.grid, row.key, row.seconds, row.loudness),
            (analysis.grid, analysis.key, Some(180.0), analysis.loudness)
        );
        assert_eq!(l.wave(id).unwrap(), analysis.wave);
        assert!(l.next_unanalyzed(0).unwrap().is_none());
        let bad = add(&l, "b");
        l.mark_unreadable(bad).unwrap();
        assert!(l.next_unanalyzed(0).unwrap().is_none());
    }

    #[test]
    fn cues_are_replaced_and_cleared() {
        let l = library();
        let id = add(&l, "a");
        l.set_cue(id, 2, Some(1.0)).unwrap();
        l.set_cue(id, 2, Some(3.5)).unwrap();
        l.set_cue(id, 0, Some(0.0)).unwrap();
        l.set_cue(id, 0, None).unwrap();
        let cues = l.cues(id).unwrap();
        assert_eq!((cues[0], cues[2]), (None, Some(3.5)));
        l.name_cue(id, 2, "Drop").unwrap();
        l.set_cue(id, 2, Some(4.0)).unwrap();
        assert_eq!(l.cue_names(id).unwrap()[2], "Drop");
        l.set_cue(id, 2, None).unwrap();
        l.set_cue(id, 2, Some(4.0)).unwrap();
        assert_eq!(l.cue_names(id).unwrap()[2], "");
    }

    #[test]
    fn removing_a_track_empties_its_places() {
        let l = library();
        let (a, b) = (add(&l, "a"), add(&l, "b"));
        let list = l.create_playlist("Friday").unwrap();
        for id in [b, a, b] {
            l.add_to_playlist(list, id).unwrap();
        }
        assert_eq!(l.playlist(list).unwrap(), [b, a]);
        l.set_cue(b, 1, Some(1.0)).unwrap();
        l.remove(b).unwrap();
        assert_eq!(l.playlist(list).unwrap(), [a]);
        l.remove_from_playlist(list, a).unwrap();
        assert!(l.playlist(list).unwrap().is_empty());
        l.delete_playlist(list).unwrap();
        assert!(l.playlists().unwrap().is_empty());
    }

    #[test]
    fn a_moved_track_keeps_everything() {
        let l = library();
        let (old, new) = (add(&l, "a"), add(&l, "b"));
        let lists = ["One", "Two"].map(|name| l.playlist_named(name).unwrap());
        assert_eq!(l.playlist_named("One").unwrap(), lists[0]);
        l.add_to_playlist(lists[0], old).unwrap();
        l.add_to_playlist(lists[0], new).unwrap();
        l.add_to_playlist(lists[1], new).unwrap();
        l.set_cue(old, 0, Some(1.0)).unwrap();
        l.set_cue(new, 0, Some(2.0)).unwrap();
        l.set_cue(new, 1, Some(3.0)).unwrap();
        l.mark_unreadable(old).unwrap();
        // It had been added again where it is now: both become one, and what the old one had wins.
        l.relocate(old, Path::new("/music/b.mp3")).unwrap();
        let rows = l.tracks().unwrap();
        assert_eq!((rows.len(), rows[0].id, rows[0].seconds), (1, old, None));
        assert_eq!(rows[0].path, Path::new("/music/b.mp3"));
        assert_eq!(lists.map(|id| l.playlist(id).unwrap()), [[old], [old]]);
        assert_eq!(l.cues(old).unwrap()[..2], [Some(1.0), Some(3.0)]);
    }

    #[test]
    fn playlists_keep_the_order_of_the_user() {
        let l = library();
        let ids = ["a", "b", "c"].map(|name| add(&l, name));
        let list = l.create_playlist("Friday").unwrap();
        l.set_playlist(list, &ids).unwrap();
        l.set_playlist(list, &[ids[2], ids[0], ids[1]]).unwrap();
        assert_eq!(l.playlist(list).unwrap(), [ids[2], ids[0], ids[1]]);
        // One that does not exist changes nothing.
        assert!(l.set_playlist(list, &[ids[0], 99]).is_err());
        assert_eq!(l.playlist(list).unwrap().len(), 3);
    }

    #[test]
    fn remembers_what_was_played_and_the_tags() {
        let l = library();
        let ids = ["a", "b", "c"].map(|name| add(&l, name));
        for id in [ids[0], ids[1], ids[0]] {
            l.add_play(id).unwrap();
        }
        assert_eq!(l.history().unwrap(), [ids[0], ids[1]]);
        assert!(l.track(ids[0]).unwrap().played.unwrap() > 1_700_000_000);
        assert_eq!(l.track(ids[2]).unwrap().played, None);
        l.set_rating(ids[0], 4).unwrap();
        let tags = Tags {
            genre: "House".into(),
            year: Some(1999),
            rating: 2,
            ..Default::default()
        };
        l.save_tags(ids[0], &tags).unwrap();
        let row = l.track(ids[0]).unwrap();
        // The stars of the user stay.
        assert_eq!(
            (row.genre.as_deref(), row.year, row.rating),
            (Some("House"), Some(1999), 4)
        );
        l.add_folder(Path::new("/music")).unwrap();
        l.add_folder(Path::new("/music")).unwrap();
        assert_eq!(l.folders().unwrap(), [Path::new("/music")]);
    }

    #[test]
    fn settings_default_to_empty() {
        let l = library();
        assert_eq!(l.setting("theme"), "");
        assert_eq!(l.now().unwrap().len(), "2026-01-31 23.59".len());
        assert_eq!(l.saved("theme"), None);
        l.set_setting("theme", "").unwrap();
        assert_eq!(l.saved("theme"), Some(String::new()));
        l.set_setting("theme", "dark").unwrap();
        l.set_setting("theme", "light").unwrap();
        assert_eq!(l.setting("theme"), "light");
    }

    #[test]
    fn recognizes_sound_files() {
        for ok in ["a.mp3", "b.FLAC", "c.d.wav", "e.ogg", "f.m4a", "g.AIFF"] {
            assert!(is_sound(Path::new(ok)), "{ok}");
        }
        for no in ["a.txt", "mp3", "._a.mp3", "a.mp3.part"] {
            assert!(!is_sound(Path::new(no)), "{no}");
        }
    }
}
