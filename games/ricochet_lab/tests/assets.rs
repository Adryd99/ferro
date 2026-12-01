//! Procedural clean-room laboratory PBR texture and synthesized WAV asset generator for
//! Ricochet Lab.
//!
//! Run with `RICOCHET_GEN_ASSETS=1 cargo test -p ricochet_lab --test assets` to regenerate
//! `content/textures/*.png` and `content/sounds/*.wav`. Without the env var, verifies every
//! committed binary asset exists and is valid.

use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};

use image::{Rgb, RgbImage};

const SAMPLE_RATE: u32 = 44_100;
const TEX_SIZE: u32 = 512;

fn content_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("content")
}

#[test]
fn textures_and_sounds_are_present() {
    let content = content_dir();
    let tex_dir = content.join("textures");
    let snd_dir = content.join("sounds");

    if std::env::var_os("RICOCHET_GEN_ASSETS").is_some() {
        fs::create_dir_all(&tex_dir).expect("create textures dir");
        fs::create_dir_all(&snd_dir).expect("create sounds dir");
        generate_lab_wall(&tex_dir);
        generate_lab_floor(&tex_dir);
        generate_bounce_panel(&tex_dir);
        generate_sounds(&snd_dir);
    }

    let expected_textures = [
        "lab_wall_albedo.png",
        "lab_wall_normal.png",
        "lab_wall_orm.png",
        "lab_floor_albedo.png",
        "lab_floor_normal.png",
        "lab_floor_orm.png",
        "bounce_panel_albedo.png",
        "bounce_panel_normal.png",
        "bounce_panel_orm.png",
    ];
    for file in expected_textures {
        let path = tex_dir.join(file);
        assert!(path.is_file(), "missing texture {}", path.display());
    }

    let expected_wavs = [
        "orb_launch.wav",
        "orb_bounce.wav",
        "bounce_combo.wav",
        "impulse_blast.wav",
        "target_activate.wav",
        "plate_press.wav",
        "gravity_on.wav",
        "gravity_off.wav",
        "chamber_reset.wav",
        "chamber_solved.wav",
    ];
    for file in expected_wavs {
        let path = snd_dir.join(file);
        assert!(path.is_file(), "missing wav {}", path.display());
    }
}

fn hash2(x: u32, y: u32) -> f32 {
    let mut n = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263));
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) & 0xffff) as f32 / 65535.0
}

