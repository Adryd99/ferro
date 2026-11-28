//! A raw wooden barrel, the test model of the M7 definition of done (ADR-0133): a dense surface
//! of revolution (about 67k triangles, far over the 5000 of a prop) two units tall and centered
//! on the origin like a generated model, with metal hoops and stave grooves in the geometry, a
//! floating chip the cleanup must drop, an atlas (the side unrolled, the heads as discs, the
//! rims as strips) and 1024 px maps whose albedo has light painted in (a brighter top and side,
//! darker grooves) for the delighting to remove.

use std::f32::consts::{PI, TAU};

use ferro_assets::{
    IgnoredFeatures, Material, Mesh, MeshData, Model, ModelImage, Node, Primitive, Rgba8Image,
    TextureRef, write_glb,
};
use ferro_core::Transform;

/// Half the height of the raw model.
const HALF: f32 = 1.0;
/// Radius at the top and bottom rims, and at the middle of the bulge.
const END_RADIUS: f32 = 0.58;
const MID_RADIUS: f32 = 0.68;
/// Radius of the heads, which sit `RECESS` inside the rims.
const LID_RADIUS: f32 = 0.55;
const RECESS: f32 = 0.06;
/// Staves around the barrel, segments per stave.
const STAVES: u32 = 16;
const SEGMENTS_PER_STAVE: u32 = 8;
/// Centers of the four hoops along the side (0 at the top rim, 1 at the bottom), their half
/// width and how far they stand out.
const HOOPS: [f32; 4] = [0.08, 0.28, 0.72, 0.92];
const HOOP_HALF_WIDTH: f32 = 0.035;
const HOOP_RISE: f32 = 0.012;
/// Atlas: the side takes the rows down to `SIDE_END`; below it the two heads are discs of
/// radius `DISC` and the rims and inner walls are strips right of `STRIP_START`.
const SIDE_END: f32 = 0.68;
const DISC: f32 = 0.15;
const TOP_DISC: (f32, f32) = (0.17, 0.84);
const BOTTOM_DISC: (f32, f32) = (0.5, 0.84);
const STRIP_START: f32 = 0.68;

/// The raw barrel as a GLB with base color, metallic-roughness, normal and occlusion maps of
/// `texture` pixels.
pub fn barrel_glb(texture: u32) -> Vec<u8> {
    let image = |index| {
        Some(TextureRef {
            image: index,
            tex_coord: 0,
        })
    };
    let model = Model {
        meshes: vec![Mesh {
            name: Some("barrel".to_owned()),
            primitives: vec![
                Primitive {
                    data: barrel_mesh(),
                    material: Some(0),
                },
                Primitive {
                    data: chip(),
                    material: Some(0),
                },
            ],
        }],
        materials: vec![Material {
            name: Some("Barrel".to_owned()),
            base_color_texture: image(0),
            metallic_factor: 1.0,
            roughness_factor: 1.0,
            metallic_roughness_texture: image(1),
            normal_texture: image(2),
            occlusion_texture: image(3),
            ..Material::default()
        }],
        images: vec![
            named("albedo", paint(texture, albedo)),
            named("metallic_roughness", paint(texture, metallic_roughness)),
            named("normal", paint(texture, |_, _| [128, 128, 255])),
            named("occlusion", paint(texture, occlusion)),
        ],
        nodes: vec![Node {
            name: Some("barrel".to_owned()),
            mesh: Some(0),
            children: Vec::new(),
            transform: Transform::IDENTITY,
        }],
        scene: vec![0],
        ignored: IgnoredFeatures::default(),
    };
    write_glb(&model).expect("glb")
}

fn named(name: &str, image: Rgba8Image) -> ModelImage {
    ModelImage {
        name: Some(name.to_owned()),
        image,
    }
}

/// Where a section of the profile goes in the atlas.
#[derive(Debug, Clone, Copy)]
enum Layout {
    /// Unrolled: `u` across the barrel's turn, `v` along the profile between `rows`.
    Strip { u: (f32, f32), rows: (f32, f32) },
    /// Seen along the axis: a disc of radius [`DISC`] around `center`.
    Disc { center: (f32, f32) },
}

/// One section of the profile: points `(radius, height)` from the top center down to the bottom
/// center. Sections meet at hard edges (their own vertices, their own normals).
struct Section {
    layout: Layout,
    points: Vec<(f32, f32)>,
}

