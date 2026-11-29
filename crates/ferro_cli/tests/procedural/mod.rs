//! Procedural raw assets for the import tests (ADR-0030: no binaries in the repository): a
//! textured bumpy sphere as a GLB, the raw barrel of the M7 definition of done, the PNG maps of
//! a tileable material and a small HDRI.

#![allow(dead_code)] // Each test crate uses a part of the generators.

pub mod barrel;

use std::path::Path;

use ferro_assets::{
    IgnoredFeatures, Material, Mesh, MeshData, Model, ModelImage, Node, Primitive, Rgba8Image,
    TextureRef, write_glb,
};
use ferro_core::Transform;
use ferro_core::math::Vec3;
use image::ImageEncoder as _;

/// A UV sphere of radius 1 (`rings` x `segments`) with bumps that vanish at the poles, smooth
/// normals and MikkTSpace tangents. It uses the standard library's `sin`/`cos`: the same bytes
/// on one machine, which is all these tests compare (the pipeline's own determinism tests across
/// platforms build their inputs with `libm`).
pub fn bumpy_sphere(rings: u32, segments: u32) -> MeshData {
    let mut mesh = MeshData::default();
    for ring in 0..=rings {
        let v = ring as f32 / rings as f32;
        let theta = v * std::f32::consts::PI;
        let (sin_t, cos_t) = match ring {
            0 => (0.0, 1.0),
            r if r == rings => (0.0, -1.0),
            _ => (theta.sin(), theta.cos()),
        };
        let start = mesh.positions.len();
        for segment in 0..=segments {
            let u = segment as f32 / segments as f32;
            let p = if segment == segments {
                mesh.positions[start]
            } else {
                let phi = u * std::f32::consts::TAU;
                let bump = 1.0 + 0.03 * sin_t * sin_t * (8.0 * phi).sin() * (6.0 * theta).sin();
                [
                    sin_t * phi.cos() * bump,
                    cos_t * bump,
                    -sin_t * phi.sin() * bump,
                ]
            };
            mesh.positions.push(p);
            mesh.uvs.push([u, v]);
        }
    }
    let stride = segments + 1;
    for ring in 0..rings {
        for segment in 0..segments {
            let a = ring * stride + segment;
            let b = a + stride;
            mesh.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    mesh.generate_smooth_normals().expect("normals");
    mesh.generate_tangents().expect("tangents");
    mesh
}

/// A checker with gradients, `size` x `size`.
pub fn pattern(size: u32) -> Rgba8Image {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let checker = if (x / 4 + y / 4) % 2 == 0 { 210 } else { 60 };
            pixels.extend([checker, (x * 255 / size) as u8, (y * 255 / size) as u8, 255]);
        }
    }
    Rgba8Image::new(size, size, pixels).expect("valid pattern")
}

/// A one-material model of a bumpy sphere 1 m across (a node scaled by 0.5) with base color,
/// metallic-roughness, normal and occlusion textures of `texture` x `texture` pixels: a raw prop
/// as a GLB.
pub fn prop_glb(rings: u32, segments: u32, texture: u32) -> Vec<u8> {
    let flat = |rgba: [u8; 4]| Rgba8Image::filled(texture, texture, rgba).expect("valid");
    let image = |index| {
        Some(TextureRef {
            image: index,
            tex_coord: 0,
        })
    };
    let model = Model {
        meshes: vec![Mesh {
            name: Some("crate".to_owned()),
            primitives: vec![Primitive {
                data: bumpy_sphere(rings, segments),
                material: Some(0),
            }],
        }],
        materials: vec![Material {
            name: Some("Painted".to_owned()),
            base_color_texture: image(0),
            metallic_factor: 0.0,
            roughness_factor: 0.8,
            metallic_roughness_texture: image(1),
            normal_texture: image(2),
            occlusion_texture: image(3),
            ..Material::default()
        }],
        images: vec![
            ModelImage {
                name: Some("albedo".to_owned()),
                image: pattern(texture),
            },
            ModelImage {
                name: Some("mr".to_owned()),
                image: flat([0, 200, 30, 255]),
            },
            ModelImage {
                name: Some("normal".to_owned()),
                image: flat([128, 128, 255, 255]),
            },
            ModelImage {
                name: Some("ao".to_owned()),
                image: flat([230, 230, 230, 255]),
            },
        ],
        nodes: vec![Node {
            name: Some("crate".to_owned()),
            mesh: Some(0),
            children: Vec::new(),
            transform: Transform::IDENTITY.with_scale(Vec3::splat(0.5)),
        }],
        scene: vec![0],
        ignored: IgnoredFeatures::default(),
    };
    write_glb(&model).expect("glb")
}

