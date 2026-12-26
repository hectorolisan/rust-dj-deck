// Synth soundtrack of the trailer: 120 BPM, F minor, 34 s. What the app does on screen is done to the sound too:
// solo of each stem, hot cues, roll, filter, echo, crusher and crossfader. Run: node scripts/soundtrack.mjs
// Also writes assets/waves.js, the level of each stem, so the waveforms on screen are the ones that sound.
import { writeFileSync } from "node:fs";

const SR = 44100, DUR = 34, N = SR * DUR, BEAT = 0.5, TAU = Math.PI * 2;

// Seeded noise, so every render is the same.
let seed = 4099;
const rnd = () => ((seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 4294967296) * 2 - 1;

const bus = () => ({ l: new Float32Array(N), r: new Float32Array(N), send: new Float32Array(N) });
const drums = bus(), bass = bus(), melody = bus(), vox = bus(), fx = bus();
const mtof = (m) => 440 * 2 ** ((m - 69) / 12);
const at = (t) => Math.round(t * SR);
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));

function put(b, i, l, r = l, send = 0) {
  if (i < 0 || i >= N) return;
  b.l[i] += l;
  b.r[i] += r;
  b.send[i] += (l + r) * 0.5 * send;
}

// RBJ biquad whose cutoff may move on every sample.
function biquad() {
  let x1 = 0, x2 = 0, y1 = 0, y2 = 0;
  return (x, type, f, q = 0.707) => {
    const w = (TAU * Math.min(f, SR * 0.45)) / SR, c = Math.cos(w), a = Math.sin(w) / (2 * q);
    const [b0, b1, b2] = type === "lp" ? [(1 - c) / 2, 1 - c, (1 - c) / 2] : type === "hp" ? [(1 + c) / 2, -1 - c, (1 + c) / 2] : [a, 0, -a];
    const y = (b0 * x + b1 * x1 + b2 * x2 + 2 * c * y1 - (1 - a) * y2) / (1 + a);
    x2 = x1; x1 = x; y2 = y1; y1 = y;
    return y;
  };
}
const saw = (ph) => 2 * (ph - Math.floor(ph + 0.5));

// ---------- drums ----------
function kick(t, g = 1) {
  for (let i = 0, ph = 0, s = at(t); i < SR * 0.42; i++) {
    const x = i / SR;
    ph += (TAU * (47 + 150 * Math.exp(-x / 0.03))) / SR;
    const v = Math.sin(ph) * Math.exp(-x / 0.19) + (i < 90 ? rnd() * 0.5 * (1 - i / 90) : 0);
    put(drums, s + i, Math.tanh(v * 1.8) * 0.85 * g);
  }
}
function clap(t, g = 1) {
  const f = biquad();
  for (let i = 0, s = at(t); i < SR * 0.3; i++) {
    const x = i / SR;
    const v = f(rnd(), "bp", 1500, 1.1) * (x < 0.03 ? Math.exp(-((x % 0.01) / 0.003)) : Math.exp(-(x - 0.03) / 0.08)) * 1.3 * g;
    put(drums, s + i, v * 0.9, v, 0.3);
  }
}
function hat(t, open, g = 1) {
  const f = biquad(), d = open ? 0.12 : 0.03;
  for (let i = 0, s = at(t); i < SR * d * 4; i++) {
    const v = f(rnd(), "hp", 8500) * Math.exp(-i / SR / d) * 0.34 * g;
    put(drums, s + i, v, v * (open ? 0.8 : 0.6));
  }
}
function roll(t0, t1, g = 1) {
  for (let k = 0; k < 16; k++) clap(t0 + (t1 - t0) * (1 - (1 - k / 16) ** 1.6), (0.2 + (0.7 * k) / 16) * g);
}

// ---------- tonal ----------
const CHORDS = [[53, 56, 60, 63], [49, 53, 56, 60], [56, 60, 63, 67], [51, 55, 58, 61]]; // Fm7 Dbmaj7 Abmaj7 Eb7
const ROOTS = [41, 37, 44, 39];
const bar = (t) => Math.floor(t / 2 + 1e-6) % 4;