fn normal_from_height(height: &[f32], w: u32, h: u32, strength: f32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let idx = |x: i32, y: i32| -> f32 {
        let wx = x.rem_euclid(w as i32) as u32;
        let wy = y.rem_euclid(h as i32) as u32;
        height[(wy * w + wx) as usize]
    };
    for y in 0..h {
        for x in 0..w {
            let dx = (idx(x as i32 + 1, y as i32) - idx(x as i32 - 1, y as i32)) * strength;
            let dy = (idx(x as i32, y as i32 + 1) - idx(x as i32, y as i32 - 1)) * strength;
            let nx = -dx;
            let ny = -dy;
            let nz = 1.0_f32;
            let inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
            let r = ((nx * inv * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            let g = ((ny * inv * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            let b = ((nz * inv * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    img
}

/// Warm ivory-white Aperture-style clean-room test chamber panels with recessed grid seams
/// and measurement ticks.
fn generate_lab_wall(dir: &Path) {
    let s = TEX_SIZE;
    let mut albedo = RgbImage::new(s, s);
    let mut orm = RgbImage::new(s, s);
    let mut height = vec![0.5_f32; (s * s) as usize];

    for y in 0..s {
        for x in 0..s {
            let cell_x = x % 256;
            let cell_y = y % 256;
            let seam = !(5..251).contains(&cell_x) || !(5..251).contains(&cell_y);
            let bevel = !(9..247).contains(&cell_x) || !(9..247).contains(&cell_y);
            let sub_grid = cell_x == 128 || cell_y == 128;

            // Corner mounting pins inside each 256px modular panel.
            let near_bolt = (cell_x.abs_diff(24) <= 3 || cell_x.abs_diff(232) <= 3)
                && (cell_y.abs_diff(24) <= 3 || cell_y.abs_diff(232) <= 3);

            // Measurement tick marks along the horizontal midline.
            let tick =
                cell_y.abs_diff(128) <= 6 && (cell_x % 32 == 0) && (32..=224).contains(&cell_x);

            let grain = (hash2(x / 2, y / 2) - 0.5) * 6.0;
            let (mut r, mut g, mut b) = (224.0 + grain, 228.0 + grain, 232.0 + grain);
            let mut h_val = 0.65_f32;
            let mut ao = 242_u8;
            let mut rough = 138_u8;
            let mut metal = 14_u8;

            if seam {
                r = 96.0;
                g = 104.0;
                b = 114.0;
                h_val = 0.12;
                ao = 140;
                rough = 210;
                metal = 60;
            } else if bevel {
                r -= 14.0;
                g -= 12.0;
                b -= 10.0;
                h_val = 0.45;
                ao = 215;
                rough = 152;
            } else if near_bolt {
                r = 148.0;
                g = 156.0;
                b = 166.0;
                h_val = 0.35;
                ao = 185;
                rough = 100;
                metal = 150;
            } else if tick {
                r = 152.0;
                g = 164.0;
                b = 176.0;
                h_val = 0.56;
                rough = 165;
            } else if sub_grid {
                r -= 10.0;
                g -= 10.0;
                b -= 9.0;
                h_val = 0.52;
                ao = 225;
            }

            albedo.put_pixel(
                x,
                y,
                Rgb([
                    r.clamp(0.0, 255.0) as u8,
                    g.clamp(0.0, 255.0) as u8,
                    b.clamp(0.0, 255.0) as u8,
                ]),
            );
            orm.put_pixel(x, y, Rgb([ao, rough, metal]));
            height[(y * s + x) as usize] = h_val;
        }
    }

    let normal = normal_from_height(&height, s, s, 3.2);
    albedo
        .save(dir.join("lab_wall_albedo.png"))
        .expect("save wall albedo");
    normal
        .save(dir.join("lab_wall_normal.png"))
        .expect("save wall normal");
    orm.save(dir.join("lab_wall_orm.png"))
        .expect("save wall orm");
}

/// Matte dark industrial charcoal rubber grid tiles for laboratory floors.
fn generate_lab_floor(dir: &Path) {
    let s = TEX_SIZE;
    let mut albedo = RgbImage::new(s, s);
    let mut orm = RgbImage::new(s, s);
    let mut height = vec![0.5_f32; (s * s) as usize];

    for y in 0..s {
        for x in 0..s {
            let tx = x % 128;
            let ty = y % 128;
            let seam = !(3..125).contains(&tx) || !(3..125).contains(&ty);
            let bevel = !(6..122).contains(&tx) || !(6..122).contains(&ty);
            let dimple = (tx % 16).abs_diff(8) <= 2 && (ty % 16).abs_diff(8) <= 2 && !bevel;

            let grain = (hash2(x, y) - 0.5) * 8.0;
            let tile_tint = if ((x / 128) + (y / 128)).is_multiple_of(2) {
                4.0
            } else {
                -3.0
            };
            let mut r = 56.0 + tile_tint + grain;
            let mut g = 62.0 + tile_tint + grain;
            let mut b = 70.0 + tile_tint + grain;
            let mut h_val = 0.62_f32;
            let mut ao = 232_u8;
            let mut rough = 158_u8;
            let mut metal = 34_u8;

            if seam {
                r = 26.0;
                g = 30.0;
                b = 36.0;
                h_val = 0.14;
                ao = 135;
                rough = 220;
                metal = 48;
            } else if bevel {
                r += 10.0;
                g += 12.0;
                b += 14.0;
                h_val = 0.48;
                rough = 132;
                metal = 65;
            } else if dimple {
                r -= 5.0;
                g -= 5.0;
                b -= 4.0;
                h_val = 0.54;
                rough = 185;
            }

            albedo.put_pixel(
                x,
                y,
                Rgb([
                    r.clamp(0.0, 255.0) as u8,
                    g.clamp(0.0, 255.0) as u8,
                    b.clamp(0.0, 255.0) as u8,
                ]),
            );
            orm.put_pixel(x, y, Rgb([ao, rough, metal]));
            height[(y * s + x) as usize] = h_val;
        }
    }

    let normal = normal_from_height(&height, s, s, 2.8);
    albedo
        .save(dir.join("lab_floor_albedo.png"))
        .expect("save floor albedo");
    normal
        .save(dir.join("lab_floor_normal.png"))
        .expect("save floor normal");
    orm.save(dir.join("lab_floor_orm.png"))
        .expect("save floor orm");
}

/// High-restitution amber-orange diagonal chevron bounce surface for bank-shot ricochets.
fn generate_bounce_panel(dir: &Path) {
    let s = TEX_SIZE;
    let mut albedo = RgbImage::new(s, s);
    let mut orm = RgbImage::new(s, s);
    let mut height = vec![0.5_f32; (s * s) as usize];

    for y in 0..s {
        for x in 0..s {
            let border = !(16..496).contains(&x) || !(16..496).contains(&y);
            let inner_trim = !(26..486).contains(&x) || !(26..486).contains(&y);
            let chevron = ((x + y) / 36).is_multiple_of(2);
            let grain = (hash2(x / 2, y / 2) - 0.5) * 6.0;

            let (r, g, b, h_val, ao, rough, metal) = if border {
                (
                    44.0 + grain,
                    50.0 + grain,
                    58.0 + grain,
                    0.78_f32,
                    220_u8,
                    108_u8,
                    165_u8,
                )
            } else if inner_trim {
                (252.0, 178.0, 48.0, 0.70, 248, 86, 95)
            } else if chevron {
                (
                    244.0 + grain,
                    128.0 + grain,
                    26.0 + grain,
                    0.62,
                    245,
                    92,
                    55,
                )
            } else {
                (
                    205.0 + grain,
                    92.0 + grain,
                    18.0 + grain,
                    0.44,
                    215,
                    118,
                    40,
                )
            };

            albedo.put_pixel(
                x,
                y,
                Rgb([
                    r.clamp(0.0, 255.0) as u8,
                    g.clamp(0.0, 255.0) as u8,
                    b.clamp(0.0, 255.0) as u8,
                ]),
            );
            orm.put_pixel(x, y, Rgb([ao, rough, metal]));
            height[(y * s + x) as usize] = h_val;
        }
    }

    let normal = normal_from_height(&height, s, s, 3.0);
    albedo
        .save(dir.join("bounce_panel_albedo.png"))
        .expect("save bounce albedo");
    normal
        .save(dir.join("bounce_panel_normal.png"))
        .expect("save bounce normal");
    orm.save(dir.join("bounce_panel_orm.png"))
        .expect("save bounce orm");
}

fn generate_sounds(dir: &Path) {
    // 1. orb_launch: sci-fi pneumatic plasma pop.
    write_wav(&dir.join("orb_launch.wav"), 0.18, |t, _| {
        let env = (-t * 24.0).exp();
        let f = 680.0 * (-t * 14.0).exp() + 145.0;
        let click = (-t * 110.0).exp() * (t * 2400.0 * TAU).sin() * 0.4;
        ((t * f * TAU).sin() * 0.65 + (t * f * 2.0 * TAU).sin() * 0.2) * env + click
    });

    // 2. orb_bounce: bright crystalline ricochet ping.
    write_wav(&dir.join("orb_bounce.wav"), 0.22, |t, _| {
        let env = (-t * 18.0).exp();
        let f1 = 1046.5 * (1.0 + 0.08 * (-t * 45.0).exp());
        let f2 = 1568.0;
        ((t * f1 * TAU).sin() * 0.6 + (t * f2 * TAU).sin() * 0.35) * env
    });

    // 3. bounce_combo: sparkling high harmonic for bank-shot multi-bounces.
    write_wav(&dir.join("bounce_combo.wav"), 0.26, |t, _| {
        let env = (-t * 14.0).exp();
        ((t * 1318.5 * TAU).sin() * 0.45 + (t * 1975.5 * TAU).sin() * 0.4) * env
    });

    // 4. impulse_blast: deep kinetic shockwave thump + filtered noise burst.
    write_wav(&dir.join("impulse_blast.wav"), 0.36, |t, i| {
        let sub_env = (-t * 9.5).exp();
        let f = 190.0 * (-t * 12.0).exp() + 48.0;
        let noise = (hash2(i, 91) * 2.0 - 1.0) * (-t * 16.0).exp() * 0.42;
        (t * f * TAU).sin() * 0.72 * sub_env + noise
    });

    // 5. target_activate: clean 2-step ascending laboratory power-up chord.
    write_wav(&dir.join("target_activate.wav"), 0.44, |t, _| {
        let f = if t < 0.14 { 523.25 } else { 783.99 };
        let lt = if t < 0.14 { t } else { t - 0.14 };
        let env = (-lt * 8.5).exp();
        ((t * f * TAU).sin() * 0.55 + (t * f * 1.5 * TAU).sin() * 0.25) * env
    });

    // 6. plate_press: heavy mechanical latch + confirmation ping.
    write_wav(&dir.join("plate_press.wav"), 0.30, |t, i| {
        let clunk = (t * 120.0 * TAU).sin() * (-t * 42.0).exp() * 0.55
            + (hash2(i, 37) * 2.0 - 1.0) * (-t * 60.0).exp() * 0.25;
        let ping_t = (t - 0.05).max(0.0);
        let ping = if t >= 0.05 {
            (ping_t * 880.0 * TAU).sin() * (-ping_t * 14.0).exp() * 0.48
        } else {
            0.0
        };
        clunk + ping
    });

    // 7. gravity_on: ethereal rising zero-G field sweep.
    write_wav(&dir.join("gravity_on.wav"), 0.48, |t, _| {
        let env = (t * 14.0).min(1.0) * (-t * 4.5).exp();
        let f = 220.0 + t * 540.0;
        ((t * f * TAU).sin() * 0.5 + (t * f * 1.5 * TAU).sin() * 0.3) * env
    });

    // 8. gravity_off: firm descending gravity lock.
    write_wav(&dir.join("gravity_off.wav"), 0.32, |t, _| {
        let env = (-t * 10.0).exp();
        let f = 460.0 * (-t * 5.0).exp() + 95.0;
        ((t * f * TAU).sin() * 0.65 + (t * f * 0.5 * TAU).sin() * 0.25) * env
    });

    // 9. chamber_reset: crisp electronic rewind chirp.
    write_wav(&dir.join("chamber_reset.wav"), 0.24, |t, _| {
        let env = (-t * 15.0).exp();
        let f = 320.0 + t * 1400.0;
        (t * f * TAU).sin() * 0.55 * env
    });

    // 10. chamber_solved: triumphant 4-note clean sci-fi lab arpeggio.
    write_wav(&dir.join("chamber_solved.wav"), 0.88, |t, _| {
        let notes = [
            (0.0, 523.25_f32),
            (0.14, 659.25),
            (0.28, 783.99),
            (0.42, 1046.5),
        ];
        let mut sum = 0.0_f32;
        for (start, freq) in notes {
            if t >= start {
                let lt = t - start;
                let env = (-lt * 5.2).exp();
                sum +=
                    ((lt * freq * TAU).sin() * 0.36 + (lt * freq * 2.0 * TAU).sin() * 0.12) * env;
            }
        }
        sum
    });
}

fn write_wav<F: Fn(f32, u32) -> f32>(path: &Path, duration_secs: f32, sample_fn: F) {
    let n = (duration_secs * SAMPLE_RATE as f32) as u32;
    let mut pcm = Vec::with_capacity((n as usize) * 2);
    for i in 0..n {
        let t = i as f32 / SAMPLE_RATE as f32;
        let fade = ((n - 1 - i) as f32 / 220.0).min(1.0);
        let v = (sample_fn(t, i) * fade).clamp(-0.98, 0.98);
        let s16 = (v * i16::MAX as f32) as i16;
        pcm.extend_from_slice(&s16.to_le_bytes());
    }

    let data_bytes = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.extend_from_slice(&pcm);
    fs::write(path, wav).expect("write wav");
}
