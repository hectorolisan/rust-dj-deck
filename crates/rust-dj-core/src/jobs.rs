//! Slow work away from the interface: scanning folders, decoding and analysis.

use crate::analysis::{self, Analysis};
use crate::deck::{Audio, Track};
use crate::engine::{DECKS, DeckCommand, Remote};
use crate::library::{self, Library};
use crate::stems::{Cache, Progress, Separator};
use crate::{decode, guard};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// The interface reads the whole library again after each change: with many in a row it waits this long.
const TELL_EVERY: Duration = Duration::from_secs(1);
/// Each one keeps a whole track in memory.
const MAX_ANALYSTS: usize = 4;

pub struct Jobs {
    pub library: Arc<Library>,
    pub remote: Arc<Remote>,
    /// Counts the loads of each deck: a slow one that is no longer wanted is dropped.
    loads: [AtomicU64; DECKS],
    /// Last track of each deck.
    loaded: [AtomicI64; DECKS],
    /// Make the stems of every track that goes to a deck.
    pub stems_on_load: AtomicBool,
    /// Goes up when the library changes.
    revision: AtomicU64,
    busy: AtomicBool,
    wake: Mutex<Sender<()>>,
    errors: Mutex<Vec<String>>,
    told: Mutex<Instant>,
    cache: Cache,
    to_separate: Mutex<Sender<i64>>,
    /// Tracks whose stems are on the way.
    separating: Mutex<HashMap<i64, Progress>>,
}

impl Jobs {
    /// `data` is the folder for the stems and their model.
    pub fn new(library: Arc<Library>, remote: Arc<Remote>, data: &Path) -> Arc<Self> {
        let (wake, sleep) = channel();
        let (to_separate, separations) = channel();
        let jobs = Arc::new(Self {
            library,
            remote,
            loads: Default::default(),
            loaded: Default::default(),
            stems_on_load: AtomicBool::new(false),
            revision: AtomicU64::new(1),
            busy: AtomicBool::new(false),
            wake: Mutex::new(wake),
            errors: Default::default(),
            told: Mutex::new(Instant::now()),
            cache: Cache(data.join("stems")),
            to_separate: Mutex::new(to_separate),
            separating: Default::default(),
        });
        let worker = jobs.clone();
        thread::spawn(move || {
            loop {
                worker.analyze_pending();
                if sleep.recv().is_err() {
                    break;
                }
            }
        });
        let (worker, models) = (jobs.clone(), data.join("models"));
        thread::spawn(move || worker.separate_all(&separations, &models));
        jobs
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(SeqCst)
    }

    /// The library changed outside of here.
    pub fn touch(&self) {
        self.revision.fetch_add(1, SeqCst);
        self.remote.wake();
    }

    /// One of many changes in a row. The last one needs a `touch`.
    fn touch_soon(&self) {
        let mut told = self.told.lock().unwrap();
        if told.elapsed() >= TELL_EVERY {
            *told = Instant::now();
            self.touch();
        }
    }

    /// Something is being analyzed.
    pub fn busy(&self) -> bool {
        self.busy.load(SeqCst)
    }

    pub fn fail(&self, what: impl Into<String>) {
        self.errors.lock().unwrap().push(what.into());
        self.remote.wake();
    }

    /// Errors since the last call.
    pub fn errors(&self) -> Vec<String> {
        std::mem::take(&mut self.errors.lock().unwrap())
    }

    /// Finds out everything about a track, and saves it.
    fn analyze(&self, id: i64, audio: &Audio) -> crate::Result<Analysis> {
        let analysis = guard(|| Ok(analysis::analyze(audio)))?;
        self.library.save_analysis(id, audio.seconds(), &analysis)?;
        Ok(analysis)
    }

