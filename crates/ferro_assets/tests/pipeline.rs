//! The import pipeline end to end with the builtin tools (ADR-0032): no Blender needed, so
//! these run everywhere. Every input is generated here.

mod common;

use std::cell::RefCell;

use common::{bumpy_sphere, png, test_license, textured_model};
use ferro_assets::pipeline::{
    CollisionAsset, CollisionShape, HdriImport, ImportConfig, ImportError, ImportOptions,
    MaterialImport, MaterialMaps, MeshTools, ModelImport, PreviewRenderer, PreviewRequest,
    TextureRole, default_output, import_hdri, import_material, import_model, stage_source,
};
use ferro_assets::{
    AssetMeta, ContentRoot, ImportProfile, ImportSettings, Rgba8Image, TextureFormat, read_ktx2,
    write_glb,
};
use ferro_core::AssetPath;

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

/// A content folder with a 1 m textured bumpy sphere at `raw/props/ball.glb`.
fn content(rings: u32, segments: u32, texture: u32) -> (tempfile::TempDir, ContentRoot) {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path().join("content"));
    let model = textured_model(bumpy_sphere(rings, segments), texture, 0.5);
    root.write(
        &asset("raw/props/ball.glb"),
        &write_glb(&model).expect("glb"),
    )
    .expect("write source");
    (dir, root)
}

fn request(profile: ImportProfile) -> ModelImport {
    let source = asset("raw/props/ball.glb");
    ModelImport {
        output: default_output(&source, "glb").expect("output"),
        source,
        settings: ImportSettings {
            profile: Some(profile),
            height: None,
            stylize: false,
        },
        license: test_license(),
    }
}

fn run(
    root: &ContentRoot,
    request: &ModelImport,
    config: &ImportConfig,
    work: &std::path::Path,
) -> Result<ferro_assets::pipeline::ImportReport, ImportError> {
    let tools = MeshTools::Builtin;
    let mut options = ImportOptions::new(config, &tools, work);
    options.threads = 2;
    import_model(root, request, &options)
}

