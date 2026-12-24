//! Slow work away from the interface: scanning folders, decoding and analysis.

use crate::analysis;
use crate::deck::Track;
use crate::decode;
use crate::engine::{DECKS, DeckCommand, Remote};
use crate::library::{self, Library};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

pub struct Jobs {
    library: Arc<Library>,
    remote: Arc<Remote>,
    /// Counts the loads of each deck: a slow one that is no longer wanted is dropped.
    loads: [AtomicU64; DECKS],
    /// Goes up when the library changes.
    revision: AtomicU64,
    busy: AtomicBool,
    wake: Mutex<Sender<()>>,
    errors: Mutex<Vec<String>>,
}

impl Jobs {
    pub fn new(library: Arc<Library>, remote: Arc<Remote>) -> Arc<Self> {
        let (wake, sleep) = channel();
        let jobs = Arc::new(Self {
            library,
            remote,
            loads: Default::default(),
            revision: AtomicU64::new(1),
            busy: AtomicBool::new(false),
            wake: Mutex::new(wake),
            errors: Default::default(),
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
        jobs
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(SeqCst)
    }

    /// The library changed outside of here.
    pub fn touch(&self) {
        self.revision.fetch_add(1, SeqCst);
    }

    /// Something is being analyzed.
    pub fn busy(&self) -> bool {
        self.busy.load(SeqCst)
    }

    pub fn fail(&self, what: impl Into<String>) {
        self.errors.lock().unwrap().push(what.into());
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
        let track = Arc::new(Track {
            id,
            audio,
            grid: row.grid,
            cues: self.library.cues(id)?,
        });
        if self.loads[deck].load(SeqCst) != ticket {
            return Ok(());
        }
        self.remote.deck(deck, DeckCommand::Load(Some(track.clone())));
        if row.seconds.is_none() {
            // It can play already; the grid comes when it is ready.
            let analysis = analysis::analyze(&track.audio);
            self.library.save_analysis(id, track.audio.seconds(), &analysis)?;
            self.touch();
            self.remote.deck(deck, DeckCommand::Grid(id, analysis.grid));
        }
        Ok(())
    }
}
