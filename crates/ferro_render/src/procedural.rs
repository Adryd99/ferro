//! Procedural meshes and textures for tests, demos and placeholders, in engine conventions:
//! meters, +Y up, counter-clockwise front faces, UV origin at the top-left, no tangents (they
//! are generated on upload).
//!
//! The meshes take their sines and cosines from `libm`, not from the platform: a scene's
//! primitives have the same vertices on every system, so its light probe bake has the same
//! input hash and bytes on Windows and Linux (ADR-0190, ADR-0192).

use std::f32::consts::{PI, TAU};

use ferro_assets::{MeshData, TextureData, TextureFormat};
use ferro_core::math::Vec3;

/// Faces of the cube: outward normal and the direction of increasing U. V grows along
/// `u × normal`, which is "down" when the face is seen from outside (+Y up for side faces).
const CUBE_FACES: [(Vec3, Vec3); 6] = [
    (Vec3::Z, Vec3::X),
    (Vec3::NEG_Z, Vec3::NEG_X),
    (Vec3::X, Vec3::NEG_Z),
    (Vec3::NEG_X, Vec3::Z),
    (Vec3::Y, Vec3::X),
    (Vec3::NEG_Y, Vec3::X),
];

/// A cube of edge `size` centered on the origin: 24 vertices (flat normals), each face mapped
/// to the whole texture, upright when seen from outside.
pub fn cube(size: f32) -> MeshData {
    let half = size * 0.5;
    let mut mesh = MeshData::default();
    for (normal, right) in CUBE_FACES {
        let down = right.cross(normal);
        quad(&mut mesh, normal * half, right * half, down * half, normal);
    }
    mesh
}

/// A box of `size` meters centered on the origin, laid out like [`cube`] but with texture
/// coordinates in meters on every face (U from 0 to the face width, V from 0 at the top edge to
/// the face height), so one material tiles walls and blocks of any size at the same density
/// (`uv_scale` = 1 / the texture's size in meters).
pub fn block(size: Vec3) -> MeshData {
    let half = size * 0.5;
    let mut mesh = MeshData::default();
    for (normal, right) in CUBE_FACES {
        let down = right.cross(normal);
        let start = mesh.uvs.len();
        quad(&mut mesh, normal * half, right * half, down * half, normal);
        let meters = [right.dot(size).abs(), down.dot(size).abs()];
        for uv in &mut mesh.uvs[start..] {
            *uv = [uv[0] * meters[0], uv[1] * meters[1]];
        }
    }
    mesh
}

/// A plane of `width` (X) by `depth` (Z) meters through the origin, facing +Y. U grows along
/// +X and V along +Z, so the texture is upright when seen from above with -Z ahead.
pub fn plane(width: f32, depth: f32) -> MeshData {
    let mut mesh = MeshData::default();
    quad(
        &mut mesh,
        Vec3::ZERO,
        Vec3::X * (width * 0.5),
        Vec3::Z * (depth * 0.5),
        Vec3::Y,
    );
    mesh
}

/// Appends a quad centered on `center` with half extents `right` (U) and `down` (V).
fn quad(mesh: &mut MeshData, center: Vec3, right: Vec3, down: Vec3, normal: Vec3) {
    let base = u32::try_from(mesh.positions.len()).unwrap_or(u32::MAX);
    let corners = [
        (center - right - down, [0.0, 0.0]),
        (center - right + down, [0.0, 1.0]),
        (center + right + down, [1.0, 1.0]),
        (center + right - down, [1.0, 0.0]),
    ];
    for (position, uv) in corners {
        mesh.positions.push(position.to_array());
        mesh.normals.push(normal.to_array());
        mesh.uvs.push(uv);
    }
    // Top-left, bottom-left, bottom-right, top-right: counter-clockwise from outside.
    mesh.indices
        .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
}

