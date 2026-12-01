//! Deterministic procedural generator and verifier for Neon Gauntlet's binary assets:
//! - 14 synthesized sci-fi WAV sound effects in `content/sounds/*.wav`
//! - 6 stylized cyber-panel PBR textures (albedo, normal, ORM) in `content/textures/*.png`
//!
//! Run with `NEON_GEN_ASSETS=1 cargo test -p neon_gauntlet --test assets` to regenerate them.

use std::f32::consts::TAU;
use std::fs;
use std::path::Path;

use image::{Rgba, RgbaImage};
use neon_gauntlet::GAME;

const SAMPLE_RATE: u32 = 44_100;

/// Simple deterministic hash noise in `[-1, 1]` from sample index and seed.
fn noise(i: usize, seed: u32) -> f32 {
    let mut x = (i as u32)
        .wrapping_mul(747_796_405)
        .wrapping_add(seed.wrapping_mul(289_133_645));
    x = ((x >> ((x >> 28).wrapping_add(4))) ^ x).wrapping_mul(277_803_737);
    x = (x >> 22) ^ x;
    (x as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Encodes mono 16-bit PCM samples as a canonical RIFF/WAVE byte buffer.
fn encode_wav(samples: &[f32]) -> Vec<u8> {
    let num_samples = samples.len() as u32;
    let data_bytes = num_samples * 2;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity((44 + data_bytes) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1_u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2_u16.to_le_bytes()); // block align
    out.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let pcm = (clamped * 32_767.0).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
    out
}

fn synth_samples(duration_secs: f32, mut f: impl FnMut(usize, f32) -> f32) -> Vec<u8> {
    let count = (duration_secs * SAMPLE_RATE as f32).round() as usize;
    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        let t = i as f32 / SAMPLE_RATE as f32;
        samples.push(f(i, t));
    }
    encode_wav(&samples)
}

fn all_sounds() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        // Punchy electric plasma pulse rifle shot: sharp downward laser chirp + sub punch + hiss.
        (
            "sounds/pulse_shot.wav",
            synth_samples(0.18, |i, t| {
                let env = libm::expf(-t * 24.0);
                let sub_env = libm::expf(-t * 36.0);
                let freq = 140.0 + 1350.0 * libm::expf(-t * 48.0);
                let laser = libm::sinf(TAU * freq * t) * 0.55;
                let sub = libm::sinf(TAU * (85.0 + 70.0 * sub_env) * t) * sub_env * 0.48;
                let crack = noise(i, 11) * libm::expf(-t * 65.0) * 0.35;
                (laser * env + sub + crack) * 0.82
            }),
        ),
        // Crisp hit marker blip.
        (
            "sounds/hit.wav",
            synth_samples(0.075, |_, t| {
                let env = libm::expf(-t * 55.0);
                let tone = libm::sinf(TAU * 1380.0 * t) + 0.4 * libm::sinf(TAU * 2070.0 * t);
                tone * env * 0.52
            }),
        ),
        // Bright critical core hit double chime.
        (
            "sounds/crit_hit.wav",
            synth_samples(0.14, |_, t| {
                let env1 = libm::expf(-t * 32.0);
                let env2 = if t > 0.035 {
                    libm::expf(-(t - 0.035) * 28.0)
                } else {
                    0.0
                };
                let c1 = libm::sinf(TAU * 1760.0 * t) * env1;
                let c2 = libm::sinf(TAU * 2637.0 * t) * env2;
                (c1 * 0.5 + c2 * 0.6) * 0.72
            }),
        ),
        // Neon synth kill confirmation chord (rising fifth + sparkle).
        (
            "sounds/kill.wav",
            synth_samples(0.26, |_, t| {
                let env = libm::expf(-t * 11.5);
                let f1 = libm::sinf(TAU * 523.25 * t);
                let f2 = libm::sinf(TAU * 783.99 * t);
                let f3 = libm::sinf(TAU * 1046.5 * t) * libm::expf(-t * 18.0);
                (f1 * 0.38 + f2 * 0.38 + f3 * 0.32) * env * 0.75
            }),
        ),
        // Energy cell reload: eject click + rising capacitor whine.
        (
            "sounds/reload.wav",
            synth_samples(0.45, |i, t| {
                let click = if t < 0.04 {
                    noise(i, 23) * libm::expf(-t * 90.0) * 0.45
                } else {
                    0.0
                };
                let charge_t = (t - 0.08).max(0.0);
                let charge_env = if t >= 0.08 {
                    (charge_t / 0.37).min(1.0) * libm::expf(-(t - 0.38).max(0.0) * 45.0)
                } else {
                    0.0
                };
                let freq = 260.0 + 920.0 * (charge_t / 0.37).min(1.0);
                let hum = libm::sinf(TAU * freq * t) * charge_env * 0.45;
                (click + hum) * 0.75
            }),
        ),
        // 3D spatial enemy plasma bolt (distinct lower magenta pew).
        (
            "sounds/enemy_shot.wav",
            synth_samples(0.20, |i, t| {
                let env = libm::expf(-t * 19.0);
                let freq = 180.0 + 780.0 * libm::expf(-t * 32.0);
                let osc = libm::sinf(TAU * freq * t) + 0.35 * libm::sinf(TAU * freq * 1.5 * t);
                let grit = noise(i, 37) * libm::expf(-t * 45.0) * 0.25;
                (osc * 0.55 + grit) * env * 0.85
            }),
        ),
        // Massive plasma barrel explosion boom (deep sub drop + roaring broadband blast).
        (
            "sounds/explosion.wav",
            synth_samples(0.68, |i, t| {
                let boom_env = libm::expf(-t * 5.2);
                let roar_env = libm::expf(-t * 7.8);
                let sub_freq = 42.0 + 95.0 * libm::expf(-t * 14.0);
                let sub = libm::sinf(TAU * sub_freq * t) * boom_env * 0.65;
                let n1 = noise(i, 51);
                let n2 = noise(i.wrapping_sub(1), 51);
                let low_noise = (n1 + n2) * 0.5 * roar_env * 0.55;
                (sub + low_noise).clamp(-0.98, 0.98) * 0.92
            }),
        ),
        // Emerald jump pad launch whoosh (bright upward harmonic sweep).
        (
            "sounds/jump_pad.wav",
            synth_samples(0.32, |i, t| {
                let env = (t * 25.0).min(1.0) * libm::expf(-t * 8.5);
                let freq = 190.0 + 960.0 * (1.0 - libm::expf(-t * 10.0));
                let sweep = libm::sinf(TAU * freq * t) * 0.55;
                let air = noise(i, 61) * env * 0.22;
                (sweep + air) * env * 0.82
            }),
        ),
        // Cyber-dash whoosh (quick filtered air burst + crisp synth zip).
        (
            "sounds/dash.wav",
            synth_samples(0.18, |i, t| {
                let env = (t * 45.0).min(1.0) * libm::expf(-t * 17.0);
                let freq = 320.0 + 540.0 * libm::expf(-t * 18.0);
                let zip = libm::sinf(TAU * freq * t) * 0.35;
                let whoosh = noise(i, 73) * 0.45;
                (zip + whoosh) * env * 0.78
            }),
        ),
        // Health pickup arpeggio chime.
        (
            "sounds/pickup.wav",
            synth_samples(0.28, |_, t| {
                let freq = if t < 0.08 {
                    587.33
                } else if t < 0.16 {
                    880.0
                } else {
                    1174.66
                };
                let env = libm::expf(-t * 8.5);
                (libm::sinf(TAU * freq * t) * 0.6 + libm::sinf(TAU * freq * 2.0 * t) * 0.2)
                    * env
                    * 0.75
            }),
        ),
        // Player hurt low warning thump.
        (
            "sounds/player_hurt.wav",
            synth_samples(0.20, |i, t| {
                let env = libm::expf(-t * 18.0);
                let thump = libm::sinf(TAU * (110.0 - 45.0 * t) * t) * 0.65;
                let static_hit = noise(i, 89) * libm::expf(-t * 40.0) * 0.25;
                (thump + static_hit) * env * 0.85
            }),
        ),
        // Wave start rising cyber horn fanfare.
        (
            "sounds/wave_start.wav",
            synth_samples(0.45, |_, t| {
                let env = (t * 16.0).min(1.0) * libm::expf(-(t - 0.12).max(0.0) * 6.5);
                let f = if t < 0.14 { 329.63 } else { 493.88 };
                let wave = libm::sinf(TAU * f * t) * 0.55 + libm::sinf(TAU * f * 2.0 * t) * 0.22;
                wave * env * 0.72
            }),
        ),
        // Wave clear bright triumphant chord.
        (
            "sounds/wave_clear.wav",
            synth_samples(0.55, |_, t| {
                let env = (t * 18.0).min(1.0) * libm::expf(-t * 4.8);
                let c = libm::sinf(TAU * 523.25 * t)
                    + libm::sinf(TAU * 659.25 * t)
                    + libm::sinf(TAU * 783.99 * t)
                    + 0.5 * libm::sinf(TAU * 1046.5 * t);
                c * 0.24 * env * 0.8
            }),
        ),
        // Run ended dramatic synth swell.
        (
            "sounds/run_end.wav",
            synth_samples(0.65, |_, t| {
                let env = (t * 12.0).min(1.0) * libm::expf(-t * 3.8);
                let c = libm::sinf(TAU * 261.63 * t)
                    + libm::sinf(TAU * 392.0 * t)
                    + 0.7 * libm::sinf(TAU * 523.25 * t);
                c * 0.3 * env * 0.82
            }),
        ),
    ]
}

