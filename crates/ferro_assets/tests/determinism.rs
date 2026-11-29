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
        textures: Vec::new(),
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

mod pipeline_steps {
    //! The Rust steps of the import pipeline (ADR-0032): normalization, builtin cleanup, LODs,
    //! collision, delighting, stylization, BC7/BC5 and a whole builtin import.

    use ferro_assets::pipeline::cleanup::reduce;
    use ferro_assets::pipeline::collision::generate;
    use ferro_assets::pipeline::delight::delight;
    use ferro_assets::pipeline::filter::{Edge, to_oklab, uv_coverage};
    use ferro_assets::pipeline::lod::build_lods;
    use ferro_assets::pipeline::maps::{color_levels, normal_levels};
    use ferro_assets::pipeline::normalize::normalize;
    use ferro_assets::pipeline::stylize::{stylize_albedo, stylize_normals};
    use ferro_assets::pipeline::{
        BcFormat, CollisionKind, DecompositionSettings, DelightSettings, ImportConfig,
        ImportOptions, MeshTools, ModelImport, StylizeSettings, compress_levels, import_model,
    };
    use ferro_assets::{
        ColorSpace, ContentHash, ContentRoot, ImportProfile, ImportSettings, LinearImage, Mesh,
        write_content, write_glb,
    };
    use ferro_core::AssetPath;

    use super::common::{bumpy_sphere, pattern, test_license, textured_model};
    use super::mesh_bytes;

    fn mesh_hash(mesh: &Mesh) -> ContentHash {
        let mut bytes = Vec::new();
        for primitive in &mesh.primitives {
            bytes.extend(
                primitive
                    .material
                    .map_or(u64::MAX, |m| m as u64)
                    .to_le_bytes(),
            );
            bytes.extend(mesh_bytes(&primitive.data));
        }
        ContentHash::of(&bytes)
    }

    fn image_hash(image: &LinearImage) -> ContentHash {
        let bytes: Vec<u8> = image
            .pixels()
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        ContentHash::of(&bytes)
    }

    /// Every step's output, by name, with its hash.
    pub(super) fn artifacts() -> Vec<(&'static str, ContentHash)> {
        let model = textured_model(bumpy_sphere(24, 48), 64, 0.5);
        let normalized = normalize(&model, Some(1.3)).expect("normalize");
        let (reduced, _) = reduce(&normalized.mesh, 0.001, Some(600));
        let mut lods = vec![reduced];
        let coarser = build_lods(&lods[0], &[0.5, 0.25, 0.1]);
        lods.extend(coarser);
        let settings = DecompositionSettings {
            resolution: 32,
            ..DecompositionSettings::default()
        };
        let collision = |kind| {
            let asset = generate(kind, &lods, &settings)
                .expect("collision")
                .expect("file");
            ContentHash::of(asset.to_ron().expect("ron").as_bytes())
        };

        let albedo = pattern(64, 64).to_linear(ColorSpace::Srgb);
        let ao = LinearImage::new(
            64,
            64,
            (0..64 * 64)
                .map(|i| [0.4 + (i % 64) as f32 / 128.0; 4])
                .collect(),
        )
        .expect("ao");
        let coverage = uv_coverage(&[&lods[0].primitives[0].data], 64, 2);
        let palette = [to_oklab([0.5, 0.35, 0.2]), to_oklab([0.2, 0.3, 0.45])];
        let mut delit = albedo.clone();
        delight(
            &mut delit,
            Some(&ao),
            Some(&coverage),
            &DelightSettings::default(),
            &palette,
        );
        let mut styled = albedo.clone();
        stylize_albedo(
            &mut styled,
            None,
            &StylizeSettings::default(),
            &palette,
            Edge::Wrap,
        );
        let mut normals = LinearImage::new(
            64,
            64,
            (0..64 * 64)
                .map(|i| {
                    [
                        0.5 + (i % 7) as f32 * 0.05,
                        0.5 - (i % 5) as f32 * 0.04,
                        0.9,
                        1.0,
                    ]
                })
                .collect(),
        )
        .expect("normals");
        stylize_normals(&mut normals, &StylizeSettings::default());

        let bc7 = compress_levels(
            &color_levels(&delit, ColorSpace::Srgb),
            BcFormat::Bc7Srgb,
            3,
        );
        let mut translucent = styled.clone();
        for (i, pixel) in translucent.pixels_mut().iter_mut().enumerate() {
            pixel[3] = (i % 64) as f32 / 63.0;
        }
        let bc7_alpha = compress_levels(
            &color_levels(&translucent, ColorSpace::Srgb),
            BcFormat::Bc7Srgb,
            2,
        );
        let bc5 = compress_levels(&normal_levels(&normals), BcFormat::Bc5, 4);

        // A whole import with the builtin tools.
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path().join("content"));
        let source = AssetPath::parse("raw/props/ball.glb").expect("valid");
        write_content(&root, &source, &write_glb(&model).expect("glb")).expect("write");
        let config = ImportConfig::default();
        let tools = MeshTools::Builtin;
        let work = dir.path().join("work");
        let mut options = ImportOptions::new(&config, &tools, &work);
        options.threads = 3;
        let request = ModelImport {
            output: AssetPath::parse("processed/props/ball.glb").expect("valid"),
            source,
            settings: ImportSettings {
                profile: Some(ImportProfile::PropLarge),
                height: Some(1.3),
                stylize: true,
            },
            license: test_license(),
        };
        let report = import_model(&root, &request, &options).expect("import");
        let manifest = root.read(&report.manifest).expect("manifest");

