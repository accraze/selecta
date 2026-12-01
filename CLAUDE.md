# Selecta

Wheel-up / rewind / record-stop plugin (CLAP/VST3) in Rust using nih-plug, inspired by PotenzaDSP's
PullUpMachine. Single crate, all DSP in `src/lib.rs`. Scaffolding and CI copied from `../vibe`.
The user runs it in Bitwig Studio on Linux (CLAP).

## Commands

```sh
cargo xtask bundle selecta --release && cp -r target/bundled/Selecta.clap ~/.clap/   # build + install
cargo test --release --lib -- --nocapture
cargo clippy --release --lib
```

- Prefix commands with `PATH="$HOME/.cargo/bin:$PATH"` (old distro Rust in `/usr/bin` can't build nih-plug).
- Add user-facing changes to `CHANGELOG.md` under `[Unreleased]`. Releases: `docs/RELEASING.md`.
- The "trailing semicolon in macro" warnings come from nih-plug's export macros.

## DSP structure

- `Deck` writes every input frame into a ring buffer and reads it back `lag` samples behind (f64, so the
  fraction stays precise far behind). Each frame `lag += 1 - speed`; speed never exceeds 1, so the read
  head never passes the write head. At rest `lag = 0`, so switching to the deck is seamless.
- `Phase`: Live -> Gesture (held) -> Stopped -> SpinUp (released, if Spin-Up > 0) -> Return (crossfade
  to live over `DECK_FADE`) -> Live. Retriggering starts a new gesture from the current speed.
- `gesture_speed()` holds the speed curves. Output gain is `sqrt(|speed|)`, so a stopped record is silent.
- Trigger = Pull Up param OR any held MIDI note (sample-accurate).
- GUI in `src/editor.rs`: a turntable. `Shared` (speed bits + engaged, stored once per block) drives the
  platter angle, integrated in egui memory at 33 1/3 rpm x speed. Pressing the button or the record holds
  the Pull Up param via `momentary()`, which only releases presses the editor made. `knob()`, `screw()`
  and window scaling come from Vibe. Preview it standalone (see the verify-UI memory) before handing over.
- The audio thread must not allocate (`assert_process_allocs`). Buffers are allocated in `initialize()`.
- `CLAP_ID` and `VST3_CLASS_ID` must never change, or saved projects lose the plugin.
