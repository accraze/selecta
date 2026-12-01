//! Wheel-up, rewind and record-stop effects.
//!
//! The input is recorded into a ring buffer all the time. Holding Pull Up (or any MIDI note)
//! hands the output to a virtual record playing that buffer, starting exactly where the live
//! signal is, and runs a speed gesture on it:
//! - Stop: the platter slows to a halt over Time, pitch falling with it.
//! - Rewind: the record is yanked backwards and spins back to a stop over Time (a wheel-up).
//!
//! While held after the gesture the record stays stopped (silent). Letting go spins it back up
//! to speed over Spin-Up, then crossfades to the live signal so the track stays in time.

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

mod editor;

/// Bypass crossfade time in seconds, long enough to avoid clicks
const BYPASS_FADE: f32 = 0.01;
/// Crossfade between the record and the live input, in seconds
const DECK_FADE: f32 = 0.02;
/// Ring buffer length in seconds: a full-length rewind plus spin-up fits with room to spare
const BUF_SECONDS: f32 = 16.0;
/// Top reverse speed of a rewind
const REWIND_SPEED: f32 = 3.0;
/// Share of a rewind spent reversing the platter, before it spins down
const FLICK: f32 = 0.08;

#[derive(Enum, PartialEq, Clone, Copy, Debug)]
enum Mode {
    Stop,
    Rewind,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    /// Output is the live input; the record turns at speed 1 with no lag
    Live,
    /// Running the gesture: `t` samples into `len`, starting from speed `from`
    Gesture { t: f32, len: f32, from: f32 },
    /// Stopped at the end of the gesture, still held
    Stopped,
    /// Released: speeding from `from` back to 1
    SpinUp { t: f32, len: f32, from: f32 },
    /// Back at speed, crossfading to the live input
    Return,
}

/// Platter speed `u` (0..1) of the way through a gesture that started at speed `from`.
fn gesture_speed(mode: Mode, u: f32, from: f32) -> f32 {
    match mode {
        Mode::Stop => from * (1.0 - u),
        Mode::Rewind if u < FLICK => from + (-REWIND_SPEED - from) * u / FLICK,
        Mode::Rewind => -REWIND_SPEED * ((1.0 - u) / (1.0 - FLICK)).powi(2),
    }
}

/// The ring buffer and the virtual record reading it.
struct Deck {
    buf: [Vec<f32>; 2],
    /// Index of the newest sample
    w: usize,
    /// How far the record is behind the live input, in samples. f64 so the fraction stays
    /// precise seconds behind.
    lag: f64,
    speed: f32,
    phase: Phase,
    /// 0 = live input, 1 = record
    mix: f32,
    held: bool,
}

impl Deck {
    /// Allocates, so call it from `initialize()` only.
    fn new(fs: f32) -> Self {
        let cells = (BUF_SECONDS * fs) as usize;
        Self {
            buf: [vec![0.0; cells], vec![0.0; cells]],
            w: 0,
            lag: 0.0,
            speed: 1.0,
            phase: Phase::Live,
            mix: 0.0,
            held: false,
        }
    }

    fn reset(&mut self) {
        self.buf.iter_mut().for_each(|b| b.fill(0.0));
        self.lag = 0.0;
        self.speed = 1.0;
        self.phase = Phase::Live;
        self.mix = 0.0;
        self.held = false;
    }

    /// `time` and `spin_up` are in samples, `fade` is the mix step per sample.
    fn process(
        &mut self,
        x: [f32; 2],
        held: bool,
        mode: Mode,
        time: f32,
        spin_up: f32,
        fade: f32,
    ) -> [f32; 2] {
        let cap = self.buf[0].len();
        self.w = (self.w + 1) % cap;
        self.buf[0][self.w] = x[0];
        self.buf[1][self.w] = x[1];

        if held && !self.held {
            self.phase = Phase::Gesture {
                t: 0.0,
                len: time.max(1.0),
                from: self.speed,
            };
        } else if !held && self.held && self.phase != Phase::Live {
            self.phase = if spin_up >= 1.0 {
                Phase::SpinUp {
                    t: 0.0,
                    len: spin_up,
                    from: self.speed,
                }
            } else {
                Phase::Return
            };
        }
        self.held = held;

        self.speed = match &mut self.phase {
            Phase::Live | Phase::Return => 1.0,
            Phase::Stopped => 0.0,
            Phase::Gesture { t, len, from } => {
                let s = gesture_speed(mode, *t / *len, *from);
                *t += 1.0;
                if *t >= *len {
                    self.phase = Phase::Stopped;
                }
                s
            }
            Phase::SpinUp { t, len, from } => {
                let s = *from + (1.0 - *from) * *t / *len;
                *t += 1.0;
                if *t >= *len {
                    self.phase = Phase::Return;
                }
                s
            }
        };

        let target = match self.phase {
            Phase::Live | Phase::Return => 0.0,
            _ => 1.0,
        };
        self.mix += (target - self.mix).clamp(-fade, fade);
        if self.phase == Phase::Return && self.mix == 0.0 {
            self.phase = Phase::Live;
            self.lag = 0.0;
        }
        if self.phase == Phase::Live && self.mix == 0.0 {
            return x;
        }

        // Speed is at most 1, so the record never gets ahead of the input. Held past the buffer,
        // it slips forward with the write head (silently, since it's stopped).
        self.lag = (self.lag + 1.0 - self.speed as f64).clamp(0.0, (cap - 2) as f64);
        let whole = self.lag as usize;
        let frac = (self.lag - whole as f64) as f32;
        let i0 = (self.w + cap - whole) % cap;
        let i1 = (i0 + cap - 1) % cap;
        // A record's level falls with its speed, which also keeps a stopped platter silent
        // instead of holding a DC level. shortcut: linear interpolation, no anti-aliasing on
        // fast rewinds; add a band-limited reader if the aliasing sounds wrong.
        let g = self.speed.abs().min(1.0).sqrt();
        [0, 1].map(|c| {
            let rec = (self.buf[c][i0] + (self.buf[c][i1] - self.buf[c][i0]) * frac) * g;
            x[c] + (rec - x[c]) * self.mix
        })
    }
}

