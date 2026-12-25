//! Tempo, beat grid, key and waveform of a track. Slow: runs in worker threads.

use crate::deck::{Audio, Grid};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use std::f32::consts::TAU;

/// Waveform columns per second.
pub const WAVE_RATE: usize = 150;

/// One column of the waveform: peak of the lows, mids and highs.
pub type Column = [u8; 3];

pub struct Analysis {
    pub grid: Option<Grid>,
    pub key: Option<Key>,
    pub wave: Vec<Column>,
    pub loudness: Option<f32>,
}

pub fn analyze(audio: &Audio) -> Analysis {
    let mono: Vec<f32> = audio.iter().map(|f| (f[0] + f[1]) * 0.5).collect();
    let rate = audio.rate as f32;
    Analysis {
        grid: grid(&mono, rate),
        key: key(&mono, rate),
        wave: wave(&mono, rate),
        loudness: loudness(audio),
    }
}

/// Second order filter for a whole track, as `b` and `a`.
struct Weight {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl Weight {
    fn run(&mut self, ch: usize, x: f64) -> f64 {
        let (Self { b, a, .. }, z) = (&*self, self.z[ch]);
        let y = b[0] * x + z[0];
        self.z[ch] = [b[1] * x - a[0] * y + z[1], b[2] * x - a[1] * y];
        y
    }
}

/// Loudness in LUFS without the silences (ITU-R BS.1770). `None` when nothing can be heard.
pub fn loudness(audio: &Audio) -> Option<f32> {
    let rate = f64::from(audio.rate);
    let filter = |freq: f64, q: f64, top: &dyn Fn(f64) -> [f64; 3]| {
        let k = (std::f64::consts::PI * freq / rate).tan();
        let a0 = 1.0 + k / q + k * k;
        Weight {
            b: top(k).map(|b| b / a0),
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [[0.0; 2]; 2],
        }
    };
    // What the head does to the highs, and the ear to the lows, for any sample rate.
    const Q: f64 = 0.707_175_236_955_419_6;
    let high = 10f64.powf(3.999_843_853_973_347 / 20.0);
    let middle = high.powf(0.499_666_774_154_541_6);
    let mut head = filter(1_681.974_450_955_533, Q, &|k| {
        let (side, square) = (middle * k / Q, k * k);
        [high + side + square, 2.0 * (square - high), high - side + square]
    });
    let mut ear = filter(38.135_470_876_024_44, 0.500_327_037_323_877_3, &|k| {
        let a0 = 1.0 + k / 0.500_327_037_323_877_3 + k * k;
        [a0, -2.0 * a0, a0]
    });
    // Power of each tenth of a second, joined in blocks of four.
    let hop = (audio.rate / 10).max(1) as usize;
    let mut tenths = Vec::with_capacity(audio.frames.len() / hop + 1);
    let mut sum = 0.0;
    for (i, frame) in audio.iter().enumerate() {
        for (ch, x) in frame.into_iter().enumerate() {
            let x = head.run(ch, f64::from(x));
            sum += ear.run(ch, x).powi(2);
        }
        if (i + 1) % hop == 0 {
            tenths.push(std::mem::take(&mut sum) / hop as f64);
        }
    }
    let blocks: Vec<f64> = tenths.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
    let lufs = |power: f64| -0.691 + 10.0 * power.log10();
    let mean = |gate: f64| {
        let loud = blocks.iter().filter(|p| lufs(**p) > gate);
        let (sum, count) = loud.fold((0.0, 0), |(sum, n), p| (sum + p, n + 1));
        (count > 0).then(|| lufs(sum / f64::from(count)))
    };
    mean(mean(-70.0)? - 10.0).map(|l| l as f32)
}

/// Magnitudes of windowed FFTs of `size` samples every `hop`, one call per frame.
fn spectra(mono: &[f32], size: usize, hop: usize, mut each: impl FnMut(&[f32])) {
    let fft = FftPlanner::new().plan_fft_forward(size);
    let window: Vec<f32> = (0..size)
        .map(|i| 0.5 - 0.5 * (TAU * i as f32 / size as f32).cos())
        .collect();
    let mut buffer = vec![Complex::default(); size];
    let mut scratch = vec![Complex::default(); fft.get_inplace_scratch_len()];
    let mut magnitudes = vec![0.0; size / 2];
    let mut start = 0;
    while start + size <= mono.len() {
        for ((b, x), w) in buffer.iter_mut().zip(&mono[start..]).zip(&window) {
            *b = Complex::new(x * w, 0.0);
        }
        fft.process_with_scratch(&mut buffer, &mut scratch);
        for (m, b) in magnitudes.iter_mut().zip(&buffer) {
            *m = b.norm();
        }
        each(&magnitudes);
        start += hop;
    }
}

const ONSET_SIZE: usize = 1024;
const ONSET_HOP: usize = 256;
pub const MIN_BPM: f64 = 70.0;
pub const MAX_BPM: f64 = 180.0;

/// How much energy appears in each frame, in the whole spectrum and in the kick drum range.
fn onsets(mono: &[f32], rate: f32) -> [Vec<f32>; 2] {
    let kick = (150.0 * ONSET_SIZE as f32 / rate) as usize;
    let mut last = vec![0.0f32; ONSET_SIZE / 2];
    let mut flux = [const { Vec::new() }; 2];
    spectra(mono, ONSET_SIZE, ONSET_HOP, |magnitudes| {
        let mut sums = [0.0; 2];
        for (i, (m, last)) in magnitudes.iter().zip(&mut last).enumerate() {
            let level = (1.0 + 10.0 * m).ln();
            let rise = (level - *last).max(0.0);
            sums[0] += rise;
            if i <= kick {
                sums[1] += rise;
            }
            *last = level;
        }
        for (flux, sum) in flux.iter_mut().zip(sums) {
            flux.push(sum);
        }
    });
    flux.map(level_out)
}

/// Removes the slow changes, leaving the hits.
fn level_out(mut flux: Vec<f32>) -> Vec<f32> {
    if let Some(first) = flux.first_mut() {
        *first = 0.0;
    }
    // Mean of about a third of a second around each frame.
    const HALF: usize = 28;
    let mut sums = Vec::with_capacity(flux.len() + 1);
    sums.push(0.0f64);
    for v in &flux {
        sums.push(sums[sums.len() - 1] + f64::from(*v));
    }
    (0..flux.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(HALF), (i + HALF).min(flux.len()));
            (f64::from(flux[i]) - (sums[b] - sums[a]) / (b - a) as f64).max(0.0) as f32
        })
        .collect()
}