    fn analyze_pending(&self) {
        // Half of the processor stays free for the sound.
        let analysts = thread::available_parallelism().map_or(1, |n| n.get() / 2);
        // Last track that somebody took.
        let taken = Mutex::new(0);
        let next = || {
            let mut taken = taken.lock().unwrap();
            let row = self.library.next_unanalyzed(*taken).ok()??;
            *taken = row.id;
            self.busy.store(true, SeqCst);
            Some(row)
        };
        thread::scope(|scope| {
            for _ in 0..analysts.clamp(1, MAX_ANALYSTS) {
                scope.spawn(|| {
                    while let Some(row) = next() {
                        let done = decode::decode(&row.path).and_then(|audio| self.analyze(row.id, &audio));
                        if let Err(e) = done {
                            self.fail(format!("{}: {e}", row.path.display()));
                            // The database refuses writes: the next ones would be lost too.
                            if let Err(e) = self.library.mark_unreadable(row.id) {
                                self.fail(e.to_string());
                                break;
                            }
                        }
                        self.touch_soon();
                    }
                });
            }
        });
        if self.busy.swap(false, SeqCst) {
            self.touch();
        }
    }

    /// Adds files and folders to the library.
    pub fn add(self: &Arc<Self>, paths: Vec<PathBuf>) {
        let jobs = self.clone();
        thread::spawn(move || {
            for path in paths {
                let files = if path.is_dir() {
                    library::files(&path)
                } else {
                    vec![path]
                };
                for file in files.iter().filter(|f| library::is_sound(f)) {
                    if jobs.library.contains(file).unwrap_or(false) {
                        continue;
                    }
                    let added = decode::tags(file).and_then(|tags| jobs.library.add(file, &tags));
                    match added {
                        Ok(_) => jobs.touch_soon(),
                        Err(e) => jobs.fail(format!("{}: {e}", file.display())),
                    }
                }
            }
            jobs.touch();
            let _ = jobs.wake.lock().unwrap().send(());
        });
    }

    /// Decodes a track and puts it on a deck.
    pub fn load(self: &Arc<Self>, deck: usize, id: i64) {
        let jobs = self.clone();
        let ticket = self.loads[deck].fetch_add(1, SeqCst) + 1;
        thread::spawn(move || {
            if let Err(e) = jobs.load_now(deck, id, ticket) {
                jobs.fail(e.to_string());
            }
        });
    }

    fn load_now(&self, deck: usize, id: i64, ticket: u64) -> crate::Result<()> {
        let row = self.library.track(id)?;
        let audio = decode::decode(&row.path).map_err(|e| format!("{}: {e}", row.path.display()))?;
        let (flip, flip_auto) = self.library.flip(id)?;
        let mut loudness = row.loudness;
        // Analyzed before it was measured.
        if loudness.is_none() {
            loudness = guard(|| Ok(analysis::loudness(&audio)))?;
            if let Some(loudness) = loudness {
                self.library.set_loudness(id, loudness)?;
            }
        }
        let track = Arc::new(Track {
            id,
            audio,
            grid: row.grid,
            cues: self.library.cues(id)?,
            loops: self.library.loops(id)?,
            flip,
            flip_auto,
            loudness,
        });
        if self.loads[deck].load(SeqCst) != ticket {
            return Ok(());
        }
        self.loaded[deck].store(id, SeqCst);
        self.remote.deck(deck, DeckCommand::Load(Some(track.clone())));
        // A cache that cannot be read is made again by the user, the track plays anyway.
        if let Some(stems) = self.cache.read(&row.path, track.audio.seconds())? {
            self.remote.deck(deck, DeckCommand::Stems(id, Arc::new(stems)));
        } else if self.stems_on_load.load(SeqCst) {
            self.separate(id);
        }
        if row.seconds.is_none() {
            // It can play already; the grid comes when it is ready.
            let analysis = self.analyze(id, &track.audio)?;
            self.touch();
            self.remote.deck(deck, DeckCommand::Grid(id, analysis.grid));
        }
        Ok(())
    }