/// Generates crisp dark cyber-tile floor textures (albedo, normal, ORM), 256×256 tileable.
fn generate_floor_textures() -> (RgbaImage, RgbaImage, RgbaImage) {
    let size = 256_u32;
    let mut albedo = RgbaImage::new(size, size);
    let mut normal = RgbaImage::new(size, size);
    let mut orm = RgbaImage::new(size, size);

    for y in 0..size {
        for x in 0..size {
            let cell_x = x % 128;
            let cell_y = y % 128;
            let border = !(4..124).contains(&cell_x) || !(4..124).contains(&cell_y);
            let bevel_x = if cell_x == 4 || cell_x == 5 {
                1.0_f32
            } else if cell_x == 122 || cell_x == 123 {
                -1.0
            } else {
                0.0
            };
            let bevel_y = if cell_y == 4 || cell_y == 5 {
                1.0_f32
            } else if cell_y == 122 || cell_y == 123 {
                -1.0
            } else {
                0.0
            };
            let sub_seam = (cell_x == 64 || cell_y == 64) && !border;
            let corner_accent = (cell_x < 16 && cell_y < 16) && !border;

            // Subtle deterministic micro-grain.
            let grain = (noise((y * size + x) as usize, 101) * 4.0) as i32;

            let (r, g, b, occ, rough, metal) = if border {
                (16, 20, 30, 120_u8, 225_u8, 20_u8)
            } else if sub_seam {
                (26, 33, 46, 185, 200, 35)
            } else if corner_accent {
                (38, 52, 70, 235, 110, 130)
            } else {
                (44, 50, 64, 245, 140, 55)
            };

            albedo.put_pixel(
                x,
                y,
                Rgba([
                    (r + grain).clamp(0, 255) as u8,
                    (g + grain).clamp(0, 255) as u8,
                    (b + grain).clamp(0, 255) as u8,
                    255,
                ]),
            );

            let nx = (bevel_x * 0.45 * 127.0 + 128.0).clamp(0.0, 255.0) as u8;
            let ny = (-bevel_y * 0.45 * 127.0 + 128.0).clamp(0.0, 255.0) as u8;
            let nz = if bevel_x != 0.0 || bevel_y != 0.0 {
                228
            } else {
                255
            };
            normal.put_pixel(x, y, Rgba([nx, ny, nz, 255]));
            orm.put_pixel(x, y, Rgba([occ, rough, metal, 255]));
        }
    }
    (albedo, normal, orm)
}

