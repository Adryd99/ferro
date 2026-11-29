//! The engine's decal atlas (ADR-0153): a bullet hole with its crater in the normal map, a
//! scorch mark, a dirt stain and a painted arrow, in a 2 x 2 grid of cells, generated from
//! integer hashes and analytic shapes.
//!
//! Every texel of the first level is computed with exact float operations only (additions,
//! products, divisions, square roots, `floor`) and colors in sRGB levels, so the images are the
//! same bytes on every machine: the PNGs in `content/textures/` are compared with them. Each
//! shape stays within 92% of its cell's half-size, so the cells keep a transparent margin for
//! the filtering across their borders (ADR-0153).

use ferro_assets::TextureData;
use ferro_core::math::{Vec2, Vec3};

use crate::procedural::rgba8_with_mips;

/// Cells across and down the atlas.
const GRID: u32 = 2;
/// Side of a cell of the atlas images in `content/textures/`, in texels.
pub const ATLAS_CELL: u32 = 256;
/// Samples per texel along each axis (16 per texel): smooth edges at every size.
const SUPERSAMPLES: u32 = 4;
/// Shapes end before this radius of the cell (in units of its half-size).
const CONTENT_RADIUS: f32 = 0.92;
/// Slope of the normal map per unit of height and of cell half-size: the bullet hole's crater
/// walls lean about 40°.
const RELIEF: f32 = 0.18;

/// A cell of the engine's decal atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AtlasDecal {
    /// A bullet hole in concrete or plaster: a dark core, a chipped crater (its relief is in
    /// the normal map) and a soot halo.
    BulletHole,
    /// A scorch mark: soft, irregular soot.
    Scorch,
    /// A dirt stain (design §6: "sporco").
    Dirt,
    /// A painted arrow pointing up the texture (towards -v), slightly worn: signage.
    Arrow,
}

impl AtlasDecal {
    /// Every cell, in row order from the top left.
    pub const ALL: [Self; 4] = [Self::BulletHole, Self::Scorch, Self::Dirt, Self::Arrow];

    /// The name of the cell (snake case, as in content files).
    pub fn name(self) -> &'static str {
        match self {
            Self::BulletHole => "bullet_hole",
            Self::Scorch => "scorch",
            Self::Dirt => "dirt",
            Self::Arrow => "arrow",
        }
    }

    /// Column and row of the cell.
    fn cell(self) -> (u32, u32) {
        match self {
            Self::BulletHole => (0, 0),
            Self::Scorch => (1, 0),
            Self::Dirt => (0, 1),
            Self::Arrow => (1, 1),
        }
    }

    /// The cell's rectangle for [`super::DecalDesc::rect`]: `[u_min, v_min, u_max, v_max]`.
    pub fn rect(self) -> [f32; 4] {
        let (column, row) = self.cell();
        let size = 1.0 / GRID as f32;
        let (u, v) = (column as f32 * size, row as f32 * size);
        [u, v, u + size, v + size]
    }
}

/// The two images of the engine's decal atlas, laid out alike.
#[derive(Debug, Clone, PartialEq)]
pub struct AtlasImages {
    /// Color and coverage: sRGB with straight alpha, with a full mip chain.
    pub albedo: TextureData,
    /// Tangent-space normals (linear, green up): flat but for the bullet hole's crater, with a
    /// full mip chain.
    pub normal: TextureData,
}

/// The engine's decal atlas with cells of `cell` x `cell` texels (at least 8; the content
/// images use [`ATLAS_CELL`]): upload `albedo` and `normal` with
/// [`crate::Renderer::add_texture`] and name them in [`super::DecalAtlas`].
pub fn engine_atlas(cell: u32) -> AtlasImages {
    let cell = cell.max(8);
    let side = cell * GRID;
    let mut albedo = Vec::with_capacity(side as usize * side as usize * 4);
    let mut normal = Vec::with_capacity(side as usize * side as usize * 4);
    for y in 0..side {
        for x in 0..side {
            let decal = cell_at(x / cell, y / cell);
            let (local_x, local_y) = ((x % cell) as f32, (y % cell) as f32);
            albedo.extend(color_texel(decal, local_x, local_y, cell));
            normal.extend(normal_texel(decal, local_x, local_y, cell));
        }
    }
    AtlasImages {
        albedo: rgba8_with_mips(side, side, albedo, true),
        normal: rgba8_with_mips(side, side, normal, false),
    }
}

