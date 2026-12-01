//! Procedural noir-industrial PBR texture and synthesized stealth WAV generator for Blackout.
//!
//! Run with `BLACKOUT_GEN_ASSETS=1 cargo test -p blackout --test assets` to regenerate
//! `content/textures/*.png` and `content/sounds/*.wav`.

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

    if std::env::var_os("BLACKOUT_GEN_ASSETS").is_some() {
        fs::create_dir_all(&tex_dir).expect("create textures dir");
        fs::create_dir_all(&snd_dir).expect("create sounds dir");
        generate_noir_floor(&tex_dir);
        generate_noir_wall(&tex_dir);
        generate_server_rack(&tex_dir);
        generate_sounds(&snd_dir);
    }

    let expected_textures = [
        "noir_floor_albedo.png",
        "noir_floor_normal.png",
        "noir_floor_orm.png",
        "noir_wall_albedo.png",
        "noir_wall_normal.png",
        "noir_wall_orm.png",
        "server_rack_albedo.png",
        "server_rack_normal.png",
        "server_rack_orm.png",
        "decal_atlas.png",
        "decal_atlas_normal.png",
    ];
    for file in expected_textures {
        let path = tex_dir.join(file);
        assert!(path.is_file(), "missing texture {}", path.display());
    }

    let expected_wavs = [
        "emp_shot.wav",
        "emp_empty.wav",
        "emp_disable.wav",
        "core_destroy.wav",
        "terminal_hack.wav",
        "vault_open.wav",
        "alert_siren.wav",
        "drone_ping.wav",
        "flashlight_click.wav",
        "mission_reset.wav",
        "extracted.wav",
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

/// Semi-glossy dark brushed industrial steel/slate floor plates so sweeping SpotLights cast
/// dramatic specular pools across the facility floor.
fn generate_noir_floor(dir: &Path) {
    let s = TEX_SIZE;
    let mut albedo = RgbImage::new(s, s);
    let mut orm = RgbImage::new(s, s);
    let mut height = vec![0.5_f32; (s * s) as usize];

    for y in 0..s {
        for x in 0..s {
            let tx = x % 128;
            let ty = y % 128;
            let seam = !(3..125).contains(&tx) || !(3..125).contains(&ty);
            let tread = ((tx + ty) % 16 <= 2) && (12..116).contains(&tx) && (12..116).contains(&ty);
            let grain = (hash2(x / 2, y / 2) - 0.5) * 9.0;
            // Subtle wet-sheen variation across tiles.
            let sheen = hash2(x / 64, y / 64);

            let (mut r, mut g, mut b) = (44.0 + grain, 50.0 + grain, 60.0 + grain);
            let mut h_val = 0.58_f32;
            let mut ao = 232_u8;
            let mut rough = (78.0 + sheen * 44.0) as u8;
            let mut metal = 110_u8;

            if seam {
                r = 16.0;
                g = 20.0;
                b = 26.0;
                h_val = 0.14;
                ao = 128;
                rough = 215;
                metal = 40;
            } else if tread {
                r += 10.0;
                g += 12.0;
                b += 14.0;
                h_val = 0.72;
                rough = 104;
                metal = 155;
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
        .save(dir.join("noir_floor_albedo.png"))
        .expect("save floor albedo");
    normal
        .save(dir.join("noir_floor_normal.png"))
        .expect("save floor normal");
    orm.save(dir.join("noir_floor_orm.png"))
        .expect("save floor orm");
}

/// Dark riveted concrete & armored steel bulkhead wall panels with subtle blue-steel trim.
fn generate_noir_wall(dir: &Path) {
    let s = TEX_SIZE;
    let mut albedo = RgbImage::new(s, s);
    let mut orm = RgbImage::new(s, s);
    let mut height = vec![0.5_f32; (s * s) as usize];

    for y in 0..s {
        for x in 0..s {
            let cx = x % 256;
            let cy = y % 256;
            let seam = !(5..251).contains(&cx) || !(5..251).contains(&cy);
            let stripe = (242..=258).contains(&y);
            let rivet = (cx.abs_diff(20) <= 3 || cx.abs_diff(236) <= 3)
                && (cy.abs_diff(20) <= 3 || cy.abs_diff(236) <= 3);
            let grain = (hash2(x, y) - 0.5) * 10.0;

            let (mut r, mut g, mut b) = (58.0 + grain, 66.0 + grain, 78.0 + grain);
            let mut h_val = 0.56_f32;
            let mut ao = 236_u8;
            let mut rough = 148_u8;
            let mut metal = 82_u8;

            if seam {
                r = 22.0;
                g = 26.0;
                b = 34.0;
                h_val = 0.12;
                ao = 128;
                rough = 215;
                metal = 45;
            } else if stripe {
                r = 38.0;
                g = 96.0;
                b = 132.0;
                h_val = 0.64;
                rough = 102;
                metal = 130;
            } else if rivet {
                r = 92.0;
                g = 102.0;
                b = 114.0;
                h_val = 0.78;
                rough = 95;
                metal = 185;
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

    let normal = normal_from_height(&height, s, s, 3.0);
    albedo
        .save(dir.join("noir_wall_albedo.png"))
        .expect("save wall albedo");
    normal
        .save(dir.join("noir_wall_normal.png"))
        .expect("save wall normal");
    orm.save(dir.join("noir_wall_orm.png"))
        .expect("save wall orm");
}

/// Dark datacenter server rack facade with sculpted horizontal louver vents and status LEDs.
fn generate_server_rack(dir: &Path) {
    let s = TEX_SIZE;
    let mut albedo = RgbImage::new(s, s);
    let mut orm = RgbImage::new(s, s);
    let mut height = vec![0.5_f32; (s * s) as usize];

    for y in 0..s {
        for x in 0..s {
            let frame = !(20..492).contains(&x) || !(16..496).contains(&y);
            let slot_y = y % 32;
            let vent = !frame && (8..22).contains(&slot_y) && (44..390).contains(&x);
            let led =
                !frame && (12..18).contains(&slot_y) && (424..468).contains(&x) && (x % 14) < 6;
            let grain = (hash2(x, y) - 0.5) * 6.0;

            let (r, g, b, h_val, ao, rough, metal) = if frame {
                (
                    38.0 + grain,
                    44.0 + grain,
                    52.0 + grain,
                    0.76_f32,
                    224_u8,
                    110_u8,
                    170_u8,
                )
            } else if led {
                let amber = hash2(x / 14, y / 32) > 0.72;
                if amber {
                    (255.0, 168.0, 32.0, 0.65, 255, 80, 40)
                } else {
                    (40.0, 220.0, 255.0, 0.65, 255, 80, 40)
                }
            } else if vent {
                (14.0, 16.0, 20.0, 0.16, 110, 220, 60)
            } else {
                (
                    28.0 + grain,
                    32.0 + grain,
                    40.0 + grain,
                    0.56,
                    210,
                    130,
                    135,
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

    let normal = normal_from_height(&height, s, s, 3.2);
    albedo
        .save(dir.join("server_rack_albedo.png"))
        .expect("save rack albedo");
    normal
        .save(dir.join("server_rack_normal.png"))
        .expect("save rack normal");
    orm.save(dir.join("server_rack_orm.png"))
        .expect("save rack orm");
}

fn generate_sounds(dir: &Path) {
    // 1. emp_shot: hushed suppressed electric dart zip.
    write_wav(&dir.join("emp_shot.wav"), 0.16, |t, i| {
        let env = (-t * 28.0).exp();
        let f = 1480.0 * (-t * 22.0).exp() + 260.0;
        let hiss = (hash2(i, 19) * 2.0 - 1.0) * (-t * 42.0).exp() * 0.35;
        (t * f * TAU).sin() * 0.48 * env + hiss
    });

    // 2. emp_empty: dry mechanical empty click.
    write_wav(&dir.join("emp_empty.wav"), 0.08, |t, _| {
        let env = (-t * 90.0).exp();
        (t * 1850.0 * TAU).sin() * 0.45 * env
    });

    // 3. emp_disable: electric zap + descending motor power-down whine.
    write_wav(&dir.join("emp_disable.wav"), 0.48, |t, i| {
        let env = (-t * 5.8).exp();
        let f = 720.0 * (-t * 4.5).exp() + 95.0;
        let crackle = (hash2(i, 53) * 2.0 - 1.0) * (-t * 16.0).exp() * 0.38;
        ((t * f * TAU).sin() * 0.52 + (t * f * 2.01 * TAU).sin() * 0.18) * env + crackle
    });

    // 4. core_destroy: crisp crystal shatter + power discharge.
    write_wav(&dir.join("core_destroy.wav"), 0.44, |t, i| {
        let env = (-t * 7.5).exp();
        let boom = (t * (160.0 * (-t * 10.0).exp() + 55.0) * TAU).sin() * 0.55 * env;
        let chime = (t * 987.77 * TAU).sin() * (-t * 12.0).exp() * 0.32;
        let sparks = (hash2(i, 71) * 2.0 - 1.0) * (-t * 20.0).exp() * 0.3;
        boom + chime + sparks
    });

    // 5. terminal_hack: 3 rapid ascending tactical data beeps.
    write_wav(&dir.join("terminal_hack.wav"), 0.38, |t, _| {
        let f = if t < 0.10 {
            659.25
        } else if t < 0.20 {
            880.0
        } else {
            1318.5
        };
        let lt = if t < 0.10 {
            t
        } else if t < 0.20 {
            t - 0.10
        } else {
            t - 0.20
        };
        let env = (-lt * 14.0).exp();
        (t * f * TAU).sin() * 0.55 * env
    });

    // 6. vault_open: heavy hydraulic latch + low armored door slide.
    write_wav(&dir.join("vault_open.wav"), 0.68, |t, i| {
        let env = (t * 18.0).min(1.0) * (-t * 2.6).exp();
        let rumble = (t * 68.0 * TAU).sin() * 0.52 + (t * 102.0 * TAU).sin() * 0.22;
        let air = (hash2(i, 103) * 2.0 - 1.0) * 0.18;
        let chime = if t < 0.18 {
            (t * 523.25 * TAU).sin() * (-t * 16.0).exp() * 0.32
        } else {
            0.0
        };
        (rumble + air) * env + chime
    });

    // 7. alert_siren: tense two-tone security klaxon.
    write_wav(&dir.join("alert_siren.wav"), 0.56, |t, _| {
        let env = (t * 25.0).min(1.0) * (-t * 2.8).exp();
        let f = if ((t * 6.0) as u32).is_multiple_of(2) {
            840.0
        } else {
            620.0
        };
        ((t * f * TAU).sin() * 0.52 + (t * f * 1.5 * TAU).sin() * 0.2) * env
    });

    // 8. drone_ping: eerie 3D spatialized sonar hum.
    write_wav(&dir.join("drone_ping.wav"), 0.28, |t, _| {
        let env = (t * 40.0).min(1.0) * (-t * 11.0).exp();
        ((t * 587.33 * TAU).sin() * 0.42 + (t * 293.66 * TAU).sin() * 0.24) * env
    });

    // 9. flashlight_click: sharp tactical switch click.
    write_wav(&dir.join("flashlight_click.wav"), 0.07, |t, _| {
        let env = (-t * 110.0).exp();
        ((t * 2200.0 * TAU).sin() * 0.5 + (t * 950.0 * TAU).sin() * 0.3) * env
    });

    // 10. mission_reset: crisp stealth reset pulse.
    write_wav(&dir.join("mission_reset.wav"), 0.20, |t, _| {
        let env = (-t * 18.0).exp();
        let f = 360.0 + t * 900.0;
        (t * f * TAU).sin() * 0.48 * env
    });

    // 11. extracted: cool stealth minor-to-major victory chord.
    write_wav(&dir.join("extracted.wav"), 0.90, |t, _| {
        let notes = [
            (0.0, 440.0_f32),
            (0.14, 554.37),
            (0.28, 659.25),
            (0.44, 880.0),
        ];
        let mut sum = 0.0_f32;
        for (start, freq) in notes {
            if t >= start {
                let lt = t - start;
                let env = (-lt * 4.8).exp();
                sum += ((lt * freq * TAU).sin() * 0.34 + (lt * freq * 2.0 * TAU).sin() * 0.1) * env;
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
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.extend_from_slice(&pcm);
    fs::write(path, wav).expect("write wav");
}
