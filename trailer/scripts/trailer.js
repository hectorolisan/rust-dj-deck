// Everything that moves. `draw(t)` paints what depends only on the time (canvases, camera, interface);
// GSAP does the entrances. The times match scripts/soundtrack.mjs.
const tl = gsap.timeline({ paused: true });
const $ = (s) => document.querySelector(s);
const $$ = (s) => [...document.querySelectorAll(s)];
const V = $("#root").classList.contains("v"); // vertical, for phones
const [W, H] = V ? [1080, 1920] : [1920, 1080];
const CX = W / 2;
for (const c of ["#dots", "#flat", "#fxc", "#hor"]) Object.assign($(c), { width: W, height: H });
const A = "#00bcff", B = "#ff637e", GREEN = "#05df72", MUTED = "#a1a1aa", FG = "#ededef";
const CUES = ["#ff6467", "#ff8904", "#fdc700", "#05df72", "#00d3f2", "#7c86ff", "#c27aff", "#fb64b6"];
const TAU = Math.PI * 2;

const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const span = (t, a, b) => clamp((t - a) / (b - a));
const smooth = (p) => p * p * (3 - 2 * p);
const out = (p) => (p >= 1 ? 1 : 1 - 2 ** (-10 * p));
const inout = (p) => (p < 0.5 ? 4 * p ** 3 : 1 - (2 - 2 * p) ** 3 / 2);
const mix = (a, b, p) => a + (b - a) * p;
const beat = (t) => Math.exp(-(t % 0.5) / 0.13); // 1 on each kick
let seed = 7;
const rnd = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let x = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  x = (x + Math.imul(x ^ (x >>> 7), 61 | x)) ^ x;
  return ((x ^ (x >>> 14)) >>> 0) / 4294967296;
};

/** Level of a stem at a time, from 0 to 1. */
function level(name, t) {
  const v = WAVES[name], x = clamp(t * WAVES.rate, 0, v.length - 2), i = Math.floor(x);
  return mix(v[i], v[i + 1], x - i) / 99;
}
const song = (t) => 8 + (((t % 8) + 8) % 8); // the eight seconds that repeat
const trackA = (t) => { const s = song(t); return [Math.max(level("drums", s), 0.55 * level("bass", s), 0.35 * level("vocals", s)), 0.3 * Math.max(level("melody", s), level("vocals", s)) + 0.12 * level("drums", s)]; };
const trackB = (t) => { const s = song(t + 4); return [Math.max(0.95 * level("drums", s), 0.7 * level("bass", s)), 0.34 * level("melody", s) + 0.1 * level("drums", s)]; };

/** Mirrored shape around `y`. */
function shape(c, x0, x1, y, h, f, color, step = 2) {
  c.beginPath();
  for (let x = x0; x <= x1; x += step) c.lineTo(x, y - Math.max(0.6, f(x) * h));
  for (let x = x1; x >= x0; x -= step) c.lineTo(x, y + Math.max(0.6, f(x) * h));
  c.fillStyle = color;
  c.fill();
}

function el(parent, cls, css, html = "") {
  const e = document.createElement("div");
  e.className = cls;
  e.style.cssText = css;
  e.innerHTML = html;
  parent.appendChild(e);
  return e;
}

// ---------------- backdrop ----------------
const dots = $("#dots").getContext("2d");
/** Place of the crossfader, from 0 (A) to 1 (B). Same as in the soundtrack. */
const fader = (t) => smooth(span(t, 26.4, 27.3)) - 0.5 * smooth(span(t, 27.9, 28.6));

function backdrop(t) {
  const c = dots, split = t >= 26;
  if (split) {
    const x = (V ? mix(1010, 70, fader(t)) : mix(1800, 120, fader(t))) * smooth(span(t, 25.9, 26.2)) + CX * (1 - smooth(span(t, 25.9, 26.2)));
    c.fillStyle = A; c.fillRect(0, 0, W, H);
    c.fillStyle = B; c.beginPath(); c.moveTo(x + 90, 0); c.lineTo(W, 0); c.lineTo(W, H); c.lineTo(x - 90, H); c.fill();
  } else {
    const g = c.createLinearGradient(0, 0, W, H);
    g.addColorStop(0, "#00b8ff"); g.addColorStop(0.5, "#8088dc"); g.addColorStop(1, "#ff5872");
    c.fillStyle = g; c.fillRect(0, 0, W, H);
  }
  const S = 56, off = (t * 44) % S, wave = (t % 0.5) * 2900, fall = 1 - (t % 0.5) * 1.7;
  c.fillStyle = split ? "rgba(0,0,0,.2)" : "rgba(24,24,120,.34)";
  c.beginPath();
  for (let y = -S; y < H + S; y += S) for (let x = -S; x < W + S; x += S) {
    const px = x - off + S, py = y + off * 0.5;
    const d = Math.hypot(px - CX, py - H / 2);
    const r = 8.5 + 13 * Math.max(0, fall) * Math.exp(-(((d - wave) / 150) ** 2));
    c.moveTo(px + r, py);
    c.arc(px, py, r, 0, TAU);
  }
  c.fill();
}

// ---------------- S1: paused (0-4) ----------------
const flat = $("#flat").getContext("2d");
function cold(t) {
  const c = flat;
  c.clearRect(0, 0, W, H);
  const wake = span(t, 3.5, 4.1), y = V ? 980 : 620;
  const g = c.createLinearGradient(0, 0, W, 0);
  g.addColorStop(0, A); g.addColorStop(0.5, "#fff"); g.addColorStop(1, B);
  // Each key typed gives the line a small hit.
  const hit = (x) => 0.02 + 0.1 * Math.exp(-(((x - CX) / 260) ** 2)) * level("mix", t) * (t < 2.5 ? 3 : 0);
  shape(c, 0, W, y, 230, (x) => {
    const d = Math.abs(x - CX) / CX;
    return wake > d * 0.7 ? hit(x) + wake ** 2 * trackA(8 + (x - CX) / 420 + wake ** 2)[0] : hit(x) * (0.5 + 0.5 * Math.sin(x * 0.09 + t * 30));
  }, g, 3);
}
function type(line, parts, t0, t1) {
  const chars = [];
  for (const [text, cls] of parts) for (const ch of text) {
    const s = document.createElement("span");
    s.className = "ch " + cls;
    s.textContent = ch;
    line.appendChild(s);
    chars.push(s);
  }
  chars.forEach((s, k) => tl.set(s, { display: "inline" }, t0 + ((t1 - t0) * k) / chars.length));
}
type($("#l1"), [["Tu música", ""]], 0.35, 1.05);
type($("#l2"), [["está en ", ""], ["pausa", "px"], [".", ""]], 1.35, 2.2);
tl.fromTo(".lines", { scale: 1.1 }, { scale: 1, duration: 3.5, ease: "power1.out" }, 0);
tl.fromTo("#play", { opacity: 0, scale: 0.4, y: 90 }, { opacity: 1, scale: 1, y: 0, duration: 0.6, ease: "elastic.out(1, 0.5)" }, 2.6);
tl.to("#play", { scale: 0.86, duration: 0.09, ease: "power2.in" }, 3.41);
tl.set("#play", { backgroundColor: GREEN, borderColor: GREEN, color: "#000", boxShadow: "0 0 160px 20px rgba(5,223,114,.75)" }, 3.5);
tl.to("#play", { scale: 1.08, duration: 0.4, ease: "elastic.out(1.2, 0.4)" }, 3.5);
tl.to(".lines", { y: -60, opacity: 0, filter: "blur(18px)", duration: 0.35, ease: "power2.in" }, 3.6);
// The record starts: a hole opens on the button and lets the color in.
gsap.set("#s1", { webkitMaskImage: `radial-gradient(circle at ${CX}px ${V ? 1215 : 805}px, transparent var(--h), #000 calc(var(--h) + 3px))`, "--h": "-10px" });
tl.fromTo("#s1", { "--h": "-10px" }, { "--h": "1500px", duration: 0.55, ease: "power2.in" }, 3.95);
tl.to("#play", { scale: 5, opacity: 0, duration: 0.22, ease: "power2.in" }, 3.93);