function bassline(t0, t1) {
  const steps = [0, 3, 6, 10, 11, 14]; // sixteenths of a bar, never on top of the kick's body
  for (let b = t0; b < t1; b += 2) for (const [n, st] of steps.entries()) {
    const f = biquad(), t = b + (st * BEAT) / 4, note = mtof(ROOTS[bar(b)] - 12 + (n % 3 === 2 ? 12 : 0));
    for (let i = 0, ph = 0, s = at(t); i < SR * 0.26; i++) {
      const x = i / SR;
      ph += note / SR;
      const v = f(saw(ph) * 0.7 + Math.sin(TAU * ph) * 0.9, "lp", 160 + 1700 * Math.exp(-x / 0.05), 2) * Math.min(1, i / 80) * Math.exp(-x / 0.16) * 0.55;
      put(bass, s + i, v);
    }
  }
}
function stab(t, g = 1, long = 0.13, notes = CHORDS[bar(t)]) {
  const f = biquad();
  for (let i = 0, s = at(t); i < SR * long * 5; i++) {
    const x = i / SR;
    let v = 0;
    for (const m of notes) v += saw(mtof(m + 12) * x) + saw(mtof(m + 12.09) * x) + Math.sin(TAU * mtof(m + 24) * x);
    v = f(v, "lp", 700 + 5200 * Math.exp(-x / 0.06), 1.2) * Math.min(1, i / 40) * Math.exp(-x / long) * 0.075 * g;
    put(melody, s + i, v, v * 0.92, 0.6);
  }
}
function pluck(t, m, g = 1, pan = 0) {
  const f = biquad();
  for (let i = 0, ph = 0, s = at(t); i < SR * 0.3; i++) {
    const x = i / SR;
    ph += mtof(m) / SR;
    const v = f((ph % 1 < 0.4 ? 1 : -1) * 0.5 + saw(ph * 1.004) * 0.6, "lp", 700 + 5000 * Math.exp(-x / 0.05), 1.4) * Math.exp(-x / 0.1) * 0.15 * g;
    for (const [d, e] of [[0, 1], [0.375, 0.4], [0.75, 0.18]]) put(melody, s + i + at(d), v * e * (1 - pan), v * e * (1 + pan), 0.45);
  }
}
const RIFF = [[0, 3], [2, 2], [3, 1], [5, 3], [8, 0], [10, 2], [11, 3], [14, 1]];
function chords(t0, t1, g = 1) {
  for (let b = t0; b < t1; b += 2) {
    for (const st of [2, 5, 10, 13]) stab(b + (st * BEAT) / 4, g);
    for (const [st, n] of RIFF) pluck(b + (st * BEAT) / 4, CHORDS[bar(b)][n] + 24, g, st % 4 ? 0.35 : -0.35);
  }
}
// A voice: a buzz through the formants of a vowel that opens.
const VOWELS = [[[400, 1], [800, 0.6], [2600, 0.25]], [[750, 1], [1200, 0.8], [2700, 0.35]]];
function sing(t, m, long, g = 1) {
  const fs = [biquad(), biquad(), biquad()];
  for (let i = 0, ph = 0, s = at(t); i < SR * long; i++) {
    const x = i / SR, open = clamp(x / (long * 0.5));
    ph += (mtof(m) * (1 - 0.06 * Math.exp(-x / 0.03)) * (1 + 0.007 * Math.sin(TAU * 5.5 * x))) / SR;
    const src = saw(ph) + rnd() * 0.12;
    let v = 0;
    fs.forEach((f, k) => {
      const [a, b] = [VOWELS[0][k], VOWELS[1][k]];
      v += f(src, "bp", a[0] + (b[0] - a[0]) * open, 7) * (a[1] + (b[1] - a[1]) * open);
    });
    v *= Math.min(1, x / 0.02, (long - x) / 0.06) * 0.62 * g;
    put(vox, s + i, v, v * 0.95, 0.8);
    put(vox, s + i + at(0.375), v * 0.2, v * 0.32, 0.4);
  }
}
function voice(t0, t1) {
  const line = [[0, 3, 0.42], [3, 2, 0.2], [5, 3, 0.2], [8, 1, 0.6], [14, 2, 0.22]];
  for (let b = t0; b < t1; b += 2) for (const [st, n, long] of line) sing(b + (st * BEAT) / 4, CHORDS[bar(b)][n] + 12, long);
}
function pad(t0, t1, notes, g = 1, top = 1500) {
  const fl = biquad(), fr = biquad(), ph = new Float64Array(8);
  for (let i = 0, len = at(t1 - t0), s = at(t0); i < len; i++) {
    let l = 0, r = 0;
    notes.forEach((m, k) => {
      l += saw((ph[k] += mtof(m - 0.07) / SR));
      r += saw((ph[k + 4] += mtof(m + 0.07) / SR));
    });
    const e = Math.min(1, i / (SR * 0.02), (len - i) / (SR * 1.5)) * 0.07 * g;
    put(melody, s + i, fl(l, "lp", top) * e, fr(r, "lp", top) * e, 0.7);
  }
}

