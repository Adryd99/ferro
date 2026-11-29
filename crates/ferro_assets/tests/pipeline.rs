//! The import pipeline end to end with the builtin tools (ADR-0032): no Blender needed, so
//! these run everywhere. Every input is generated here.

mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;

use block_compression::decode::decompress_blocks_as_rgba8;
use block_compression::{BC7Settings, CompressionVariant};
use common::{bumpy_sphere, png, test_license, textured_model, three_spheres, with_rig};
use ferro_assets::pipeline::{
    CollisionAsset, CollisionShape, HdriImport, ImportConfig, ImportError, ImportOptions,
    MaterialImport, MaterialMaps, MeshTools, ModelImport, PreviewRenderer, PreviewRequest,
    TextureRole, default_output, import_hdri, import_material, import_model, stage_source,
};
use ferro_assets::{
    AlphaMode, AssetMeta, ContentRoot, ImportProfile, ImportSettings, MaterialTexture, ModelImage,
    Rgba8Image, TextureFormat, TextureRef, read_ktx2, write_content, write_glb,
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
    write_content(
        &root,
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
    // The UV seam and the poles stop the simplifier above 10% on a UV sphere: a warning, not a
    // budget failure.
    assert!(triangles.windows(2).all(|w| w[1] < w[0]), "{triangles:?}");
    let short = triangles[3] as f64 > 1.2 * (triangles[0] as f64 * 0.1).round();
    assert_eq!(
        report.warnings.iter().any(|w| w.starts_with("LOD3 has")),
        short,
        "{triangles:?}: {:?}",
        report.warnings
    );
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
    let model = ferro_assets::load_gltf_file(
        &root
            .resolve(&asset("processed/props/ball.glb"))
            .expect("written"),
    )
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
    // Without a renderer the caller skipped the preview: no sheet and no warning (ADR-0133).
    assert_eq!(report.preview, None);
    assert!(
        !report.warnings.iter().any(|w| w.contains("preview")),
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
    let model = ferro_assets::load_gltf_file(
        &root
            .resolve(&asset("processed/props/ball.glb"))
            .expect("written"),
    )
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
    let model = ferro_assets::load_gltf_file(
        &root
            .resolve(&asset("processed/props/ball.glb"))
            .expect("written"),
    )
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
    write_content(&root, &config_path, b"ImportConfig(palette: [\"#806040\"])")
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
    /// Fails every render with this reason, if set.
    failure: Option<&'static str>,
}

impl FakeRenderer {
    fn new(failure: Option<&'static str>) -> Self {
        Self {
            requests: RefCell::new(Vec::new()),
            failure,
        }
    }
}

impl PreviewRenderer for FakeRenderer {
    fn render(&self, _: &ContentRoot, request: &PreviewRequest) -> Result<Vec<u8>, String> {
        self.requests.borrow_mut().push(request.clone());
        if let Some(reason) = self.failure {
            return Err(reason.to_owned());
        }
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
    let renderer = FakeRenderer::new(None);
    let work = dir.path().join("work");
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.preview = Some(&renderer);
    let report = import_model(&root, &request(ImportProfile::Prop), &options).expect("import");
    let preview = report.preview.clone().expect("a preview");
    assert_eq!(preview, asset("processed/previews/props/ball.png"));
    assert!(root.exists(&preview));
    let requests = renderer.requests.borrow();
    assert_eq!(requests[0].model, asset("processed/props/ball.glb"));
    assert_eq!(requests[0].textures.len(), 3);
    assert_eq!(requests[0].views.len(), 6);
    assert_eq!(requests[0].output, preview);
    // The title carries the output, the profile, LOD0 and the budget verdict.
    assert_eq!(
        requests[0].title,
        format!(
            "processed/props/ball.glb - profile prop - lod0 {} triangles - within budget",
            report.lods[0].triangles
        )
    );
    assert!(
        report.outputs.iter().all(|o| o.path != preview),
        "previews are not manifest outputs"
    );
}

#[test]
fn a_preview_that_fails_is_a_warning() {
    let (dir, root) = content(12, 24, 32);
    let config = ImportConfig::default();
    let tools = MeshTools::Builtin;
    let renderer = FakeRenderer::new(Some("no GPU adapter"));
    let work = dir.path().join("work");
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.preview = Some(&renderer);
    let report = import_model(&root, &request(ImportProfile::Prop), &options).expect("import");
    assert_eq!(report.preview, None);
    assert!(
        report
            .warnings
            .contains(&"the contact sheet could not be rendered: no GPU adapter".to_owned()),
        "{:?}",
        report.warnings
    );
    assert!(!root.exists(&asset("processed/previews/props/ball.png")));
    let manifest = AssetMeta::load(&root, &report.manifest).expect("manifest");
    assert_eq!(manifest.verify(&root, report.manifest.path()), vec![]);
}

#[test]
fn an_import_without_a_new_preview_removes_the_old_one() {
    let (dir, root) = content(12, 24, 32);
    let config = ImportConfig::default();
    let tools = MeshTools::Builtin;
    let work = dir.path().join("work");
    let sheet = asset("processed/previews/props/ball.png");
    let drawn = FakeRenderer::new(None);
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.preview = Some(&drawn);
    let first = import_model(&root, &request(ImportProfile::Prop), &options).expect("import");
    assert_eq!(first.preview.as_ref(), Some(&sheet));

    // A renderer that fails leaves no sheet of the earlier import behind: it would show the
    // LODs and maps of that one. It is listed with the removed files.
    let failing = FakeRenderer::new(Some("device lost"));
    options.preview = Some(&failing);
    let mut taller = request(ImportProfile::Prop);
    taller.settings.height = Some(2.0);
    let second = import_model(&root, &taller, &options).expect("import");
    assert_eq!(second.preview, None);
    assert_eq!(second.removed, std::slice::from_ref(&sheet));
    assert!(!root.exists(&sheet));

    // Without a renderer (`--no-preview`) the same, and nothing is removed twice.
    options.preview = Some(&drawn);
    let redrawn = import_model(&root, &request(ImportProfile::Prop), &options).expect("import");
    assert!(redrawn.preview.is_some() && root.exists(&sheet));
    let skipped = run(&root, &taller, &config, &work).expect("import");
    assert_eq!(skipped.removed, std::slice::from_ref(&sheet));
    assert!(!root.exists(&sheet));
    let again = run(&root, &taller, &config, &work).expect("import");
    assert!(again.removed.is_empty(), "{:?}", again.removed);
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
        write_content(&root, &asset(&format!("raw/materials/{name}")), &png(image)).expect("write");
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
    // A request with an incomplete license fails before anything is written.
    let mut unlicensed = request.clone();
    unlicensed.license.name = String::new();
    let error = import_material(&root, &unlicensed, &options).expect_err("no license name");
    assert_eq!(
        error.diagnostics()[0].field.as_deref(),
        Some("license.name")
    );
    assert!(!root.path().join("processed").exists());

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
    write_content(&root, &source, &exr.into_inner()).expect("write");
    let config = ImportConfig::default();
    let tools = MeshTools::Builtin;
    let request = HdriImport {
        output: default_output(&source, "ktx2").expect("output"),
        source,
        license: test_license(),
    };
    let options = ImportOptions::new(&config, &tools, dir.path());
    // A request with an incomplete license fails before anything is written.
    let mut unlicensed = request.clone();
    unlicensed.license.source = String::new();
    let error = import_hdri(&root, &unlicensed, &options).expect_err("no provenance");
    assert_eq!(
        error.diagnostics()[0].field.as_deref(),
        Some("license.source")
    );
    assert!(!root.exists(&request.output));

    let report = import_hdri(&root, &request, &options).expect("hdri");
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

/// Every file under `processed/`, with its bytes.
fn processed_files(root: &ContentRoot) -> BTreeMap<String, Vec<u8>> {
    root.list(None, None)
        .expect("list")
        .files
        .into_iter()
        .filter(|path| path.path().starts_with("processed/"))
        .map(|path| (path.to_string(), root.read(&path).expect("read")))
        .collect()
}

/// Level 0 of a BC7 or BC5 KTX2 output, decoded to RGBA8.
fn decoded(root: &ContentRoot, path: &AssetPath) -> Vec<u8> {
    let texture = read_ktx2(&root.read(path).expect("read")).expect("ktx2");
    let variant = match texture.format {
        TextureFormat::Bc5RgUnorm => CompressionVariant::BC5,
        _ => CompressionVariant::BC7(BC7Settings::alpha_basic()),
    };
    let mut rgba = vec![0u8; (texture.width * texture.height * 4) as usize];
    decompress_blocks_as_rgba8(
        variant,
        texture.width,
        texture.height,
        &texture.mips[0],
        &mut rgba,
    );
    rgba
}

#[test]
fn a_bad_request_fails_before_any_work_and_writes_nothing() {
    let (dir, root) = content(8, 12, 8);
    let config = ImportConfig::default();
    let work = dir.path().join("work");
    let mut anonymous = request(ImportProfile::Prop);
    anonymous.license.author = String::new();
    let error = run(&root, &anonymous, &config, &work).expect_err("empty author");
    let fields: Vec<Option<String>> = error.diagnostics().into_iter().map(|d| d.field).collect();
    assert_eq!(fields, [Some("license.author".to_owned())], "{error}");
    assert!(
        !error.to_string().contains(".meta.ron"),
        "no manifest is named before it exists: {error}"
    );

    let missing = asset("import.ron");
    let tools = MeshTools::Builtin;
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.config_file = Some(&missing);
    let error =
        import_model(&root, &request(ImportProfile::Prop), &options).expect_err("no config");
    assert!(matches!(error, ImportError::Asset(_)), "{error}");

    assert!(
        processed_files(&root).is_empty(),
        "nothing under processed/"
    );
    assert!(!work.exists(), "not even the work folder");
}

#[test]
fn a_failed_reimport_leaves_the_previous_import_intact() {
    let (dir, root) = content(12, 24, 32);
    let config = ImportConfig::default();
    let first = run(
        &root,
        &request(ImportProfile::Prop),
        &config,
        &dir.path().join("w1"),
    )
    .expect("first import");
    let before = processed_files(&root);
    assert_eq!(
        before.len(),
        first.outputs.len() + 1,
        "outputs and manifest"
    );

    // Fails before the work: the configuration file is missing.
    let mut restyled = request(ImportProfile::Prop);
    restyled.settings.stylize = true;
    let missing = asset("import.ron");
    let tools = MeshTools::Builtin;
    let work = dir.path().join("w2");
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.config_file = Some(&missing);
    import_model(&root, &restyled, &options).expect_err("missing configuration");
    assert_eq!(processed_files(&root), before, "byte-identical");

    // Fails after the work: the new source is a flat poster, which a convex hull cannot hold.
    let mut poster = common::quad(0.0);
    poster.generate_tangents().expect("tangents");
    write_content(
        &root,
        &asset("raw/props/ball.glb"),
        &write_glb(&textured_model(poster, 8, 1.0)).expect("glb"),
    )
    .expect("write source");
    let error = run(
        &root,
        &request(ImportProfile::Prop),
        &config,
        &dir.path().join("w3"),
    )
    .expect_err("flat prop");
    let diagnostic = &error.diagnostics()[0];
    assert_eq!(
        diagnostic.field.as_deref(),
        Some("profiles.prop.collision"),
        "{error}"
    );
    assert_eq!(diagnostic.file.as_deref(), Some("raw/props/ball.glb"));
    assert!(
        error.to_string().contains("`tri_mesh` or `none`"),
        "{error}"
    );
    assert_eq!(processed_files(&root), before, "byte-identical");

    // The manifest of the first import still matches its files; only the source changed.
    let manifest = AssetMeta::load(&root, &first.manifest).expect("manifest");
    let problems = manifest.verify(&root, first.manifest.path());
    let fields: Vec<(bool, Option<String>)> = problems
        .into_iter()
        .map(|d| (d.is_error(), d.field))
        .collect();
    assert_eq!(fields, [(false, Some("source_hash".to_owned()))]);
}

#[test]
fn textures_are_named_per_material_and_mapped_in_the_manifest() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path().join("content"));
    let source = asset("raw/props/spheres.glb");
    write_content(
        &root,
        &source,
        &write_glb(&three_spheres(true, true)).expect("glb"),
    )
    .expect("write");
    let request = ModelImport {
        output: default_output(&source, "glb").expect("output"),
        source,
        settings: ImportSettings {
            profile: Some(ImportProfile::Prop),
            height: None,
            stylize: false,
        },
        license: test_license(),
    };
    let config = ImportConfig::default();
    let report = run(&root, &request, &config, &dir.path().join("w1")).expect("import");
    let names: Vec<(Option<usize>, TextureRole, &str)> = report
        .textures
        .iter()
        .map(|t| (t.material, t.role, t.path.path()))
        .collect();
    assert_eq!(
        names,
        [
            (
                Some(0),
                TextureRole::Albedo,
                "processed/props/spheres_m0_albedo.ktx2"
            ),
            (
                Some(0),
                TextureRole::Normal,
                "processed/props/spheres_m0_normal.ktx2"
            ),
            (
                Some(1),
                TextureRole::Albedo,
                "processed/props/spheres_m1_albedo.ktx2"
            ),
        ]
    );
    // The manifest maps every texture to its material and role; the GLB keeps the materials.
    let manifest = AssetMeta::load(&root, &report.manifest).expect("manifest");
    let mapped: Vec<MaterialTexture> = report
        .textures
        .iter()
        .map(|t| MaterialTexture {
            material: t.material,
            role: t.role,
            path: t.path.clone(),
        })
        .collect();
    assert_eq!(manifest.textures, mapped);
    assert_eq!(manifest.verify(&root, "m"), vec![]);
    let model = ferro_assets::load_gltf_file(&root.resolve(&request.output).expect("written"))
        .expect("load");
    let materials: Vec<Option<usize>> = model.meshes[0]
        .primitives
        .iter()
        .map(|p| p.material)
        .collect();
    assert_eq!(materials, [None, Some(0), Some(1)]);
    assert_eq!(model.materials[1].name.as_deref(), Some("Right"));

    // Material 1 loses its texture: the files of material 0 keep their names.
    write_content(
        &root,
        &request.source,
        &write_glb(&three_spheres(false, true)).expect("glb"),
    )
    .expect("write");
    let again = run(&root, &request, &config, &dir.path().join("w2")).expect("re-import");
    let paths: Vec<&str> = again.textures.iter().map(|t| t.path.path()).collect();
    assert_eq!(
        paths,
        [
            "processed/props/spheres_m0_albedo.ktx2",
            "processed/props/spheres_m0_normal.ktx2"
        ]
    );
    assert_eq!(
        again.removed,
        [asset("processed/props/spheres_m1_albedo.ktx2")]
    );
}

#[test]
fn emissive_and_alpha_tested_materials_keep_their_maps() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path().join("content"));
    let mut model = textured_model(bumpy_sphere(12, 24), 32, 0.5);
    let mut pixels = common::pattern(32, 32).into_pixels();
    for (i, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        pixel[3] = (i % 32 * 8) as u8;
    }
    model.images[0].image = Rgba8Image::new(32, 32, pixels).expect("valid");
    model.images.push(ModelImage {
        name: Some("glow".to_owned()),
        image: Rgba8Image::filled(32, 32, [255, 160, 0, 255]).expect("valid"),
    });
    let material = &mut model.materials[0];
    material.alpha_mode = AlphaMode::Mask;
    material.emissive_texture = Some(TextureRef {
        image: 4,
        tex_coord: 0,
    });
    material.emissive_factor = [1.0; 3];
    write_content(
        &root,
        &asset("raw/props/ball.glb"),
        &write_glb(&model).expect("glb"),
    )
    .expect("write");
    let report = run(
        &root,
        &request(ImportProfile::Prop),
        &ImportConfig::default(),
        &dir.path().join("work"),
    )
    .expect("import");
    let roles: Vec<TextureRole> = report.textures.iter().map(|t| t.role).collect();
    assert_eq!(
        roles,
        [
            TextureRole::Albedo,
            TextureRole::Normal,
            TextureRole::Orm,
            TextureRole::Emissive
        ]
    );
    let emissive = &report.textures[3];
    assert_eq!(emissive.path, asset("processed/props/ball_emissive.ktx2"));
    assert_eq!(emissive.format, "Bc7RgbaUnormSrgb");
    let glow = decoded(&root, &emissive.path);
    assert!(
        glow.as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0].abs_diff(255) <= 3 && p[1].abs_diff(160) <= 3 && p[2] <= 3),
        "{:?}",
        &glow[..8]
    );
    // An alpha-tested material keeps its alpha through BC7.
    let albedo = decoded(&root, &report.textures[0].path);
    let alphas: Vec<u8> = albedo.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    let (low, high) = (
        alphas.iter().copied().min().unwrap_or(255),
        alphas.iter().copied().max().unwrap_or(0),
    );
    assert!(low <= 16 && high >= 232, "alpha {low}..{high}");
    let output =
        ferro_assets::load_gltf_file(&root.resolve(&report.outputs[0].path).expect("written"))
            .expect("glb");
    assert_eq!(output.materials[0].alpha_mode, AlphaMode::Mask);
    assert_eq!(output.materials[0].emissive_factor, [1.0; 3]);
}