#[test]
fn a_prop_comes_out_within_budget_with_every_output() {
    let (dir, root) = content(24, 48, 64);
    let mut config = ImportConfig::default();
    config.profiles.prop.triangles = Some(ferro_assets::pipeline::TriangleBudget {
        min: 100,
        max: Some(800),
    });
    let report = run(
        &root,
        &request(ImportProfile::Prop),
        &config,
        &dir.path().join("work"),
    )
    .expect("import");

    // LODs: 50%, 25%, 10% of LOD0, which is within the budget.
    let triangles: Vec<usize> = report.lods.iter().map(|lod| lod.triangles).collect();
    assert_eq!(triangles.len(), 4);
    assert!(triangles[0] <= 800 && triangles[0] > 600, "{triangles:?}");
    for (lod, fraction) in triangles[1..3].iter().zip([0.5, 0.25]) {
        let target = (triangles[0] as f64 * fraction).round() as usize;
        assert!(
            *lod <= target + 2 && *lod * 10 >= target * 7,
            "{triangles:?}"
        );
    }
    // The UV seam and the poles stop the simplifier above 10% on a UV sphere.
    assert!(triangles.windows(2).all(|w| w[1] < w[0]), "{triangles:?}");
    assert!(report.within_budget(), "{:?}", report.checks);
    let cleanup = report.cleanup.expect("cleanup");
    assert_eq!(cleanup.islands, 1);
    assert_eq!(report.tools, [ferro_assets::pipeline::BUILTIN_TOOLS]);

    // Textures: one material with albedo, normal and ORM; 64 px sources stay 64 px.
    let roles: Vec<TextureRole> = report.textures.iter().map(|t| t.role).collect();
    assert_eq!(
        roles,
        [TextureRole::Albedo, TextureRole::Normal, TextureRole::Orm]
    );
    let expected = [
        (
            "processed/props/ball_albedo.ktx2",
            TextureFormat::Bc7RgbaUnormSrgb,
        ),
        (
            "processed/props/ball_normal.ktx2",
            TextureFormat::Bc5RgUnorm,
        ),
        ("processed/props/ball_orm.ktx2", TextureFormat::Bc7RgbaUnorm),
    ];
    for (texture, (path, format)) in report.textures.iter().zip(expected) {
        assert_eq!(texture.path, asset(path));
        assert_eq!(texture.size, 64);
        let ktx2 = read_ktx2(&root.read(&texture.path).expect("read")).expect("ktx2");
        assert_eq!((ktx2.format, ktx2.width, ktx2.mips.len()), (format, 64, 7));
        assert!(texture.texel_density.is_some_and(|d| d > 10.0));
    }

    // The GLB: one mesh per LOD, LOD0 in the scene, no images.
    let model = ferro_assets::load_gltf_file(&root.resolve(&asset("processed/props/ball.glb")))
        .expect("load output");
    let names: Vec<Option<&str>> = model.meshes.iter().map(|m| m.name.as_deref()).collect();
    assert_eq!(
        names,
        [Some("lod0"), Some("lod1"), Some("lod2"), Some("lod3")]
    );
    assert!(model.images.is_empty());
    assert_eq!(model.materials[0].name.as_deref(), Some("Painted"));
    assert_eq!(model.materials[0].base_color_texture, None);
    assert_eq!(model.instances().len(), 1);
    assert_eq!(model.meshes[0].triangle_count(), triangles[0]);
    let (min, max) = model.meshes[0].bounds().expect("bounds");
    assert!(min[1].abs() < 1e-6, "pivot at the base: {min:?}");
    assert!(
        (max[1] - 1.0).abs() < 0.1,
        "the 1 m ball keeps its size: {max:?}"
    );

    // Collision: one convex hull.
    let collision = report.collision.as_ref().expect("collision");
    let path = collision.path.clone().expect("a file");
    assert_eq!(path, asset("processed/props/ball.collision.ron"));
    let text = root.read_to_string(&path).expect("read");
    let asset_file = CollisionAsset::from_ron(&text, path.path()).expect("parse");
    assert!(matches!(
        asset_file.shapes.as_slice(),
        [CollisionShape::ConvexHull { .. }]
    ));

    // Manifest: valid, verified against the files, outputs in write order.
    let manifest = AssetMeta::load(&root, &report.manifest).expect("manifest");
    assert_eq!(report.manifest, asset("processed/props/ball.glb.meta.ron"));
    assert_eq!(manifest.validate(report.manifest.path()), vec![]);
    assert_eq!(manifest.verify(&root, report.manifest.path()), vec![]);
    let outputs: Vec<&str> = manifest.outputs.iter().map(|o| o.path.path()).collect();
    assert_eq!(
        outputs,
        [
            "processed/props/ball.glb",
            "processed/props/ball_albedo.ktx2",
            "processed/props/ball_normal.ktx2",
            "processed/props/ball_orm.ktx2",
            "processed/props/ball.collision.ron"
        ]
    );
    assert_eq!(manifest.outputs, report.outputs);
    assert!(
        report.warnings.iter().any(|w| w.contains("preview")),
        "{:?}",
        report.warnings
    );
    let json = serde_json::to_value(&report).expect("json report");
    assert_eq!(json["lods"][0]["mesh"], "lod0");
}

#[test]
fn the_same_import_twice_gives_the_same_bytes() {
    let (dir, root) = content(16, 32, 32);
    let config = ImportConfig::default();
    let first = run(
        &root,
        &request(ImportProfile::PropLarge),
        &config,
        &dir.path().join("w1"),
    )
    .expect("first import");
    let manifest = root.read(&first.manifest).expect("read");
    let second = run(
        &root,
        &request(ImportProfile::PropLarge),
        &config,
        &dir.path().join("w2"),
    )
    .expect("second import");
    assert_eq!(first.outputs, second.outputs, "same output hashes");
    assert_eq!(root.read(&second.manifest).expect("read"), manifest);
    assert!(second.removed.is_empty());
    let collision = first.collision.expect("collision");
    assert_eq!(
        collision.kind,
        ferro_assets::pipeline::CollisionKind::ConvexDecomposition
    );
    assert!(collision.shapes >= 1);
}