// ---------- effects of the film ----------
function impact(t, g = 1) {
  const f = biquad(), h = biquad();
  for (let i = 0, ph = 0, s = at(t); i < SR * 2.4; i++) {
    const x = i / SR;
    ph += (TAU * (33 + 70 * Math.exp(-x / 0.08))) / SR;
    const body = f(rnd(), "lp", 200 + 3200 * Math.exp(-x / 0.06)) * Math.exp(-x / 0.22);
    const crash = h(rnd(), "hp", 5200) * Math.exp(-x / 0.8) * 0.3;
    const v = (Math.tanh(Math.sin(ph) * Math.exp(-x / 0.8) * 1.8) * 0.8 + body * 1.1 + crash) * g;
    put(fx, s + i, v, v, 0.25);
  }
}
function riser(t0, t1, g = 1) {
  const f = biquad();
  for (let i = 0, ph = 0, len = at(t1 - t0), s = at(t0); i < len; i++) {
    const p = i / len;
    ph += (180 + 1700 * p * p) / SR;
    const v = (f(rnd(), "bp", 300 + 7000 * p * p, 2.2) * 1.3 + Math.sin(TAU * ph) * 0.1) * p * p * g;
    put(fx, s + i, v * (1 - 0.3 * p), v, 0.3);
  }
}
function whoosh(t, g = 1, d = 0.45) {
  const f = biquad();
  for (let i = 0, len = at(d), s = at(t - d * 0.6); i < len; i++) {
    const p = i / len, e = Math.sin(Math.PI * p);
    const v = f(rnd(), "bp", 400 + 5000 * e, 1.8) * e * e * 0.8 * g;
    put(fx, s + i, v * (1 - p), v * p);
  }
}
function tick(t, g = 1, freq = 3000) {
  const f = biquad();
  for (let i = 0, s = at(t); i < SR * 0.02; i++) put(fx, s + i, f(rnd(), "hp", freq) * Math.exp(-i / SR / 0.004) * 0.5 * g);
}
function pop(t, g = 1, base = 300) {
  for (let i = 0, ph = 0, s = at(t); i < SR * 0.15; i++) {
    const x = i / SR;
    ph += (TAU * (base + 900 * Math.exp(-x / 0.02))) / SR;
    put(fx, s + i, Math.sin(ph) * Math.exp(-x / 0.05) * 0.45 * g, undefined, 0.2);
  }
}
function ding(t, g = 1) {
  for (let i = 0, s = at(t); i < SR; i++) {
    const x = i / SR;
    const v = (Math.sin(TAU * 1396.9 * x) + 0.6 * Math.sin(TAU * 2093 * x) + 0.3 * Math.sin(TAU * 2793.8 * x)) * Math.exp(-x / 0.3) * 0.15 * g;
    put(fx, s + i, v, v, 0.6);
  }
}
// The sounds of the sampler of the app, from sounds.rs.
function airhorn(t, g = 1) {
  const harm = [0.3, 0.8, 0.35, 1, 0.7, 0.6, 0.65, 0.9, 0.7, 0.45, 0.42, 0.38, 0.33, 0.3, 0.24, 0.22, 0.2, 0.16, 0.14, 0.12];
  const ph = [0, 0], long = 0.55;
  for (let i = 0, s = at(t); i < SR * long; i++) {
    const x = i / SR, bend = 1 + 0.24 * Math.exp(-x / 0.07) + 0.02 * Math.exp(-x / 0.5);
    const h = [300, 302.7].map((f, k) => {
      ph[k] += (f * bend * (1 + 0.02 * rnd())) / SR;
      return harm.reduce((a, level, n) => a + Math.sin(TAU * ph[k] * (n + 1)) * level, 0);
    });
    const e = Math.min(1, x / 0.004, (long - x) / 0.06) * 0.42 * g;
    put(fx, s + i, Math.tanh((h[0] + 0.7 * h[1]) * 0.2) * e, Math.tanh((h[1] + 0.7 * h[0]) * 0.2) * e, 0.35);
  }
}
function siren(t, g = 1) {
  for (let i = 0, ph = 0, s = at(t); i < SR * 0.5; i++) {
    const x = i / SR;
    ph += (1560 - 780 * Math.exp(-x / 0.13)) / SR;
    const v = saw(ph) * Math.min(1, x / 0.008, (0.5 - x) / 0.04) * 0.2 * g;
    put(fx, s + i, v, v, 0.5);
  }
}
function subdrop(t, g = 1) {
  for (let i = 0, ph = 0, s = at(t); i < SR * 1.2; i++) {
    const x = i / SR;
    ph += (40 + 73 * Math.exp(-x / 0.4)) / SR;
    put(fx, s + i, Math.tanh(Math.sin(TAU * ph) * 1.6) * Math.min(1, x / 0.004, (1.2 - x) / 0.3) * 0.7 * g);
  }
}