/// Deck state for the editor's platter, updated once per block.
#[derive(Default)]
pub struct Shared {
    /// Platter speed as f32 bits
    speed: AtomicU32,
    /// The record is playing instead of the live input
    engaged: AtomicBool,
}

struct Selecta {
    params: Arc<SelectaParams>,
    shared: Arc<Shared>,
    sample_rate: f32,
    deck: Deck,
    /// MIDI notes currently held
    notes: u32,
    /// 0 = bypassed, 1 = fully processed
    wet: f32,
}

#[derive(Params)]
struct SelectaParams {
    #[persist = "editor-size"]
    editor_state: Arc<EguiState>,
    #[id = "pull"]
    pull: BoolParam,
    #[id = "mode"]
    mode: EnumParam<Mode>,
    #[id = "time"]
    time: FloatParam,
    #[id = "spinup"]
    spin_up: FloatParam,
    #[id = "bypass"]
    bypass: BoolParam,
}

fn seconds(name: &str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(
        name,
        default,
        FloatRange::Skewed {
            min,
            max,
            factor: FloatRange::skew_factor(-1.5),
        },
    )
    .with_unit(" s")
    .with_value_to_string(formatters::v2s_f32_rounded(2))
}

impl Default for SelectaParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(editor::WIDTH, editor::HEIGHT),
            pull: BoolParam::new("Pull Up", false),
            mode: EnumParam::new("Mode", Mode::Rewind),
            time: seconds("Time", 1.0, 0.05, 4.0),
            spin_up: seconds("Spin-Up", 0.0, 0.0, 2.0),
            bypass: BoolParam::new("Bypass", false).make_bypass(),
        }
    }
}

impl Default for Selecta {
    fn default() -> Self {
        Self {
            params: Arc::new(SelectaParams::default()),
            shared: Arc::new(Shared::default()),
            sample_rate: 48000.0,
            deck: Deck::new(1.0),
            notes: 0,
            wet: 1.0,
        }
    }
}

impl Plugin for Selecta {
    const NAME: &'static str = "Selecta";
    const VENDOR: &'static str = "accraze";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    const MIDI_INPUT: MidiConfig = MidiConfig::Basic;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(self.params.clone(), self.shared.clone())
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl InitContext<Self>,
    ) -> bool {
        // Allocated here because reset() can run on the audio thread
        self.sample_rate = buffer_config.sample_rate;
        self.deck = Deck::new(self.sample_rate);
        self.reset();
        true
    }

    fn reset(&mut self) {
        self.deck.reset();
        self.notes = 0;
        self.wet = if self.params.bypass.value() { 0.0 } else { 1.0 };
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let fs = self.sample_rate;
        let bypass_step = 1.0 / (BYPASS_FADE * fs);
        let deck_step = 1.0 / (DECK_FADE * fs);
        let mut event = context.next_event();

        for (i, mut frame) in buffer.iter_samples().enumerate() {
            while let Some(ev) = event {
                if ev.timing() > i as u32 {
                    break;
                }
                match ev {
                    NoteEvent::NoteOn { velocity, .. } if velocity > 0.0 => self.notes += 1,
                    NoteEvent::NoteOn { .. } | NoteEvent::NoteOff { .. } => {
                        self.notes = self.notes.saturating_sub(1)
                    }
                    _ => {}
                }
                event = context.next_event();
            }

            let held = self.params.pull.value() || self.notes > 0;
            let target = if self.params.bypass.value() { 0.0 } else { 1.0 };
            self.wet += (target - self.wet).clamp(-bypass_step, bypass_step);

            // Mono runs through the stereo deck with both sides the same
            let stereo = frame.len() > 1;
            let l = *frame.get_mut(0).unwrap();
            let r = if stereo {
                *frame.get_mut(1).unwrap()
            } else {
                l
            };

            // Keeps recording while bypassed, so un-bypassing mid-gesture has audio to play
            let out = self.deck.process(
                [l, r],
                held,
                self.params.mode.value(),
                self.params.time.value() * fs,
                self.params.spin_up.value() * fs,
                deck_step,
            );
            for (c, sample) in frame.iter_mut().enumerate() {
                let dry = *sample;
                *sample = dry + (out[c] - dry) * self.wet;
            }
        }
        self.shared
            .speed
            .store(self.deck.speed.to_bits(), Ordering::Relaxed);
        self.shared
            .engaged
            .store(self.deck.phase != Phase::Live, Ordering::Relaxed);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for Selecta {
    const CLAP_ID: &'static str = "com.accraze.selecta";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Wheel-up, rewind and record-stop effects");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Stereo,
        ClapFeature::Mono,
        ClapFeature::Glitch,
    ];
}