// ---------------- S2: the board (4-8) ----------------
const JOG = [[330, 270], [1230, 270]];
const lights = [];
{
  const board = $("#board");
  for (let k = 7; k > 0; k--) el(board, "slab", `transform: translateZ(${-k * 7}px)`);
  let s = `<defs><radialGradient id="jg"><stop offset="0" stop-color="#26262c"/><stop offset=".75" stop-color="#121216"/><stop offset="1" stop-color="#2c2c34"/></radialGradient>
    <linearGradient id="top" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#1f1f26"/><stop offset="1" stop-color="#0c0c10"/></linearGradient></defs>
    <rect width="1560" height="800" rx="46" fill="url(#top)" stroke="#3a3a44" stroke-width="2"/>`;
  const label = (x, y, text, size = 15, fill = "#8b8b96") => (s += `<text x="${x}" y="${y}" font-size="${size}" fill="${fill}" text-anchor="middle" font-family="Geist">${text}</text>`);
  const key = (x, y, w, h, color, step, text) => {
    s += `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="12" fill="#1c1c22" stroke="#34343e" stroke-width="2"/>`;
    s += `<rect class="lit" data-step="${step}" x="${x}" y="${y}" width="${w}" height="${h}" rx="12" fill="${color}" opacity="0" style="filter: drop-shadow(0 0 16px ${color})"/>`;
    if (text) label(x + w / 2, y + h / 2 + 7, text, 19, "#fff");
  };
  const knob = (x, y, name, r = 27) => {
    s += `<circle cx="${x}" cy="${y}" r="${r}" fill="#24242b" stroke="#4a4a56" stroke-width="2"/><line x1="${x}" y1="${y - 6}" x2="${x}" y2="${y - r + 3}" stroke="#fff" stroke-width="4" stroke-linecap="round"/>`;
    label(x, y + r + 20, name, 13);
  };
  JOG.forEach(([x, y], d) => {
    const col = d ? B : A, x0 = d ? 990 : 90;
    s += `<circle class="lit" data-step="7" cx="${x}" cy="${y}" r="205" fill="none" stroke="${col}" stroke-width="10" opacity="0" style="filter: drop-shadow(0 0 22px ${col})"/>
      <circle cx="${x}" cy="${y}" r="194" fill="url(#jg)" stroke="#44444f" stroke-width="3"/><g class="jog" data-d="${d}" data-c="${x} ${y}">`;
    for (let k = 0; k < 60; k++) s += `<line x1="${x + 176 * Math.cos((k / 60) * TAU)}" y1="${y + 176 * Math.sin((k / 60) * TAU)}" x2="${x + 190 * Math.cos((k / 60) * TAU)}" y2="${y + 190 * Math.sin((k / 60) * TAU)}" stroke="#5a5a66" stroke-width="4"/>`;
    for (const r of [150, 128, 106, 84]) s += `<circle cx="${x}" cy="${y}" r="${r}" fill="none" stroke="#2f2f38" stroke-width="2"/>`;
    s += `<path d="M ${x} ${y - 160} A 160 160 0 0 1 ${x + 113} ${y - 113}" fill="none" stroke="${col}" stroke-width="12" stroke-linecap="round"/>
      <circle cx="${x}" cy="${y}" r="62" fill="#ededef"/><circle cx="${x}" cy="${y}" r="20" fill="#000"/></g>`;
    ["HOT CUE", "STEMS", "FX", "SAMPLER"].forEach((n, k) => label(x0 + 60 + k * 122, 518, n, 14));
    for (let k = 0; k < 4; k++) key(x0 + 5 + k * 122, 532, 110, 84, CUES[k], 3 + k);
    [["CUE", "#ff8904", 1], ["PLAY", GREEN, 2], ["SYNC", col, 0]].forEach(([n, c, st], k) => key(x0 + 5 + k * 163, 652, 151, 96, c, st, n));
    const fx = d ? 1505 : 55;
    s += `<rect x="${fx - 4}" y="150" width="8" height="300" rx="4" fill="#000"/><rect x="${fx - 22}" y="284" width="44" height="30" rx="7" fill="#d4d4d8"/>`;
    label(fx, 478, "TEMPO", 13);
  });
  [["GAIN", 90], ["HIGH", 185], ["LOW", 280], ["FILTER", 375]].forEach(([n, y]) => { knob(650, y, n); knob(910, y, n); });
  knob(780, 100, "BROWSER", 38);
  for (const x of [730, 830]) s += `<rect x="${x - 4}" y="210" width="8" height="270" rx="4" fill="#000"/><rect class="vol" x="${x - 26}" y="240" width="52" height="30" rx="7" fill="#d4d4d8"/>`;
  s += `<rect x="640" y="690" width="280" height="8" rx="4" fill="#000"/><rect id="bxf" x="764" y="664" width="32" height="60" rx="7" fill="#d4d4d8"/>`;
  label(780, 600, "Inpulse 200", 24, "#d4d4d8");
  const svg = el(board, "", "position: absolute; inset: 0; transform: translateZ(1px)", `<svg viewBox="0 0 1560 800">${s}</svg>`);
  lights.push(...svg.querySelectorAll(".lit"));
}
function board(t) {
  for (const e of lights) {
    const on = 4.75 + e.dataset.step * 0.125;
    const chase = e.dataset.step >= 3 && e.dataset.step < 7 ? 0.35 + 0.65 * (Math.floor(t * 8) % 4 === e.dataset.step - 3) : 0.72 + 0.28 * beat(t);
    e.setAttribute("opacity", t < on ? 0 : t < on + 0.1 ? 1 : t < 6 ? 0.9 : chase);
  }
  const turn = t < 5.6 ? 0 : (t - 5.6) ** 1.4 * 200;
  for (const e of $$("#board .jog")) e.setAttribute("transform", `rotate(${e.dataset.d === "1" ? -turn * 0.8 : turn} ${e.dataset.c})`);
  $("#bxf").setAttribute("x", 764 + 90 * Math.sin((t - 4) * 2.4));
}
{
  const [jx, jy] = JOG[0];
  gsap.set("#board", { transformOrigin: `${jx}px ${jy}px` });
  const pose = V
    ? [{ rotateX: 78, rotateZ: -90, z: -1500, x: 170, y: 1200 }, { rotateX: 34, rotateZ: -56, z: -120, x: 190, y: 455, scale: 0.67 }, { rotateX: 24, rotateZ: -36, rotateY: -10, x: 120, y: 385 }]
    : [{ rotateX: 78, rotateZ: -34, z: -1500, x: 0, y: 700 }, { rotateX: 36, rotateZ: -8, z: -330, x: 0, y: 30, scale: 1 }, { rotateX: 26, rotateZ: 7, rotateY: -9, x: 0, y: 0 }];
  const [left, top] = V ? [-240, 620] : [180, 170];
  tl.fromTo("#board", { rotateY: 0, scale: pose[1].scale, ...pose[0] }, { ...pose[1], duration: 1.1, ease: "expo.out" }, 4.05);
  tl.to("#board", { ...pose[2], duration: 2.05, ease: "sine.inOut" }, 5.15);
  // Into the wheel of the deck A, that ends in the middle of the screen.
  tl.to("#board", { rotateX: 0, rotateY: 0, rotateZ: V ? 50 : 100, z: 0, x: CX - left - jx, y: H / 2 - top - jy, scale: 17, duration: 0.78, ease: "power4.in" }, 7.22);
  tl.fromTo("#hail span", { opacity: 0, y: 90, rotateX: -80 }, { opacity: 1, y: 0, rotateX: 0, duration: 0.6, ease: "back.out(1.8)", stagger: 0.12 }, 4.5);
  tl.fromTo("#model", { opacity: 0, y: 50 }, { opacity: 1, y: 0, duration: 0.5, ease: "expo.out" }, 5.8);
  tl.to("#hail span, #model", { opacity: 0, y: -50, duration: 0.25, ease: "power2.in", stagger: 0.03 }, 7.15);
}