// ---------- arrangement: the times are the ones of index.html ----------
for (let t = 4; t < 28.4; t += BEAT) kick(t);
for (let t = 4.5; t < 28.4; t += 2 * BEAT) clap(t, 0.75);
for (let t = 4; t < 28.4; t += BEAT / 2) hat(t, Math.round(t * 4) % 2 === 1, Math.round(t * 4) % 2 ? 0.75 : 0.45);
bassline(4, 28);
chords(4, 28);
voice(8, 28);

const press = [0.35, 1.05, 1.35, 2.2]; // the two lines being typed
for (let k = 0; k < 9; k++) tick(press[0] + ((press[1] - press[0]) * k) / 9, 0.8);
for (let k = 0; k < 14; k++) tick(press[2] + ((press[3] - press[2]) * k) / 14, 0.8);
impact(0, 0.12);
pop(2.6, 0.8, 200);
tick(3.5, 1.6, 1200); pop(3.5, 1, 420);
impact(4, 0.9);
for (let k = 0; k < 8; k++) pop(4.75 + k * 0.125, 0.35, 400 + k * 90); // lights of the board
riser(6, 8, 0.8); roll(7, 7.95, 0.6);
impact(8, 1);
whoosh(10, 0.9); for (let k = 0; k < 3; k++) clap(10.17 + k * 0.25, 0.4); // the other deck, out of time
tick(10.75, 1.5, 1200); ding(11, 0.8);
whoosh(12, 1); whoosh(16, 0.9); impact(16, 0.4);
whoosh(18, 0.9); whoosh(20, 0.9);
for (let k = 0; k < 8; k++) tick(20.1 + k * 0.07, 0.7);
ding(21, 0.9);
for (const t of [22, 22.5, 23, 23.5]) { stab(t, 1.6, 0.18); whoosh(t, 0.5, 0.25); impact(t, 0.3); }
impact(24, 0.6);
airhorn(24.5, 0.9); siren(25, 0.9); subdrop(25.5, 1);
riser(24.25, 26, 0.55);
impact(26, 0.7);
whoosh(27, 0.8, 0.9); riser(27, 29, 0.8); roll(28, 28.95, 0.7);
impact(29, 1.2);
const END = [53, 56, 60, 67]; // the last chord, with its ninth
pad(29, 33.9, END, 1.5, 2200); stab(29, 2, 0.3, END);
for (const [k, m] of [72, 75, 79, 84, 79, 75, 72, 68].entries()) pluck(29.25 + k * 0.25, m + 12, 1 - k * 0.08, k % 2 ? 0.5 : -0.5);