#[test]
fn reused_source_maps_carry_the_normal_scale_and_occlusion_strength() {
    let import = |normal_scale: f32, occlusion_strength: f32| {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path().join("content"));
        let mut model = textured_model(bumpy_sphere(12, 24), 16, 0.5);
        // A normal map tilted toward +X and an occlusion of 100 / 255 everywhere.
        model.images[2].image = Rgba8Image::filled(16, 16, [220, 128, 200, 255]).expect("valid");
        model.images[3].image = Rgba8Image::filled(16, 16, [100, 100, 100, 255]).expect("valid");
        model.materials[0].normal_scale = normal_scale;
        model.materials[0].occlusion_strength = occlusion_strength;
        write_content(
            &root,
            &asset("raw/props/ball.glb"),
            &write_glb(&model).expect("glb"),
        )
        .expect("write");
        let report = run(
            &root,
            &request(ImportProfile::Prop),
            &ImportConfig::default(),
            &dir.path().join("work"),
        )
        .expect("import");
        let output =
            ferro_assets::load_gltf_file(&root.resolve(&report.outputs[0].path).expect("written"))
                .expect("output glb");
        let material = &output.materials[0];
        assert_eq!(
            (material.normal_scale, material.occlusion_strength),
            (1.0, 1.0)
        );
        let normal = decoded(&root, &asset("processed/props/ball_normal.ktx2"));
        let orm = decoded(&root, &asset("processed/props/ball_orm.ktx2"));
        (normal[0], orm[0])
    };
    // normalize(0.725 s, 0.004 s, 0.569), encoded: x is 0.893 for s = 1, 0.652 for s = 0.25.
    let (x, occlusion) = import(1.0, 1.0);
    assert!(
        x.abs_diff(228) <= 3 && occlusion.abs_diff(100) <= 3,
        "{x} {occlusion}"
    );
    // Occlusion 1 + 0.2 * (100 / 255 - 1) = 0.878.
    let (x, occlusion) = import(0.25, 0.2);
    assert!(
        x.abs_diff(166) <= 3 && occlusion.abs_diff(224) <= 3,
        "{x} {occlusion}"
    );
}

