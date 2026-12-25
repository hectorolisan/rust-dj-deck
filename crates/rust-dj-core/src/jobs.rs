//! Slow work away from the interface: scanning folders, decoding and analysis.

use crate::analysis;
use crate::deck::Track;
use crate::decode;
use crate::engine::{DECKS, DeckCommand, Remote};
use crate::library::{self, Library};
use crate::stems::{Cache, Progress, Separator};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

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

    fn analyze_pending(&self) {
        while let Ok(Some(row)) = self.library.next_unanalyzed() {
            self.busy.store(true, SeqCst);
            let saved = match decode::decode(&row.path) {
                Ok(audio) => {
                    let analysis = analysis::analyze(&audio);
                    self.library.save_analysis(row.id, audio.seconds(), &analysis)
                }
                Err(e) => {
                    self.fail(format!("{}: {e}", row.path.display()));
                    self.library.mark_unreadable(row.id)
                }
            };
            self.touch();
            // The database refuses writes: asking for the next one would loop on this one.
            if let Err(e) = saved {
                self.fail(e.to_string());
                break;
            }
        }
        self.busy.store(false, SeqCst);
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
                        Ok(_) => jobs.touch(),
                        Err(e) => jobs.fail(format!("{}: {e}", file.display())),
                    }
                }
            }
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
        let track = Arc::new(Track {
            id,
            audio,
            grid: row.grid,
            cues: self.library.cues(id)?,
            loops: self.library.loops(id)?,
            flip,
            flip_auto,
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
            let analysis = analysis::analyze(&track.audio);
            self.library.save_analysis(id, track.audio.seconds(), &analysis)?;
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
                let analysis = analysis::analyze(&audio);
                jobs.library.save_analysis(id, audio.seconds(), &analysis)?;
                Ok(analysis.grid)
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
                if wanted && let Err(e) = self.separate_now(&mut separator, models, id) {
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