// ---------- mix ----------
function reverb(input) {
  const run = (shift) => {
    const out = new Float32Array(N);
    for (const len of [1557, 1617, 1491, 1422, 1277, 1356].map((x) => x + shift)) {
      const buf = new Float32Array(len);
      for (let i = 0, p = 0, lp = 0; i < N; i++, p = (p + 1) % len) {
        const y = buf[p];
        lp = y * 0.7 + lp * 0.3;
        buf[p] = input[i] + lp * 0.84;
        out[i] += y * 0.07;
      }
    }
    for (const len of [225 + shift, 556 + shift]) {
      const buf = new Float32Array(len);
      for (let i = 0, p = 0; i < N; i++, p = (p + 1) % len) {
        const b = buf[p], y = b - out[i];
        buf[p] = out[i] + b * 0.5;
        out[i] = y;
      }
    }
    return out;
  };
  return [run(0), run(23)];
}

// Solo of each stem, one second each, from 12 to 16.
const SOLO = [[vox, 12], [melody, 13], [bass, 14], [drums, 15]];
const stems = [drums, bass, melody, vox];
const duck = new Float32Array(N).fill(1);
for (let t = 4; t < 28.4; t += BEAT) {
  if (t >= 12 && t < 15) continue; // no kick to make room for
  for (let i = 0, s = at(t); i < SR * BEAT; i++) duck[s + i] = 1 - 0.7 * Math.exp(-i / SR / 0.08);
}
const send = new Float32Array(N), dry = [new Float32Array(N), new Float32Array(N)];
for (const b of stems) {
  const start = SOLO.find((s) => s[0] === b)[1];
  for (let i = 0; i < N; i++) {
    const t = i / SR;
    let g = 1;
    if (t >= 12 && t < 16) g = clamp(Math.min((t - start) / 0.004, (start + 1 - t) / 0.02)) * (b === drums || b === bass ? 1.1 : 1.6);
    if (b !== drums) g *= duck[i];
    dry[0][i] += b.l[i] * g;
    dry[1][i] += b.r[i] * g;
    send[i] += b.send[i] * g;
  }
}
for (let i = 0; i < N; i++) send[i] += fx.send[i];
const verb = reverb(send);

