//! Procedural textures of the style reference scene (ADR-0106): clean surfaces with soft,
//! slightly painted variation and no photographic detail (design §2). Integer hashing and
//! supersampled shapes only, so every texel is reproducible on any machine.

use ferro_assets::TextureData;
use ferro_core::math::Vec2;

use crate::procedural::rgba8_with_mips;

/// A stable pseudo-random value in `[0, 1)` for the integer cell `(x, y)` and `seed`.
fn hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841);
    h ^= seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h >> 8) as f32 / 16_777_216.0
}

/// `color` with every channel moved by `offset` levels, clamped to a byte.
fn shade(color: [u8; 3], offset: f32) -> [u8; 3] {
    color.map(|c| (f32::from(c) + offset).round().clamp(0.0, 255.0) as u8)
}

/// An sRGB texture of `width` x `height` whose texel `(x, y)` is `texel(x, y)`, with mips.
fn srgb_texture(width: u32, height: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> TextureData {
    let mut level0 = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            level0.extend(texel(x, y));
        }
    }
    rgba8_with_mips(width, height, level0, true)
}

/// Floor tiles: `tiles` x `tiles` square tiles over `size` texels, each with its own slight
/// tone and a soft painted gradient, separated by thin grout lines.
pub(super) fn floor_tiles(size: u32, tiles: u32) -> TextureData {
    let tile = (size / tiles.max(1)).max(4);
    let (base, grout) = ([160, 144, 120], [118, 106, 90]);
    srgb_texture(size, size, |x, y| {
        let (cx, cy) = (x / tile, y / tile);
        let (lx, ly) = (x % tile, y % tile);
        if lx < 2 || ly < 2 {
            let [r, g, b] = grout;
            return [r, g, b, 255];
        }
        let tone = (hash(cx, cy, 1) - 0.5) * 12.0;
        let slope = (hash(cx, cy, 2) - 0.5) * 6.0;
        let along = (lx + ly) as f32 / (2 * tile) as f32 - 0.5;
        let [r, g, b] = shade(base, tone + slope * along);
        [r, g, b, 255]
    })
}

/// Fraction of the wall height covered by the painted lower band (the bottom meter of a 3.6 m
/// wall).
pub(super) const BAND_FROM: f32 = 0.72;

/// Two-tone painted wall panels over 4 m x 3.6 m: a calm light upper color, a muted blue-gray
/// band at the bottom with a darker trim line, and two panels per repeat whose seams and tones
/// differ slightly.
pub(super) fn wall_panels(width: u32, height: u32) -> TextureData {
    let (upper, band, trim, seam) = (
        [198, 188, 168],
        [88, 118, 122],
        [64, 86, 90],
        [160, 152, 136],
    );
    let panel = (width / 2).max(4);
    let band_row = (BAND_FROM * height as f32) as u32;
    srgb_texture(width, height, |x, y| {
        let index = x / panel;
        let [r, g, b] = if y >= band_row && y < band_row + 4 {
            trim
        } else if x % panel < 2 {
            if y >= band_row { trim } else { seam }
        } else if y >= band_row {
            shade(band, (hash(index, 7, 3) - 0.5) * 4.0)
        } else {
            // A very soft vertical gradient, lighter at the top, like a painted plaster wall.
            let fade = (1.0 - y as f32 / band_row as f32) * 4.0;
            shade(upper, (hash(index, 5, 4) - 0.5) * 5.0 + fade)
        };
        [r, g, b, 255]
    })
}

/// Crate faces: a darker frame around four horizontal planks with thin seams.
pub(super) fn crate_planks(size: u32) -> TextureData {
    let (plank, frame, seam) = ([176, 130, 84], [138, 98, 62], [92, 64, 40]);
    let border = (size / 11).max(2);
    let planks = 4;
    srgb_texture(size, size, |x, y| {
        let edge = x.min(y).min(size - 1 - x).min(size - 1 - y);
        let [r, g, b] = if edge < border {
            if edge < 2 || edge + 2 >= border {
                seam
            } else {
                frame
            }
        } else {
            let inner = size - 2 * border;
            let row = (y - border) * planks / inner.max(1);
            let local = (y - border) * planks % inner.max(1);
            if local < 2 * planks {
                seam
            } else {
                shade(plank, (hash(row, 3, 5) - 0.5) * 14.0)
            }
        };
        [r, g, b, 255]
    })
}