#[test]
fn profiles_decide_scale_collision_and_lods() {
    let (dir, root) = content(16, 32, 32);
    let config = ImportConfig::default();
    let collision = asset("processed/props/ball.collision.ron");

    run(
        &root,
        &request(ImportProfile::Prop),
        &config,
        &dir.path().join("p"),
    )
    .expect("prop");
    assert!(root.exists(&collision));

    let character = run(
        &root,
        &request(ImportProfile::Character),
        &config,
        &dir.path().join("c"),
    )
    .expect("character");
    let model = ferro_assets::load_gltf_file(&root.resolve(&asset("processed/props/ball.glb")))
        .expect("load");
    let (_, max) = model.meshes[0].bounds().expect("bounds");
    assert!((max[1] - 1.8).abs() < 0.02, "scaled to 1.8 m: {max:?}");
    assert_eq!(
        character.collision.expect("report").path,
        None,
        "hitboxes are in the prefab"
    );
    assert_eq!(
        character.removed,
        std::slice::from_ref(&collision),
        "the prop's hull is gone"
    );
    assert!(!root.exists(&collision));
    assert!(
        character.warnings.iter().any(|w| w.contains("prefab")),
        "{:?}",
        character.warnings
    );
    assert!(
        character
            .warnings
            .iter()
            .any(|w| w.contains("below the profile's minimum")),
        "a 1k-triangle character is below 15k: {:?}",
        character.warnings
    );

    let mut small = request(ImportProfile::HeroWeapon);
    small.settings.height = Some(0.25);
    let weapon = run(&root, &small, &config, &dir.path().join("w")).expect("weapon");
    assert_eq!(weapon.collision.expect("report").path, None);
    let model = ferro_assets::load_gltf_file(&root.resolve(&asset("processed/props/ball.glb")))
        .expect("load");
    let (_, max) = model.meshes[0].bounds().expect("bounds");
    assert!((max[1] - 0.25).abs() < 0.01, "--height wins: {max:?}");

    let architecture = run(
        &root,
        &request(ImportProfile::Architecture),
        &config,
        &dir.path().join("a"),
    )
    .expect("architecture");
    assert_eq!(architecture.lods.len(), 1, "no LODs for modules");
    let text = root.read_to_string(&collision).expect("trimesh file");
    assert!(text.contains("TriMesh("), "{}", &text[..80.min(text.len())]);
}

#[test]
fn stylize_and_config_files_change_and_record_the_import() {
    let (dir, root) = content(12, 24, 32);
    let config_path = asset("import.ron");
    root.write(&config_path, b"ImportConfig(palette: [\"#806040\"])")
        .expect("write config");
    let config = ImportConfig::load(&root, &config_path).expect("config");
    let tools = MeshTools::Builtin;
    let plain = import_model(
        &root,
        &request(ImportProfile::Prop),
        &ImportOptions::new(&config, &tools, &dir.path().join("p")),
    )
    .expect("plain");
    let mut styled_request = request(ImportProfile::Prop);
    styled_request.settings.stylize = true;
    let work = dir.path().join("s");
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.config_file = Some(&config_path);
    let styled = import_model(&root, &styled_request, &options).expect("stylized");
    assert_ne!(
        plain.outputs[1].hash, styled.outputs[1].hash,
        "albedo differs"
    );
    assert_eq!(
        plain.outputs[0].hash, styled.outputs[0].hash,
        "geometry does not"
    );
    let manifest = AssetMeta::load(&root, &styled.manifest).expect("manifest");
    assert!(manifest.settings.stylize);
    assert_eq!(manifest.inputs.len(), 1);
    assert_eq!(manifest.inputs[0].path, config_path);
}

struct FakeRenderer {
    requests: RefCell<Vec<PreviewRequest>>,
}