#[test]
fn rigged_sources_warn_that_the_rig_is_dropped() {
    let (dir, root) = content(8, 12, 8);
    let source = asset("raw/props/ball.glb");
    let rigged = with_rig(&root.read(&source).expect("read"));
    write_content(&root, &source, &rigged).expect("write");
    let report = run(
        &root,
        &request(ImportProfile::Character),
        &ImportConfig::default(),
        &dir.path().join("work"),
    )
    .expect("import");
    let warning = report
        .warnings
        .iter()
        .find(|w| w.contains("1 skin"))
        .unwrap_or_else(|| panic!("no rig warning: {:?}", report.warnings));
    assert!(
        warning.contains("1 animation") && warning.contains("static"),
        "{warning}"
    );
}

#[test]
fn outputs_with_an_uppercase_extension_name_their_files_from_the_stem() {
    let (dir, root) = content(8, 12, 8);
    let mut upper = request(ImportProfile::Prop);
    upper.output = asset("processed/props/Ball.GLB");
    let report = run(
        &root,
        &upper,
        &ImportConfig::default(),
        &dir.path().join("work"),
    )
    .expect("import");
    let outputs: Vec<&str> = report.outputs.iter().map(|o| o.path.path()).collect();
    assert_eq!(
        outputs,
        [
            "processed/props/Ball.GLB",
            "processed/props/Ball_albedo.ktx2",
            "processed/props/Ball_normal.ktx2",
            "processed/props/Ball_orm.ktx2",
            "processed/props/Ball.collision.ron"
        ]
    );
    assert_eq!(report.manifest, asset("processed/props/Ball.GLB.meta.ron"));
}