/// Distance from `p` to the segment `a`-`b`.
fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Coverage (0 to 1) of the texel `(x, y)` by strokes of `half_width` around `segments`
/// (coordinates in texels), from 4 x 4 samples.
fn stroke_coverage(x: u32, y: u32, segments: &[(Vec2, Vec2)], half_width: f32) -> f32 {
    let mut covered = 0u32;
    for sy in 0..4 {
        for sx in 0..4 {
            let p = Vec2::new(
                x as f32 + (sx as f32 + 0.5) / 4.0,
                y as f32 + (sy as f32 + 0.5) / 4.0,
            );
            if segments
                .iter()
                .any(|&(a, b)| segment_distance(p, a, b) <= half_width)
            {
                covered += 1;
            }
        }
    }
    covered as f32 / 16.0
}

/// The strokes of a capital A filling the box from `min` to `max` (texels, y down).
fn letter_a(min: Vec2, max: Vec2) -> [(Vec2, Vec2); 3] {
    let apex = Vec2::new((min.x + max.x) * 0.5, min.y);
    let left = Vec2::new(min.x, max.y);
    let right = Vec2::new(max.x, max.y);
    let bar = min.y + (max.y - min.y) * 0.62;
    let at = |foot: Vec2| apex + (foot - apex) * ((bar - apex.y) / (foot.y - apex.y));
    [(left, apex), (apex, right), (at(left), at(right))]
}

/// Paint of the site letter: the dark blue-gray of the walls' trim, so the letter reads
/// clearly on the light upper wall (about 4:1 in luminance) without competing in saturation
/// with the enemy (design §2).
pub(super) const LETTER_PAINT: [u8; 3] = [52, 74, 84];

/// The painted site letter "A" (design §12: site letters of a tactical map) for a transparent
/// decal: [`LETTER_PAINT`] where the letter is (alpha 1, anti-aliased edges), the same color
/// with alpha 0 elsewhere, so filtering never lightens or darkens the edges.
pub(super) fn painted_letter(size: u32) -> TextureData {
    let paint = LETTER_PAINT;
    let s = size as f32;
    let strokes = letter_a(Vec2::new(0.2 * s, 0.12 * s), Vec2::new(0.8 * s, 0.88 * s));
    let half_width = 0.06 * s;
    srgb_texture(size, size, |x, y| {
        let alpha = stroke_coverage(x, y, &strokes, half_width);
        let [r, g, b] = paint;
        [r, g, b, (alpha * 255.0).round() as u8]
    })
}

/// The emissive direction sign: an arrow pointing left and the letter "A" in warm white on a
/// dark panel (`width` = 4 x `height`). Its material multiplies this albedo by an HDR emission.
pub(super) fn sign_panel(width: u32, height: u32) -> TextureData {
    let (h, w) = (height as f32, width as f32);
    let (panel, glyph) = ([16, 18, 22], [250, 244, 228]);
    let arrow_y = h * 0.5;
    let arrow = [
        (Vec2::new(w * 0.10, arrow_y), Vec2::new(w * 0.42, arrow_y)),
        (
            Vec2::new(w * 0.10, arrow_y),
            Vec2::new(w * 0.10 + h * 0.28, arrow_y - h * 0.28),
        ),
        (
            Vec2::new(w * 0.10, arrow_y),
            Vec2::new(w * 0.10 + h * 0.28, arrow_y + h * 0.28),
        ),
    ];
    let letter = letter_a(
        Vec2::new(w * 0.62, h * 0.18),
        Vec2::new(w * 0.62 + h * 0.6, h * 0.82),
    );
    let strokes: Vec<(Vec2, Vec2)> = arrow.into_iter().chain(letter).collect();
    let half_width = h * 0.065;
    let border = (height / 16).max(1);
    srgb_texture(width, height, |x, y| {
        let edge = x.min(y).min(width - 1 - x).min(height - 1 - y);
        let coverage = if edge < border {
            0.35
        } else {
            stroke_coverage(x, y, &strokes, half_width)
        };
        let mix = |p: u8, g: u8| {
            let (p, g) = (f32::from(p), f32::from(g));
            (p + (g - p) * coverage).round() as u8
        };
        [
            mix(panel[0], glyph[0]),
            mix(panel[1], glyph[1]),
            mix(panel[2], glyph[2]),
            255,
        ]
    })
}