const BINS: usize = 64;

/// Folds the onsets over one beat. Returns how strongly they gather and where, from 0 to 1.
/// `near` limits the search to a tenth of a beat around a phase.
fn fold(onsets: &[f32], beat: f64, near: Option<f64>) -> (f64, f64) {
    let mut bins = [0.0f64; BINS];
    let step = 1.0 / beat;
    for (i, v) in onsets.iter().enumerate() {
        let phase = (i as f64 * step).fract();
        bins[(phase * BINS as f64) as usize % BINS] += f64::from(*v);
    }
    let get = |i: isize| bins[i.rem_euclid(BINS as isize) as usize];
    let around = |i: usize| (-2..=2).map(|k| get(i as isize + k)).sum::<f64>();
    let allowed = |i: &usize| {
        near.is_none_or(|phase| {
            let gap = *i as f64 / BINS as f64 - phase;
            (gap - gap.round()).abs() < 0.1
        })
    };
    let best = (0..BINS)
        .filter(allowed)
        .max_by(|a, b| around(*a).total_cmp(&around(*b)))
        .unwrap_or(0);
    let total: f64 = bins.iter().sum();
    let center: f64 = (-2..=2).map(|k| get(best as isize + k) * k as f64).sum::<f64>() / around(best).max(1e-9);
    (
        around(best) / total.max(1e-9),
        ((best as f64 + center + 0.5) / BINS as f64).rem_euclid(1.0),
    )
}