// ---------------- the interface ----------------
const ui = $("#ui");
const txt = (x, y, text, size, color = FG, cls = "") => el(ui, "t " + cls, `left:${x}px;top:${y}px;font-size:${size}px;color:${color}`, text);
const pad = (x, y, w, h, text, css = "") => el(ui, "p", `left:${x}px;top:${y}px;width:${w}px;height:${h}px;${css}`, text);
const card = (x, y, w, h) => el(ui, "c", `left:${x}px;top:${y}px;width:${w}px;height:${h}px`);
/** Canvas twice as dense, for when the camera comes close. */
function sheet(x, y, w, h, k = 2) {
  const c = document.createElement("canvas");
  c.width = w * k; c.height = h * k;
  c.style.cssText = `left:${x}px;top:${y}px;width:${w}px;height:${h}px`;
  ui.appendChild(c);
  const g = c.getContext("2d");
  g.scale(k, k);
  return g;
}
const tinted = (c, on) => (on ? `background:${c};border-color:${c};color:#000` : `background:${c}30;border-color:${c}aa`);

txt(8, 14, "Rust DJ Deck", 17, FG, "px");
txt(118, 14, "● Inpulse 200 MK2", 11, GREEN);
[["● Grabar", 1007, 77], ["✦ Asistente", 1093, 93], ["♫ Librería", 1194, 82], ["MIDI", 1284, 64], ["Ajustes", 1357, 82], ["Pantalla completa", 1447, 145]].forEach(([n, x, w]) => {
  const e = pad(x, 3, w, 25, n.replace("●", '<span style="color:#ff6467;display:contents">●</span>'), "border-radius:9px;flex-direction:row;gap:5px;font-size:13px");
  if (n.includes("Asis")) e.id = "assist";
});
el(ui, "", "position:absolute;left:0;top:30px;width:1600px;height:1px;background:#222");
card(8, 38, 1584, 62); card(8, 106, 1584, 62);
const waves = [sheet(8, 38, 1584, 62), sheet(8, 106, 1584, 62)];

const decks = [0, 1].map((d) => {
  const o = d * 936, col = d ? B : A;
  card(8 + o, 175, 648, 342);
  el(ui, "", `position:absolute;left:${19 + o}px;top:185px;width:40px;height:40px;border-radius:7px;background:linear-gradient(135deg,${d ? "#00d5be,#04222b" : "#9ae600,#16533a"})`);
  txt(67 + o, 195, d ? "Salt Lines" : "Mirador", 15);
  txt(67 + o, 215, d ? '<span style="color:#ff637e">4B</span>&nbsp; Ab &nbsp;Costa Vidrio' : '<span style="color:#00bcff">4A</span>&nbsp; Fm &nbsp;Costa Vidrio', 12, MUTED);
  const left = txt(559 + o, 195, "", 16, FG, "r"), done = txt(559 + o, 215, "", 11, MUTED, "r");
  const bpm = txt(646 + o, 194, "120.00", 22, col, "r px"), pct = txt(646 + o, 215, "+0.00 %", 11, MUTED, "r");
  bpm.style.transformOrigin = "100% 50%";
  left.style.fontFamily = done.style.fontFamily = pct.style.fontFamily = "Geist Mono";
  const over = sheet(19 + o, 231, 626, 34);
  pad(19 + o, 271, 188, 40, "CUE");
  pad(213 + o, 271, 188, 40, "PLAY", tinted(GREEN, true));
  const sync = pad(407 + o, 271, 188, 40, "SYNC<small>Beat</small>");
  ["LOOP<small>4 beats</small>", "1/2", "X2", "IN", "OUT"].forEach((n, k) => pad(19 + o + k * 116.5, 317, 110, 36, n));
  el(ui, "", `position:absolute;left:${19 + o}px;top:359px;width:472px;height:22px;border-radius:7px;background:#1c1c1d`);
  const bank = el(ui, "", `position:absolute;left:${21 + o}px;top:361px;width:64px;height:18px;border-radius:5px;background:#ededef`);
  const banks = ["Cues", "5-8", "Saltos", "Slicer", "Roll", "Loops", "Flip"].map((n, k) => txt(53 + o + k * 67.4, 370, n, 12, k ? MUTED : "#000", "m"));
  pad(497 + o, 359, 46, 22, "SLIP"); pad(549 + o, 359, 46, 22, "Q");
  const names = ["1", "2<small>Bajo</small>", "3", "4<small>Break</small>"];
  const cues = names.map((n, k) => pad(19 + o + k * 145.6, 387, 140, 36, n, tinted(CUES[k])));
  ["Voz", "Melodía", "Bajo", "Batería"].forEach((n, k) => pad(19 + o + k * 145.6, 429, 140, 36, n));
  ["Echo<small>1/2</small>", "Reverb", "Crush", "FX: todo"].forEach((n, k) => pad(19 + o + k * 145.6, 471, 140, 36, n));
  txt(623 + o, 277, "±8%", 11, MUTED, "m");
  el(ui, "", `position:absolute;left:${622 + o}px;top:294px;width:3px;height:180px;background:#2a2a2a`);
  const tempo = el(ui, "", `position:absolute;left:${612 + o}px;top:380px;width:23px;height:8px;border-radius:2px;background:#b4b4bb`);
  pad(601 + o, 485, 44, 22, "KEY");
  return { left, done, bpm, pct, over, sync, bank, banks, cues, names, tempo, col, o };
});

card(664, 175, 272, 342);
const mixer = sheet(664, 175, 272, 342);
[["GAIN", 706, 224], ["MASTER", 769, 224], ["HEADPHONES", 831, 224], ["GAIN", 893, 224], ["HIGH", 706, 297], ["HIGH", 893, 297], ["LOW", 706, 370], ["LOW", 893, 370], ["FILTER", 706, 443], ["FILTER", 893, 443], ["CUE", 751, 456], ["MIX", 805, 456]].forEach(([n, x, y]) => txt(x, y, n, 10, MUTED, "m"));
pad(743, 404, 52, 24, "🎧︎"); pad(805, 404, 52, 24, "🎧︎"); pad(819, 433, 38, 18, "SPLIT");
txt(683, 495, "A", 13, A, "m"); txt(917, 495, "B", 13, B, "m");
["Airhorn", "Siren", "Subdrop", "Sweep up", "+", "+", "+", "+"].forEach((n, k) => pad(8 + (k % 4) * 164 + (k > 3 ? 936 : 0), 524, 156, 24, n));