/// A sphere of `radius` centered on the origin, with `segments` slices around +Y (at least 3)
/// and `rings` stacks from pole to pole (at least 2). U wraps eastwards from +Z, V goes from the
/// north pole (top of the image) to the south pole.
pub fn uv_sphere(radius: f32, segments: u32, rings: u32) -> MeshData {
    let segments = segments.max(3);
    let rings = rings.max(2);
    let mut mesh = MeshData::default();
    for ring in 0..=rings {
        let v = ring as f32 / rings as f32;
        let theta = v * PI;
        for segment in 0..=segments {
            let u = segment as f32 / segments as f32;
            let normal = unit_from_angles(theta, u * TAU);
            mesh.positions.push((normal * radius).to_array());
            mesh.normals.push(normal.to_array());
            mesh.uvs.push([u, v]);
        }
    }
    let stride = segments + 1;
    for ring in 0..rings {
        for segment in 0..segments {
            let top_left = ring * stride + segment;
            let bottom_left = top_left + stride;
            let (top_right, bottom_right) = (top_left + 1, bottom_left + 1);
            // Skip the triangles that collapse into the poles.
            if ring > 0 {
                mesh.indices.extend([top_left, bottom_left, top_right]);
            }
            if ring + 1 < rings {
                mesh.indices.extend([top_right, bottom_left, bottom_right]);
            }
        }
    }
    mesh
}

/// The unit vector `theta` radians from +Y and `phi` radians around it from +Z towards +X (the
/// layout of [`uv_sphere`] and [`capsule`]), with `libm` trigonometry.
fn unit_from_angles(theta: f32, phi: f32) -> Vec3 {
    let (sin_theta, cos_theta) = libm::sincosf(theta);
    let (sin_phi, cos_phi) = libm::sincosf(phi);
    Vec3::new(sin_theta * sin_phi, cos_theta, sin_theta * cos_phi)
}

/// A capsule along +Y centered on the origin: two hemispheres of `radius` joined by a cylinder of
/// `height` (total height `height + 2 * radius`), with `segments` slices around +Y (at least 3)
/// and `rings` stacks per hemisphere (at least 1). Smooth normals; U wraps eastwards from +Z as
/// on [`uv_sphere`], V follows the arc length from the top (0) to the bottom (1).
pub fn capsule(radius: f32, height: f32, segments: u32, rings: u32) -> MeshData {
    let segments = segments.max(3);
    let rings = rings.max(1);
    let half = height.max(0.0) * 0.5;
    let length = PI * radius + 2.0 * half;
    let mut mesh = MeshData::default();
    // Rows from the north pole to the equator of the top hemisphere, then from the equator to
    // the south pole of the bottom one: the band between the two equators is the cylinder.
    for row in 0..=2 * rings + 1 {
        let (theta, offset, arc) = if row <= rings {
            let theta = row as f32 / rings as f32 * PI * 0.5;
            (theta, half, radius * theta)
        } else {
            let theta = (1.0 + (row - rings - 1) as f32 / rings as f32) * PI * 0.5;
            (theta, -half, radius * theta + 2.0 * half)
        };
        for segment in 0..=segments {
            let u = segment as f32 / segments as f32;
            let normal = unit_from_angles(theta, u * TAU);
            mesh.positions
                .push((normal * radius + Vec3::Y * offset).to_array());
            mesh.normals.push(normal.to_array());
            mesh.uvs.push([u, arc / length]);
        }
    }
    let stride = segments + 1;
    let bands = 2 * rings + 1;
    for band in 0..bands {
        for segment in 0..segments {
            let top_left = band * stride + segment;
            let bottom_left = top_left + stride;
            let (top_right, bottom_right) = (top_left + 1, bottom_left + 1);
            // Skip the triangles that collapse into the poles.
            if band > 0 {
                mesh.indices.extend([top_left, bottom_left, top_right]);
            }
            if band + 1 < bands {
                mesh.indices.extend([top_right, bottom_left, bottom_right]);
            }
        }
    }
    mesh
}

/// A closed cylinder along +Y centered on the origin, of `radius` and `height`, with `segments`
/// slices (at least 3): smooth side normals (U wraps eastwards from +Z, V from the top edge down)
/// and flat caps mapped from above (U along +X, V along +Z).
pub fn cylinder(radius: f32, height: f32, segments: u32) -> MeshData {
    let segments = segments.max(3);
    let half = height * 0.5;
    let mut mesh = MeshData::default();
    let around = |segment: u32| {
        let (sin, cos) = libm::sincosf(segment as f32 / segments as f32 * TAU);
        Vec3::new(sin, 0.0, cos)
    };
    for (y, v) in [(half, 0.0), (-half, 1.0)] {
        for segment in 0..=segments {
            let normal = around(segment);
            mesh.positions
                .push((normal * radius + Vec3::Y * y).to_array());
            mesh.normals.push(normal.to_array());
            mesh.uvs.push([segment as f32 / segments as f32, v]);
        }
    }
    let stride = segments + 1;
    for segment in 0..segments {
        let (top_left, bottom_left) = (segment, segment + stride);
        mesh.indices.extend([
            top_left,
            bottom_left,
            top_left + 1,
            top_left + 1,
            bottom_left,
            bottom_left + 1,
        ]);
    }
    for (y, normal) in [(half, Vec3::Y), (-half, Vec3::NEG_Y)] {
        let center = u32::try_from(mesh.positions.len()).unwrap_or(u32::MAX);
        mesh.positions.push([0.0, y, 0.0]);
        mesh.normals.push(normal.to_array());
        mesh.uvs.push([0.5, 0.5]);
        for segment in 0..segments {
            let p = around(segment) * radius;
            mesh.positions.push([p.x, y, p.z]);
            mesh.normals.push(normal.to_array());
            mesh.uvs
                .push([p.x / (2.0 * radius) + 0.5, p.z / (2.0 * radius) + 0.5]);
        }
        for segment in 0..segments {
            let a = center + 1 + segment;
            let b = center + 1 + (segment + 1) % segments;
            // Counter-clockwise seen from the side the cap faces.
            if normal.y > 0.0 {
                mesh.indices.extend([center, a, b]);
            } else {
                mesh.indices.extend([center, b, a]);
            }
        }
    }
    mesh
}