impl Vst3Plugin for Selecta {
    const VST3_CLASS_ID: [u8; 16] = *b"SelectaWheelUp!!";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx];
}

nih_export_clap!(Selecta);
nih_export_vst3!(Selecta);

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    const FS: f32 = 48000.0;
    const FADE: f32 = 1.0 / (DECK_FADE * FS);

    fn sine(i: usize) -> f32 {
        0.5 * (2.0 * PI * 440.0 * i as f32 / FS).sin()
    }

    /// Runs `n` samples of a sine from sample `start`, returning the left output.
    fn run(d: &mut Deck, start: usize, n: usize, held: bool, mode: Mode, spin: f32) -> Vec<f32> {
        (start..start + n)
            .map(|i| d.process([sine(i); 2], held, mode, FS, spin, FADE)[0])
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|y| y * y).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn crossings(x: &[f32]) -> usize {
        x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
    }

    fn max_step(x: &[f32]) -> f32 {
        x.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn stop_slows_to_silence_and_drops_back_in() {
        let mut d = Deck::new(FS);
        let n = FS as usize;
        assert_eq!(run(&mut d, 0, 4800, false, Mode::Stop, 0.0)[100], sine(100));
        // One second stop: no click going in, pitch falls, silent at the end
        let stop = run(&mut d, 4800, n, true, Mode::Stop, 0.0);
        let (a, b) = (crossings(&stop[..n / 4]), crossings(&stop[3 * n / 4..]));
        println!(
            "stop crossings {a} -> {b}, rms tail {}",
            rms(&stop[n - 480..])
        );
        assert!(max_step(&stop) < 0.07, "click {}", max_step(&stop));
        assert!(b * 3 < a && rms(&stop[n - 480..]) < 0.02);
        // Holding past the end stays silent; releasing returns to the live input after the fade
        assert!(run(&mut d, 4800 + n, n, true, Mode::Stop, 0.0)
            .iter()
            .all(|y| y.abs() < 1e-3));
        let back = run(&mut d, 4800 + 2 * n, 4800, false, Mode::Stop, 0.0);
        assert_eq!(d.phase, Phase::Live);
        assert_eq!(back[4799], sine(4800 + 2 * n + 4799));
    }

    #[test]
    fn rewind_plays_backwards_then_spins_up() {
        let mut d = Deck::new(FS);
        let n = FS as usize;
        run(&mut d, 0, 2 * n, false, Mode::Rewind, 0.0);
        let rw = run(&mut d, 2 * n, n, true, Mode::Rewind, 0.0);
        // Reversing runs the record back past where it started, so it falls far behind live
        println!("rewind lag {:.2} s, rms {}", d.lag / FS as f64, rms(&rw));
        assert!(d.lag > 1.8 * FS as f64 && rms(&rw[..n / 2]) > 0.2);
        assert!(max_step(&rw) < 0.25, "click {}", max_step(&rw));
        // Let go with half a second of spin-up: back to speed, then back to live
        let spin = run(&mut d, 3 * n, n, false, Mode::Rewind, 0.5 * FS);
        assert!(rms(&spin[n / 4..n / 2]) > 0.2, "spin-up is silent");
        assert_eq!(d.phase, Phase::Live);
        assert_eq!(spin[n - 1], sine(4 * n - 1));
    }

    #[test]
    fn retrigger_and_long_holds_stay_bounded() {
        let mut d = Deck::new(FS);
        let n = FS as usize;
        // Tap the trigger repeatedly mid-gesture and mid-return, then hold far past the buffer
        let mut out = Vec::new();
        for k in 0..20 {
            out.extend(run(&mut d, k * 4000, 3000, true, Mode::Rewind, 0.0));
            out.extend(run(
                &mut d,
                k * 4000 + 3000,
                1000,
                false,
                Mode::Stop,
                0.2 * FS,
            ));
        }
        out.extend(run(&mut d, 80000, 20 * n, true, Mode::Stop, 0.0));
        out.extend(run(&mut d, 80000 + 20 * n, n, false, Mode::Stop, FS * 0.5));
        assert!(out.iter().all(|y| y.is_finite() && y.abs() <= 0.5 + 1e-4));
        assert!(d.lag < d.buf[0].len() as f64);
    }
}
