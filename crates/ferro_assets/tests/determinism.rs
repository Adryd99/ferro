//! Determinism (design §7: same source and settings → same bytes): generated normals and
//! tangents, mip chains, float conversion, GLB, KTX2 and manifest bytes are hashed and compared
//! with constants recorded on Windows. The inputs are built with `libm`, so the same constants
//! must hold on Linux: a mismatch there means a platform-dependent result.

mod common;

use common::{pattern, sphere};
use ferro_assets::{
    AssetMeta, ColorSpace, ContentHash, HdrFormat, ImportProfile, ImportSettings, License,
    LinearImage, MeshData, Mips, Model, Node, OutputFile, Primitive, TextureData, write_glb,
    write_ktx2,
};
use ferro_core::AssetPath;

fn mesh_bytes(mesh: &MeshData) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(
        mesh.positions
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes()),
    );
    bytes.extend(mesh.normals.iter().flatten().flat_map(|v| v.to_le_bytes()));
    bytes.extend(mesh.uvs.iter().flatten().flat_map(|v| v.to_le_bytes()));
    bytes.extend(mesh.tangents.iter().flatten().flat_map(|v| v.to_le_bytes()));
    bytes.extend(mesh.indices.iter().flat_map(|i| i.to_le_bytes()));
    bytes
}

fn texture_bytes(texture: &TextureData) -> Vec<u8> {
    texture.mips.concat()
}

fn generated_sphere() -> MeshData {
    let mut mesh = sphere(32, 48);
    mesh.normals.clear();
    mesh.generate_smooth_normals().expect("normals");
    mesh.generate_tangents().expect("tangents");
    mesh
}

fn hdr_gradient() -> LinearImage {
    let (width, height) = (37u32, 19u32);
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = ((i % width) as f32, (i / width) as f32);
            [x * 0.37, y * 1.9, (x * y) * 0.01, 1.0]
        })
        .collect();
    LinearImage::new(width, height, pixels).expect("valid")
}

/// Every artifact, by name, with its hash.
fn artifacts() -> Vec<(&'static str, ContentHash)> {
    let sphere = generated_sphere();
    let albedo = pattern(256, 128);
    let srgb = albedo.to_texture(ColorSpace::Srgb, Mips::Full);
    let linear = albedo.to_texture(ColorSpace::Linear, Mips::Full);
    let half = hdr_gradient().to_texture(HdrFormat::Rgba16Float, Mips::Full);
    let model = Model {
        meshes: vec![ferro_assets::Mesh {
            name: Some("sphere".to_owned()),
            primitives: vec![Primitive {
                data: sphere.clone(),
                material: None,
            }],
        }],
        images: vec![ferro_assets::ModelImage {
            name: None,
            image: albedo.clone(),
        }],
        nodes: vec![Node {
            mesh: Some(0),
            ..Node::default()
        }],
        scene: vec![0],
        ..Model::default()
    };
    let glb = write_glb(&model).expect("glb");
    let ktx2 = write_ktx2(&srgb).expect("ktx2");
    let meta = AssetMeta {
        source: AssetPath::parse("raw/sphere.glb").expect("valid"),
        source_hash: ContentHash::of(&glb),
        settings: ImportSettings {
            profile: Some(ImportProfile::Prop),
            height: Some(1.25),
            stylize: true,
        },
        inputs: Vec::new(),
        license: License {
            name: "CC0-1.0".to_owned(),
            author: "Ferro".to_owned(),
            source: "generated".to_owned(),
            url: Some("https://example.com/sphere".to_owned()),
        },
        tools: Vec::new(),
        outputs: vec![OutputFile {
            path: AssetPath::parse("processed/sphere.ktx2").expect("valid"),
            hash: ContentHash::of(&ktx2),
        }],
    };
    let manifest = meta.to_ron().expect("ron");
    vec![
        (
            "sphere normals and tangents",
            ContentHash::of(&mesh_bytes(&sphere)),
        ),
        ("sRGB mip chain", ContentHash::of(&texture_bytes(&srgb))),
        ("linear mip chain", ContentHash::of(&texture_bytes(&linear))),
        (
            "Rgba16Float mip chain",
            ContentHash::of(&texture_bytes(&half)),
        ),
        ("GLB file", ContentHash::of(&glb)),
        ("KTX2 file", ContentHash::of(&ktx2)),
        ("manifest", ContentHash::of(manifest.as_bytes())),
    ]
}

/// Hashes recorded on Windows (MSVC); Linux (glibc) must produce the same.
const EXPECTED: [(&str, &str); 7] = [
    ("sphere normals and tangents", "xxh3:87a482743ce9c385"),
    ("sRGB mip chain", "xxh3:b6a0ad13f5fbe214"),
    ("linear mip chain", "xxh3:b73931e78413a970"),
    ("Rgba16Float mip chain", "xxh3:45f448e3c3025a6f"),
    ("GLB file", "xxh3:a98ead7318d7714c"),
    ("KTX2 file", "xxh3:fdd1e4cb2ba007c7"),
    ("manifest", "xxh3:329033017f7c3adc"),
];

#[test]
fn outputs_are_identical_across_runs_and_platforms() {
    let first = artifacts();
    assert_eq!(first, artifacts(), "two runs in one process differ");
    let actual: Vec<(&str, String)> = first
        .iter()
        .map(|(name, hash)| (*name, hash.to_string()))
        .collect();
    let expected: Vec<(&str, String)> = EXPECTED
        .iter()
        .map(|(name, hash)| (*name, (*hash).to_owned()))
        .collect();
    assert_eq!(
        actual, expected,
        "platform-dependent output; if the change is intended, update EXPECTED"
    );
}

#[test]
fn generated_sphere_is_sound() {
    let mesh = generated_sphere();
    assert_eq!(mesh.validate(), Ok(()));
    assert_eq!(mesh.triangle_count(), 32 * 48 * 2);
    // The seam keeps its UVs apart: MikkTSpace splits nothing it does not need to.
    assert!(mesh.vertex_count() >= 33 * 49, "{}", mesh.vertex_count());
}