/// A `size` x `size` checkerboard of `cells` x `cells` squares in two sRGB colors, with a full
/// mip chain (filtered in linear space). `size` should be a power of two.
pub fn checker_texture(size: u32, cells: u32, a: [u8; 3], b: [u8; 3]) -> TextureData {
    let size = size.max(1);
    let cell = (size / cells.max(1)).max(1);
    let mut level0 = Vec::with_capacity(size as usize * size as usize * 4);
    for y in 0..size {
        for x in 0..size {
            let [r, g, bl] = if (x / cell + y / cell).is_multiple_of(2) {
                a
            } else {
                b
            };
            level0.extend([r, g, bl, 255]);
        }
    }
    rgba8_with_mips(size, size, level0, true)
}

/// A `size` x `size` white disc whose alpha falls from 1 at the center to 0 at the edge as
/// `(1 - r²)²`, with a full mip chain (sRGB): the default sprite of particles (ADR-0151).
pub fn soft_disc(size: u32) -> TextureData {
    let size = size.max(1);
    let mut level0 = Vec::with_capacity(size as usize * size as usize * 4);
    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let falloff = (1.0 - (u * u + v * v)).max(0.0);
            let alpha = (falloff * falloff * 255.0).round() as u8;
            level0.extend([255, 255, 255, alpha]);
        }
    }
    rgba8_with_mips(size, size, level0, true)
}

/// A tangent-space normal map of `size` x `size` (green up) with `tiles` x `tiles` raised tiles
/// whose edges bevel over `bevel` (fraction of a tile), with a full mip chain.
pub fn tile_normal_map(size: u32, tiles: u32, bevel: f32) -> TextureData {
    let size = size.max(1);
    let tile = size as f32 / tiles.max(1) as f32;
    let bevel = (bevel.clamp(0.01, 0.5) * tile).max(1.0);
    let slope = |coordinate: f32| {
        let local = coordinate % tile;
        if local < bevel {
            -1.0
        } else if local > tile - bevel {
            1.0
        } else {
            0.0
        }
    };
    let mut level0 = Vec::with_capacity(size as usize * size as usize * 4);
    for y in 0..size {
        for x in 0..size {
            // Near the left edge the surface rises to the right, so the normal tilts left (-X);
            // near the top edge (small v, up in the image) it tilts up (+Y, green up).
            let nx = slope(x as f32 + 0.5) * 0.6;
            let ny = -slope(y as f32 + 0.5) * 0.6;
            let normal = Vec3::new(nx, ny, 1.0).normalize();
            level0.extend(encode_normal(normal));
        }
    }
    rgba8_with_mips(size, size, level0, false)
}