fn grid(mono: &[f32], rate: f32) -> Option<Grid> {
    let [onsets, kicks] = onsets(mono, rate);
    let fps = f64::from(rate) / ONSET_HOP as f64;
    // Less than 4 s has no tempo worth telling.
    if (onsets.len() as f64) < 4.0 * fps || onsets.iter().all(|v| *v < 1e-3) {
        return None;
    }
    let auto = |hits: &[f32], lag: f64| {
        let i = lag as usize;
        let t = (lag - i as f64) as f32;
        let ahead = hits.get(i..).unwrap_or(&[]);
        let sum: f64 = hits
            .iter()
            .zip(ahead.windows(2))
            .map(|(a, w)| f64::from(a * (w[0] + (w[1] - w[0]) * t)))
            .sum();
        sum / ahead.len().max(1) as f64
    };
    // Rough tempo: repeats at one, two and four beats, leaning a little towards common dance tempos.
    let powers = [&onsets, &kicks].map(|hits| (hits, auto(hits, 0.0).max(1e-9)));
    let score = |bpm: f64| {
        let beat = fps * 60.0 / bpm;
        let lean = (-0.5 * ((bpm / 122.0).log2() / 0.9).powi(2)).exp();
        let repeats = |(hits, power): &(&Vec<f32>, f64)| {
            [1.0, 2.0, 4.0].iter().map(|n| auto(hits, beat * n)).sum::<f64>() / power
        };
        powers.iter().map(repeats).sum::<f64>() * lean
    };
    let steps = ((MAX_BPM - MIN_BPM) * 2.0) as usize;
    let scores: Vec<(f64, f64)> = (0..=steps)
        .map(|i| MIN_BPM + i as f64 * 0.5)
        .map(|bpm| (bpm, score(bpm)))
        .collect();
    let mut peaks: Vec<_> = (0..scores.len())
        .filter(|&i| {
            let near = &scores[i.saturating_sub(4)..(i + 5).min(scores.len())];
            near.iter().all(|s| s.1 <= scores[i].1)
        })
        .map(|i| scores[i])
        .collect();
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
    // Fine tempo: the one that stacks every beat of the track on the same spot.
    let refine = |around: f64, reach: f64, step: f64| {
        let n = (reach / step) as i32;
        (-n..=n)
            .map(|i| around + f64::from(i) * step)
            .map(|bpm| (bpm, fold(&onsets, fps * 60.0 / bpm, None).0))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((around, 0.0))
    };
    let (mut bpm, strength, _) = peaks
        .iter()
        .take(6)
        .map(|&(rough, score)| {
            let (bpm, _) = refine(rough, 1.0, 0.02);
            let (bpm, strength) = refine(bpm, 0.03, 0.002);
            (bpm, strength, score * strength.sqrt())
        })
        .max_by(|a, b| a.2.total_cmp(&b.2))?;
    // Most music is made at a whole tempo.
    let whole = bpm.round();
    if (bpm - whole).abs() < 0.06 && fold(&onsets, fps * 60.0 / whole, None).0 > strength * 0.97 {
        bpm = whole;
    }
    let beat = 60.0 / bpm;
    // The kick tells the beat from the off-beat, the whole spectrum tells its exact time.
    let has_kick = kicks.iter().any(|v| *v > 1e-3);
    let kick = has_kick.then(|| fold(&kicks, fps * beat, None).1);
    let phase = fold(&onsets, fps * beat, kick).1;
    // A frame reports a hit once it is well inside the window.
    let late = (ONSET_SIZE as f64 * 0.72) / f64::from(rate);
    let first = (phase * beat + late).rem_euclid(beat);
    Some(Grid { bpm, first })
}

/// 0-11 are the major keys from C up, 12-23 the minor ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key(pub u8);

const NOTES: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

impl Key {
    pub fn new(index: u8) -> Option<Self> {
        (index < 24).then_some(Self(index))
    }

    fn minor(self) -> bool {
        self.0 >= 12
    }

    /// `Am`, `C`...
    pub fn name(self) -> String {
        let note = NOTES[usize::from(self.0 % 12)];
        if self.minor() {
            format!("{note}m")
        } else {
            note.to_owned()
        }
    }

    /// Hour on the Camelot wheel, 1 to 12.
    pub fn hour(self) -> u8 {
        // Minor keys share the hour of their relative major, three semitones up.
        let major = if self.minor() { self.0 + 3 } else { self.0 } % 12;
        // A fifth up is one hour more, C is 8.
        (major * 7 + 7) % 12 + 1
    }

    pub fn camelot(self) -> String {
        format!("{}{}", self.hour(), if self.minor() { 'A' } else { 'B' })
    }

    pub fn shifted(self, semitones: i32) -> Self {
        let note = (i32::from(self.0 % 12) + semitones).rem_euclid(12) as u8;
        Self(note + if self.minor() { 12 } else { 0 })
    }

    /// Fewest semitones that make it mix with another key.
    pub fn shift_to(self, other: Self) -> i32 {
        let steps = (0..=6).flat_map(|n| [n, -n]);
        steps
            .into_iter()
            .find(|n| self.shifted(*n).mixes_with(other))
            .unwrap_or(0)
    }

    /// Same key, relative major or minor, or one hour away.
    pub fn mixes_with(self, other: Self) -> bool {
        let gap = (self.hour() + 12 - other.hour()) % 12;
        gap == 0 || (self.minor() == other.minor() && (gap == 1 || gap == 11))
    }
}

/// Krumhansl-Kessler profiles.
const MAJOR: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

fn correlation(a: &[f32; 12], b: impl Fn(usize) -> f32) -> f32 {
    let mean = |f: &dyn Fn(usize) -> f32| (0..12).map(f).sum::<f32>() / 12.0;
    let (ma, mb) = (mean(&|i| a[i]), mean(&b));
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (i, x) in a.iter().enumerate() {
        let (x, y) = (x - ma, b(i) - mb);
        ab += x * y;
        aa += x * x;
        bb += y * y;
    }
    ab / (aa * bb).sqrt().max(1e-9)
}