card(8, 554, 1584, 338);
pad(19, 566, 79, 23, "Todas (10)", "background:#2c2c33;font-size:13px");
["Historial", "Closing", "Friday warm-up"].forEach((n, k) => txt(29, 609 + k * 31, n, 13));
pad(19, 689, 174, 25, "Nueva playlist", "background:#0c0c0c;color:#a1a1aa;align-items:flex-start;padding-left:8px;font-size:13px");
pad(19, 721, 78, 24, "+ Carpeta", "font-size:13px"); pad(105, 721, 81, 24, "+ Archivos", "font-size:13px");
pad(217, 566, 1348, 24, "Buscar (Ctrl+F)", "background:#0c0c0c;color:#a1a1aa;align-items:flex-start;padding-left:8px;font-size:13px");
const COLS = [7, 42, 547, 912, 1032, 1082, 1162, 1232, 1302];
["#", "Título", "Artista", "Género", "Año", "Nota", "BPM", "Tono", "Tiempo"].forEach((n, k) => (txt(217 + COLS[k], 606, n, 11, MUTED).dataset.col = k));
// On a phone only some columns are on, like in the settings of the app, so that they can be read.
const TIGHT = [7, 42, 160, 0, 0, 0, 272, 330, 394], HIDDEN = [3, 4, 5];
const OK = "#05df72", NEAR = "#fdc700";
const SONGS = [
  ["Mirador", "Costa Vidrio", "Afro House", 2025, 5, "120.0", "4A Fm", "2:22", OK],
  ["Blue Static", "Kelpie Motor", "Techno", 2026, 4, "138.0", "9A Em", "3:22"],
  ["Salt Lines", "Costa Vidrio", "Deep House", 2025, 5, "124.0", "4B Ab", "3:32", NEAR],
  ["Night Bus 12", "Luma Pikes", "House", 2023, 4, "128.0", "11B A", "2:18"],
  ["Second Floor", "Luma Pikes", "Garage", 2021, 3, "132.0", "1A Abm", "2:10"],
  ["Low Orbit", "Kelpie Motor", "Tech House", 2022, 3, "121.0", "5A Cm", "2:12", NEAR],
  ["Copper Rain", "Nadir Oval", "Breaks", 2023, 4, "134.0", "7B F", "3:25"],
  ["Glass Harbor", "Nadir Oval", "House", 2024, 5, "122.0", "4A Fm", "3:29", OK],
  ["Paper Sun", "Ora Tenn", "Nu Disco", 2024, 4, "118.0", "3A Bbm", "3:39", NEAR],
];
const rows = SONGS.map(([title, artist, genre, year, stars, bpm, key, time, fit], k) => {
  const cells = [k + 1, title, artist, genre, year, "★".repeat(stars), bpm, key, time];
  const e = el(ui, "row", "", cells.map((v, n) => `<i data-col="${n}" style="left:${COLS[n]}px;color:${n === 1 ? FG : n === 5 ? "#ffb900" : n === 7 && fit ? fit : MUTED}">${v}</i>`).join(""));
  e.fit = fit;
  return e;
});
let tight = false;
function columns(on) {
  if (on === tight) return;
  tight = on;
  for (const e of ui.querySelectorAll("[data-col]")) {
    const n = +e.dataset.col;
    e.style.left = (e.tagName === "I" ? 0 : 217) + (on ? TIGHT : COLS)[n] + "px";
    e.style.display = on && HIDDEN.includes(n) ? "none" : "";
  }
}
const rings = CUES.slice(0, 4).map((c, k) => Object.assign(el(ui, "ring", `left:${19 + k * 145.6}px;top:387px;width:140px;height:36px;border-color:${c}`), { k }));

/** Knob like the ones of the app: ticks, arc from its middle and hand. */
function knob(c, x, y, r, v, color, home = 0.5) {
  const ang = (p) => 0.75 * Math.PI + p * 1.5 * Math.PI, w = r / 12;
  c.lineCap = "butt";
  for (let k = 0; k <= 8; k++) {
    const a = ang(k / 8);
    c.strokeStyle = "#666"; c.lineWidth = w;
    c.beginPath(); c.moveTo(x + Math.cos(a) * (r + 2.5 * w), y + Math.sin(a) * (r + 2.5 * w)); c.lineTo(x + Math.cos(a) * (r + 5 * w), y + Math.sin(a) * (r + 5 * w)); c.stroke();
  }
  c.lineWidth = 3 * w; c.strokeStyle = "#2a2a2a";
  c.beginPath(); c.arc(x, y, r, ang(0), ang(1)); c.stroke();
  if (Math.abs(v - home) > 0.004) { c.strokeStyle = color; c.beginPath(); c.arc(x, y, r, ang(Math.min(v, home)), ang(Math.max(v, home))); c.stroke(); }
  c.strokeStyle = FG; c.lineWidth = 2 * w;
  c.beginPath(); c.moveTo(x + Math.cos(ang(v)) * 4 * w, y + Math.sin(ang(v)) * 4 * w); c.lineTo(x + Math.cos(ang(v)) * (r - 3 * w), y + Math.sin(ang(v)) * (r - 3 * w)); c.stroke();
}
const clock = (s) => `${Math.floor(s / 60)}:${(s % 60).toFixed(1).padStart(4, "0")}`;
const JUMPS = [[16, 0, 0.02], [16.25, 2, 0.24], [16.5, 3, 0.36], [16.75, 1, 0.13]]; // time, pad, place in the track
const ROLLS = [[17, 17.5, 2], [17.5, 17.75, 1], [17.75, 18, 0]];