/// Generates sleek dark architectural wall panel textures (albedo, normal, ORM), 256×256 tileable.
fn generate_wall_textures() -> (RgbaImage, RgbaImage, RgbaImage) {
    let size = 256_u32;
    let mut albedo = RgbaImage::new(size, size);
    let mut normal = RgbaImage::new(size, size);
    let mut orm = RgbaImage::new(size, size);

    for y in 0..size {
        for x in 0..size {
            let h_groove = !(3..253).contains(&y) || (126..=129).contains(&y);
            let v_seam = !(3..253).contains(&x);
            let tech_band = (60..=66).contains(&y) || (188..=194).contains(&y);
            let grain = (noise((y * size + x) as usize, 211) * 3.5) as i32;

            let (r, g, b, occ, rough, metal) = if h_groove || v_seam {
                (18, 22, 32, 130_u8, 235_u8, 15_u8)
            } else if tech_band {
                (38, 46, 62, 215, 130, 120)
            } else {
                (52, 58, 74, 245, 195, 25)
            };

            albedo.put_pixel(
                x,
                y,
                Rgba([
                    (r + grain).clamp(0, 255) as u8,
                    (g + grain).clamp(0, 255) as u8,
                    (b + grain).clamp(0, 255) as u8,
                    255,
                ]),
            );

            let ny = if y == 3 || y == 130 {
                180_u8
            } else if y == 252 || y == 125 {
                76_u8
            } else {
                128_u8
            };
            let nx = if x == 3 {
                180_u8
            } else if x == 252 {
                76_u8
            } else {
                128_u8
            };
            normal.put_pixel(x, y, Rgba([nx, ny, 248, 255]));
            orm.put_pixel(x, y, Rgba([occ, rough, metal, 255]));
        }
    }
    (albedo, normal, orm)
}