#[cfg(test)]
mod tests {
    use ferro_assets::{TextureData, TextureFormat};

    use super::{crate_planks, floor_tiles, hash, painted_letter, sign_panel, wall_panels};

    fn texel(texture: &TextureData, x: u32, y: u32) -> [u8; 4] {
        let start = ((y * texture.width + x) * 4) as usize;
        let mut rgba = [0; 4];
        rgba.copy_from_slice(&texture.mips[0][start..start + 4]);
        rgba
    }

    #[test]
    fn hashes_are_stable_and_spread() {
        assert_eq!(hash(3, 4, 1), hash(3, 4, 1));
        assert_ne!(hash(3, 4, 1), hash(4, 3, 1));
        let values: Vec<f32> = (0..64).map(|i| hash(i, i * 7, 2)).collect();
        assert!(values.iter().all(|v| (0.0..1.0).contains(v)));
        assert!(values.iter().any(|&v| v < 0.25) && values.iter().any(|&v| v > 0.75));
    }

    #[test]
    fn textures_are_valid_srgb_with_mips() {
        for texture in [
            floor_tiles(64, 4),
            wall_panels(64, 64),
            crate_planks(64),
            painted_letter(64),
            sign_panel(128, 32),
        ] {
            assert_eq!(texture.validate(), Ok(()));
            assert_eq!(texture.format, TextureFormat::Rgba8UnormSrgb);
            assert_eq!(
                texture.mips.len(),
                TextureData::full_mip_count(texture.width, texture.height)
            );
        }
    }

    #[test]
    fn tiles_have_grout_and_calm_tones() {
        let floor = floor_tiles(64, 4);
        let grout = texel(&floor, 0, 5);
        let inside = texel(&floor, 8, 8);
        assert!(
            grout[0] < inside[0],
            "grout {grout:?} is darker than {inside:?}"
        );
        // Tile tones stay within a few levels of the base color: no photographic noise.
        for (x, y) in [(8, 8), (24, 40), (56, 56)] {
            let [r, g, b, a] = texel(&floor, x, y);
            assert!(r.abs_diff(160) <= 12 && g.abs_diff(144) <= 12 && b.abs_diff(120) <= 12);
            assert_eq!(a, 255);
        }
    }

    #[test]
    fn walls_have_a_painted_lower_band() {
        let wall = wall_panels(64, 64);
        let upper = texel(&wall, 20, 10);
        let band = texel(&wall, 20, 60);
        assert!(upper[0] > band[0] + 40, "upper {upper:?}, band {band:?}");
        assert!(band[2] > band[0], "the band is blue-gray: {band:?}");
    }

    #[test]
    fn the_painted_letter_is_opaque_on_its_strokes_only() {
        let letter = painted_letter(64);
        // The apex of the A is at the top center; the corners are bare wall.
        assert_eq!(texel(&letter, 32, 10)[3], 255);
        assert_eq!(texel(&letter, 2, 2)[3], 0);
        assert_eq!(texel(&letter, 32, 26)[3], 0, "inside the A, above the bar");
        assert_eq!(texel(&letter, 2, 2)[..3], texel(&letter, 32, 10)[..3]);
    }

    #[test]
    fn crates_and_signs_have_their_shapes() {
        let crate_face = crate_planks(64);
        assert!(texel(&crate_face, 3, 32)[0] < texel(&crate_face, 32, 26)[0]);
        let sign = sign_panel(128, 32);
        let glyph = texel(&sign, 20, 16); // On the arrow shaft.
        let panel = texel(&sign, 64, 4);
        assert!(
            glyph[0] > 200 && panel[0] < 40,
            "glyph {glyph:?}, panel {panel:?}"
        );
    }
}