impl PreviewRenderer for FakeRenderer {
    fn render(&self, _: &ContentRoot, request: &PreviewRequest) -> Result<Vec<u8>, String> {
        self.requests.borrow_mut().push(request.clone());
        Ok(png(
            &Rgba8Image::filled(4, 4, [255, 0, 255, 255]).expect("valid")
        ))
    }
}

#[test]
fn the_preview_hook_gets_the_model_and_its_textures() {
    let (dir, root) = content(12, 24, 32);
    let config = ImportConfig::default();
    let tools = MeshTools::Builtin;
    let renderer = FakeRenderer {
        requests: RefCell::new(Vec::new()),
    };
    let work = dir.path().join("work");
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.preview = Some(&renderer);
    let report = import_model(&root, &request(ImportProfile::Prop), &options).expect("import");
    let preview = report.preview.expect("a preview");
    assert_eq!(preview, asset("processed/previews/props/ball.png"));
    assert!(root.exists(&preview));
    let requests = renderer.requests.borrow();
    assert_eq!(requests[0].model, asset("processed/props/ball.glb"));
    assert_eq!(requests[0].textures.len(), 3);
    assert_eq!(requests[0].views.len(), 6);
    assert!(
        report.outputs.iter().all(|o| o.path != preview),
        "previews are not manifest outputs"
    );
}

#[test]
fn bad_requests_explain_themselves() {
    let (dir, root) = content(8, 12, 8);
    let config = ImportConfig::default();
    let work = dir.path().join("work");
    let mut no_profile = request(ImportProfile::Prop);
    no_profile.settings.profile = None;
    let error = run(&root, &no_profile, &config, &work).expect_err("no profile");
    assert!(error.to_string().contains("needs a profile"), "{error}");
    assert!(error.is_user_error());

    let mut outside = request(ImportProfile::Prop);
    outside.source = asset("models/ball.glb");
    let error = run(&root, &outside, &config, &work).expect_err("not in raw");
    assert!(error.to_string().contains("under `raw/`"), "{error}");

    let mut missing = request(ImportProfile::Prop);
    missing.source = asset("raw/props/none.glb");
    let error = run(&root, &missing, &config, &work).expect_err("missing");
    assert!(matches!(error, ImportError::Asset(_)), "{error}");

    let bad_config = ImportConfig {
        texel_density: -1.0,
        ..ImportConfig::default()
    };
    let error = run(&root, &request(ImportProfile::Prop), &bad_config, &work).expect_err("config");
    assert_eq!(
        error.diagnostics()[0].field.as_deref(),
        Some("texel_density")
    );
}

#[test]
fn outside_sources_are_staged_into_raw() {
    let (dir, root) = content(8, 12, 8);
    let elsewhere = dir.path().join("download.glb");
    std::fs::write(
        &elsewhere,
        root.read(&asset("raw/props/ball.glb")).expect("read"),
    )
    .expect("write");
    let staged = stage_source(&root, &elsewhere, "props").expect("stage");
    assert_eq!(staged.source, asset("raw/props/download.glb"));
    let mut request = request(ImportProfile::Prop);
    request.output = default_output(&staged.source, "glb").expect("output");
    request.source = staged.source;
    let report = run(
        &root,
        &request,
        &ImportConfig::default(),
        &dir.path().join("w"),
    )
    .expect("import");
    assert_eq!(
        report.outputs[0].path,
        asset("processed/props/download.glb")
    );
}

