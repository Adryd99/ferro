//! The trainer's sounds (ADR-0179). Their WAV files are made here, from code: tones and noise
//! with envelopes, computed with `libm` and a fixed noise generator, so the same bytes come out
//! on every platform and nothing is downloaded. `FERRO_SOUND_BLESS=1 cargo test -p angle_trainer
//! --test sounds` writes them into `content/sounds/` (Git LFS); otherwise the test checks that
//! the files are exactly what the code makes, and that every sound of the trainer loads.

use std::f64::consts::TAU;
use std::fs;
use std::path::PathBuf;

use angle_trainer::GAME;
use angle_trainer::sounds::ALL;
use ferro_app::AudioOutput;
use ferro_audio::SoundLibrary;

/// Samples per second of the files.
const RATE: u32 = 48_000;

/// The loudest sample of a sound, as a fraction of full scale (headroom for the variations'
/// gain and the mix).
const PEAK: f64 = 0.8;

/// White noise from a 32-bit xorshift: the same sequence everywhere.
struct Noise(u32);

impl Noise {
    /// The next sample, in [-1, 1].
    fn next(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        f64::from(x) / f64::from(u32::MAX) * 2.0 - 1.0
    }
}

/// A sine of `hz` at time `t`.
fn sine(hz: f64, t: f64) -> f64 {
    libm::sin(TAU * hz * t)
}

/// A linear attack of `attack` seconds and an exponential decay of time constant `decay` from
/// `start` (silence before).
fn envelope(t: f64, start: f64, attack: f64, decay: f64) -> f64 {
    let local = t - start;
    if local < 0.0 {
        return 0.0;
    }
    let rise = if attack > 0.0 {
        (local / attack).min(1.0)
    } else {
        1.0
    };
    rise * libm::exp(-local / decay)
}

/// A tone of `hz` held from `start` for `length` seconds with short fades in and out.
fn note(t: f64, hz: f64, start: f64, length: f64) -> f64 {
    let local = t - start;
    if !(0.0..length).contains(&local) {
        return 0.0;
    }
    let fade = 0.006;
    let gain = (local / fade).min(1.0) * ((length - local) / fade).min(1.0);
    gain * (sine(hz, t) + 0.25 * sine(2.0 * hz, t))
}

/// `seconds` of samples of `voice`, normalized to [`PEAK`] and faded out at the end.
fn render(seconds: f64, seed: u32, mut voice: impl FnMut(f64, &mut Noise) -> f64) -> Vec<i16> {
    let count = (seconds * f64::from(RATE)) as usize;
    let mut noise = Noise(seed);
    let raw: Vec<f64> = (0..count)
        .map(|i| voice(i as f64 / f64::from(RATE), &mut noise))
        .collect();
    let loudest = raw
        .iter()
        .fold(0.0_f64, |max, sample| max.max(sample.abs()));
    let scale = if loudest > 0.0 { PEAK / loudest } else { 0.0 };
    let tail = (0.005 * f64::from(RATE)) as usize;
    raw.iter()
        .enumerate()
        .map(|(i, sample)| {
            // Zero at the last sample: the sound always ends in silence.
            let fade = ((count - 1 - i) as f64 / tail as f64).min(1.0);
            (sample * scale * fade * f64::from(i16::MAX)).round() as i16
        })
        .collect()
}

/// A one-pole low-pass at `cutoff` Hz: `y += a (x - y)`.
struct LowPass {
    alpha: f64,
    state: f64,
}

impl LowPass {
    fn new(cutoff: f64) -> Self {
        Self {
            alpha: 1.0 - libm::exp(-TAU * cutoff / f64::from(RATE)),
            state: 0.0,
        }
    }

    fn filter(&mut self, input: f64) -> f64 {
        self.state += self.alpha * (input - self.state);
        self.state
    }
}