/// The profile of the barrel: top head, inner wall, top rim, side, bottom rim, inner wall,
/// bottom head.
fn profile() -> Vec<Section> {
    let (top, bottom) = (HALF, -HALF);
    let line = |from: (f32, f32), to: (f32, f32), steps: u32| -> Vec<(f32, f32)> {
        (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
            })
            .collect()
    };
    let strip = |rows| Layout::Strip {
        u: (STRIP_START, 1.0),
        rows,
    };
    let side_steps = 200;
    let side = (0..=side_steps)
        .map(|i| {
            let s = i as f32 / side_steps as f32;
            let y = top + (bottom - top) * s;
            let bulge = 1.0 - (y / HALF).powi(2);
            let radius = END_RADIUS + (MID_RADIUS - END_RADIUS) * bulge + HOOP_RISE * hoop(s);
            (radius, y)
        })
        .collect();
    let (lid_top, lid_bottom) = (top - RECESS, bottom + RECESS);
    vec![
        Section {
            layout: Layout::Disc { center: TOP_DISC },
            points: line((0.0, lid_top), (LID_RADIUS, lid_top), 24),
        },
        Section {
            layout: strip((0.70, 0.76)),
            points: line((LID_RADIUS, lid_top), (LID_RADIUS, top), 4),
        },
        Section {
            layout: strip((0.77, 0.83)),
            points: line((LID_RADIUS, top), (END_RADIUS, top), 3),
        },
        Section {
            layout: Layout::Strip {
                u: (0.0, 1.0),
                rows: (0.0, SIDE_END),
            },
            points: side,
        },
        Section {
            layout: strip((0.85, 0.91)),
            points: line((END_RADIUS, bottom), (LID_RADIUS, bottom), 3),
        },
        Section {
            layout: strip((0.92, 0.98)),
            points: line((LID_RADIUS, bottom), (LID_RADIUS, lid_bottom), 4),
        },
        Section {
            layout: Layout::Disc {
                center: BOTTOM_DISC,
            },
            points: line((LID_RADIUS, lid_bottom), (0.0, lid_bottom), 24),
        },
    ]
}

/// 1 on a hoop, 0 between hoops, with a one-percent ramp at the edges.
fn hoop(s: f32) -> f32 {
    HOOPS
        .iter()
        .map(|center| {
            let inside = HOOP_HALF_WIDTH - (s - center).abs();
            (inside / 0.01).clamp(0.0, 1.0)
        })
        .fold(0.0, f32::max)
}

/// The surface of revolution of the profile, with a groove between staves, analytic normals and
/// MikkTSpace tangents.
fn barrel_mesh() -> MeshData {
    let segments = STAVES * SEGMENTS_PER_STAVE;
    let stride = segments + 1;
    let mut mesh = MeshData::default();
    for section in profile() {
        let points = &section.points;
        let start = mesh.positions.len() as u32;
        for (k, &(radius, y)) in points.iter().enumerate() {
            // Profile tangent (downwards along the section) and its outward normal.
            let (before, after) = (
                points[k.saturating_sub(1)],
                points[(k + 1).min(points.len() - 1)],
            );
            let (dr, dy) = (after.0 - before.0, after.1 - before.1);
            let length = (dr * dr + dy * dy).sqrt().max(1e-9);
            let (normal_r, normal_y) = (-dy / length, dr / length);
            let along = k as f32 / (points.len() - 1) as f32;
            for segment in 0..=segments {
                let turn = segment as f32 / segments as f32;
                let (sin, cos) = (turn * TAU).sin_cos();
                let groove = if radius > LID_RADIUS && segment % SEGMENTS_PER_STAVE == 0 {
                    0.004
                } else {
                    0.0
                };
                let r = (radius - groove).max(0.0);
                mesh.positions.push([r * cos, y, -r * sin]);
                mesh.normals
                    .push([normal_r * cos, normal_y, -normal_r * sin]);
                mesh.uvs.push(match section.layout {
                    Layout::Strip { u, rows } => {
                        [u.0 + (u.1 - u.0) * turn, rows.0 + (rows.1 - rows.0) * along]
                    }
                    Layout::Disc { center } => {
                        let scale = DISC * radius / LID_RADIUS;
                        [center.0 + scale * cos, center.1 - scale * sin]
                    }
                });
            }
        }
        let rings = points.len() as u32;
        for ring in 0..rings - 1 {
            for segment in 0..segments {
                let a = start + ring * stride + segment;
                let b = a + stride;
                mesh.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
    }
    mesh.generate_tangents().expect("tangents");
    mesh
}

/// A splinter of 2 cm floating in the top recess: a separate piece far below the cleanup's
/// minimum island area, inside the box of the barrel (it must not move the pivot).
fn chip() -> MeshData {
    let (x, y, z, h) = (0.2, HALF - RECESS * 0.5, 0.1, 0.01);
    let corners = [
        [x - h, y - h, z - h],
        [x + h, y - h, z - h],
        [x + h, y + h, z - h],
        [x - h, y + h, z - h],
        [x - h, y - h, z + h],
        [x + h, y - h, z + h],
        [x + h, y + h, z + h],
        [x - h, y + h, z + h],
    ];
    let mut mesh = MeshData {
        positions: corners.to_vec(),
        uvs: vec![[TOP_DISC.0, TOP_DISC.1]; 8],
        indices: vec![
            0, 2, 1, 0, 3, 2, // back (-Z)
            4, 5, 6, 4, 6, 7, // front (+Z)
            0, 1, 5, 0, 5, 4, // bottom
            3, 7, 6, 3, 6, 2, // top
            0, 4, 7, 0, 7, 3, // left
            1, 2, 6, 1, 6, 5, // right
        ],
        ..MeshData::default()
    };
    mesh.generate_smooth_normals().expect("normals");
    mesh.generate_tangents().expect("tangents");
    mesh
}

/// A `size` x `size` image of `color(u, v)` (sRGB or data bytes), opaque.
fn paint(size: u32, color: impl Fn(f32, f32) -> [u8; 3]) -> Rgba8Image {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32;
            let v = (y as f32 + 0.5) / size as f32;
            let [r, g, b] = color(u, v);
            pixels.extend([r, g, b, 255]);
        }
    }
    Rgba8Image::new(size, size, pixels).expect("valid image")
}