function face(t) {
  // SYNC at 10.75: the deck B lets go of its tempo and falls on the beat of the other.
  const lock = out(span(t, 10.75, 11.15));
  const tB = t + mix((t - 10) * 0.034 + 0.19, 0, lock);
  const PX = 100;
  [[waves[0], trackA, t, A, 0], [waves[1], trackB, tB, B, 1]].forEach(([c, f, now, col, d]) => {
    c.clearRect(0, 0, 1584, 62);
    const time = (x) => now + (x - 792) / PX;
    shape(c, 1, 1583, 31, 29, (x) => f(time(x))[0], col, 1);
    shape(c, 1, 1583, 31, 29, (x) => f(time(x))[1], "#fff", 1);
    for (let b = Math.ceil(time(0) * 2); b <= time(1584) * 2; b++) {
      const x = 792 + (b / 2 - now) * PX, first = ((b % 4) + 4) % 4 === 0;
      c.fillStyle = first ? "rgba(255,255,255,.75)" : "rgba(255,255,255,.2)";
      c.fillRect(x, 0, 1, 62);
      if (first) { c.font = "11px Geist"; c.fillStyle = "#cfcfd6"; c.fillText(String(b / 4 + 13 + d * 8), x + 3, 10); }
    }
    c.fillStyle = "#ff6467"; c.fillRect(791, 0, 2, 62);
    if (t > 10.75 && t < 12) { c.fillStyle = `rgba(5,223,114,${0.3 * (1 - span(t, 10.8, 11.4))})`; c.fillRect(0, 0, 1584, 62); }
  });
  const jump = [...JUMPS].reverse().find((j) => t >= j[0]);
  decks.forEach((k, d) => {
    const c = k.over, w = 626, track = d ? trackB : trackA;
    let p = 0.3 + (t - 8) / 142 + d * 0.06;
    if (!d && jump && t < 18) p = jump[2] + (t < 17 ? (t - jump[0]) / 142 : 0);
    c.clearRect(0, 0, w, 34);
    const env = (x) => { const u = x / w; return (0.35 + 0.65 * Math.abs(Math.sin(u * 9 + d * 2)) ** 0.4) * (0.45 + 0.55 * track(u * 61 + d)[0]); };
    shape(c, 0, w, 17, 16, env, k.col, 1); shape(c, 0, w, 17, 5, env, "#fff", 1);
    c.fillStyle = "rgba(0,0,0,.6)"; c.fillRect(0, 0, p * w, 34);
    [0.02, 0.13, 0.24, 0.36, 0.48, 0.6, 0.72, 0.9].forEach((q, n) => { c.fillStyle = CUES[n]; c.fillRect(q * w, 0, 2, 34); c.fillRect(q * w, 0, 11, 11); c.fillStyle = "#000"; c.font = "9px Geist"; c.fillText(n + 1, q * w + 3, 9); });
    c.fillStyle = "#ff6467"; c.fillRect(p * w, 0, 2, 34);
    k.left.textContent = "-" + clock(142 * (1 - p)); k.done.textContent = clock(142 * p).slice(0, -2);
  });
  const b = decks[1], on = t >= 10.75;
  b.bpm.textContent = mix(124, 120, lock).toFixed(2);
  b.bpm.style.transform = `translate(-100%, -50%) scale(${1 + 0.55 * Math.sin(Math.PI * span(t, 10.7, 11.5))})`;
  b.left.style.opacity = 1 - Math.sin(Math.PI * span(t, 10.7, 11.5)) ** 0.5;
  b.pct.textContent = (on ? "-" : "+") + (3.23 * lock).toFixed(2) + " %";
  b.tempo.style.top = mix(380, 344, lock) + "px";
  b.sync.style.cssText += on ? `;background:${B};border-color:${B};color:#000` : ";background:#161616;border-color:#232323;color:#ededef";
  b.sync.style.transform = `scale(${1 - 0.1 * Math.exp(-(((t - 10.75) / 0.06) ** 2))})`;
  b.sync.style.boxShadow = on ? `0 0 ${60 * (1 - span(t, 10.75, 11.8))}px ${B}` : "none";

  // Pads: hot cues, then roll.
  const a = decks[0], roll = t >= 17 && t < 18;
  a.bank.style.left = mix(21, 21 + 4 * 67.4, out(span(t, 16.94, 17.1)) * (t < 18)) + "px";
  a.banks.forEach((e, k) => (e.style.color = k === (roll ? 4 : 0) ? "#000" : MUTED));
  a.cues.forEach((e, k) => {
    const color = roll ? "#ed6aff" : CUES[k];
    const hit = roll ? ROLLS.some(([p, q, n]) => n === k && t >= p && t < q) : JUMPS.some(([p, n]) => n === k && t >= p && t < p + 0.2);
    const text = roll ? ["1/8", "1/4", "1/2", "1"][k] : a.names[k];
    if (e.innerHTML !== text) e.innerHTML = text;
    e.style.background = hit ? color : color + "30";
    e.style.borderColor = color; e.style.color = hit ? "#000" : FG;
    e.style.boxShadow = hit ? `0 0 34px ${color}` : "none";
    e.style.transform = `scale(${hit ? 0.95 : 1})`;
  });
  rings.forEach((e) => {
    const h = JUMPS.find((j) => j[1] === e.k), p = span(t, h[0], h[0] + 0.45);
    e.style.opacity = p > 0 && p < 1 ? 1 - p : 0;
    e.style.transform = `scale(${1 + p * 0.9}, ${1 + p * 3})`;
  });

  // Mixer.
  const c = mixer, X = (x) => x - 664, Y = (y) => y - 175;
  c.clearRect(0, 0, 272, 342);
  [[706, 202, 0.52, A], [769, 202, 0.42, FG], [831, 202, 0.42, FG], [893, 202, 0.5, B], [706, 275, 0.5, A], [893, 275, 0.5 + 0.2 * Math.sin(t), B], [706, 348, 0.5 - 0.25 * Math.max(0, Math.sin(t * 1.3)), A], [893, 348, 0.5, B], [706, 421, 0.5, A], [893, 421, 0.5 - 0.2 * Math.max(0, Math.sin(t * 0.9)), B]].forEach(([x, y, v, col]) => knob(c, X(x), Y(y), 12, v, col));
  [[769, 0], [831, 1]].forEach(([x, d]) => {
    c.fillStyle = "#2a2a2a"; c.fillRect(X(x) - 1.5, Y(264), 3, 130);
    c.fillStyle = "#b4b4bb"; c.fillRect(X(x) - 11, Y(262) + (d ? 14 + 10 * Math.sin(t * 1.1) : 2), 22, 8);
  });
  [0.95, 1, 0.85].forEach((g, k) => {
    const v = clamp(level("mix", t + k * 0.004) * 0.98 * g + 0.05), h = 140 * v;
    c.fillStyle = "#222"; c.fillRect(X(787) + k * 10, Y(258), 7, 140);
    c.fillStyle = GREEN; c.fillRect(X(787) + k * 10, Y(398) - h, 7, h);
    if (v > 0.8) { c.fillStyle = "#ffb900"; c.fillRect(X(787) + k * 10, Y(398) - h, 7, h - 112); }
  });
  c.fillStyle = "#2a2a2a"; c.fillRect(X(703), Y(494), 195, 3); c.fillRect(X(743), Y(441), 66, 3);
  c.fillStyle = "#b4b4bb"; c.fillRect(X(796) + 50 * Math.sin((t - 8) * 0.9), Y(484), 8, 22); c.fillRect(X(744), Y(435), 7, 14);

  // Library: at 21 the assistant leaves only the ones that match.
  const keep = inout(span(t, 21, 21.4));
  let place = 0;
  columns(V && t >= 18);
  rows.forEach((e, k) => {
    const enter = t < 20 ? 1 : out(span(t, 20.1 + k * 0.07, 20.6 + k * 0.07));
    const y = mix(k * 30, e.fit ? place++ * 30 : k * 30, e.fit ? keep : 0);
    e.style.transform = `translate(${(1 - enter) * 500}px, ${y + (e.fit ? 0 : keep * 40)}px)`;
    e.style.opacity = enter * (e.fit ? 1 : 1 - keep);
    e.style.background = e.fit && keep > 0 ? `rgba(${e.fit === OK ? "5,223,114" : "253,199,0"},${0.16 * keep})` : k % 2 ? "transparent" : "#181818";
  });
  $("#assist").style.cssText += t >= 21 ? `;background:${GREEN};color:#000` : ";background:#161616;color:#ededef";
}

// Camera over the interface: point looked at, scale, turns and height on screen.
const SHOTS = V ? [
  [8, 800, 450, 0.12, 75, 0, -40, 0, out],
  [8.65, 800, 450, 0.6, 16, -20, 4, 40, out],
  [9.1, 790, 445, 0.62, 13, -12, 3, 40, smooth],
  [9.7, 330, 400, 1.6, 12, 12, -2, 20, inout],
  [10, 345, 400, 1.62, 12, 10, -2, 20, smooth],
  [10.45, 1262, 345, 1.56, 15, -12, 2, 10, inout],
  [11.85, 1268, 340, 1.63, 9, 9, -1, 10, smooth],
  [12.2, 1268, 340, 0.4, -50, 60, 20, -500, (p) => p ** 3],
  [15.9, 60, 620, 1.1, 50, 40, 14, 200, smooth],
  [16.3, 338, 400, 1.5, 18, -14, 3, 60, out],
  [18, 334, 405, 1.6, 10, 12, -3, 60, smooth],
  [20, 433, 700, 1.2, 55, 30, 8, 300, smooth],
  [20.5, 433, 745, 2.15, 13, 10, -1, -205, out],
  [22, 435, 742, 2.24, 8, -8, 1, -205, smooth],
] : [
  [8, 800, 450, 0.2, 75, 0, -40, 0, out],
  [8.7, 800, 450, 0.93, 13, -17, 2, -50, out],
  [9.85, 800, 450, 0.98, 7, 13, -1, -50, smooth],
  [10.4, 1010, 178, 1.74, 20, -12, 2, -70, inout],
  [11.85, 1080, 182, 1.86, 12, 9, -1, -70, smooth],
  [12.2, 1080, 182, 0.4, -50, 60, 20, -500, (p) => p ** 3],
  [15.9, 60, 620, 1.1, 50, 40, 14, 200, smooth],
  [16.3, 330, 392, 2.35, 19, -17, 3, -70, out],
  [18, 330, 405, 2.6, 11, 15, -3, -70, smooth],
  [20, 600, 700, 0.9, 55, 30, 8, 300, smooth],
  [20.5, 890, 880, 1.24, 14, 9, -1, -40, out],
  [22, 896, 872, 1.29, 8, -7, 1, -40, smooth],
];
function camera(t) {
  const i = clamp(SHOTS.findIndex((s) => s[0] > t), 1, SHOTS.length - 1) || SHOTS.length - 1;
  const [a, b] = [SHOTS[i - 1], SHOTS[i]], p = b[8](span(t, a[0], b[0]));
  const [x, y, s, rx, ry, rz, oy] = [1, 2, 3, 4, 5, 6, 7].map((k) => mix(a[k], b[k], p));
  ui.style.transform = `translate(${CX}px, ${H / 2 + oy}px) rotateX(${rx}deg) rotateY(${ry}deg) rotateZ(${rz}deg) scale(${s * (1 + 0.006 * beat(t))}) translate(${-x}px, ${-y}px)`;
  ui.style.visibility = (t >= 12.2 && t < 15.9) || (t >= 18 && t < 20) ? "hidden" : "visible";
}