/// A flat poster 1 m wide and 1.5 m tall (two triangles in the XY plane, facing +Z) with a
/// 16 px print: a raw model that a convex hull cannot hold.
pub fn poster_glb() -> Vec<u8> {
    let mut data = MeshData {
        positions: vec![
            [-0.5, 0.0, 0.0],
            [0.5, 0.0, 0.0],
            [0.5, 1.5, 0.0],
            [-0.5, 1.5, 0.0],
        ],
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..MeshData::default()
    };
    data.generate_smooth_normals().expect("normals");
    data.generate_tangents().expect("tangents");
    let model = Model {
        meshes: vec![Mesh {
            name: Some("poster".to_owned()),
            primitives: vec![Primitive {
                data,
                material: Some(0),
            }],
        }],
        materials: vec![Material {
            name: Some("Print".to_owned()),
            base_color_texture: Some(TextureRef {
                image: 0,
                tex_coord: 0,
            }),
            ..Material::default()
        }],
        images: vec![ModelImage {
            name: Some("print".to_owned()),
            image: pattern(16),
        }],
        nodes: vec![Node {
            name: Some("poster".to_owned()),
            mesh: Some(0),
            children: Vec::new(),
            transform: Transform::IDENTITY,
        }],
        scene: vec![0],
        ignored: IgnoredFeatures::default(),
    };
    write_glb(&model).expect("glb")
}

/// The model of `glb` as a `.gltf` whose buffer is the external file `bin`: the glTF JSON (the
/// GLB's, with the buffer's `uri`) and the bytes of `bin` (the GLB's binary chunk, images
/// included).
pub fn gltf_with_buffer(glb: &[u8], bin: &str) -> (Vec<u8>, Vec<u8>) {
    let word = |at: usize| {
        let bytes: [u8; 4] = glb[at..at + 4].try_into().expect("4 bytes");
        u32::from_le_bytes(bytes) as usize
    };
    assert_eq!(&glb[..4], b"glTF", "a GLB");
    // Header (12 bytes), then the JSON chunk and the BIN chunk: length, type, data.
    let json_length = word(12);
    assert_eq!(&glb[16..20], b"JSON");
    let json = &glb[20..20 + json_length];
    let chunk = 20 + json_length;
    assert_eq!(&glb[chunk + 4..chunk + 8], b"BIN\0");
    let mut data = glb[chunk + 8..chunk + 8 + word(chunk)].to_vec();
    let mut document: serde_json::Value = serde_json::from_slice(json).expect("glTF JSON");
    let buffer = &mut document["buffers"][0];
    let length = buffer["byteLength"].as_u64().expect("byteLength");
    data.truncate(usize::try_from(length).expect("a small buffer"));
    buffer["uri"] = serde_json::Value::from(bin);
    let text = serde_json::to_vec_pretty(&document).expect("JSON");
    (text, data)
}

/// PNG bytes of `image`.
pub fn png(image: &Rgba8Image) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            image.pixels(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("encode png");
    out
}

/// The maps of a tileable material set named `rock` (ambientCG names) in `dir`: color, OpenGL
/// normal and roughness, `size` x `size`.
pub fn material_set(dir: &Path, size: u32) {
    std::fs::create_dir_all(dir).expect("folder");
    let flat = |rgba: [u8; 4]| Rgba8Image::filled(size, size, rgba).expect("valid");
    std::fs::write(dir.join("rock_Color.png"), png(&pattern(size))).expect("write");
    std::fs::write(
        dir.join("rock_NormalGL.png"),
        png(&flat([128, 128, 255, 255])),
    )
    .expect("write");
    std::fs::write(
        dir.join("rock_Roughness.png"),
        png(&flat([180, 180, 180, 255])),
    )
    .expect("write");
}

/// A Radiance HDR panorama of `width` x `width / 2` with a bright sun pixel.
pub fn hdri(width: u32) -> Vec<u8> {
    let height = width / 2;
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let sky = 0.2 + 0.8 * (1.0 - y as f32 / height as f32);
            let sun = if x == width / 3 && y == height / 4 {
                400.0
            } else {
                0.0
            };
            pixels.push(image::Rgb([sky * 0.5 + sun, sky * 0.7 + sun, sky + sun]));
        }
    }
    let mut out = Vec::new();
    image::codecs::hdr::HdrEncoder::new(&mut out)
        .encode(&pixels, width as usize, height as usize)
        .expect("encode hdr");
    out
}
