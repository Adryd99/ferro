//! Test input generators: every glTF, PNG and texture is built in code (no binary assets).

#![allow(dead_code)] // Each test binary uses a different subset.

use std::borrow::Cow;

use ferro_assets::{
    AlphaMode, IgnoredFeatures, Material, Mesh, MeshData, Model, ModelImage, Node, Primitive,
    Rgba8Image, TextureRef,
};
use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use image::ImageEncoder as _;
use image::codecs::png::PngEncoder;
use serde_json::Value;

/// A unit quad in the XY plane facing +Z, UV origin top-left, without tangents.
pub fn quad(offset: f32) -> MeshData {
    MeshData {
        positions: vec![
            [offset, 1.0, 0.0],
            [offset, 0.0, 0.0],
            [offset + 1.0, 0.0, 0.0],
            [offset + 1.0, 1.0, 0.0],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        uvs: vec![[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
        tangents: Vec::new(),
        indices: vec![0, 1, 2, 0, 2, 3],
    }
}

/// A unit UV sphere with exact poles and seam, built with `libm` (bit-identical everywhere).
pub fn sphere(rings: u32, segments: u32) -> MeshData {
    let mut mesh = MeshData::default();
    for ring in 0..=rings {
        let v = ring as f32 / rings as f32;
        let theta = v * std::f32::consts::PI;
        let (sin_t, cos_t) = match ring {
            0 => (0.0, 1.0),
            r if r == rings => (0.0, -1.0),
            _ => (libm::sinf(theta), libm::cosf(theta)),
        };
        let ring_start = mesh.positions.len();
        for segment in 0..=segments {
            let u = segment as f32 / segments as f32;
            let p = if segment == segments {
                mesh.positions[ring_start]
            } else {
                let phi = u * std::f32::consts::TAU;
                [sin_t * libm::cosf(phi), cos_t, -sin_t * libm::sinf(phi)]
            };
            mesh.positions.push(p);
            mesh.normals.push(p);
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
    mesh
}

/// A procedural RGBA8 pattern (checker plus gradients).
pub fn pattern(width: u32, height: u32) -> Rgba8Image {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let checker = if (x / 4 + y / 4) % 2 == 0 { 220 } else { 40 };
            pixels.extend([
                checker,
                (x * 255 / width.max(1)) as u8,
                (y * 255 / height.max(1)) as u8,
                255,
            ]);
        }
    }
    Rgba8Image::new(width, height, pixels).expect("valid pattern")
}

/// PNG bytes of an RGBA8 image.
pub fn png(image: &Rgba8Image) -> Vec<u8> {
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            image.pixels(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("encode png");
    out
}

/// A model that exercises every field the writer and loader handle.
pub fn sample_model() -> Model {
    let mut body = quad(0.0);
    body.generate_tangents().expect("tangents");
    let mut visor = quad(2.0);
    visor.generate_tangents().expect("tangents");
    let mut trim = quad(4.0);
    trim.generate_tangents().expect("tangents");
    Model {
        meshes: vec![
            Mesh {
                name: Some("Body".to_owned()),
                primitives: vec![
                    Primitive {
                        data: body,
                        material: Some(0),
                    },
                    Primitive {
                        data: trim,
                        material: Some(1),
                    },
                ],
            },
            Mesh {
                name: Some("Visor".to_owned()),
                primitives: vec![Primitive {
                    data: visor,
                    material: None,
                }],
            },
        ],
        materials: vec![
            Material {
                name: Some("Paint".to_owned()),
                base_color_factor: [0.8, 0.2, 0.1, 1.0],
                base_color_texture: Some(TextureRef {
                    image: 0,
                    tex_coord: 0,
                }),
                metallic_factor: 0.0,
                roughness_factor: 0.7,
                metallic_roughness_texture: Some(TextureRef {
                    image: 1,
                    tex_coord: 0,
                }),
                normal_texture: Some(TextureRef {
                    image: 1,
                    tex_coord: 0,
                }),
                normal_scale: 0.5,
                occlusion_texture: Some(TextureRef {
                    image: 1,
                    tex_coord: 0,
                }),
                occlusion_strength: 0.25,
                emissive_factor: [1.0, 0.5, 0.0],
                emissive_texture: Some(TextureRef {
                    image: 0,
                    tex_coord: 0,
                }),
                emissive_strength: 2.0,
                alpha_mode: AlphaMode::Mask,
                alpha_cutoff: 0.3,
                double_sided: false,
                unlit: false,
            },
            Material {
                name: None,
                alpha_mode: AlphaMode::Blend,
                double_sided: true,
                unlit: true,
                ..Material::default()
            },
        ],
        images: vec![
            ModelImage {
                name: Some("albedo".to_owned()),
                image: pattern(8, 4),
            },
            ModelImage {
                name: None,
                image: Rgba8Image::filled(2, 2, [128, 128, 255, 255]).expect("valid"),
            },
        ],
        nodes: vec![
            Node {
                name: Some("root".to_owned()),
                mesh: None,
                children: vec![1, 2],
                transform: Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
            },
            Node {
                name: Some("body".to_owned()),
                mesh: Some(0),
                children: Vec::new(),
                transform: Transform::from_rotation(Quat::from_rotation_y(0.5)),
            },
            Node {
                name: None,
                mesh: Some(1),
                children: Vec::new(),
                transform: Transform::IDENTITY.with_scale(Vec3::splat(2.0)),
            },
        ],
        scene: vec![0],
        ignored: IgnoredFeatures::default(),
    }
}

/// The JSON and binary chunk of a GLB file.
pub fn split_glb(glb: &[u8]) -> (Value, Vec<u8>) {
    let glb = gltf::Glb::from_slice(glb).expect("valid glb");
    let json = serde_json::from_slice(&glb.json).expect("valid json");
    (json, glb.bin.map(Cow::into_owned).unwrap_or_default())
}

/// A GLB file from its JSON and binary chunk.
pub fn join_glb(json: &Value, bin: &[u8]) -> Vec<u8> {
    gltf::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0, // Recomputed by the writer.
        },
        json: Cow::Owned(serde_json::to_vec(json).expect("json")),
        bin: (!bin.is_empty()).then(|| Cow::Owned(bin.to_vec())),
    }
    .to_vec()
    .expect("glb")
}

/// `glb` with its JSON edited by `edit`.
pub fn edit_glb(glb: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let (mut json, bin) = split_glb(glb);
    edit(&mut json);
    join_glb(&json, &bin)
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A loader callback for documents that must not reference external files.
pub fn no_external(uri: &str) -> Result<Vec<u8>, String> {
    Err(format!("unexpected external reference `{uri}`"))
}

/// A bumpy unit sphere (`rings` × `segments`) with smooth normals and MikkTSpace tangents. The
/// bumps vanish at the poles, so the surface stays well formed there. Built with `libm`.
pub fn bumpy_sphere(rings: u32, segments: u32) -> MeshData {
    let mut mesh = sphere(rings, segments);
    for (position, uv) in mesh.positions.iter_mut().zip(&mesh.uvs) {
        let theta = uv[1] * std::f32::consts::PI;
        let phi = uv[0] * std::f32::consts::TAU;
        let sin_t = libm::sinf(theta);
        let bump = 1.0 + 0.03 * sin_t * sin_t * libm::sinf(8.0 * phi) * libm::sinf(6.0 * theta);
        *position = position.map(|v| v * bump);
    }
    mesh.normals.clear();
    mesh.generate_smooth_normals().expect("normals");
    mesh.generate_tangents().expect("tangents");
    mesh
}

/// A one-material model of `data` with base color, metallic-roughness, normal and occlusion
/// textures of `size` × `size` (images 0 to 3), as a node scaled by `scale`.
pub fn textured_model(data: MeshData, size: u32, scale: f32) -> Model {
    let flat = |rgba: [u8; 4]| Rgba8Image::filled(size, size, rgba).expect("valid");
    Model {
        meshes: vec![Mesh {
            name: Some("ball".to_owned()),
            primitives: vec![Primitive {
                data,
                material: Some(0),
            }],
        }],
        materials: vec![Material {
            name: Some("Painted".to_owned()),
            base_color_texture: Some(TextureRef {
                image: 0,
                tex_coord: 0,
            }),
            metallic_factor: 0.0,
            roughness_factor: 0.8,
            metallic_roughness_texture: Some(TextureRef {
                image: 1,
                tex_coord: 0,
            }),
            normal_texture: Some(TextureRef {
                image: 2,
                tex_coord: 0,
            }),
            occlusion_texture: Some(TextureRef {
                image: 3,
                tex_coord: 0,
            }),
            ..Material::default()
        }],
        images: vec![
            ModelImage {
                name: Some("albedo".to_owned()),
                image: pattern(size, size),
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
            name: Some("ball".to_owned()),
            mesh: Some(0),
            children: Vec::new(),
            transform: Transform::IDENTITY.with_scale(Vec3::splat(scale)),
        }],
        scene: vec![0],
        ignored: IgnoredFeatures::default(),
    }
}

/// `glb` with a one-joint skin on node 0 and a two-key translation animation, both of which the
/// loader skips (ADR-0030): a stand-in for a rigged character.
pub fn with_rig(glb: &[u8]) -> Vec<u8> {
    let (mut json, mut bin) = split_glb(glb);
    bin.resize(bin.len().next_multiple_of(4), 0);
    let times = bin.len();
    for t in [0.0f32, 1.0] {
        bin.extend(t.to_le_bytes());
    }
    let moves = bin.len();
    for v in [0.0f32, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend(v.to_le_bytes());
    }
    let views = json["bufferViews"].as_array_mut().expect("buffer views");
    views.push(serde_json::json!({"buffer": 0, "byteOffset": times, "byteLength": 8}));
    views.push(serde_json::json!({"buffer": 0, "byteOffset": moves, "byteLength": 24}));
    let view = views.len() - 2;
    let accessors = json["accessors"].as_array_mut().expect("accessors");
    accessors.push(serde_json::json!({
        "bufferView": view, "componentType": 5126, "count": 2, "type": "SCALAR",
        "min": [0.0], "max": [1.0]
    }));
    accessors.push(serde_json::json!({
        "bufferView": view + 1, "componentType": 5126, "count": 2, "type": "VEC3"
    }));
    let accessor = accessors.len() - 2;
    json["buffers"][0]["byteLength"] = serde_json::json!(bin.len());
    json["skins"] = serde_json::json!([{"joints": [0]}]);
    json["nodes"][0]["skin"] = serde_json::json!(0);
    json["animations"] = serde_json::json!([{
        "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
        "samplers": [{"input": accessor, "output": accessor + 1}]
    }]);
    join_glb(&json, &bin)
}

/// A model of three spheres of radius 0.5 side by side: material 0, material 1 and no
/// material. Material 0 has a base color and a normal map, material 1 a base color if
/// `second_textured` (else no texture at all); `uvs` false clears material 1's UVs.
pub fn three_spheres(second_textured: bool, uvs: bool) -> Model {
    let place = |x: f32| {
        let mut data = sphere(12, 24);
        for p in &mut data.positions {
            *p = [p[0] * 0.5 + x, p[1] * 0.5 + 0.5, p[2] * 0.5];
        }
        data
    };
    let mut right = place(1.2);
    if !uvs {
        right.uvs.fill([0.0, 0.0]);
    }
    let tangents = |mut data: MeshData| {
        data.generate_tangents().expect("tangents");
        data
    };
    let texture = |image| {
        Some(TextureRef {
            image,
            tex_coord: 0,
        })
    };
    Model {
        meshes: vec![Mesh {
            name: Some("spheres".to_owned()),
            primitives: vec![
                Primitive {
                    data: tangents(place(0.0)),
                    material: Some(0),
                },
                Primitive {
                    data: tangents(right),
                    material: Some(1),
                },
                Primitive {
                    data: tangents(place(-1.2)),
                    material: None,
                },
            ],
        }],
        materials: vec![
            Material {
                name: Some("Left".to_owned()),
                base_color_texture: texture(0),
                normal_texture: texture(1),
                ..Material::default()
            },
            Material {
                name: Some("Right".to_owned()),
                base_color_texture: if second_textured { texture(2) } else { None },
                ..Material::default()
            },
        ],
        images: vec![
            ModelImage {
                name: None,
                image: pattern(32, 32),
            },
            ModelImage {
                name: None,
                image: Rgba8Image::filled(32, 32, [128, 128, 255, 255]).expect("valid"),
            },
            ModelImage {
                name: None,
                image: pattern(16, 16),
            },
        ],
        nodes: vec![Node {
            name: Some("spheres".to_owned()),
            mesh: Some(0),
            children: Vec::new(),
            transform: Transform::IDENTITY,
        }],
        scene: vec![0],
        ignored: IgnoredFeatures::default(),
    }
}

/// The license used by generated test assets.
pub fn test_license() -> ferro_assets::License {
    ferro_assets::License {
        name: "CC0-1.0".to_owned(),
        author: "Ferro tests".to_owned(),
        source: "generated".to_owned(),
        url: None,
    }
}
