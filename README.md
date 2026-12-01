# Selecta

Wheel-up, rewind and record-stop effects for your DAW (CLAP/VST3, Linux). Selecta records its input
all the time; when you pull up, the output switches to a virtual record playing that recording and
changes its speed, like a hand on the platter.

## Controls

| Control | What it does |
|---------|--------------|
| **Pull Up** | Hold to run the gesture, release to drop back in. Holding the record on the faceplate or any MIDI note does the same. |
| **Mode** | **Rewind**: the record is yanked backwards and spins down (a wheel-up). **Stop**: the platter slows to a halt. |
| **Time** | How long the gesture takes, 0.05–4 s. |
| **Spin-Up** | On release, how long the record takes to get back to speed before it fades to the live signal. 0 drops straight back in. |

Holding past the end of the gesture leaves the record stopped (silent). On release Selecta crossfades
back to the live input, so the track stays in time with the session.

## Build

Needs Rust (stable) and, on Linux, `libx11-xcb-dev libxcb1-dev libxcb-dri2-0-dev libxcb-icccm4-dev
libxcursor-dev libxkbcommon-dev libxcb-shape0-dev libxcb-xfixes0-dev libgl-dev`.

```sh
cargo xtask bundle selecta --release
cp -r target/bundled/Selecta.clap ~/.clap/
```

## License

GPL-3.0-or-later
