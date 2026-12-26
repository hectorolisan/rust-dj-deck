# Rust DJ Deck

Open source DJ software written in Rust: two decks, mixer, effects, sampler, stems and a music library, made to be played with the Hercules DJControl Inpulse 200 MK2.

- **Rust** — engine and interface in a single native binary for Windows, macOS and Linux
- **egui / eframe** — immediate-mode UI rendered with OpenGL (`glow`)
- **cpal** — audio output (WASAPI, CoreAudio, ALSA)
- **midir** — controls and lights of the controller, plug it in at any time
- **symphonia** — MP3, WAV, FLAC, OGG, M4A (AAC and ALAC) and AIFF
- **rtrb** — lock-free queues to the audio thread, which never allocates or waits
- **rustfft** — tempo, beat grid, key and waveform analysis
- **ONNX Runtime + HT-Demucs** — stem separation on the processor
- **SQLite** — tracks, hot cues, playlists and settings
- **Geist** — Geist, Geist Mono and Geist Pixel fonts embedded in the binary
- **Clippy + rustfmt** — linting and formatting
- **cargo test** — unit tests of the logic

![cover](./public/cover.webp)

## Install

On Windows, get it from the [Microsoft Store](https://apps.microsoft.com/detail/9NBFFW04P4SV) or with `winget install --id 9NBFFW04P4SV --source msstore`.

Or download the binary for your system from [Releases](https://github.com/hectorolisan/rust-dj-deck/releases). They are not signed,
so the system warns the first time, and each one has a `.sha256` file to check the download.

- **Windows** — needs the [Visual C++ Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe), which most computers already have
- **macOS** (Apple silicon) — `chmod +x rust-dj-deck-macos-aarch64 && xattr -d com.apple.quarantine rust-dj-deck-macos-aarch64`
- **Linux** — `chmod +x rust-dj-deck-linux-x86_64`

## Features

| Part | What it does |
| --- | --- |
| Decks | Play, cue, sync (beat, tempo or Smart), tempo (±8, ±16, ±25 or ±50 %, faster up or down), 8 hot cues with their color and name, beat loops, 4 saved loops, loop roll, flip, beat jump, slicer, slip, quantize, key lock and shift, scratch and pitch bend |
| Vinyl brake | The platter slows down when you stop and speeds up when you play: 0 to 4 s, with linear, exponential or turntable curve. It is off until you set it in the settings |
| Mixer | Every track at the same loudness (can be turned off in the settings), gain, LOW and HIGH EQ, filter, volume, crossfader (linear or power curve, smooth to sharp, reverse or off), headphones cue, volume, cue/mix and split, and master limiter |
| Effects | Echo, reverb and bit crusher per deck, on the whole track or on a single stem. Right click one for its amount, and for the beats of the echo |
| Stems | Vocals, melody, bass and drums: mute or solo each one |
| Sampler | 8 pads, each with its volume, once or in a loop, on the beat, and in the mix or only in the headphones: right click one to choose. The first four come with an airhorn, a siren, a subdrop and a sweep up, made by the app itself; the same menu changes or removes the sound |
| Recording | Saves the mix to a 24-bit WAV, in `Rust DJ Deck` inside your music folder or wherever you choose, with the list of tracks and when each one came in next to it |
| Library | Folders, playlists in the order you want, search, tempo, key, genre, year, stars and cover of each track; the ones that mix well are green. Right click a track to load it, show its file or delete it |
| History | Everything you played, the last one first. The tracks of the last 12 hours have a check mark |
| Languages | English and Spanish, in the settings |
| Assistant | Shows only the tracks that match the one playing in key and tempo, with its same key in green and the ones next to it on the Camelot wheel in yellow, and the half and the double of the BPM of each deck |

Each track is analyzed once. Stems are made when you press any of their pads, or when a track loads if you turn it on in the settings: the first time it downloads the model (166 MB,
MIT), and a track takes about a third of its length on a recent laptop and around 5 GB of memory while it works. They are
kept as WAV (about 40 MB per minute) and removed with the track.

If the tempo or the beat of a track is wrong, click its BPM to correct them: type the tempo, tap along, set where a bar starts, or
choose *Edit on the waveform* to drag the beats (with Shift, to stretch them). *Analyze again* starts over.

Right click SYNC to choose how it works: **Beat** takes the tempo and the beat of the other deck until a tempo fader moves, **Tempo**
only the tempo, and **Smart** stays on the beat of the other deck through its fader, jumps and loops.

**Playlists**: with the list sorted by `#`, drag the tracks to put them in order, or move the selected one with `Alt` and the arrows. *+ Files* also takes M3U lists
and the collection that rekordbox exports to XML, with its playlists, and its hot cues and loops for the tracks that have none here.

**Rescan** looks for new files in the folders that you added. A track whose file is gone is greyed out: **Lost** looks for all of them in a folder, and
right click → *Locate file* for one. They keep their cues, loops, stems and playlists. It also happens by itself when you add the folder where they are now.

A track counts as played after 20 seconds on air. The stars are kept in the library, not in the file.

The button in the corner of the waveforms chooses how to see them: **Horizontal**, **Stacked** (joined by the middle, to compare the
beats), **Extended** (higher, with a smaller library) or **Vertical** (at both sides of the mixer). The mouse wheel zooms them. The numbers count the bars of the track.

**KEY**, under the tempo fader, locks the key: the tempo no longer changes the pitch, except while you scratch or brake. Right click moves the
key by semitones, or to one that mixes with the other deck.

**On screen**, in the settings, chooses which rows of the decks, modes of the pads, views of the waveforms and columns of the library are there. At first only the hot cues,
the loop buttons and the horizontal waveforms: turn on there cues 5-8, jump, slicer, roll, loops, flip, quantize, slip and the other views. HOT CUE skips the modes that are off.

**Hot cues**: right click a pad on screen to give it a name, which also shows on the waveform, or to clear it.

**Roll** repeats from 1/8 of a beat to a whole one while you hold the pad, and the track goes on underneath.

**Flip** records your jumps, loops and slices of a track and makes them again, to play your own edit of it. It is saved with the track.

**Video**: with [ffmpeg](https://ffmpeg.org) installed and in the `PATH`, the library also takes MP4, MKV, MOV, WebM and AVI. A video with the
name of a song next to it, like `song.mp3` and `song.mp4`, plays with it too. The **Video** button shows up with the first one that you load and
opens a window for a second screen, where the faders and the crossfader mix the pictures. Double click makes it fill the screen.

**SLIP** leaves the track going on underneath: after a loop, a hot cue that you held or a scratch, it comes back where it would be.

The echo and the reverb come after the fader, so their tails go on when you close it. For that reason the headphones do not play them in the cue: use
the slider under the headphones buttons to hear the mix too, or **SPLIT** to have the cue in one ear and the mix in the other.

**Q** (quantize) rounds cues and loops to the beat, and keeps the rhythm when it jumps to them. Right click chooses how much.

## Audio output

It plays through the default output of the system and follows it when it changes. To hear the cue in the headphones
of the controller, pick its sound card in **Settings → Audio output**: outputs with four channels send the master to
1-2 and the headphones to 3-4.

## MIDI mapping

**MIDI**, in the menu, assigns the controls of any MIDI device: click an action and move a button, knob, fader or wheel. It takes both
7 and 14-bit controls, and lights the buttons that accept it. On the Inpulse 200 MK2 what you assign replaces what the control does by
default. Right click an action to clear it.

## Hercules DJControl Inpulse 200 MK2

It needs no setup. Every control works, and the lights follow the software.

| Control | Alone | With SHIFT |
| --- | --- | --- |
| PLAY | Play / pause | Play again from the cue |
| CUE | Cue (hold to listen) | Go to the start |
| SYNC | Match the other deck (right click on screen: Beat, Tempo or Smart) | Original tempo |
| LOOP | 4-beat loop on / off | Vinyl mode on / off (starts on) |
| 1/2, X2 | Halve or double the loop | Loop in, loop out |
| Headphones | Cue the deck | KEY: keep the key when the tempo changes |
| Wheel | Bend the pitch, scratch from the top in vinyl mode | Move fast through the track |
| Browser knob | Move through the list; press to switch between tracks and playlists | Jump 10 tracks; press to expand the library |
| MASTER, HEADPHONES | Volume of the output and of the headphones | |
| LOAD | Load the selected track | Unload the deck |
| ASSISTANT | Only tracks that match | |
| HOT CUE pads | Set or play cues 1-4 | Delete them |
| HOT CUE again | Next mode of those pads, of the ones that are on: cues 5-8, jump, slicer, roll, loops, flip | |
| … cues 5-8 | Set or play cues 5-8 | Delete them |
| … jump | Back 4 or 1 beats, forward 1 or 4 | 8 times more |
| … slicer | Repeat a beat of the bar while held; the track goes on underneath | Repeat half a beat |
| … roll | Repeat 1/8, 1/4, 1/2 or 1 beat while held | 4 times longer |
| … loops | Save the loop, or go in and out of a saved one | Delete it |
| … flip | Record, play, play when the track loads, clear | |
| STEMS pads | Make the stems; then mute vocals, melody, bass, drums | Solo |
| FX pads | Echo, reverb, crush; the fourth picks the stem | Only while held |
| SAMPLER pads | Play | Stop |

A small line marks the row that the pads play: hot cues, stems, effects or sampler. The app knows it from the first
time you press a pad or change their mode.

The beatmatch guide lights point at the way to move the tempo fader and the wheel.

## Keyboard

| | Load | Cue | Play | Sync |
| --- | --- | --- | --- | --- |
| Deck A | `Z` | `X` | `C` | `V` |
| Deck B | `B` | `N` | `M` | `,` |

`↑` `↓` move through the tracks, with `Alt` they move the track in its playlist, and `Ctrl+F` searches.

## Project Structure

```
rust-dj-deck/
├── crates/
│   ├── rust-dj-core/        # engine, no interface
│   │   ├── src/
│   │   │   ├── engine.rs    # audio callback, mixer, commands and state
│   │   │   ├── deck.rs      # playback, loops, cues, scratch and vinyl brake
│   │   │   ├── dsp.rs       # EQ, filter, effects and limiter
│   │   │   ├── output.rs    # sound card
│   │   │   ├── decode.rs    # audio files and tags
│   │   │   ├── analysis.rs  # tempo, grid, key and waveform
│   │   │   ├── stems.rs     # stem separation and its cache
│   │   │   ├── library.rs   # SQLite
│   │   │   ├── import.rs    # playlists of other programs
│   │   │   ├── jobs.rs      # background work
│   │   │   └── controller/  # MIDI and the Inpulse 200 MK2 mapping
│   │   └── tests/           # the audio callback never allocates
│   └── rust-dj-ui/          # app
│       ├── assets/fonts/    # Geist fonts (OFL)
│       └── src/             # decks, waves, mixer, library, settings and theme
├── packaging/msix/          # Microsoft Store package
└── public/                  # cover
```

## Available Scripts

| Command | Action |
| --- | --- |
| `cargo run --release` | Run the app |
| `cargo build --release` | Build the binary |
| `cargo fmt` | Format |
| `cargo clippy --workspace --all-targets -- -D warnings` | Lint |
| `cargo test --workspace` | Unit tests |

Linux needs `libasound2-dev`.

---

Developed by Héctor Olivares Sánchez.

[Privacy policy](PRIVACY.md)

Inspired by [Mixxx](https://github.com/mixxxdj/mixxx).