fn key(mono: &[f32], rate: f32) -> Option<Key> {
    // Notes live below 2 kHz: average four samples into one, so the FFT tells semitones apart.
    let slow: Vec<f32> = mono
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| c.iter().sum::<f32>() / 4.0)
        .collect();
    let rate = rate / 4.0;
    const SIZE: usize = 8192;
    let bins: Vec<Option<usize>> = (0..SIZE / 2)
        .map(|i| {
            let freq = i as f32 * rate / SIZE as f32;
            (80.0..2000.0).contains(&freq).then(|| {
                let note = 69.0 + 12.0 * (freq / 440.0).log2();
                (note.round() as usize) % 12
            })
        })
        .collect();
    let mut chroma = [0.0f32; 12];
    spectra(&slow, SIZE, SIZE / 2, |magnitudes| {
        let mut frame = [0.0f32; 12];
        let loudest = magnitudes.iter().copied().fold(0.0, f32::max);
        for i in 1..magnitudes.len() - 1 {
            let m = magnitudes[i];
            // Only clear peaks: the rest is noise, drums and the skirts of the window.
            if let Some(note) = bins[i]
                && m > loudest * 0.1
                && m > magnitudes[i - 1]
                && m >= magnitudes[i + 1]
            {
                frame[note] += m.sqrt();
            }
        }
        let top = frame.iter().copied().fold(0.0, f32::max);
        if top > 0.5 {
            for (c, f) in chroma.iter_mut().zip(frame) {
                *c += f / top;
            }
        }
    });
    if chroma.iter().all(|c| *c == 0.0) {
        return None;
    }
    (0..24u8)
        .map(|k| {
            let profile = if k < 12 { &MAJOR } else { &MINOR };
            let tonic = usize::from(k % 12);
            (Key(k), correlation(profile, |i| chroma[(i + tonic) % 12]))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(key, _)| key)
}

fn wave(mono: &[f32], rate: f32) -> Vec<Column> {
    let pole = |freq: f32| 1.0 - (-TAU * freq / rate).exp();
    let (slow, fast) = (pole(200.0), pole(2000.0));
    let (mut low, mut mid) = ([0.0f32; 2], 0.0f32);
    let columns = mono.len() * WAVE_RATE / rate as usize;
    let mut out = Vec::with_capacity(columns);
    let mut start = 0;
    for column in 1..=columns {
        let end = (column as f64 * f64::from(rate) / WAVE_RATE as f64) as usize;
        let mut peaks = [0.0f32; 3];
        for x in &mono[start..end.min(mono.len())] {
            low[0] += (x - low[0]) * slow;
            low[1] += (low[0] - low[1]) * slow;
            mid += (x - mid) * fast;
            for (peak, v) in peaks.iter_mut().zip([low[1], mid - low[1], x - mid]) {
                *peak = peak.max(v.abs());
            }
        }
        out.push(peaks.map(|p| (p.min(1.0) * 255.0) as u8));
        start = end;
    }
    out
}