// ---------------- stems (12-16) ----------------
const BAND = V ? { top: 460, step: 276, w: 960, h: 258, from: 36, to: 924, head: 480, y: 168, amp: 78, px: 300 } : { top: 150, step: 196, w: 1700, h: 190, from: 420, to: 1480, head: 1000, y: 95, amp: 82, px: 420 };
const STEMS = [["Voz", "vocals", "#fb64b6"], ["Melodía", "melody", "#00d492"], ["Bajo", "bass", "#a684ff"], ["Batería", "drums", "#ff8904"]].map(([name, key, col], k) => {
  const e = el($("#s3b"), "abs stem", `top:${BAND.top + k * BAND.step}px`, `<div class="bg"></div><canvas width="${BAND.w}" height="${BAND.h}"></canvas><div class="name">${name}</div><div class="solo px" style="background:${col}">SOLO</div>`);
  return { e, key, col, k, bg: e.children[0], c: e.children[1].getContext("2d"), name: e.children[2], solo: e.children[3] };
});
function stems(t) {
  if (t < 12 || t > 16.2) return;
  const open = out(span(t, 12, 12.7)), leave = span(t, 15.8, 16.1) ** 3;
  for (const s of STEMS) {
    const on = smooth(clamp(Math.min(span(t, 11.94 + s.k, 12.08 + s.k), 1 - span(t, 12.94 + s.k, 13.06 + s.k))));
    const hit = on * level(s.key, t);
    const side = s.k % 2 ? 1 : -1;
    s.e.style.transform = `translate3d(${side * leave * 2400}px, ${(1 - open) * (1.5 - s.k) * BAND.step - 30}px, ${mix(-900, mix(-420, -60, on), open)}px) rotateX(${mix(60, 16, open)}deg) rotateY(${mix(-15, 12, span(t, 12, 16))}deg) scale(${1 + hit * 0.035})`;
    s.e.style.zIndex = on > 0.5 ? 9 : s.k;
    s.bg.style.borderColor = on > 0.5 ? s.col : "#2b2b32";
    s.bg.style.boxShadow = on > 0.05 ? `0 0 ${30 + 110 * hit}px ${s.col}${on > 0.5 ? "cc" : "33"}` : "0 20px 50px rgba(0,0,20,.4)";
    s.solo.style.opacity = on;
    s.name.style.color = on > 0.5 ? "#fff" : "#77777f";
    const c = s.c;
    c.clearRect(0, 0, BAND.w, BAND.h);
    const f = (x) => level(s.key, t + (x - BAND.head) / BAND.px) * 0.95;
    c.globalAlpha = mix(0.3, 1, on);
    shape(c, BAND.from, BAND.to, BAND.y, BAND.amp, f, s.col, 2);
    shape(c, BAND.from, BAND.to, BAND.y, BAND.amp * 0.32, f, "#fff", 2);
    c.globalAlpha = 1;
    c.fillStyle = "#fff"; c.fillRect(BAND.head - 2, BAND.y - BAND.amp - 5, 4, 2 * BAND.amp + 10);
  }
}

// ---------------- effects (18-20) ----------------
const fxc = $("#fxc").getContext("2d");
const ghosts = Array.from({ length: 9 }, (_, k) => el($("#echoes"), "abs word", `width:${W}px`, "Echo"));
function effects(t) {
  if (t < 18 || t >= 20) return;
  const c = fxc, crush = t >= 19.5, echo = t >= 19 && !crush;
  c.clearRect(0, 0, W, H);
  const cut = t < 19 ? 1 - Math.abs(Math.cos(Math.PI * (t - 18))) : 0; // 1 with the filter closed
  const g = c.createLinearGradient(0, 0, W, 0);
  g.addColorStop(0, A); g.addColorStop(0.5, mix(255, 90, cut) > 170 ? "#d9dcff" : "#7c86ff"); g.addColorStop(1, B);
  const y = V ? 800 : 400, PXS = V ? 460 : 700, R = V ? 190 : 150, now = crush ? Math.floor(t * 24) / 24 : t;
  const raw = (x) => 0.75 * level("drums", song(now + (x - CX) / PXS)) + 0.45 * level("melody", song(now + (x - CX) / PXS));
  const low = (x) => { let v = 0; for (let k = -5; k <= 5; k++) v += raw(x + k * 34 * cut); return v / 11; };
  if (crush) {
    c.fillStyle = g;
    for (let x = 0; x < W; x += 48) { const h = Math.ceil(raw(x) * 7) * 48; c.fillRect(x + 2, y - h, 44, 2 * h); }
    c.fillStyle = "#000";
    for (let k = (y - 2) % 48; k < H; k += 48) c.fillRect(0, k, W, 4);
  } else if (echo) {
    const age = t - 19;
    for (let k = 6; k >= 0; k--) {
      c.globalAlpha = 0.62 ** k * (k * 0.07 < age + 0.05);
      c.save(); c.translate(k * 70 * out(span(age, 0, 0.4)), -k * 26 * out(span(age, 0, 0.4)));
      shape(c, 0, W, y, V ? 320 : 300, raw, g, 3);
      c.restore();
    }
    c.globalAlpha = 1;
  } else {
    shape(c, 0, W, y, V ? 320 : 300, cut > 0.02 ? low : raw, g, 3);
    c.fillStyle = "#000"; c.beginPath(); c.arc(CX, y, R * 1.55, 0, TAU); c.fill();
    knob(c, CX, y, R, 0.5 - 0.5 * cut, A);
  }
  $("#wf").style.opacity = t < 19 ? 1 : 0;
  $("#wf").style.filter = `blur(${cut * 16}px)`;
  $("#wc").style.opacity = crush ? 1 : 0;
  $("#wc").style.transform = `translate(${crush ? (Math.floor(t * 30) % 3 - 1) * 12 : 0}px, 0) scale(${1.25 - 0.25 * out(span(t, 19.5, 19.7))})`;
  ghosts.forEach((e, k) => {
    const p = out(span(t, 19 + k * 0.03, 19.4 + k * 0.03));
    e.style.opacity = echo ? 0.6 ** k * (k ? p : 1) : 0;
    e.style.zIndex = 20 - k;
    e.style.transform = `translate(${k * (V ? 24 : 78) * p}px, ${k * (V ? 16 : -20) * p}px) scale(${1 + k * 0.05 * p})`;
  });
}

