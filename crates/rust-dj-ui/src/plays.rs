//! Which tracks were played, for the history and the list of a recording.

use rust_dj_core::engine::DECKS;

/// Seconds that a track has to be heard to count as played.
const ENOUGH: f64 = 20.0;

#[derive(Clone, Copy, Default)]
struct Turn {
    track: Option<i64>,
    heard: f64,
    /// Since it was heard for the first time.
    age: f64,
}

#[derive(Default)]
pub struct Plays([Turn; DECKS]);

impl Plays {
    /// `now` has the track of each deck and whether it is heard. Returns the ones that count from this moment, and how
    /// many seconds ago they came in.
    pub fn update(&mut self, now: [(Option<i64>, bool); DECKS], dt: f64) -> Vec<(i64, f64)> {
        let mut new = vec![];
        for (turn, (track, heard)) in self.0.iter_mut().zip(now) {
            if turn.track != track {
                *turn = Turn {
                    track,
                    ..Default::default()
                };
            }
            let before = turn.heard;
            if heard {
                turn.heard += dt;
            }
            if turn.heard > 0.0 {
                turn.age += dt;
            }
            if let Some(id) = track.filter(|_| before < ENOUGH && turn.heard >= ENOUGH) {
                new.push((id, turn.age));
            }
        }
        new
    }

    /// The track of a deck, if it already counted.
    pub fn counted(&self, deck: usize) -> Option<i64> {
        self.0[deck].track.filter(|_| self.0[deck].heard >= ENOUGH)
    }
}

/// Line of a track in the list of a recording.
pub fn line(seconds: f64, artist: &str, title: &str) -> String {
    let time = crate::app::elapsed(seconds.max(0.0) as u64);
    let dash = if artist.is_empty() { "" } else { " - " };
    format!("{time} {artist}{dash}{title}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_counts_once_after_a_while() {
        let mut plays = Plays::default();
        let mut run = |a: (Option<i64>, bool), seconds: usize| {
            let turns = (0..seconds).flat_map(|_| plays.update([a, (None, false)], 1.0));
            turns.collect::<Vec<_>>()
        };
        assert!(run((Some(1), false), 60).is_empty());
        assert!(run((Some(1), true), 10).is_empty());
        // Silent for a moment: it still came in when it did.
        assert!(run((Some(1), false), 5).is_empty());
        assert_eq!(run((Some(1), true), 60), [(1, 25.0)]);
        assert_eq!(run((Some(2), true), 60), [(2, 20.0)]);
        assert_eq!(plays.counted(0), Some(2));
        assert_eq!(plays.counted(1), None);
    }

    #[test]
    fn lines_of_the_list() {
        assert_eq!(line(75.4, "Ana", "Uno"), "0:01:15 Ana - Uno\n");
        assert_eq!(line(-3.0, "", "Dos"), "0:00:00 Dos\n");
    }
}