#[test]
fn packed_arm_maps_become_the_orm_texture() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path());
    let albedo = common::pattern(16, 16);
    let arm = Rgba8Image::filled(16, 16, [100, 150, 50, 255]).expect("valid");
    for (name, image) in [("brick_diff_1k.png", &albedo), ("brick_arm_1k.png", &arm)] {
        write_content(&root, &asset(&format!("raw/materials/{name}")), &png(image)).expect("write");
    }
    let maps =
        MaterialMaps::discover(&root, &asset("raw/materials/brick_diff_1k.png")).expect("maps");
    assert_eq!(maps.orm, Some(asset("raw/materials/brick_arm_1k.png")));
    let config = ImportConfig::default();
    let tools = MeshTools::Builtin;
    let request = MaterialImport {
        prefix: maps.default_prefix().expect("prefix"),
        maps,
        settings: ImportSettings::default(),
        license: test_license(),
    };
    let report = import_material(
        &root,
        &request,
        &ImportOptions::new(&config, &tools, dir.path()),
    )
    .expect("import");
    let roles: Vec<TextureRole> = report.textures.iter().map(|t| t.role).collect();
    assert_eq!(roles, [TextureRole::Albedo, TextureRole::Orm]);
    assert!(
        report.warnings.iter().any(|w| w.contains("no normal map")),
        "{:?}",
        report.warnings
    );
    let orm = decoded(&root, &asset("processed/materials/brick_1k_orm.ktx2"));
    for (channel, expected) in [100u8, 150, 50].into_iter().enumerate() {
        assert!(
            orm[channel].abs_diff(expected) <= 3,
            "channel {channel}: {}",
            orm[channel]
        );
    }
    let manifest = AssetMeta::load(&root, &report.manifest).expect("manifest");
    assert_eq!(manifest.inputs.len(), 1);
    let mapped: Vec<(Option<usize>, TextureRole)> = manifest
        .textures
        .iter()
        .map(|t| (t.material, t.role))
        .collect();
    assert_eq!(
        mapped,
        [(None, TextureRole::Albedo), (None, TextureRole::Orm)]
    );
}

#[test]
fn wide_hdris_are_filtered_down_to_the_maximum_width() {
    use image::ImageEncoder as _;
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path());
    let (width, height) = (8192u32, 4u32);
    let pixels: Vec<f32> = (0..width * height)
        .flat_map(|i| [(i % width) as f32 / width as f32, 1.0, 4.0, 1.0])
        .collect();
    let bytes: Vec<u8> = pixels.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut exr = std::io::Cursor::new(Vec::new());
    image::codecs::openexr::OpenExrEncoder::new(&mut exr)
        .write_image(&bytes, width, height, image::ExtendedColorType::Rgba32F)
        .expect("encode exr");
    let source = asset("raw/hdri/wide.exr");
    write_content(&root, &source, &exr.into_inner()).expect("write");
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
    assert_eq!((texture.width, texture.height), (4096, 2), "aspect kept");
    assert_eq!(texture.mips.len(), 13, "down to 1x1");
    assert_eq!(report.textures[0].size, 4096);
}