fn encode_normal(normal: Vec3) -> [u8; 4] {
    let byte = |v: f32| ((v * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
    [byte(normal.x), byte(normal.y), byte(normal.z), 255]
}

/// An RGBA8 texture with `level0` and a box-filtered mip chain down to 1x1 (sRGB data is
/// filtered in linear space).
pub fn rgba8_with_mips(width: u32, height: u32, level0: Vec<u8>, srgb: bool) -> TextureData {
    let format = if srgb {
        TextureFormat::Rgba8UnormSrgb
    } else {
        TextureFormat::Rgba8Unorm
    };
    let mut texture = TextureData {
        width,
        height,
        layers: 1,
        cube: false,
        format,
        mips: vec![level0],
    };
    for level in 1..TextureData::full_mip_count(width, height) {
        let (src_w, src_h) = texture.level_extent(level - 1);
        let (dst_w, dst_h) = texture.level_extent(level);
        let source = &texture.mips[level - 1];
        let mut next = Vec::with_capacity(dst_w as usize * dst_h as usize * 4);
        for y in 0..dst_h {
            for x in 0..dst_w {
                for channel in 0..4 {
                    let mut sum = 0.0;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let sx = (x * 2 + dx).min(src_w - 1) as usize;
                        let sy = (y * 2 + dy).min(src_h - 1) as usize;
                        let value = source[(sy * src_w as usize + sx) * 4 + channel];
                        sum += decode(value, srgb && channel < 3);
                    }
                    next.push(encode(sum / 4.0, srgb && channel < 3));
                }
            }
        }
        texture.mips.push(next);
    }
    texture
}

fn decode(value: u8, srgb: bool) -> f32 {
    let v = f32::from(value) / 255.0;
    if !srgb {
        v
    } else if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(linear: f32, srgb: bool) -> u8 {
    let v = if !srgb {
        linear
    } else if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// An equirectangular HDR image (`Rgba32Float`) of `width` x `width / 2` texels for
/// [`crate::Renderer::add_environment`]: the texel looking along the unit `direction` holds
/// `radiance(direction)`, with the mapping of ADR-0102 (the image center looks along -Z, u
/// grows towards +X, the top row is the zenith). Procedural skies and test environments.
pub fn equirect(width: u32, radiance: impl Fn(Vec3) -> [f32; 3]) -> TextureData {
    let width = width.max(2);
    let height = width / 2;
    let mut bytes = Vec::with_capacity(width as usize * height as usize * 16);
    for y in 0..height {
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let v = (y as f32 + 0.5) / height as f32;
            let theta = v * PI;
            let phi = (u - 0.5) * TAU;
            let direction = Vec3::new(
                theta.sin() * phi.sin(),
                theta.cos(),
                -theta.sin() * phi.cos(),
            );
            let [r, g, b] = radiance(direction);
            for value in [r, g, b, 1.0] {
                bytes.extend(value.to_le_bytes());
            }
        }
    }
    TextureData {
        width,
        height,
        layers: 1,
        cube: false,
        format: TextureFormat::Rgba32Float,
        mips: vec![bytes],
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::{MeshData, TextureFormat};
    use ferro_core::Hash64;
    use ferro_core::math::Vec3;

    use super::{
        block, capsule, checker_texture, cube, cylinder, decode, encode, equirect, plane,
        tile_normal_map, uv_sphere,
    };
    use crate::mesh::generate_tangents;

    /// Every triangle is counter-clockwise seen from the side its normals point to.
    fn assert_outward_ccw(mesh: &MeshData) {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let p = |i: u32| Vec3::from(mesh.positions[i as usize]);
            let face = (p(triangle[1]) - p(triangle[0])).cross(p(triangle[2]) - p(triangle[0]));
            let normal = Vec3::from(mesh.normals[triangle[0] as usize]);
            assert!(
                face.dot(normal) > 0.0,
                "triangle {triangle:?} faces inwards"
            );
        }
    }

    #[test]
    fn cube_is_closed_outward_and_upright() {
        let mesh = cube(2.0);
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!((mesh.vertex_count(), mesh.triangle_count()), (24, 12));
        assert_eq!(mesh.bounds(), Some(([-1.0; 3], [1.0; 3])));
        assert_outward_ccw(&mesh);
        for (position, normal) in mesh.positions.iter().zip(&mesh.normals) {
            assert_eq!(Vec3::from(*position).dot(Vec3::from(*normal)), 1.0);
        }
        // On the four side faces the top edge (v = 0) is at y = +1.
        for (position, uv) in mesh.positions.iter().zip(&mesh.uvs).take(16) {
            assert_eq!(position[1] == 1.0, uv[1] == 0.0, "{position:?} {uv:?}");
        }
        // Analytic tangent frames: U to the right, bitangent up, never mirrored.
        assert!(generate_tangents(&mesh).iter().all(|t| t[3] == 1.0));
    }

    #[test]
    fn block_maps_every_face_in_meters() {
        let size = Vec3::new(4.0, 3.0, 0.5);
        let mesh = block(size);
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!((mesh.vertex_count(), mesh.triangle_count()), (24, 12));
        assert_eq!(mesh.bounds(), Some(([-2.0, -1.5, -0.25], [2.0, 1.5, 0.25])));
        assert_outward_ccw(&mesh);
        // The front face (+Z, the first four vertices) spans 4 m along U and 3 m along V, with
        // V = 0 on its top edge; the top face spans the width and the depth.
        for (position, uv) in mesh.positions.iter().zip(&mesh.uvs).take(4) {
            assert_eq!(uv[0], position[0] + 2.0, "{position:?} {uv:?}");
            assert_eq!(uv[1], 1.5 - position[1], "{position:?} {uv:?}");
        }
        let top: Vec<[f32; 2]> = mesh.uvs[16..20].to_vec();
        assert!(
            top.contains(&[4.0, 0.5]) && top.contains(&[0.0, 0.0]),
            "{top:?}"
        );
        assert!(generate_tangents(&mesh).iter().all(|t| t[3] == 1.0));
    }

    #[test]
    fn plane_faces_up_with_u_along_x_and_v_along_z() {
        let mesh = plane(4.0, 2.0);
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.bounds(), Some(([-2.0, 0.0, -1.0], [2.0, 0.0, 1.0])));
        assert_outward_ccw(&mesh);
        assert_eq!(mesh.positions[0], [-2.0, 0.0, -1.0]);
        assert_eq!(mesh.uvs[0], [0.0, 0.0]);
        for tangent in generate_tangents(&mesh) {
            assert_eq!(tangent, [1.0, 0.0, 0.0, 1.0]);
        }
    }

    #[test]
    fn sphere_is_outward_without_degenerate_triangles() {
        let mesh = uv_sphere(0.5, 16, 8);
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.vertex_count(), 17 * 9);
        assert_eq!(mesh.triangle_count(), 16 * 2 * (8 - 1));
        assert_outward_ccw(&mesh);
        for (position, normal) in mesh.positions.iter().zip(&mesh.normals) {
            let p = Vec3::from(*position);
            assert!((p.length() - 0.5).abs() < 1e-5);
            assert!(p.normalize().abs_diff_eq(Vec3::from(*normal), 1e-5));
        }
        // At the front (+Z) U grows to the right (+X) and the north pole is at v = 0.
        let tangents = generate_tangents(&mesh);
        let front = mesh
            .normals
            .iter()
            .position(|n| Vec3::from(*n).abs_diff_eq(Vec3::Z, 1e-5))
            .expect("a vertex at the front");
        assert!(Vec3::from_slice(&tangents[front][..3]).abs_diff_eq(Vec3::X, 1e-2));
        assert_eq!(tangents[front][3], 1.0);
        assert_eq!(mesh.uvs[0][1], 0.0);
        assert_eq!(mesh.positions[0][1], 0.5);
    }

    #[test]
    fn capsule_is_a_closed_outward_pill() {
        let (radius, height) = (0.3, 1.2);
        let mesh = capsule(radius, height, 16, 6);
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.vertex_count(), 17 * 14);
        assert_eq!(mesh.triangle_count(), 16 * 2 * 13 - 2 * 16);
        assert_outward_ccw(&mesh);
        let (min, max) = mesh.bounds().expect("bounds");
        assert!((max[1] - 0.9).abs() < 1e-5 && (min[1] + 0.9).abs() < 1e-5);
        assert!((max[0] - radius).abs() < 1e-5 && (min[2] + radius).abs() < 1e-5);
        for (position, normal) in mesh.positions.iter().zip(&mesh.normals) {
            let p = Vec3::from(*position);
            // Every vertex lies at `radius` from the capsule's axis segment.
            let axis = Vec3::new(0.0, p.y.clamp(-height / 2.0, height / 2.0), 0.0);
            assert!(((p - axis).length() - radius).abs() < 1e-5, "{p}");
            assert!(
                (p - axis)
                    .normalize()
                    .abs_diff_eq(Vec3::from(*normal), 1e-5)
            );
        }
        assert_eq!(mesh.uvs[0][1], 0.0);
        assert!((mesh.uvs.last().expect("uvs")[1] - 1.0).abs() < 1e-6);
        // On the side U grows to the right (+X at the front) and the frame is not mirrored.
        let tangents = generate_tangents(&mesh);
        let front = mesh
            .normals
            .iter()
            .position(|n| Vec3::from(*n).abs_diff_eq(Vec3::Z, 1e-5))
            .expect("a vertex at the front");
        assert!(Vec3::from_slice(&tangents[front][..3]).abs_diff_eq(Vec3::X, 1e-2));
        assert_eq!(tangents[front][3], 1.0);
    }

    #[test]
    fn cylinder_has_a_smooth_side_and_flat_caps() {
        let mesh = cylinder(0.5, 2.0, 12);
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.vertex_count(), 2 * 13 + 2 * 13);
        assert_eq!(mesh.triangle_count(), 12 * 2 + 2 * 12);
        assert_outward_ccw(&mesh);
        assert_eq!(mesh.bounds(), Some(([-0.5, -1.0, -0.5], [0.5, 1.0, 0.5])));
        let caps = mesh.normals.iter().filter(|n| n[1].abs() == 1.0).count();
        assert_eq!(caps, 26, "13 vertices per cap face +Y or -Y");
    }

    #[test]
    fn meshes_have_the_same_bits_on_every_platform() {
        // `libm` trigonometry: the same hashes on Windows and Linux (ADR-0190, ADR-0192).
        let bits = |mesh: &MeshData| {
            let mut bytes = Vec::new();
            for value in mesh.positions.iter().chain(&mesh.normals).flatten() {
                bytes.extend(value.to_le_bytes());
            }
            Hash64::of(&bytes).to_string()
        };
        assert_eq!(
            [
                bits(&uv_sphere(0.5, 24, 12)),
                bits(&capsule(0.32, 1.16, 32, 12)),
                bits(&cylinder(0.35, 1.0, 32)),
            ],
            ["0da589a306b987b6", "229afab924c2ee63", "7f09eafa6d63cce3"]
        );
    }

    #[test]
    fn checker_has_a_full_valid_mip_chain() {
        let texture = checker_texture(64, 8, [200, 200, 200], [60, 60, 60]);
        assert_eq!(texture.validate(), Ok(()));
        assert_eq!(texture.format, TextureFormat::Rgba8UnormSrgb);
        assert_eq!(texture.mips.len(), 7);
        assert_eq!(&texture.mips[0][..4], &[200, 200, 200, 255]);
        assert_eq!(&texture.mips[0][8 * 4..8 * 4 + 4], &[60, 60, 60, 255]);
        // The 1x1 level is the linear average of the two colors, re-encoded as sRGB.
        let average = encode((decode(200, true) + decode(60, true)) / 2.0, true);
        let last = texture.mips.last().expect("mips");
        assert!(last[0].abs_diff(average) <= 1, "{} vs {average}", last[0]);
        assert_eq!(last[3], 255);
    }

    #[test]
    fn tile_normal_map_tilts_at_the_edges() {
        let texture = tile_normal_map(32, 2, 0.1);
        assert_eq!(texture.validate(), Ok(()));
        assert_eq!(texture.format, TextureFormat::Rgba8Unorm);
        let pixel = |x: usize, y: usize| {
            let i = (y * 32 + x) * 4;
            [
                texture.mips[0][i],
                texture.mips[0][i + 1],
                texture.mips[0][i + 2],
            ]
        };
        let flat = pixel(8, 8);
        assert_eq!(flat, [128, 128, 255]);
        assert!(pixel(0, 8)[0] < 128, "left edge tilts to -X");
        assert!(pixel(8, 0)[1] > 128, "top edge tilts up (+Y)");
        assert!(pixel(15, 8)[0] > 128, "right edge tilts to +X");
    }

    #[test]
    fn srgb_round_trip() {
        for value in [0u8, 1, 10, 128, 200, 255] {
            assert_eq!(encode(decode(value, true), true), value);
            assert_eq!(encode(decode(value, false), false), value);
        }
    }

    #[test]
    fn equirect_images_follow_the_mapping_of_adr_0102() {
        let image = equirect(8, |d| [d.x, d.y, d.z]);
        assert_eq!((image.width, image.height), (8, 4));
        assert_eq!(image.format, TextureFormat::Rgba32Float);
        assert_eq!(image.validate(), Ok(()));
        let texel = |x: usize, y: usize| {
            let start = (y * 8 + x) * 16;
            let channel = |c: usize| {
                let bytes = &image.mips[0][start + c * 4..start + c * 4 + 4];
                f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
            };
            Vec3::new(channel(0), channel(1), channel(2))
        };
        // Just right of the center looks almost along -Z, a quarter turn further along +X.
        let center = texel(4, 2);
        assert!(center.z < -0.8 && center.x > 0.0, "{center}");
        let right = texel(6, 1);
        assert!(right.x > 0.6 && right.y > 0.0, "{right}");
        assert!(texel(0, 0).y > 0.9, "the top row is the zenith");
    }
}