        vec![
            ("normalized mesh", mesh_hash(&normalized.mesh)),
            ("builtin cleanup and decimation", mesh_hash(&lods[0])),
            ("lod 1", mesh_hash(&lods[1])),
            ("lod 3", mesh_hash(&lods[3])),
            ("convex hull", collision(CollisionKind::ConvexHull)),
            (
                "convex decomposition",
                collision(CollisionKind::ConvexDecomposition),
            ),
            ("trimesh", collision(CollisionKind::TriMesh)),
            ("delighted albedo", image_hash(&delit)),
            ("stylized albedo", image_hash(&styled)),
            ("stylized normals", image_hash(&normals)),
            ("BC7 opaque", ContentHash::of(&bc7.mips.concat())),
            ("BC7 alpha", ContentHash::of(&bc7_alpha.mips.concat())),
            ("BC5", ContentHash::of(&bc5.mips.concat())),
            ("builtin import manifest", ContentHash::of(&manifest)),
        ]
    }
}

/// Pipeline hashes recorded on Windows (MSVC); Linux (glibc, g++ for meshoptimizer) must
/// produce the same.
const EXPECTED_PIPELINE: [(&str, &str); 14] = [
    ("normalized mesh", "xxh3:c75db47a1278288b"),
    ("builtin cleanup and decimation", "xxh3:285ec5ffbed90ddc"),
    ("lod 1", "xxh3:91350f966901267b"),
    ("lod 3", "xxh3:2f07731ef18d99e7"),
    ("convex hull", "xxh3:c92984fc0c1cfdab"),
    ("convex decomposition", "xxh3:508222af37da1ebf"),
    ("trimesh", "xxh3:69c7162192b250f5"),
    ("delighted albedo", "xxh3:3e6f3fe636c7852d"),
    ("stylized albedo", "xxh3:4f7c10e93b9d2bbc"),
    ("stylized normals", "xxh3:24de085911bcc2e0"),
    ("BC7 opaque", "xxh3:74d91a32d2cafc53"),
    ("BC7 alpha", "xxh3:3221d00afee5f705"),
    ("BC5", "xxh3:6f11f665a0e1f2a1"),
    ("builtin import manifest", "xxh3:9afb564d80325f16"),
];

#[test]
fn pipeline_outputs_are_identical_across_runs_and_platforms() {
    let first = pipeline_steps::artifacts();
    assert_eq!(
        first,
        pipeline_steps::artifacts(),
        "two runs in one process differ"
    );
    let actual: Vec<(&str, String)> = first
        .iter()
        .map(|(name, hash)| (*name, hash.to_string()))
        .collect();
    let expected: Vec<(&str, String)> = EXPECTED_PIPELINE
        .iter()
        .map(|(name, hash)| (*name, (*hash).to_owned()))
        .collect();
    assert_eq!(
        actual, expected,
        "platform-dependent pipeline output; if the change is intended, update EXPECTED_PIPELINE"
    );
}