// ---------------- Camelot wheel (20-22) ----------------
{
  const NAMES = ["B", "Gb", "Db", "Ab", "Eb", "Bb", "F", "C", "G", "D", "A", "E"], MINOR = ["Abm", "Ebm", "Bbm", "Fm", "Cm", "Gm", "Dm", "Am", "Em", "Bm", "Gbm", "Dbm"];
  let s = '<circle r="318" fill="#000" opacity=".94"/>';
  const sector = (n, r0, r1, id, name) => {
    const a = (d) => ((n * 30 + d - 90) * Math.PI) / 180, P = (r, d) => `${r * Math.cos(a(d))} ${r * Math.sin(a(d))}`;
    const fit = { "4A": OK, "3A": NEAR, "5A": NEAR, "4B": NEAR }[id];
    const m = [(r0 + r1) / 2 * Math.cos(a(0)), (r0 + r1) / 2 * Math.sin(a(0))];
    s += `<g class="sec" data-fit="${fit || ""}"><path d="M ${P(r0, -14)} L ${P(r1, -14.4)} A ${r1} ${r1} 0 0 1 ${P(r1, 14.4)} L ${P(r0, 14)} A ${r0} ${r0} 0 0 0 ${P(r0, -14)}" fill="hsl(${n * 30 + 160} 60% ${name.endsWith("m") ? 22 : 30}%)"/>
      <text x="${m[0]}" y="${m[1] + 2}" font-size="30" text-anchor="middle" fill="#fff" font-family="Geist Pixel">${id}</text><text x="${m[0]}" y="${m[1] + 24}" font-size="17" text-anchor="middle" fill="#fff" opacity=".75" font-family="Geist">${name}</text></g>`;
  };
  for (let n = 1; n <= 12; n++) { sector(n, 214, 308, n + "B", NAMES[n - 1]); sector(n, 116, 208, n + "A", MINOR[n - 1]); }
  s += '<text y="14" font-size="46" text-anchor="middle" fill="#fff" font-family="Geist Pixel">4A</text>';
  $("#wheel").innerHTML = s;
  tl.fromTo("#wheel", { scale: 0, rotate: -220, x: 500 }, { scale: 1, rotate: 0, x: 0, duration: 0.8, ease: "expo.out" }, 20.2);
  for (const e of $$(".sec")) {
    const fit = e.dataset.fit;
    if (fit) tl.to(e.firstElementChild, { attr: { fill: fit }, duration: 0.15 }, 21), tl.to(e.querySelectorAll("text"), { attr: { fill: "#000" }, duration: 0.1 }, 21), tl.fromTo(e, { scale: 1 }, { scale: 1.1, transformOrigin: "50% 50%", duration: 0.35, ease: "back.out(4)" }, 21);
    else tl.to(e, { opacity: 0.28, duration: 0.25 }, 21);
  }
}

[["4A", OK, "mismo tono"], ["3A · 5A · 4B", NEAR, "encajan"]].forEach(([keys, col, what], k) => {
  const e = el($("#slib"), "abs fit", `top:${V ? 1090 + k * 210 : 610 + k * 140}px`, `<b class="px" style="background:${col}">${keys}</b>${what}`);
  tl.fromTo(e, { opacity: 0, x: -500 }, { opacity: 1, x: 0, duration: 0.45, ease: "back.out(1.6)" }, 21 + k * 0.25);
});

// ---------------- captions ----------------
[
  [8.35, 9.9, "Dos decks y un mezclador.", A],
  [10.15, 11.9, "Sync: mismo tempo, mismo beat.", B],
  [12.2, 15.85, "Cada canción, en cuatro partes.", "#fb64b6"],
  [16.1, 17.95, "Hot cues, slicer y loop roll.", "#fdc700"],
  [18.05, 19.95, "Efectos en cada deck.", "#7c86ff"],
  [20.15, 21.95, "El asistente encuentra la que encaja.", GREEN, 190],
].forEach(([a, b, text, col, left], k) => {
  const e = el($("#caps"), "abs cap", left && !V ? `justify-content:flex-start;left:${left}px` : "", `<div><b style="color:${col}">0${k + 1}</b>${text}</div>`);
  tl.fromTo(e, { opacity: 0, y: 110, scale: 0.8 }, { opacity: 1, y: 0, scale: 1, duration: 0.4, ease: "back.out(1.9)" }, a);
  tl.to(e, { opacity: 0, y: 50, duration: 0.14, ease: "power2.in" }, b - 0.14);
});

// ---------------- S4: slams (22-26) ----------------
$$(".slam").forEach((e, k) => {
  const t = 22 + k * 0.5, bg = ["#000", A, "#000", B][k];
  gsap.set(e, { opacity: 0 });
  tl.set("#s4", { backgroundColor: bg }, t);
  tl.set(e, { color: k % 2 ? "#000" : k ? B : A }, t);
  tl.fromTo(e, { opacity: 0, scale: 2.2, rotate: k % 2 ? 5 : -5, filter: "blur(26px)" }, { opacity: 1, scale: 1, rotate: 0, filter: "blur(0px)", duration: 0.2, ease: "expo.out", immediateRender: false }, t);
  tl.to(e, { scale: 1.07, duration: 0.3, ease: "none" }, t + 0.2);
  tl.set(e, { opacity: 0 }, t + 0.5);
});
gsap.set("#osw", { opacity: 0 });
tl.set("#s4", { backgroundColor: "#000" }, 24);
tl.set("#osw", { opacity: 1 }, 24);
tl.fromTo("#os", { scale: 1.7, opacity: 0, filter: "blur(20px)" }, { scale: 1, opacity: 1, filter: "blur(0px)", duration: 0.3, ease: "expo.out", immediateRender: false }, 24);
["Airhorn", "Siren", "Subdrop", "Sweep up"].forEach((n, k) => {
  const at = V ? `left:${60 + (k % 2) * 490}px;top:${920 + (k >> 1) * 250}px;width:470px;height:220px` : `left:${140 + k * 420}px;top:560px;width:380px;height:190px`;
  const e = el($("#osw"), "abs smp", at, n);
  const t = [24.5, 25, 25.5, 24.25][k], c = "#00d5be";
  tl.fromTo(e, { opacity: 0, y: 160, rotateX: -70 }, { opacity: 1, y: 0, rotateX: 0, duration: 0.3, ease: "back.out(1.8)", immediateRender: false }, 24.03 + k * 0.04);
  tl.set(e, { backgroundColor: c, borderColor: c, color: "#000", boxShadow: `0 0 120px ${c}aa` }, t);
  tl.fromTo(e, { scale: 0.88 }, { scale: 1.06, duration: 0.2, ease: "back.out(4)", immediateRender: false }, t);
  if (k < 3) tl.to(e, { scale: 1, backgroundColor: "#121214", borderColor: "#2b2b30", color: "#fff", boxShadow: "0 0 0px #00d5be00", duration: 0.25 }, t + 0.3);
  const ring = el($("#osw"), "ring", `${at};border-radius:28px;border-color:${c};border-width:6px`);
  tl.fromTo(ring, { opacity: 1, scale: 1 }, { opacity: 0, scale: 1.9, duration: 0.6, ease: "power2.out", immediateRender: false }, t);
});
tl.fromTo("#smpcap", { opacity: 0, y: 40 }, { opacity: 1, y: 0, duration: 0.35, ease: "expo.out", immediateRender: false }, 24.6);
tl.to("#osw", { scale: 4, opacity: 0, duration: 0.3, ease: "power3.in" }, 25.72);
tl.to("#s4", { opacity: 0, duration: 0.12 }, 25.9);

