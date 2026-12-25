//! Changes the tempo without the pitch, or the pitch without the tempo.
//!
//! The track is read at the speed of the pitch, away from where it should be, and from time to time it goes back with a
//! crossfade to the place that sounds most alike (WSOLA). The whole track is in memory, so it adds no delay.

/// Seconds that it may be away from its place, unless it just went back.
const DRIFT: f64 = 0.008;
/// Least time between two crossfades: any faster it sounds like a robot.
const HOLD: f64 = 0.04;
pub const OVERLAP: f64 = 0.01;
/// Seconds around its place where it looks for a match. Together they hold a cycle of a low bass.
const SEARCH: f64 = 0.011;
/// Points that are compared.
const POINTS: usize = 128;

#[derive(Clone, Copy)]
pub struct Grain {
    /// Second of the track that sounds.
    pub at: f64,
    /// The one that is fading out, and the seconds that it has left.
    pub old: f64,
    pub fade: f64,
    since: f64,
}

impl Grain {
    pub fn new(at: f64) -> Self {
        Self {
            at,
            old: at,
            fade: 0.0,
            since: 0.0,
        }
    }

    /// Moves `dt` seconds at the speed of the pitch. `place` is where the track is.
    pub fn advance(&mut self, dt: f64, rate: f64, place: f64, frames: &[[i16; 2]], hz: f64) {
        self.at += rate * dt;
        self.old += rate * dt;
        self.fade = (self.fade - dt).max(0.0);
        self.since += dt;
        if self.since >= HOLD && (self.at - place).abs() > DRIFT {
            self.old = self.at;
            self.at = alike(frames, hz, self.at, place);
            self.fade = OVERLAP;
            self.since = 0.0;
        }
    }
}

/// Second around `place` that sounds most like `from`.
fn alike(frames: &[[i16; 2]], hz: f64, from: f64, place: f64) -> f64 {
    let step = ((OVERLAP * hz) as i64 / POINTS as i64).max(1);
    let mono = |i: i64| {
        let frame = usize::try_from(i).ok().and_then(|i| frames.get(i));
        frame.map_or(0.0, |f| f32::from(f[0]) + f32::from(f[1]))
    };
    let (from, center, reach) = (from * hz, (place * hz) as i64, (SEARCH * hz) as i64);
    let start = from as i64;
    let sound: [f32; POINTS] = std::array::from_fn(|k| mono(start + k as i64 * step));
    let score = |at: i64| {
        let (mut ab, mut bb) = (0.0, 1e-6);
        for (k, a) in sound.iter().enumerate() {
            let b = mono(at + k as i64 * step);
            ab += a * b;
            bb += b * b;
        }
        ab / bb.sqrt()
    };
    let best = |around: i64, reach: i64, step: i64| {
        let mut best = (around, score(around));
        let mut at = around - reach;
        while at <= around + reach {
            let s = score(at);
            if s > best.1 {
                best = (at, s);
            }
            at += step;
        }
        best.0
    };
    let rough = best(center, reach, 2 * step);
    // The part between two samples stays, or the high notes would lose their phase.
    (best(rough, 2 * step, 1) as f64 + from.fract()) / hz
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_back_to_the_same_phase() {
        let hz = 44_100.0;
        let wave = |t: f64| (t * 440.0 * std::f64::consts::TAU).sin() as f32;
        let frames: Vec<_> = (0..88_200)
            .map(|i| [(wave(f64::from(i) / hz) * 30_000.0) as i16; 2])
            .collect();
        let at = alike(&frames, hz, 1.0131, 1.0);
        assert!((at - 1.0).abs() < SEARCH + 0.001);
        assert!((wave(at) - wave(1.0131)).abs() < 0.05);
        // In silence it goes where it should be.
        assert!((alike(&[[0; 2]; 88_200], hz, 1.0131, 1.0) - 1.0).abs() < 1e-4);
    }
}