/// The decal of the cell at `column`, `row`.
fn cell_at(column: u32, row: u32) -> AtlasDecal {
    AtlasDecal::ALL
        .into_iter()
        .find(|decal| decal.cell() == (column, row))
        .unwrap_or(AtlasDecal::BulletHole)
}

/// The cell position of texel coordinate `(x, y)` (fractional), in units of the half-size:
/// `[-1, 1]` across, y down.
fn cell_point(x: f32, y: f32, cell: u32) -> Vec2 {
    let half = cell as f32 * 0.5;
    Vec2::new(x / half - 1.0, y / half - 1.0)
}

/// What a decal shows at one point of its cell.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    /// Color in sRGB levels (0 to 255), defined everywhere so that the mips of transparent
    /// texels do not darken the edges.
    rgb: Vec3,
    /// Coverage, 0 to 1.
    alpha: f32,
    /// Height of the surface (0 = the wall; the bullet hole's core is at -1).
    height: f32,
}

/// The sRGB color and coverage bytes of texel `(x, y)` of `decal`'s cell: the mean of its
/// supersamples.
fn color_texel(decal: AtlasDecal, x: f32, y: f32, cell: u32) -> [u8; 4] {
    let mut rgb = Vec3::ZERO;
    let mut alpha = 0.0;
    for j in 0..SUPERSAMPLES {
        for i in 0..SUPERSAMPLES {
            let offset = |k: u32| (k as f32 + 0.5) / SUPERSAMPLES as f32;
            let sample = shade(decal, cell_point(x + offset(i), y + offset(j), cell));
            rgb += sample.rgb;
            alpha += sample.alpha;
        }
    }
    let count = (SUPERSAMPLES * SUPERSAMPLES) as f32;
    let level = |value: f32| value.round().clamp(0.0, 255.0) as u8;
    let mean = rgb / count;
    [
        level(mean.x),
        level(mean.y),
        level(mean.z),
        level(alpha / count * 255.0),
    ]
}

