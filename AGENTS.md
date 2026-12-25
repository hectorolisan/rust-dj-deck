# AGENTS.md

This file provides guidance to coding agents when working with code in this repository.

## Project

**Rust DJ Deck** is DJ software for Windows, macOS and Linux written in Rust: two decks, mixer, effects, sampler, stems and
library, built around the Hercules DJControl Inpulse 200 MK2. The interface is in English
and Spanish; code, docs and commits in English. MIT license: Mixxx is GPL, so take protocol facts from it but never code.

## Commands

- `cargo run` — run in debug (`RUST_DJ_DATA=<dir>` keeps its library apart from the real one)
- `cargo build --release` — optimized binary (LTO, stripped). It unwinds: `guard` turns the panic of a broken file into an error
- `cargo fmt --check` / `cargo fmt` — formatting (`rustfmt.toml`)
- `cargo clippy --workspace --all-targets -- -D warnings` — lint
- `cargo test --workspace` — unit tests (logic only, no UI tests)

On Windows build from PowerShell: Git Bash's `/usr/bin/link` shadows MSVC `link.exe`.

CI: `.github/workflows/ci.yml` runs fmt, clippy and tests on Ubuntu, Windows and macOS on push to `main` and PRs. On macOS it also builds the release binary. Actions are
pinned to commit SHAs with a version comment. No Dependabot: dependencies are updated by hand.

Release: set the version in `Cargo.toml`, wait for CI on `main` and push a `v*` tag. `.github/workflows/release.yml` makes a draft, builds
the three binaries with their `.sha256` and publishes it when all of them are in.

Microsoft Store: `packaging/msix/build.ps1` packs the release `.exe` (identity from Partner Center, version from `Cargo.toml`). The release workflow leaves it
as the `microsoft-store` artifact, unsigned because the Store signs it, to upload by hand. Update `PRIVACY.md` when the app talks to a new service or stores something new.

## Architecture

`rust-dj-core` knows nothing of the interface. `rust-dj-ui` and the controller are two equal clients of the engine: both send
commands through `Remote` and read the same state, so neither talks to the other.

- `engine.rs`: `Engine::process` runs in the audio callback. It must not allocate, lock or free (`tests/realtime.rs` counts
  allocations; add new commands there). `Remote::send` pushes `Command`s to an `rtrb` queue; what the engine drops goes back through
  a trash queue that `Remote::collect` empties from the UI. State is published once per block in atomics (`State`, `DeckState`). Knobs go from
  0 to 1 with 0.5 neutral. What is silent rests: a stopped deck and the effects do no work once their tails are gone, because the filters are very
  slow with numbers close to 0.
- The interface only draws when something moves (`State::moving`), a command is on its way (`Remote::pending`) or someone calls `Remote::wake`: `send`,
  the controller, the jobs and the video do. Otherwise `logic` runs twice per second, so what changes by itself on screen needs one of those.
- The echo and the reverb of a deck come after its fader and the crossfader (`Fx::run`), and the crusher before (`Fx::crush`). What goes to the effects and
  the rest are two sounds until then, each with its `Strip` (EQ and filter).
- `deck.rs`: `Audio` is a track in memory, in 16 bits and lowered if it goes past full scale. Position in seconds, resampled as it plays; pitch follows speed unless there is a key lock or shift (`stretch.rs`, WSOLA over the track in memory). `Motor` is the vinyl brake and spin-up: a
  per-sample ramp (`Ramp`) over the speed. Jumps crossfade. Stems replace the track sample by sample, in the order drums, bass, melody, vocals. With `slip`, `under`
  is where the track goes on while a loop, a held hot cue or the hand moves it: `dive` starts it and `surface` comes back.
- `output.rs`: the default device of the system unless one is chosen. The engine lives in `Arc<Mutex>` and survives a change of
  device; `lost()` is true when the stream dies or the system default changes, and the app calls `switch`. Exactly 4 channels means headphones on 3-4
  (`has_phones`); more are speakers of a home theater. The sound card of the board applies its MASTER and HEADPHONES knobs itself: with it as output
  (`State::board_volume`) the engine leaves both at full volume and only shows them.
- `controller/mod.rs`: a thread that waits for the board, asks for the position of its knobs, turns MIDI into `Command`s or `Event`s
  for the app, and sends only the lights that changed. `controller/inpulse200.rs` is the mapping, a pure `Mapper` tested with raw messages.
  The HOT CUE pads do what `Panel::bank` says
  (cues 1-4 or 5-8, beat jump, slicer, roll, saved loops or flip). A new bank also goes in `Shown` (`MODE_PLACES`), off until the user turns it on. Status low nibble: 0 shared, 1-2 decks, 3 shared with SHIFT, 4-5 decks with SHIFT, 6-7 pads. Knobs are 14 bits: controller n and n + 0x20.
- `controller/mapping.rs`: what the user assigned by hand (`Panel::mapping`), on any device. It sees each message before the `Mapper` of the board.
- `jobs.rs`: threads for scanning, decoding, analysis and stems. Everything slow goes here. Up to four threads analyze at once. `revision()` moves when the library changes and the UI reads it again.
- `analysis.rs`: tempo from the onset envelope, phase from the kick band, key from a chromagram, and a 3-band waveform at `WAVE_RATE`.
- `stems.rs`: HT-Demucs through `ort` (ONNX Runtime 1.31, downloaded at build time), processor only with half of the threads. The model is
  downloaded on first use from a pinned revision and checked by SHA-256. `separate` does the overlap-add and takes the model as a closure, so tests need no
  model. `Cache` keeps 4 WAVs per track in `<data>/stems`, named by the hash of its path.
- `library.rs`: SQLite in the data dir (`dev.hectorolisan.rust-dj-deck`), also the settings (`setting`/`set_setting`).
- `import.rs`: reads M3U and rekordbox XML. `Jobs::add_files` is the only way in for a file: before it adds one, it looks for a track with the same name of file and
  tags whose file is gone (`Jobs::lost`), and moves that track there.
- `plays.rs` of the UI decides when a track counts as played, for the history and for the `.txt` next to a recording.
- `video.rs`: the ffmpeg of the system, found in the `PATH`, decodes the pictures of a track (itself a video, or one with its name next to it) and the
  sound of the videos. One `Player` per deck follows its position in a thread. It is optional: without it nothing about video shows. `video_view.rs` is the window.
- `recorder.rs`: the callback pushes the limited master to an `rtrb` queue (`Command::Record`) and a thread writes the WAV. Its header is rewritten every second, so a set
  survives a crash.
- `sounds.rs`: the default sounds of the sampler, synthesized. A pad gets its own only while its `sample.N` setting was never saved: an empty one means that the user
  removed it.
- UI: `app.rs` owns everything and runs `logic` (events, output, keyboard) before drawing. `save_mixer` saves the settings of the engine as they change, and `fail` keeps every error for the list of the header. `deck_view.rs`, `mixer_view.rs`, `library_view.rs` and `wave.rs` draw the
  parts, `wave_gl.rs` has the shader of the waveforms (`wave.rs` draws them as shapes where it cannot run), `widgets.rs` has the painted controls, `i18n.rs` has `t(english, spanish)`: every visible text goes through it, except what is printed on the board. `files.rs` shows a track in the file manager or sends it to the trash. Always read colors from `theme::palette`, never hardcode them.

## Conventions

- Conventional Commits, English, lowercase, no body.
- Features go in a `feat/<slug>` branch with a pull request, squashed into `main` when CI passes. Everything else goes straight to `main`.
- Every feature ships with unit tests of its logic.
- Comments in English, only when needed.