// The decks: what the app does to the sound.
const mix = [0, 1].map((c) => {
  const src = dry[c], out = Float32Array.from(src);
  // Cold open: the record starts to turn, 3.5 to 4.
  for (let i = at(3.5), pos = 8; i < at(4); i++) {
    const p = (i / SR - 3.5) / 0.5;
    pos += p ** 1.5 / SR;
    out[i] = src[Math.floor(pos * SR)] * Math.min(1, p * 3) * 0.8;
  }
  // The filter opens under the board.
  const f = biquad();
  for (let i = at(4); i < at(8); i++) out[i] = f(src[i], "lp", 260 * 60 ** (((i / SR - 4) / 4) ** 1.7), 1.1);
  // Hot cues: four jumps, then a roll that gets shorter.
  [8, 9.5, 10.75, 8.5].forEach((from, k) => {
    for (let i = 0; i < at(0.25); i++) out[at(16 + k * 0.25) + i] = src[at(from) + i] * Math.min(1, i / 60, (at(0.25) - i) / 60);
  });
  for (const [a, b, len] of [[17, 17.5, 0.25], [17.5, 17.75, 0.125], [17.75, 18, 0.0625]]) {
    const n = at(len);
    for (let i = at(a); i < at(b); i++) {
      const k = (i - at(a)) % n;
      out[i] = src[at(9.5) + k] * 0.62 * Math.min(1, k / 40, (n - k) / 40);
    }
  }
  // Filter down and up, echo of one beat, crusher.
  const g = biquad();
  for (let i = at(18); i < at(19); i++) out[i] = g(src[i], "lp", 200 * 90 ** Math.abs(Math.cos(Math.PI * (i / SR - 18))) , 2.2);
  const n = at(0.1875);
  for (let i = at(19); i < at(19.5); i++) out[i] = (i < at(19.12) ? src[i] : 0) + (i - n >= at(19) ? out[i - n] * 0.62 : 0);
  for (let i = at(19.5), held = 0; i < at(20); i++) {
    if ((i - at(19.5)) % 9 === 0) held = Math.round(src[i] * 5) / 5;
    out[i] = held * 0.85;
  }
  // The crossfader takes the sound from one side to the other.
  for (let i = at(26); i < at(29); i++) {
    const side = fader(i / SR) * 2 - 1;
    out[i] *= 1 + (c ? side : -side) * 0.45;
  }
  return out;
});
/** Place of the crossfader of the outro, from 0 (A) to 1 (B). Same as in index.html. */
function fader(t) {
  const s = (a, b) => { const p = clamp((t - a) / (b - a)); return p * p * (3 - 2 * p); };
  return s(26.4, 27.3) - 0.5 * s(27.9, 28.6);
}

const out = [new Float32Array(N), new Float32Array(N)];
for (const c of [0, 1]) for (let i = 0; i < N; i++) {
  const t = i / SR, wet = t >= 19 && t < 20 ? 0.3 : 1;
  out[c][i] = Math.tanh((mix[c][i] + (c ? fx.r : fx.l)[i] * 0.9 + verb[c][i] * wet) * 0.62) * clamp((DUR - t) / 0.6);
}
const peak = out.reduce((a, ch) => ch.reduce((b, x) => Math.max(b, Math.abs(x)), a), 0);

const data = Buffer.alloc(44 + N * 4);
data.write("RIFF", 0); data.writeUInt32LE(36 + N * 4, 4); data.write("WAVEfmt ", 8); data.writeUInt32LE(16, 16);
data.writeUInt16LE(1, 20); data.writeUInt16LE(2, 22); data.writeUInt32LE(SR, 24); data.writeUInt32LE(SR * 4, 28);
data.writeUInt16LE(4, 32); data.writeUInt16LE(16, 34); data.write("data", 36); data.writeUInt32LE(N * 4, 40);
for (let i = 0; i < N; i++) for (const c of [0, 1]) data.writeInt16LE(Math.round((out[c][i] / peak) * 0.84 * 32767), 44 + i * 4 + c * 2);
writeFileSync(new URL("../assets/soundtrack.wav", import.meta.url), data);

// Peaks from 0 to 99, 150 per second.
const RATE = 150;
const peaks = (ch) => {
  const v = Array.from({ length: DUR * RATE }, (_, k) => {
    let m = 0;
    for (let i = Math.floor((k * SR) / RATE); i < ((k + 1) * SR) / RATE && i < N; i++) m = Math.max(m, Math.abs(ch[i]));
    return m;
  });
  const top = Math.max(...v);
  return v.map((x) => Math.round((x / top) * 99));
};
const waves = { rate: RATE, drums: peaks(drums.l), bass: peaks(bass.l), melody: peaks(melody.l), vocals: peaks(vox.l), mix: peaks(out[0]) };
writeFileSync(new URL("../assets/waves.js", import.meta.url), `// Made by scripts/soundtrack.mjs\nwindow.WAVES = ${JSON.stringify(waves)};\n`);
console.log("soundtrack.wav and waves.js,", DUR, "s, peak", peak.toFixed(2));