#[test]
fn tileable_materials_import_and_stylize() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path());
    let size = 32;
    let albedo = common::pattern(size, size);
    let normal_dx = Rgba8Image::filled(size, size, [128, 64, 230, 255]).expect("valid");
    let rough = Rgba8Image::filled(size, size, [180, 180, 180, 255]).expect("valid");
    let ao = Rgba8Image::filled(size, size, [200, 200, 200, 255]).expect("valid");
    for (name, image) in [
        ("rock_Color.png", &albedo),
        ("rock_NormalDX.png", &normal_dx),
        ("rock_Roughness.png", &rough),
        ("rock_AmbientOcclusion.png", &ao),
    ] {
        root.write(&asset(&format!("raw/materials/{name}")), &png(image))
            .expect("write");
    }
    let maps = MaterialMaps::discover(&root, &asset("raw/materials/rock_Color.png")).expect("maps");
    let prefix = maps.default_prefix().expect("prefix");
    assert_eq!(prefix, asset("processed/materials/rock"));
    let config = ImportConfig::default();
    let tools = MeshTools::Builtin;
    let options = ImportOptions::new(&config, &tools, dir.path());
    let mut request = MaterialImport {
        maps,
        prefix,
        settings: ImportSettings::default(),
        license: test_license(),
    };
    let plain = import_material(&root, &request, &options).expect("import");
    let roles: Vec<TextureRole> = plain.textures.iter().map(|t| t.role).collect();
    assert_eq!(
        roles,
        [TextureRole::Albedo, TextureRole::Normal, TextureRole::Orm]
    );
    assert_eq!(
        plain.manifest,
        asset("processed/materials/rock_albedo.ktx2.meta.ron")
    );
    let manifest = AssetMeta::load(&root, &plain.manifest).expect("manifest");
    assert_eq!(manifest.source, asset("raw/materials/rock_Color.png"));
    assert_eq!(manifest.inputs.len(), 3);
    assert_eq!(manifest.verify(&root, "m"), vec![]);

    // The DirectX normal (G = 64, pointing down) is stored pointing up (G > 128).
    let normal = read_ktx2(
        &root
            .read(&asset("processed/materials/rock_normal.ktx2"))
            .expect("read"),
    )
    .expect("ktx2");
    let mut decoded = vec![0u8; (size * size * 4) as usize];
    block_compression::decode::decompress_blocks_as_rgba8(
        block_compression::CompressionVariant::BC5,
        size,
        size,
        &normal.mips[0],
        &mut decoded,
    );
    assert!(decoded[1] > 150, "green {}", decoded[1]);

    request.settings.stylize = true;
    let styled = import_material(&root, &request, &options).expect("stylized");
    assert_ne!(plain.outputs[0].hash, styled.outputs[0].hash);
    assert_ne!(
        plain.outputs[1].hash, styled.outputs[1].hash,
        "normals are attenuated"
    );
    assert_eq!(
        plain.outputs[2].hash, styled.outputs[2].hash,
        "ORM is not stylized"
    );
}

#[test]
fn hdris_become_half_float_ktx2_with_mips() {
    use image::ImageEncoder as _;
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path());
    let (width, height) = (16u32, 8u32);
    let pixels: Vec<f32> = (0..width * height)
        .flat_map(|i| [(i % width) as f32 * 0.5, 2.0, 40.0, 1.0])
        .collect();
    let bytes: Vec<u8> = pixels.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut exr = std::io::Cursor::new(Vec::new());
    image::codecs::openexr::OpenExrEncoder::new(&mut exr)
        .write_image(&bytes, width, height, image::ExtendedColorType::Rgba32F)
        .expect("encode exr");
    let source = asset("raw/hdri/noon.exr");
    root.write(&source, &exr.into_inner()).expect("write");
    let config = ImportConfig::default();
    let tools = MeshTools::Builtin;
    let request = HdriImport {
        output: default_output(&source, "ktx2").expect("output"),
        source,
        license: test_license(),
    };
    let report = import_hdri(
        &root,
        &request,
        &ImportOptions::new(&config, &tools, dir.path()),
    )
    .expect("hdri");
    let texture = read_ktx2(&root.read(&request.output).expect("read")).expect("ktx2");
    assert_eq!(texture.format, TextureFormat::Rgba16Float);
    assert_eq!(
        (texture.width, texture.height, texture.mips.len()),
        (16, 8, 5)
    );
    assert_eq!(report.textures[0].role, TextureRole::Environment);
    let manifest = AssetMeta::load(&root, &report.manifest).expect("manifest");
    assert_eq!(manifest.verify(&root, "m"), vec![]);
}