/// Every sound of the trainer: its file name and samples.
fn sounds() -> Vec<(&'static str, Vec<i16>)> {
    // The body hit: a short bright tick and a click of noise.
    let hit = render(0.08, 0x1234_5678, |t, noise| {
        0.6 * sine(2_200.0, t) * envelope(t, 0.0, 0.001, 0.018)
            + 0.3 * noise.next() * envelope(t, 0.0, 0.0005, 0.004)
    });
    // The headshot: a ringing "ding" of three partials.
    let headshot = render(0.45, 0x0bad_cafe, |t, noise| {
        (0.5 * sine(2_637.0, t) + 0.3 * sine(3_951.0, t) + 0.15 * sine(5_274.0, t))
            * envelope(t, 0.0, 0.001, 0.12)
            + 0.2 * noise.next() * envelope(t, 0.0, 0.0005, 0.003)
    });
    // The kill: two rising tones.
    let kill = render(0.34, 0x0dec_0de5, |t, _| {
        note(t, 784.0, 0.0, 0.12) * 0.9 + note(t, 1_175.0, 0.11, 0.22) * envelope(t, 0.11, 0.0, 0.2)
    });
    // The reload: the magazine out (a high click), then in (a lower click and a thump).
    let mut out_click = LowPass::new(4_000.0);
    let mut in_click = LowPass::new(2_000.0);
    let reload = render(0.6, 0x5eed_0001, |t, noise| {
        let n = noise.next();
        out_click.filter(n) * envelope(t, 0.02, 0.0005, 0.012)
            + 0.6 * sine(1_500.0, t) * envelope(t, 0.02, 0.0005, 0.01)
            + in_click.filter(n) * envelope(t, 0.38, 0.0005, 0.016)
            + 0.7 * sine(120.0, t) * envelope(t, 0.38, 0.002, 0.05)
    });
    // The bot's shot: a dry crack of low-passed noise over a low thump.
    let mut crack = LowPass::new(2_500.0);
    let bot_shot = render(0.38, 0x00b0_7000, |t, noise| {
        crack.filter(noise.next()) * envelope(t, 0.0, 0.0005, 0.045)
            + 0.6 * sine(75.0, t) * envelope(t, 0.0, 0.001, 0.08)
            + 0.3 * sine(180.0, t) * envelope(t, 0.0, 0.001, 0.03)
    });
    // The round's start: a short high beep.
    let round_start = render(0.26, 0x0000_0001, |t, _| note(t, 1_046.5, 0.0, 0.25));
    // The round's end: two falling tones.
    let round_end = render(0.42, 0x0000_0002, |t, _| {
        note(t, 784.0, 0.0, 0.18) + note(t, 523.25, 0.2, 0.21)
    });
    vec![
        ("hit", hit),
        ("headshot", headshot),
        ("kill", kill),
        ("reload", reload),
        ("bot_shot", bot_shot),
        ("round_start", round_start),
        ("round_end", round_end),
    ]
}

/// A mono 16-bit PCM WAV file of `samples` at [`RATE`].
fn wav(samples: &[i16]) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).expect("a short sound");
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // size of the fmt chunk
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes per second
    bytes.extend_from_slice(&2u16.to_le_bytes()); // bytes per frame
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

fn sounds_folder() -> PathBuf {
    GAME.content_root().path().join("sounds")
}

#[test]
fn the_sound_files_are_what_the_code_makes() {
    let bless = std::env::var("FERRO_SOUND_BLESS").is_ok_and(|value| value == "1");
    let folder = sounds_folder();
    for (name, samples) in sounds() {
        let bytes = wav(&samples);
        let path = folder.join(format!("{name}.wav"));
        if bless {
            fs::write(&path, &bytes).expect("write the sound");
            continue;
        }
        let found = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "{}: {error}; make it with FERRO_SOUND_BLESS=1 cargo test -p angle_trainer \
                 --test sounds",
                path.display()
            )
        });
        assert!(
            !found.starts_with(b"version https://git-lfs"),
            "{} is a Git LFS pointer: run `git lfs pull`",
            path.display()
        );
        assert!(
            found == bytes,
            "{} is not what tests/sounds.rs makes: run it with FERRO_SOUND_BLESS=1 after a \
             change of the code",
            path.display()
        );
    }
}

#[test]
fn the_sounds_are_short_loud_enough_and_never_clip() {
    for (name, samples) in sounds() {
        let seconds = samples.len() as f64 / f64::from(RATE);
        assert!((0.05..=0.7).contains(&seconds), "{name}: {seconds} s");
        let peak = samples
            .iter()
            .map(|sample| sample.unsigned_abs())
            .max()
            .unwrap_or(0);
        let expected = (PEAK * f64::from(i16::MAX)).round() as u16;
        assert!(peak.abs_diff(expected) <= 1, "{name}: peak {peak}");
        assert_eq!(samples.last(), Some(&0), "{name} fades out to silence");
    }
}

#[test]
fn every_sound_of_the_trainer_loads() {
    let root = GAME.content_root();
    let library = SoundLibrary::load_dir(root.path()).expect("the trainer's sounds read");
    for sound in ALL {
        assert!(
            library.get(sound).is_some(),
            "{sound} is a sound of the trainer"
        );
    }
    ferro_app::engine::load_audio(&root, AudioOutput::Null)
        .unwrap_or_else(|error| panic!("the WAVs decode: {error:?}"));
}
