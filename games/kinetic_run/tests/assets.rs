//! Deterministic procedural generator and verifier for Kinetic Run's binary assets:
//! - 12 synthesized parkour & speedrun WAV sound effects in `content/sounds/*.wav`
//! - 9 crisp Mirror's Edge-inspired architectural PBR textures in `content/textures/*.png`
//!
//! Run with `KINETIC_GEN_ASSETS=1 cargo test -p kinetic_run --test assets` to regenerate.

use std::f32::consts::TAU;
use std::fs;
use std::path::Path;

use image::{Rgba, RgbaImage};
use kinetic_run::GAME;

const SAMPLE_RATE: u32 = 44_100;

fn noise(i: usize, seed: u32) -> f32 {
    let mut x = (i as u32)
        .wrapping_mul(747_796_405)
        .wrapping_add(seed.wrapping_mul(289_133_645));
    x = ((x >> ((x >> 28).wrapping_add(4))) ^ x).wrapping_mul(277_803_737);
    x = (x >> 22) ^ x;
    (x as f32 / u32::MAX as f32) * 2.0 - 1.0
}

fn encode_wav(samples: &[f32]) -> Vec<u8> {
    let num_samples = samples.len() as u32;
    let data_bytes = num_samples * 2;
    let riff_size = 36 + data_bytes;
    let mut out = Vec::with_capacity((44 + data_bytes) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        let pcm = (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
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
        // Crisp high-velocity kinetic pistol snap.
        (
            "sounds/pistol_shot.wav",
            synth_samples(0.14, |i, t| {
                let env = libm::expf(-t * 32.0);
                let freq = 220.0 + 1600.0 * libm::expf(-t * 58.0);
                let snap = libm::sinf(TAU * freq * t) * 0.55;
                let punch = libm::sinf(TAU * 120.0 * t) * libm::expf(-t * 44.0) * 0.42;
                let air = noise(i, 13) * libm::expf(-t * 80.0) * 0.32;
                (snap * env + punch + air) * 0.8
            }),
        ),
        // Crystalline target shatter + bright time-bonus double bell.
        (
            "sounds/target_shatter.wav",
            synth_samples(0.28, |i, t| {
                let glass = noise(i, 29) * libm::expf(-t * 38.0) * 0.25;
                let c1 = libm::sinf(TAU * 1174.66 * t) * libm::expf(-t * 14.0);
                let c2 = if t > 0.045 {
                    libm::sinf(TAU * 1760.0 * t) * libm::expf(-(t - 0.045) * 12.0)
                } else {
                    0.0
                };
                (glass + c1 * 0.45 + c2 * 0.55) * 0.8
            }),
        ),
        // Laser gate unlocked harmonic power-down + chime.
        (
            "sounds/gate_unlock.wav",
            synth_samples(0.45, |_, t| {
                let env = (t * 24.0).min(1.0) * libm::expf(-t * 5.8);
                let chord = libm::sinf(TAU * 440.0 * t)
                    + libm::sinf(TAU * 659.25 * t)
                    + libm::sinf(TAU * 880.0 * t);
                chord * 0.28 * env * 0.85
            }),
        ),
        // Horizontal speed-boost turbine surge.
        (
            "sounds/speed_boost.wav",
            synth_samples(0.32, |i, t| {
                let env = (t * 30.0).min(1.0) * libm::expf(-t * 8.5);
                let freq = 260.0 + 1100.0 * (1.0 - libm::expf(-t * 11.0));
                let turbine = libm::sinf(TAU * freq * t) * 0.5;
                let wind = noise(i, 41) * 0.3;
                (turbine + wind) * env * 0.85
            }),
        ),
        // Vertical jump-pad springy whoosh.
        (
            "sounds/launch_pad.wav",
            synth_samples(0.35, |i, t| {
                let env = (t * 28.0).min(1.0) * libm::expf(-t * 7.8);
                let freq = 180.0 + 880.0 * (1.0 - libm::expf(-t * 9.5));
                let sweep = libm::sinf(TAU * freq * t) * 0.58;
                let air = noise(i, 53) * 0.22;
                (sweep + air) * env * 0.84
            }),
        ),
        // Air-dash crisp directional burst.
        (
            "sounds/air_dash.wav",
            synth_samples(0.18, |i, t| {
                let env = (t * 48.0).min(1.0) * libm::expf(-t * 18.0);
                let zip = libm::sinf(TAU * (420.0 + 600.0 * libm::expf(-t * 22.0)) * t) * 0.35;
                let whoosh = noise(i, 67) * 0.48;
                (zip + whoosh) * env * 0.78
            }),
        ),
        // Wall-jump tactile kick & air snap.
        (
            "sounds/wall_jump.wav",
            synth_samples(0.15, |i, t| {
                let env = libm::expf(-t * 24.0);
                let kick = libm::sinf(TAU * (150.0 + 280.0 * libm::expf(-t * 30.0)) * t) * 0.58;
                let scuff = noise(i, 79) * libm::expf(-t * 45.0) * 0.32;
                (kick + scuff) * env * 0.8
            }),
        ),
        // Start line crisp timer GO beep.
        (
            "sounds/run_start.wav",
            synth_samples(0.22, |_, t| {
                let env = (t * 60.0).min(1.0) * libm::expf(-t * 14.0);
                (libm::sinf(TAU * 880.0 * t) * 0.65 + libm::sinf(TAU * 1320.0 * t) * 0.25)
                    * env
                    * 0.75
            }),
        ),
        // Checkpoint split ping.
        (
            "sounds/checkpoint.wav",
            synth_samples(0.26, |_, t| {
                let env = libm::expf(-t * 11.0);
                let f = if t < 0.08 { 783.99 } else { 1046.5 };
                libm::sinf(TAU * f * t) * env * 0.72
            }),
        ),
        // Fall respawn quick warp.
        (
            "sounds/respawn.wav",
            synth_samples(0.24, |_, t| {
                let env = (t * 30.0).min(1.0) * libm::expf(-t * 12.0);
                let freq = 520.0 - 280.0 * t / 0.24;
                libm::sinf(TAU * freq * t) * env * 0.72
            }),
        ),
        // Quick restart crisp rewind click.
        (
            "sounds/restart.wav",
            synth_samples(0.14, |_, t| {
                let env = libm::expf(-t * 28.0);
                let freq = 440.0 + 440.0 * (t / 0.14);
                libm::sinf(TAU * freq * t) * env * 0.65
            }),
        ),
        // Finish arch triumphant golden synth arpeggio.
        (
            "sounds/finish.wav",
            synth_samples(0.75, |_, t| {
                let env = (t * 20.0).min(1.0) * libm::expf(-t * 3.6);
                let arp = if t < 0.12 {
                    523.25
                } else if t < 0.24 {
                    659.25
                } else if t < 0.36 {
                    783.99
                } else {
                    1046.5
                };
                let pad = libm::sinf(TAU * 523.25 * t) * 0.22
                    + libm::sinf(TAU * 783.99 * t) * 0.22
                    + libm::sinf(TAU * arp * t) * 0.45;
                pad * env * 0.85
            }),
        ),
    ]
}

/// Generates crisp alpine-white sunlit concrete/ceramic deck tile textures (256x256).
fn generate_citadel_deck_textures() -> (RgbaImage, RgbaImage, RgbaImage) {
    let size = 256_u32;
    let mut albedo = RgbaImage::new(size, size);
    let mut normal = RgbaImage::new(size, size);
    let mut orm = RgbaImage::new(size, size);

    for y in 0..size {
        for x in 0..size {
            let cx = x % 128;
            let cy = y % 128;
            let seam = !(3..125).contains(&cx) || !(3..125).contains(&cy);
            let sub = cx == 64 || cy == 64;
            let grain = (noise((y * size + x) as usize, 301) * 3.0) as i32;

            let (r, g, b, occ, rough, metal) = if seam {
                (176, 184, 194, 175_u8, 225_u8, 8_u8)
            } else if sub {
                (212, 218, 224, 215, 205, 8)
            } else {
                (238, 241, 244, 250, 178, 6)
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
            let nx = if cx == 3 {
                168_u8
            } else if cx == 124 {
                88_u8
            } else {
                128_u8
            };
            let ny = if cy == 3 {
                168_u8
            } else if cy == 124 {
                88_u8
            } else {
                128_u8
            };
            normal.put_pixel(x, y, Rgba([nx, ny, 250, 255]));
            orm.put_pixel(x, y, Rgba([occ, rough, metal, 255]));
        }
    }
    (albedo, normal, orm)
}

/// Generates Signal Vermilion runner wall textures with diagonal grip chevrons (256x256).
fn generate_runner_wall_textures() -> (RgbaImage, RgbaImage, RgbaImage) {
    let size = 256_u32;
    let mut albedo = RgbaImage::new(size, size);
    let mut normal = RgbaImage::new(size, size);
    let mut orm = RgbaImage::new(size, size);

    for y in 0..size {
        for x in 0..size {
            let border = !(4..252).contains(&y);
            let diag = (x + y) % 64;
            let stripe = (24..34).contains(&diag);
            let grain = (noise((y * size + x) as usize, 409) * 3.0) as i32;

            let (r, g, b, occ, rough, metal) = if border {
                (245, 245, 248, 245_u8, 150_u8, 20_u8)
            } else if stripe {
                (252, 92, 62, 235, 130, 35)
            } else {
                (224, 46, 36, 245, 168, 18)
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
            let nx = if diag == 24 {
                164_u8
            } else if diag == 34 {
                92_u8
            } else {
                128_u8
            };
            normal.put_pixel(x, y, Rgba([nx, 128, 250, 255]));
            orm.put_pixel(x, y, Rgba([occ, rough, metal, 255]));
        }
    }
    (albedo, normal, orm)
}

/// Generates deep carbon-slate structural steel panel textures (256x256).
fn generate_carbon_beam_textures() -> (RgbaImage, RgbaImage, RgbaImage) {
    let size = 256_u32;
    let mut albedo = RgbaImage::new(size, size);
    let mut normal = RgbaImage::new(size, size);
    let mut orm = RgbaImage::new(size, size);

    for y in 0..size {
        for x in 0..size {
            let seam = !(3..253).contains(&x) || !(3..253).contains(&y);
            let rib = (y % 64) < 3;
            let grain = (noise((y * size + x) as usize, 503) * 3.0) as i32;

            let (r, g, b, occ, rough, metal) = if seam || rib {
                (30, 36, 46, 150_u8, 210_u8, 90_u8)
            } else {
                (52, 60, 74, 240, 145, 135)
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
            let ny = if (y % 64) == 3 { 164 } else { 128 };
            normal.put_pixel(x, y, Rgba([128, ny, 250, 255]));
            orm.put_pixel(x, y, Rgba([occ, rough, metal, 255]));
        }
    }
    (albedo, normal, orm)
}

fn encode_png(img: &RgbaImage) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .expect("encode png");
    buf.into_inner()
}

fn save_or_verify(path: &Path, bytes: &[u8], generate: bool) {
    if generate {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create dir");
        }
        fs::write(path, bytes).expect("write asset");
    } else {
        let on_disk = fs::read(path).unwrap_or_else(|e| {
            panic!(
                "missing asset `{}` (run with KINETIC_GEN_ASSETS=1): {e}",
                path.display()
            )
        });
        assert_eq!(
            on_disk,
            bytes,
            "asset `{}` drifted (run with KINETIC_GEN_ASSETS=1)",
            path.display()
        );
    }
}

#[test]
fn procedural_sounds_and_textures_match_disk() {
    let generate = std::env::var_os("KINETIC_GEN_ASSETS").is_some();
    let root = GAME.content_root();

    for (rel, wav) in all_sounds() {
        save_or_verify(&root.path().join(rel), &wav, generate);
    }

    let (d_a, d_n, d_o) = generate_citadel_deck_textures();
    save_or_verify(
        &root.path().join("textures/citadel_deck_albedo.png"),
        &encode_png(&d_a),
        generate,
    );
    save_or_verify(
        &root.path().join("textures/citadel_deck_normal.png"),
        &encode_png(&d_n),
        generate,
    );
    save_or_verify(
        &root.path().join("textures/citadel_deck_orm.png"),
        &encode_png(&d_o),
        generate,
    );

    let (w_a, w_n, w_o) = generate_runner_wall_textures();
    save_or_verify(
        &root.path().join("textures/runner_wall_albedo.png"),
        &encode_png(&w_a),
        generate,
    );
    save_or_verify(
        &root.path().join("textures/runner_wall_normal.png"),
        &encode_png(&w_n),
        generate,
    );
    save_or_verify(
        &root.path().join("textures/runner_wall_orm.png"),
        &encode_png(&w_o),
        generate,
    );

    let (c_a, c_n, c_o) = generate_carbon_beam_textures();
    save_or_verify(
        &root.path().join("textures/carbon_beam_albedo.png"),
        &encode_png(&c_a),
        generate,
    );
    save_or_verify(
        &root.path().join("textures/carbon_beam_normal.png"),
        &encode_png(&c_n),
        generate,
    );
    save_or_verify(
        &root.path().join("textures/carbon_beam_orm.png"),
        &encode_png(&c_o),
        generate,
    );
}