    /// Finds the beat of a track from scratch, for a grid that was spoiled by hand.
    pub fn find_grid(self: &Arc<Self>, id: i64) {
        let jobs = self.clone();
        thread::spawn(move || {
            let found = jobs.library.track(id).and_then(|row| {
                let audio = decode::decode(&row.path)?;
                Ok(jobs.analyze(id, &audio)?.grid)
            });
            match found {
                Ok(grid) => {
                    for deck in 0..DECKS {
                        jobs.remote.deck(deck, DeckCommand::Grid(id, grid));
                    }
                    jobs.touch();
                }
                Err(e) => jobs.fail(e.to_string()),
            }
        });
    }

    /// Makes the stems of a track, and puts them on the decks that have it.
    pub fn separate(&self, id: i64) {
        let mut separating = self.separating.lock().unwrap();
        if separating.contains_key(&id) {
            return;
        }
        separating.insert(id, Progress::Waiting);
        let _ = self.to_separate.lock().unwrap().send(id);
    }

    pub fn separating(&self, id: i64) -> Option<Progress> {
        self.separating.lock().unwrap().get(&id).copied()
    }

    /// Forgets a track and its stems. The file stays.
    pub fn remove(&self, id: i64) -> crate::Result<()> {
        self.cache.remove(&self.library.track(id)?.path)?;
        self.library.remove(id)?;
        self.touch();
        Ok(())
    }

    fn separate_all(&self, queue: &Receiver<i64>, models: &Path) {
        let mut separator = None;
        while let Ok(first) = queue.recv() {
            let mut next = Some(first);
            while let Some(id) = next {
                // Another track took its place while it waited.
                let wanted = self.loaded.iter().any(|l| l.load(SeqCst) == id);
                if wanted && let Err(e) = guard(|| self.separate_now(&mut separator, models, id)) {
                    self.fail(format!("stems: {e}"));
                }
                self.separating.lock().unwrap().remove(&id);
                next = queue.try_recv().ok();
            }
            if let Some(separator) = &mut separator {
                separator.rest();
            }
        }
    }

    fn separate_now(&self, separator: &mut Option<Separator>, models: &Path, id: i64) -> crate::Result<()> {
        let path = self.library.track(id)?.path;
        let audio = decode::decode(&path)?;
        let separator = match separator {
            Some(separator) => separator,
            None => separator.insert(Separator::new(models)?),
        };
        let stems = separator.run(&audio, |p| {
            self.separating.lock().unwrap().insert(id, p);
        })?;
        // They sound even if the disk is full.
        let saved = self.cache.save(&path, &stems);
        let stems = Arc::new(stems);
        for deck in 0..DECKS {
            self.remote.deck(deck, DeckCommand::Stems(id, stems.clone()));
        }
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;

    #[test]
    fn every_file_is_analyzed_and_every_error_told() {
        let folder = std::env::temp_dir().join(format!("rust-dj-jobs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for i in 0..6 {
            decode::write_wav(&folder.join(format!("{i}.wav")), 8000, &[[1000 * i; 2]; 8000]).unwrap();
        }
        for name in ["bad.wav", "worse.mp3"] {
            std::fs::write(folder.join(name), b"not a sound").unwrap();
        }
        let library = Arc::new(Library::open(&folder.join("library.db")).unwrap());
        let (_engine, remote) = Engine::new(8000);
        let jobs = Jobs::new(library.clone(), remote, &folder);
        jobs.add(vec![folder.clone()]);
        let start = Instant::now();
        let done = |rows: &[library::Row]| rows.len() == 6 && rows.iter().all(|r| r.seconds.is_some());
        while !done(&library.tracks().unwrap()) || jobs.busy() {
            assert!(start.elapsed().as_secs() < 30);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(library.tracks().unwrap().iter().all(|r| r.seconds == Some(1.0)));
        // They have no tags to read, so they never get in.
        assert_eq!(jobs.errors().len(), 2);
        drop((jobs, library));
        let _ = std::fs::remove_dir_all(folder);
    }
}