/// What a texel of the atlas shows.
enum Region {
    /// The side at `s` (0 top, 1 bottom) and `u` around: a stave, its groove or a hoop.
    Side { s: f32, u: f32 },
    /// A head at `(x, y)` from its center, in head radii.
    Head { x: f32, y: f32 },
    /// Rims, inner walls and the atlas around the heads.
    Edge,
}

fn region(u: f32, v: f32) -> Region {
    if v < SIDE_END {
        return Region::Side { s: v / SIDE_END, u };
    }
    if u >= STRIP_START {
        return Region::Edge;
    }
    let center = if u < 0.335 { TOP_DISC } else { BOTTOM_DISC };
    let (x, y) = ((u - center.0) / DISC, (v - center.1) / DISC);
    if x * x + y * y <= 1.0 {
        Region::Head { x, y }
    } else {
        Region::Edge
    }
}

/// A repeatable hash of two integers to `0..1`.
fn hash(a: u32, b: u32) -> f32 {
    let mut h = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Smooth value noise along one axis, for the wood grain.
fn noise(seed: u32, x: f32) -> f32 {
    let cell = x.floor();
    let t = x - cell;
    let t = t * t * (3.0 - 2.0 * t);
    let a = hash(seed, cell as u32);
    let b = hash(seed, cell as u32 + 1);
    a + (b - a) * t
}

/// Board index and position across it (0..1) when `count` boards share `0..1`.
fn board(x: f32, count: u32) -> (u32, f32) {
    let scaled = x * count as f32;
    (scaled.floor() as u32 % count, scaled.fract())
}

/// Wood of board `index` at `along` (grain direction) and `across` (0..1 over the board).
fn wood(index: u32, along: f32, across: f32) -> [f32; 3] {
    let tint = hash(index, 7) * 30.0 - 15.0;
    let grain = noise(index, along * 40.0 + (across * 9.0).sin()) * 0.6
        + 0.4
            * ((across * 23.0 + noise(index + 99, along * 6.0) * 4.0) * PI)
                .sin()
                .abs();
    [150.0 + tint, 98.0 + tint * 0.6, 55.0 + tint * 0.3].map(|c| c * (0.82 + 0.18 * grain))
}

/// The painted albedo: staves with grain, dark grooves, metal hoops with rivets, boards on the
/// heads, and light baked in (brighter towards the top and one side).
fn albedo(u: f32, v: f32) -> [u8; 3] {
    let (color, light) = match region(u, v) {
        Region::Side { s, u } => {
            let (index, across) = board(u, STAVES);
            let light = (0.72 + 0.28 * (1.0 - s)) * (0.85 + 0.15 * (TAU * (u - 0.15)).cos());
            if hoop(s) > 0.5 {
                let rivet = (u * 48.0).fract();
                let row = HOOPS.iter().any(|c| (s - c).abs() < 0.008);
                if row && (rivet - 0.5).abs() < 0.12 {
                    ([150.0, 150.0, 156.0], light)
                } else {
                    ([66.0, 68.0, 74.0], light)
                }
            } else if !(0.03..=0.97).contains(&across) {
                ([58.0, 36.0, 20.0], light * 0.8)
            } else {
                (wood(index, s, across), light)
            }
        }
        Region::Head { x, y } => {
            let (index, across) = board((x + 1.0) * 0.5, 5);
            if !(0.02..=0.98).contains(&across) {
                ([58.0, 36.0, 20.0], 0.85)
            } else {
                (
                    wood(index + STAVES, y * 0.5, across).map(|c| c * 1.08),
                    0.92,
                )
            }
        }
        Region::Edge => ([118.0, 78.0, 44.0], 0.85),
    };
    color.map(|c| (c * light).clamp(0.0, 255.0) as u8)
}

/// Roughness in green, metalness in blue: rough wood, polished metal hoops.
fn metallic_roughness(u: f32, v: f32) -> [u8; 3] {
    match region(u, v) {
        Region::Side { s, .. } if hoop(s) > 0.5 => [0, 115, 255],
        _ => [0, 200, 0],
    }
}

/// Occlusion in red: darker in the grooves, at the edges of the hoops and around the heads.
fn occlusion(u: f32, v: f32) -> [u8; 3] {
    let value = match region(u, v) {
        Region::Side { s, u } => {
            let (_, across) = board(u, STAVES);
            let groove = !(0.03..=0.97).contains(&across);
            let edge = HOOPS
                .iter()
                .any(|c| ((s - c).abs() - HOOP_HALF_WIDTH).abs() < 0.01);
            if groove || edge { 150 } else { 245 }
        }
        Region::Head { x, y } if x * x + y * y > 0.86 => 170,
        _ => 235,
    };
    [value, value, value]
}