fn save_or_verify_bytes(path: &Path, bytes: &[u8], generate: bool) {
    if generate {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create asset dir");
        }
        fs::write(path, bytes).expect("write asset file");
    } else {
        let on_disk = fs::read(path).unwrap_or_else(|e| {
            panic!(
                "missing asset `{}` (run with NEON_GEN_ASSETS=1): {e}",
                path.display()
            )
        });
        assert_eq!(
            on_disk,
            bytes,
            "asset `{}` drifted from generator (run with NEON_GEN_ASSETS=1)",
            path.display()
        );
    }
}

fn encode_png(img: &RgbaImage) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .expect("encode png");
    buf.into_inner()
}

#[test]
fn procedural_sounds_and_textures_match_disk() {
    let generate = std::env::var_os("NEON_GEN_ASSETS").is_some();
    let root = GAME.content_root();

    for (rel, wav) in all_sounds() {
        save_or_verify_bytes(&root.path().join(rel), &wav, generate);
    }

    let (fl_a, fl_n, fl_orm) = generate_floor_textures();
    save_or_verify_bytes(
        &root.path().join("textures/arena_floor_albedo.png"),
        &encode_png(&fl_a),
        generate,
    );
    save_or_verify_bytes(
        &root.path().join("textures/arena_floor_normal.png"),
        &encode_png(&fl_n),
        generate,
    );
    save_or_verify_bytes(
        &root.path().join("textures/arena_floor_orm.png"),
        &encode_png(&fl_orm),
        generate,
    );

    let (wl_a, wl_n, wl_orm) = generate_wall_textures();
    save_or_verify_bytes(
        &root.path().join("textures/arena_wall_albedo.png"),
        &encode_png(&wl_a),
        generate,
    );
    save_or_verify_bytes(
        &root.path().join("textures/arena_wall_normal.png"),
        &encode_png(&wl_n),
        generate,
    );
    save_or_verify_bytes(
        &root.path().join("textures/arena_wall_orm.png"),
        &encode_png(&wl_orm),
        generate,
    );
}