// ---------------- S5: crossfader (26-29) ----------------
const xf = $("#xf").getContext("2d");
xf.scale(2, 2);
function crossfader(t) {
  if (t < 26 || t > 29) return;
  const f = fader(t), c = xf, x = 60 + 880 * f;
  c.clearRect(0, 0, 1000, 130);
  c.fillStyle = "#000"; c.beginPath(); c.roundRect(0, 5, 1000, 120, 34); c.fill();
  c.fillStyle = "#33333a"; c.beginPath(); c.roundRect(50, 61, 900, 8, 4); c.fill();
  for (let k = 0; k <= 10; k++) c.fillRect(58 + k * 88, 30, 3, k % 5 ? 14 : 24);
  c.fillStyle = "#fff"; c.beginPath(); c.roundRect(x - 24, 18, 48, 94, 12); c.fill();
  c.fillStyle = f < 0.5 ? A : B; c.fillRect(x - 3, 30, 6, 70);
  const p = beat(t) * 0.07;
  const away = (f) => 540 * f + 720 * Math.max(0, f - 0.5);
  $("#sa").style.transform = `translate(${V ? -away(f) : mix(400, -900, f)}px, 0) scale(${1 + p}) rotate(${-f * 40}deg)`;
  $("#sb").style.transform = `translate(${V ? away(1 - f) : mix(900, -400, f)}px, 0) scale(${1 + p}) rotate(${(1 - f) * 40}deg)`;
}
tl.fromTo("#ab span", { opacity: 0, y: 80, rotate: 8 }, { opacity: 1, y: 0, rotate: 0, duration: 0.4, ease: "back.out(2)", stagger: 0.07 }, 26.1);
tl.fromTo("#xf", { y: 260 }, { y: 0, duration: 0.5, ease: "back.out(1.6)" }, 26.05);
tl.to("#xf, #ab", { opacity: 0, scale: 0.7, duration: 0.25, ease: "power2.in" }, 28.4);
// Both sides fall into the icon.
const LY = V ? 470 : 260; // middle of the icon
gsap.set("#s6", { clipPath: `circle(0px at ${CX}px ${LY}px)` });

// ---------------- S6: logo (29-34) ----------------
const icon = $("#icon").getContext("2d");
const hor = $("#hor").getContext("2d");
icon.scale(2, 2);
function logo(t) {
  if (t < 28.6) return;
  const c = icon, arcs = out(span(t, 29, 29.7)), turn = (1 - out(span(t, 29, 30.6))) * -9;
  c.clearRect(0, 0, 360, 360);
  c.save(); c.translate(180, 180); c.rotate(turn); c.scale(1 + 0.03 * Math.exp(-((t - 29) % 1) / 0.2), 1 + 0.03 * Math.exp(-((t - 29) % 1) / 0.2));
  c.fillStyle = "#111114"; c.strokeStyle = "#3f3f47"; c.lineWidth = 9; c.beginPath(); c.arc(0, 0, 165, 0, TAU); c.fill(); c.stroke();
  c.lineWidth = 24; c.lineCap = "round";
  for (const [col, mid] of [[A, Math.PI], [B, 0]]) {
    c.strokeStyle = col; c.shadowColor = col; c.shadowBlur = 40 * arcs;
    c.beginPath(); c.arc(0, 0, 124, mid - 1.3 * arcs, mid + 1.3 * arcs); c.stroke();
  }
  c.shadowBlur = 0; c.fillStyle = "#ededef"; c.beginPath(); c.arc(0, 0, 72, 0, TAU); c.fill();
  c.fillStyle = "#111114"; c.beginPath(); c.arc(0, 0, 19, 0, TAU); c.fill();
  c.restore();

  // Behind it, a wave that leaves from the middle and dies with the last chord.
  const h = hor;
  h.clearRect(0, 0, W, H);
  const wave = (x) => { const d = Math.abs(x - CX); return level("mix", Math.max(29, t - d / 900)) * (d < (t - 29) * 1900 ? 1 : 0) * (0.45 + 0.55 * Math.abs(Math.sin(d * 0.045)) ** 2) * (0.35 + d / 1500); };
  h.globalAlpha = 0.85;
  shape(h, 0, CX - 5, LY, V ? 290 : 230, wave, A, 5); shape(h, CX + 5, W, LY, V ? 290 : 230, wave, B, 5);
  h.globalAlpha = 1;
  h.fillStyle = "#000"; h.beginPath(); h.arc(CX, LY, V ? 218 : 205, 0, TAU); h.fill();
}
tl.to("#s6", { clipPath: `circle(1700px at ${CX}px ${LY}px)`, duration: 0.42, ease: "power3.in" }, 28.6);
for (const ch of "Rust DJ Deck") {
  const s = document.createElement("span");
  s.textContent = ch === " " ? "\u00a0" : ch;
  $("#logo").appendChild(V && ch === " " && !$("#logo br") ? document.createElement("br") : s);
}
tl.fromTo("#icon", { scale: 0 }, { scale: 1, duration: 0.9, ease: "elastic.out(1, 0.5)" }, 28.95);
tl.fromTo("#logo span", { opacity: 0, y: 160, scale: 1.7, filter: "blur(16px)" }, { opacity: 1, y: 0, scale: 1, filter: "blur(0px)", duration: 0.5, ease: "expo.out", stagger: 0.03 }, 29.05);
tl.fromTo("#sub", { opacity: 0, y: 40 }, { opacity: 1, y: 0, duration: 0.5, ease: "expo.out" }, 29.7);
tl.fromTo("#url", { opacity: 0, y: 50, scale: 0.85 }, { opacity: 1, y: 0, scale: 1, duration: 0.55, ease: "back.out(2)" }, 30);
tl.fromTo("#note", { opacity: 0 }, { opacity: 1, duration: 0.6 }, 30.6);
tl.to("#fade", { opacity: 1, duration: 0.6, ease: "power1.in" }, 33.35);

// ---------------- hits over everything ----------------
const FLASHES = [[4.05, 0.7], [8, 1], [10.75, 0.25], [12, 0.45], [16, 0.35], [18, 0.5], [20, 0.4], [21, 0.3], [24, 0.5], [26, 0.8], [29, 1]];
const SHAKES = [[4.1, 0.35, 16], [8, 0.5, 26], [10.75, 0.2, 10], [16, 0.15, 14], [16.25, 0.15, 14], [16.5, 0.15, 14], [16.75, 0.15, 14], [17.5, 0.5, 14], [19.5, 0.5, 16], [22, 0.2, 22], [22.5, 0.2, 22], [23, 0.2, 22], [23.5, 0.2, 22], [24.5, 0.35, 18], [25.5, 0.4, 20], [26, 0.25, 16], [29, 0.55, 30]];
const NOISE = Array.from({ length: 4096 }, () => rnd() * 2 - 1);
function hits(t) {
  $("#flash").style.opacity = Math.max(0, ...FLASHES.map(([a, o]) => (t < a ? 0 : o * (1 - span(t, a, a + 0.4)) ** 2)));
  let x = 0, y = 0;
  for (const [a, d, g] of SHAKES) if (t >= a && t < a + d) {
    const n = Math.floor(t * 30) * 2, k = g * (1 - (t - a) / d);
    x += NOISE[n % 4096] * k; y += NOISE[(n + 1) % 4096] * k;
  }
  // A little bigger, so that no edge shows while it shakes.
  $("#cam").style.transform = x || y ? `translate(${x}px, ${y}px) scale(1.035)` : "none";
  const cue = [...JUMPS].reverse().find((j) => t >= j[0] && t < j[0] + 0.25);
  $("#tint").style.background = cue ? CUES[cue[1]] : "none";
  $("#tint").style.opacity = cue ? 0.15 * (1 - (t - cue[0]) / 0.25) : 0;
}

function draw(t) {
  if (t < 4.7) cold(t);
  if (t >= 3.9 && t < 29.1) backdrop(t);
  if (t >= 4 && t < 8.1) board(t);
  if (t >= 8 && t < 22) { face(t); camera(t); }
  stems(t); effects(t); crossfader(t); logo(t); hits(t);
}
const time = { v: 0, get t() { return this.v; }, set t(v) { this.v = v; draw(v); } };
tl.fromTo(time, { t: 0 }, { t: 34, duration: 34, ease: "none" }, 0);

window.__timelines = window.__timelines || {};
window.__timelines["main"] = tl;
tl.seek(0);
