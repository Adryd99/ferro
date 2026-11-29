//! The trainer's gunshot, `content/sounds/gunshot.wav` (ADR-0155): generated here, never
//! downloaded. A crack of bright noise, a low thump, the boom of low-passed noise and a short
//! room tail, as 16-bit mono PCM at 48 kHz. Only additions, multiplications, divisions and
//! rounding of `f32` (no platform math library), so the bytes are the same on every machine.

/// Samples per second.
pub const RATE: u32 = 48_000;

/// Length in samples: 0.6 s.
pub const LENGTH: usize = 28_800;

/// Samples of the rise at the start (0.25 ms): no click.
const ATTACK: usize = 12;

/// Samples of the fade to silence at the end (20 ms, the last one silent): no click.
const FADE: usize = 960;

/// Cosine and sine of the thump's step, 2π · 85 Hz / 48 kHz, written out so that no math library
/// computes them.
const THUMP_STEP: (f32, f32) = (0.999_938_1, 0.011_126_244);

/// The bytes of the WAV file: a RIFF header with one `fmt ` chunk (PCM) and the `data` chunk.
pub fn wav() -> Vec<u8> {
    let samples = samples();
    let data_len = u32::try_from(samples.len() * 2).expect("a short sound");
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1_u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes per second
    bytes.extend_from_slice(&2_u16.to_le_bytes()); // bytes per frame
    bytes.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// White noise in [-1, 1) from a 32-bit xorshift.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 8_388_608.0 - 1.0
    }
}

/// A one-pole low-pass filter: `coefficient` near 0 keeps only the lows.
struct LowPass {
    state: f32,
    coefficient: f32,
}

impl LowPass {
    fn run(&mut self, input: f32) -> f32 {
        self.state += self.coefficient * (input - self.state);
        self.state
    }
}

/// An exponential decay: multiplied by `factor` at every sample.
struct Decay {
    level: f32,
    factor: f32,
}

impl Decay {
    fn next(&mut self) -> f32 {
        let level = self.level;
        self.level *= self.factor;
        level
    }
}

/// The samples of the gunshot.
pub fn samples() -> Vec<i16> {
    let mut noise = Noise(0x2545_f491);
    // The crack: broadband noise gone in about 6 ms.
    let mut crack = Decay {
        level: 1.0,
        factor: 0.9965,
    };
    // The boom: noise below about 700 Hz, about 70 ms.
    let mut boom_filter = LowPass {
        state: 0.0,
        coefficient: 0.09,
    };
    let mut boom = Decay {
        level: 3.0,
        factor: 0.9997,
    };
    // The thump: an 85 Hz sine (a turning phasor), about 60 ms.
    let (mut re, mut im) = (1.0_f32, 0.0_f32);
    let mut thump = Decay {
        level: 1.0,
        factor: 0.999_65,
    };
    // The room: noise below about 250 Hz, about 260 ms.
    let mut room_filter = LowPass {
        state: 0.0,
        coefficient: 0.03,
    };
    let mut room = Decay {
        level: 4.0,
        factor: 0.999_92,
    };
    let (cos, sin) = THUMP_STEP;
    (0..LENGTH)
        .map(|n| {
            let rise = if n < ATTACK {
                (n + 1) as f32 / ATTACK as f32
            } else {
                1.0
            };
            let left = LENGTH - 1 - n;
            let end = if left < FADE {
                left as f32 / FADE as f32
            } else {
                1.0
            };
            let white = noise.next();
            let mixed = 0.8 * white * crack.next()
                + 0.7 * boom_filter.run(white) * boom.next()
                + 0.9 * im * thump.next()
                + 0.25 * room_filter.run(noise.next()) * room.next();
            (re, im) = (re * cos - im * sin, re * sin + im * cos);
            // A soft clip of the loud start: 1.5 x - 0.5 x³ up to full scale.
            let x = (mixed * rise).clamp(-1.0, 1.0);
            let shaped = (1.5 * x - 0.5 * x * x * x) * end * 0.9;
            (shaped * 32767.0).round() as i16
        })
        .collect()
}
