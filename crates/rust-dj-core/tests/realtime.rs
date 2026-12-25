//! The audio callback must not allocate or free.

use rust_dj_core::deck::{Audio, Curve, Grid, HOT_CUES, Motor, Stems, Track};
use rust_dj_core::engine::{Command, Crossfade, DeckCommand as C, Engine, SampleMode, SyncMode};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

thread_local!(static COUNT: Cell<Option<usize>> = const { Cell::new(None) });

struct Counting;

fn count() {
    let _ = COUNT.try_with(|c| c.set(c.get().map(|n| n + 1)));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn track(id: i64) -> Option<Arc<Track>> {
    Some(Arc::new(Track {
        id,
        audio: Audio::new(48_000, vec![[0.1; 2]; 96_000]),
        grid: Some(Grid { bpm: 128.0, first: 0.0 }),
        cues: [None; HOT_CUES],
        loops: Default::default(),
        flip: vec![],
        flip_auto: false,
        loudness: None,
    }))
}

#[test]
fn callback_does_not_allocate() {
    let (mut engine, remote) = Engine::new(44_100);
    let stems = || {
        Arc::new(Stems {
            rate: 44_100,
            parts: std::array::from_fn(|_| vec![[100; 2]; 88_200]),
        })
    };
    let mut out = vec![0.0; 441 * 4];
    let mut allocations = 0;
    for round in 1..20 {
        for deck in 0..2 {
            // Replaces a track and its stems: the old ones must leave through the queue.
            remote.deck(deck, C::Load(track(round)));
            remote.deck(deck, C::Stems(round, stems()));
            remote.deck(deck, C::Stems(round - 1, stems()));
            remote.deck(
                deck,
                C::Motor(Motor {
                    brake: 0.1,
                    spin_up: 0.05,
                    curve: Curve::Exponential,
                }),
            );
            remote.deck(deck, C::PlayPause);
            remote.deck(deck, C::Brake);
            remote.deck(deck, C::PlayPause);
            remote.deck(deck, C::Sync);
            remote.deck(deck, C::ToggleLoop);
            remote.deck(deck, C::HotCue(0, true));
            for slot in 0..3 {
                remote.deck(deck, C::Fx(slot, true));
            }
            remote.deck(deck, C::Touch(true));
            remote.deck(deck, C::Scratch(0.1));
        }
        let sound = Audio::new(44_100, vec![[0.1; 2]; 100]);
        remote.send(Command::LoadSample(0, Some(Arc::new(sound))));
        let mode = SampleMode {
            looped: true,
            sync: true,
            ..Default::default()
        };
        remote.send(Command::SampleMode(0, mode));
        remote.send(Command::PlaySample(0));
        remote.send(Command::CueMix(0.5));
        remote.send(Command::SplitCue(round % 2 == 0));
        remote.send(Command::AutoGain(true));
        remote.send(Command::Crossfade(Crossfade::default()));
        remote.send(Command::SyncMode(SyncMode::Smart));
        for d in 0..2 {
            remote.deck(d, C::Quantize(1.0));
            remote.deck(d, C::Slip(true));
            remote.deck(d, C::FxAmount(0, 0.7));
            remote.deck(d, C::EchoBeats(0.75));
            remote.deck(d, C::FlipRecord);
            remote.deck(d, C::FlipStop);
            remote.deck(d, C::KeyLock(true));
            remote.deck(d, C::KeyShift(2));
            remote.deck(d, C::BeatJump(4.0));
            remote.deck(d, C::SavedLoop(1));
            remote.deck(d, C::Slice(2, 0.5, true));
            remote.deck(d, C::Roll(1, 0.25, true));
        }
        // The queue is short on purpose: a full one must not allocate either.
        let (queue, _reader) = rtrb::RingBuffer::new(1000);
        remote.send(Command::Record(Some(queue)));
        COUNT.set(Some(0));
        for _ in 0..20 {
            engine.process(&mut out, 4);
        }
        allocations += COUNT.take().unwrap();
        remote.collect();
    }
    assert_eq!(allocations, 0);
}