/// Tempo from the times of some taps, in seconds.
pub fn tap_bpm(taps: &[f64]) -> Option<f64> {
    let (first, last) = (taps.first()?, taps.last()?);
    (taps.len() >= 4 && last > first).then(|| 60.0 * (taps.len() - 1) as f64 / (last - first))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    /// Kicks on the beat, hats between them and a chord.
    fn song(bpm: f64, first: f64, seconds: f64, chord: &[f32]) -> Audio {
        let n = (seconds * f64::from(RATE)) as usize;
        let beat = 60.0 / bpm;
        let mut noise = 1u32;
        let frames = (0..n).map(|i| {
            let t = i as f64 / f64::from(RATE);
            let since = |offset: f64| (t - first - offset).rem_euclid(beat) as f32;
            let kick = since(0.0);
            let mut x = (TAU * (50.0 * kick + 8.0 * (1.0 - (-kick * 30.0).exp()))).sin() * (-kick * 12.0).exp();
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let hat = since(beat / 2.0);
            x += (noise as f32 / u32::MAX as f32 - 0.5) * (-hat * 60.0).exp() * 0.3;
            for f in chord {
                x += (TAU * f * t as f32).sin() * 0.08;
            }
            [x * 0.6; 2]
        });
        Audio::new(RATE, frames)
    }

    #[test]
    fn keys_are_moved_to_mix() {
        let (c, am, fs) = (Key(0), Key(21), Key(6));
        assert_eq!((c.shifted(-1).name(), am.shifted(4).name()), ("B".into(), "Dbm".into()));
        assert_eq!(c.shift_to(am), 0);
        for from in 0..24 {
            for to in 0..24 {
                let by = Key(from).shift_to(Key(to));
                assert!(Key(from).shifted(by).mixes_with(Key(to)), "{from} {to} {by}");
            }
        }
        assert_eq!(fs.shift_to(c).abs(), 1);
    }

    #[test]
    fn finds_tempo_and_beat() {
        for (bpm, first) in [(128.0, 0.2), (92.0, 0.05), (174.0, 0.11), (123.45, 0.3)] {
            let grid = analyze(&song(bpm, first, 60.0, &[])).grid.unwrap();
            assert!((grid.bpm - bpm).abs() < 0.02, "{bpm}: {}", grid.bpm);
            let off = grid.beats_at(first);
            let off = (off - off.round()) * grid.beat();
            assert!(off.abs() < 0.008, "{bpm}: {off} s off");
        }
    }

    #[test]
    fn silence_has_no_tempo_or_key() {
        let silence = Audio::new(RATE, vec![[0.0; 2]; 10 * RATE as usize]);
        let a = analyze(&silence);
        assert!(a.grid.is_none() && a.key.is_none());
        assert_eq!(a.wave.len(), 10 * WAVE_RATE);
    }

    #[test]
    fn finds_the_key() {
        // A minor: A C E over D and E. C major: C E G over F and B.
        let minor = [220.0, 261.63, 329.63, 440.0, 146.83];
        let major = [261.63, 329.63, 392.0, 523.25, 174.61, 246.94];
        assert_eq!(analyze(&song(120.0, 0.0, 20.0, &minor)).key.unwrap().name(), "Am");
        assert_eq!(analyze(&song(120.0, 0.0, 20.0, &major)).key.unwrap().name(), "C");
    }

    #[test]
    fn camelot_wheel() {
        let camelot = |k: u8| Key(k).camelot();
        // C, Am, G, F#m, B, Abm.
        assert_eq!(
            [0, 21, 7, 18, 11, 20].map(camelot),
            ["8B", "8A", "9B", "11A", "1B", "1A"]
        );
        let all: std::collections::HashSet<_> = (0..24).map(camelot).collect();
        assert_eq!(all.len(), 24);
        assert!(Key(0).mixes_with(Key(21)) && Key(0).mixes_with(Key(7)) && Key(0).mixes_with(Key(5)));
        assert!(!Key(0).mixes_with(Key(2)) && !Key(0).mixes_with(Key(16)));
        // 12B and 1B are neighbors.
        assert!(Key(4).mixes_with(Key(11)));
    }

    #[test]
    fn wave_splits_bands() {
        let tone = |freq: f32| {
            Audio::new(
                RATE,
                (0..RATE).map(|i| [(TAU * freq * i as f32 / RATE as f32).sin(); 2]),
            )
        };
        let column = |freq| wave(&tone(freq).iter().map(|f| f[0]).collect::<Vec<_>>(), 44_100.0)[75];
        let (bass, treble) = (column(50.0), column(10_000.0));
        assert!(bass[0] > 200 && bass[2] < 30, "{bass:?}");
        assert!(treble[0] < 10 && treble[2] > 200, "{treble:?}");
    }

    #[test]
    fn loudness_is_the_one_of_the_standard() {
        let tone = |rate: u32, level: f32| {
            let frames = (0..10 * rate).map(move |i| [(TAU * 997.0 * i as f32 / rate as f32).sin() * level; 2]);
            frames.collect::<Vec<_>>()
        };
        for rate in [44_100, 48_000] {
            // A tone of 997 Hz in both channels measures its own peak.
            let mut frames = tone(rate, 0.1);
            let found = loudness(&Audio::new(rate, frames.clone())).unwrap();
            assert!((found + 20.0).abs() < 0.1, "{found}");
            // The silences do not count.
            frames.extend(vec![[0.0; 2]; 20 * rate as usize]);
            let found = loudness(&Audio::new(rate, frames)).unwrap();
            assert!((found + 20.0).abs() < 0.2, "{found}");
        }
        assert_eq!(loudness(&Audio::new(RATE, vec![[0.0; 2]; 100_000])), None);
    }

    #[test]
    fn taps() {
        assert_eq!(tap_bpm(&[0.0, 0.5, 1.0]), None);
        assert_eq!(tap_bpm(&[0.0, 0.5, 1.0, 1.5]), Some(120.0));
        assert_eq!(tap_bpm(&[]), None);
    }
}