/// The tangent-space normal bytes of texel `(x, y)` of `decal`'s cell, from the slope of the
/// height field across one texel. The texture's up is -v, so the normal leans against the
/// height's growth along u and with its growth along v.
fn normal_texel(decal: AtlasDecal, x: f32, y: f32, cell: u32) -> [u8; 4] {
    let height =
        |dx: f32, dy: f32| shade(decal, cell_point(x + 0.5 + dx, y + 0.5 + dy, cell)).height;
    let step = 2.0 / cell as f32;
    let along_u = (height(1.0, 0.0) - height(-1.0, 0.0)) / (2.0 * step);
    let along_v = (height(0.0, 1.0) - height(0.0, -1.0)) / (2.0 * step);
    let normal = Vec3::new(-RELIEF * along_u, RELIEF * along_v, 1.0).normalize();
    let byte = |v: f32| ((v * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
    [byte(normal.x), byte(normal.y), byte(normal.z), 255]
}

/// A stable pseudo-random value in `[0, 1)` for the lattice point `(x, y)` and `seed`.
fn lattice(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841);
    h ^= seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h >> 8) as f32 / 16_777_216.0
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Value noise in `[0, 1)` at `p`: the lattice values around it, blended with a smoothstep.
fn noise(p: Vec2, seed: u32) -> f32 {
    let cell = p.floor();
    let (x, y) = (cell.x as i32, cell.y as i32);
    let t = p - cell;
    let (tx, ty) = (smoothstep(0.0, 1.0, t.x), smoothstep(0.0, 1.0, t.y));
    let top = mix(lattice(x, y, seed), lattice(x + 1, y, seed), tx);
    let bottom = mix(lattice(x, y + 1, seed), lattice(x + 1, y + 1, seed), tx);
    mix(top, bottom, ty)
}

/// Three octaves of value noise, in `[0, 1)`.
fn fractal(p: Vec2, seed: u32) -> f32 {
    let octaves = noise(p, seed) * 4.0
        + noise(p * 2.0, seed.wrapping_add(1)) * 2.0
        + noise(p * 4.0, seed.wrapping_add(2));
    octaves / 7.0
}

/// `a` to `b` by `t`, per channel.
fn blend(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a + (b - a) * t
}

/// Colors in sRGB levels.
const fn levels(r: f32, g: f32, b: f32) -> Vec3 {
    Vec3::new(r, g, b)
}

/// What `decal` shows at the cell point `p`.
fn shade(decal: AtlasDecal, p: Vec2) -> Sample {
    let shape = match decal {
        AtlasDecal::BulletHole => bullet_hole(p),
        AtlasDecal::Scorch => scorch(p),
        AtlasDecal::Dirt => dirt(p),
        AtlasDecal::Arrow => arrow(p),
    };
    // Nothing reaches the cell's margin.
    let margin = 1.0 - smoothstep(CONTENT_RADIUS - 0.06, CONTENT_RADIUS, p.length());
    Sample {
        alpha: shape.alpha * margin,
        ..shape
    }
}

/// A dark core, a chipped crater of exposed concrete sloping down to it, a raised lip and a
/// soot halo; the edges follow noise along the circle (about ten chips around).
fn bullet_hole(p: Vec2) -> Sample {
    let r = p.length();
    let direction = if r > 1e-6 { p / r } else { Vec2::X };
    let around = |scale: f32, offset: Vec2, seed: u32| noise(direction * scale + offset, seed);
    let core = 0.11 + 0.04 * around(2.5, Vec2::new(1.0, 7.0), 12);
    let edge = 0.29 + 0.13 * around(1.6, Vec2::new(5.3, 2.1), 11);
    let halo = 0.60 + 0.10 * around(1.2, Vec2::new(3.0, 9.0), 13);
    let grain = fractal(p * 14.0, 14) - 0.5;

    let in_core = 1.0 - smoothstep(core - 0.015, core + 0.015, r);
    let in_crater = 1.0 - smoothstep(edge - 0.02, edge + 0.02, r);
    let depth = ((r - core) / (edge - core)).clamp(0.0, 1.0);
    // Deep and dark next to the core, light where the concrete broke at the rim.
    let exposed = depth * (2.0 - depth);
    let crater = blend(
        levels(74.0, 69.0, 63.0),
        levels(186.0, 176.0, 160.0),
        exposed,
    ) + Vec3::splat(26.0 * grain);
    let soot = levels(44.0, 40.0, 36.0) + Vec3::splat(10.0 * grain);
    let core_color = levels(16.0, 15.0, 14.0);
    let rgb = blend(soot, blend(crater, core_color, in_core), in_crater);

    let outside = 1.0 - ((r - edge) / (halo - edge)).clamp(0.0, 1.0);
    let halo_alpha = 0.6 * outside * outside * (0.8 + 0.4 * grain);
    let alpha = mix(halo_alpha, mix(0.96, 1.0, in_core), in_crater).clamp(0.0, 1.0);

    let bowl = -(1.0 - smoothstep(core, edge, r));
    let lip =
        smoothstep(edge - 0.02, edge + 0.03, r) * (1.0 - smoothstep(edge + 0.03, edge + 0.1, r));
    Sample {
        rgb,
        alpha,
        height: bowl + 0.15 * lip,
    }
}

/// Soft, irregular soot, darkest in the middle.
fn scorch(p: Vec2) -> Sample {
    let r = p.length();
    let warp = fractal(p * 2.2 + Vec2::new(3.0, 1.0), 21);
    let reach = r * (1.0 + 0.45 * (warp - 0.5));
    let body = 1.0 - smoothstep(0.2, 0.82, reach);
    let speckle = fractal(p * 9.0, 22);
    let rgb = blend(
        levels(16.0, 14.0, 13.0),
        levels(66.0, 53.0, 42.0),
        smoothstep(0.1, 0.8, reach),
    ) + Vec3::splat(12.0 * (speckle - 0.5));
    Sample {
        rgb,
        alpha: (0.86 * body * (0.72 + 0.28 * speckle)).clamp(0.0, 1.0),
        height: 0.0,
    }
}

/// Blotches of brown dirt fading out towards the edge of the cell.
fn dirt(p: Vec2) -> Sample {
    let r = p.length();
    let blotch = fractal(p * 3.2 + Vec2::new(8.0, 4.0), 31);
    let tone = fractal(p * 7.0, 32) - 0.5;
    let falloff = 1.0 - smoothstep(0.45, 0.88, r);
    Sample {
        rgb: levels(98.0, 79.0, 58.0) + Vec3::splat(16.0 * tone),
        alpha: 0.78 * smoothstep(0.3, 0.56, blotch) * falloff,
        height: 0.0,
    }
}

/// A yellow arrow pointing up the texture (y < 0): a triangular head over a shaft, the paint
/// worn in patches.
fn arrow(p: Vec2) -> Sample {
    let shaft = p.x.abs() <= 0.14 && (-0.12..=0.78).contains(&p.y);
    let head = (-0.8..=-0.1).contains(&p.y) && p.x.abs() <= 0.52 * (p.y + 0.8) / 0.7;
    let wear = smoothstep(0.6, 0.82, fractal(p * 5.0 + Vec2::new(2.0, 6.0), 41));
    let tone = fractal(p * 11.0, 42) - 0.5;
    let painted = if shaft || head { 1.0 } else { 0.0 };
    Sample {
        rgb: levels(232.0, 182.0, 40.0) + Vec3::splat(10.0 * tone),
        alpha: painted * 0.95 * (1.0 - 0.5 * wear),
        height: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{ATLAS_CELL, AtlasDecal, AtlasImages, engine_atlas};
    use crate::capture::Image;
    use ferro_assets::{TextureData, TextureFormat};

    /// The atlas images in `content/textures/`: color and coverage, then normals.
    const CONTENT_IMAGES: [&str; 2] = ["decal_atlas.png", "decal_atlas_normal.png"];

    /// `FERRO_GOLDEN_BLESS=1` (or `true`) rewrites the content images, like the goldens
    /// (ADR-0070): only after opening and checking the new ones.
    fn bless() -> bool {
        std::env::var("FERRO_GOLDEN_BLESS").is_ok_and(|value| matches!(value.trim(), "1" | "true"))
    }

    #[test]
    fn the_content_images_are_the_generated_atlas() {
        let atlas = engine_atlas(ATLAS_CELL);
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("content/textures");
        for (file, image) in CONTENT_IMAGES
            .into_iter()
            .zip([&atlas.albedo, &atlas.normal])
        {
            let path = folder.join(file);
            if bless() {
                Image::from_rgba8(image.width, image.height, image.mips[0].clone())
                    .expect("RGBA8")
                    .write_png(&path)
                    .expect("write the content image");
                continue;
            }
            let stored = image::open(&path)
                .unwrap_or_else(|error| {
                    panic!(
                        "{}: {error}; with Git LFS installed, regenerate it with \
                         `FERRO_GOLDEN_BLESS=1 cargo test -p ferro_render --lib content_images`",
                        path.display()
                    )
                })
                .to_rgba8();
            assert_eq!(
                (stored.width(), stored.height()),
                (image.width, image.height)
            );
            assert!(
                stored.as_raw() == &image.mips[0],
                "{} differs from the generator: regenerate it after checking the new images",
                path.display()
            );
        }
    }

    /// The RGBA bytes of texel `(x, y)` of the first level of `image`.
    fn texel(image: &TextureData, x: u32, y: u32) -> [u8; 4] {
        let start = ((y * image.width + x) * 4) as usize;
        let mut rgba = [0; 4];
        rgba.copy_from_slice(&image.mips[0][start..start + 4]);
        rgba
    }

    /// Texel `(x, y)` of the cell of `decal`, counted from the cell's top-left corner.
    fn cell_texel(image: &TextureData, decal: AtlasDecal, x: u32, y: u32) -> [u8; 4] {
        let [u, v, ..] = decal.rect();
        let side = image.width as f32;
        texel(image, (u * side) as u32 + x, (v * side) as u32 + y)
    }

    fn small() -> AtlasImages {
        engine_atlas(64)
    }

    #[test]
    fn the_atlas_is_a_reproducible_grid_of_four_cells() {
        let atlas = small();
        assert_eq!(atlas, small(), "same bytes every time");
        assert_eq!((atlas.albedo.width, atlas.albedo.height), (128, 128));
        assert_eq!(atlas.albedo.format, TextureFormat::Rgba8UnormSrgb);
        assert_eq!(atlas.normal.format, TextureFormat::Rgba8Unorm);
        assert_eq!(atlas.albedo.mips.len(), 8, "a full mip chain");
        let names: Vec<&str> = AtlasDecal::ALL.iter().map(|d| d.name()).collect();
        assert_eq!(names, ["bullet_hole", "scorch", "dirt", "arrow"]);
        assert_eq!(AtlasDecal::Arrow.rect(), [0.5, 0.5, 1.0, 1.0]);
        assert_eq!(AtlasDecal::Scorch.rect(), [0.5, 0.0, 1.0, 0.5]);
        // Every cell has content in the middle and a transparent margin along its border.
        for decal in AtlasDecal::ALL {
            let mut covered = 0;
            for y in 0..64 {
                for x in 0..64 {
                    let alpha = cell_texel(&atlas.albedo, decal, x, y)[3];
                    let border = x < 2 || y < 2 || x > 61 || y > 61;
                    assert!(!border || alpha == 0, "{decal:?} at ({x}, {y}): {alpha}");
                    covered += u32::from(alpha > 128);
                }
            }
            assert!(covered > 200, "{decal:?} covers {covered} texels");
        }
    }

    #[test]
    fn the_bullet_hole_is_dark_in_the_middle_and_its_crater_leans_inwards() {
        let atlas = engine_atlas(ATLAS_CELL / 2);
        let cell = ATLAS_CELL / 2;
        let center = cell / 2;
        let core = cell_texel(&atlas.albedo, AtlasDecal::BulletHole, center, center);
        assert!(core[0] < 30 && core[3] == 255, "{core:?}");
        // The normals 20% of the half-size left, right, above and below the center lean
        // towards it (green is up the texture, against v).
        let offset = cell / 10;
        let normal = |x: u32, y: u32| {
            let [r, g, b, _] = cell_texel(&atlas.normal, AtlasDecal::BulletHole, x, y);
            [r, g, b].map(|c| f32::from(c) / 127.5 - 1.0)
        };
        assert!(
            normal(center - offset, center)[0] > 0.2,
            "left wall faces right"
        );
        assert!(
            normal(center + offset, center)[0] < -0.2,
            "right wall faces left"
        );
        assert!(
            normal(center, center - offset)[1] < -0.2,
            "top wall faces down"
        );
        assert!(
            normal(center, center + offset)[1] > 0.2,
            "bottom wall faces up"
        );
        // Flat everywhere else, and in the other cells.
        let flat = [128, 128, 255, 255];
        assert_eq!(
            cell_texel(&atlas.normal, AtlasDecal::BulletHole, 1, 1),
            flat
        );
        assert_eq!(
            cell_texel(&atlas.normal, AtlasDecal::Scorch, center, center),
            flat
        );
        // The arrow is painted yellow at its shaft and empty beside it.
        let shaft = cell_texel(&atlas.albedo, AtlasDecal::Arrow, center, cell * 3 / 4);
        assert!(
            shaft[0] > 180 && shaft[2] < 90 && shaft[3] > 80,
            "{shaft:?}"
        );
        let beside = cell_texel(&atlas.albedo, AtlasDecal::Arrow, cell / 8, cell * 3 / 4);
        assert_eq!(beside[3], 0);
    }
}
