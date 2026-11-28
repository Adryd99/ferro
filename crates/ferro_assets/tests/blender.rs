//! The import pipeline with Blender headless (ADR-0032): cleanup, decimation and bake twice
//! with the same bytes, bake sanity, tangents that match MikkTSpace. Without Blender these tests
//! print a `skipped` line and pass. `real_import_end_to_end` (ignored) imports a 512k-triangle
//! textured sphere and prints the report: `cargo test -p ferro_assets --test blender --
//! --ignored --nocapture`.

mod common;

use std::path::Path;

use common::{bumpy_sphere, test_license, textured_model};
use ferro_assets::pipeline::{
    Blender, ImportConfig, ImportOptions, ImportReport, MeshTools, ModelImport, TriangleBudget,
    default_output, import_model,
};
use ferro_assets::{
    AssetMeta, ContentRoot, ImportProfile, ImportSettings, MeshData, load_gltf_file, write_glb,
};
use ferro_core::AssetPath;

fn blender() -> Option<Blender> {
    match Blender::locate() {
        Ok(blender) => Some(blender.with_threads(4)),
        Err(error) => {
            println!("skipped: {error}");
            None
        }
    }
}

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

/// Content with a textured bumpy sphere of 1 m at `raw/props/ball.glb`.
fn content(dir: &Path, rings: u32, segments: u32, texture: u32) -> ContentRoot {
    let root = ContentRoot::new(dir.join("content"));
    let model = textured_model(bumpy_sphere(rings, segments), texture, 0.5);
    root.write(
        &asset("raw/props/ball.glb"),
        &write_glb(&model).expect("glb"),
    )
    .expect("write source");
    root
}

fn prop_request() -> ModelImport {
    let source = asset("raw/props/ball.glb");
    ModelImport {
        output: default_output(&source, "glb").expect("output"),
        source,
        settings: ImportSettings {
            profile: Some(ImportProfile::Prop),
            height: None,
            stylize: false,
        },
        license: test_license(),
    }
}

fn small_config(max_triangles: u32) -> ImportConfig {
    let mut config = ImportConfig::default();
    config.profiles.prop.triangles = Some(TriangleBudget {
        min: 100,
        max: Some(max_triangles),
    });
    config.bake.ao_samples = 16;
    config.bake.normal_samples = 4;
    config
}

fn import(
    root: &ContentRoot,
    request: &ModelImport,
    config: &ImportConfig,
    tools: &MeshTools,
    work: &Path,
) -> ImportReport {
    let mut options = ImportOptions::new(config, tools, work);
    options.threads = 4;
    import_model(root, request, &options).expect("import")
}

#[test]
fn blender_steps_run_twice_with_the_same_bytes() {
    let Some(blender) = blender() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    let root = content(dir.path(), 48, 96, 128);
    let config = small_config(2000);
    let tools = MeshTools::Blender(blender.clone());
    let request = prop_request();

    let first = import(&root, &request, &config, &tools, &dir.path().join("w1"));
    let manifest = root.read(&first.manifest).expect("manifest");
    let second = import(&root, &request, &config, &tools, &dir.path().join("w2"));
    assert_eq!(
        first.outputs, second.outputs,
        "same hashes on the second run"
    );
    assert_eq!(root.read(&second.manifest).expect("manifest"), manifest);
    for name in [
        "clean.glb",
        "lod0.glb",
        "ferro_mat_0_normal.f32",
        "ferro_mat_0_ao.f32",
    ] {
        let a = std::fs::read(dir.path().join("w1").join(name)).expect("first");
        let b = std::fs::read(dir.path().join("w2").join(name)).expect("second");
        assert!(a == b, "{name} differs between the two Blender runs");
    }

    let cleanup = first.cleanup.expect("cleanup");
    assert_eq!(cleanup.triangles_in, 48 * 96 * 2);
    assert!(
        first.lods[0].triangles <= 2000 && first.lods[0].triangles > 1800,
        "{:?}",
        first.lods
    );
    assert!(first.within_budget(), "{:?}", first.checks);
    let meta = AssetMeta::load(&root, &first.manifest).expect("manifest");
    assert_eq!(meta.tools, [blender.version().to_owned()]);
    assert_eq!(meta.verify(&root, "m"), vec![]);
    println!(
        "Blender import: {} -> lods {:?}, textures {:?}",
        cleanup.triangles_in,
        first.lods.iter().map(|l| l.triangles).collect::<Vec<_>>(),
        first
            .textures
            .iter()
            .map(|t| (t.role, t.size))
            .collect::<Vec<_>>()
    );
}

/// Mean and minimum of a raw float map channel over the texels inside the UV square.
fn channel_stats(path: &Path, size: u32, channel: usize) -> (f32, f32) {
    let bytes = std::fs::read(path).expect("raw map");
    let values: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .skip(channel)
        .step_by(4)
        .collect();
    assert_eq!(values.len(), (size * size) as usize);
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    let min = values.iter().copied().fold(f32::MAX, f32::min);
    (mean, min)
}

#[test]
fn bakes_of_a_smooth_convex_shape_are_nearly_flat_and_unoccluded() {
    let Some(blender) = blender() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    let root = content(dir.path(), 32, 64, 64);
    let config = small_config(1500);
    let tools = MeshTools::Blender(blender);
    let work = dir.path().join("work");
    let report = import(&root, &prop_request(), &config, &tools, &work);
    let size = report.textures[0].size;
    // Tangent-space Z (blue) is close to 1 where the low mesh follows the high one.
    let (z_mean, _) = channel_stats(&work.join("ferro_mat_0_normal.f32"), size, 2);
    assert!(z_mean > 0.9, "normal map blue mean {z_mean}");
    let (x_mean, _) = channel_stats(&work.join("ferro_mat_0_normal.f32"), size, 0);
    assert!((x_mean - 0.5).abs() < 0.05, "normal map red mean {x_mean}");
    // A convex ball occludes itself only in its small bumps.
    let (ao_mean, _) = channel_stats(&work.join("ferro_mat_0_ao.f32"), size, 0);
    assert!(ao_mean > 0.8, "AO mean {ao_mean}");
}

#[test]
fn blender_tangents_match_mikktspace() {
    let Some(blender) = blender() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    let root = content(dir.path(), 24, 48, 32);
    let config = small_config(800);
    let tools = MeshTools::Blender(blender);
    let work = dir.path().join("work");
    import(&root, &prop_request(), &config, &tools, &work);
    let exported = load_gltf_file(&work.join("lod0.glb")).expect("lod0");
    let data = &exported.meshes[0].primitives[0].data;
    let mut ours = MeshData {
        tangents: Vec::new(),
        ..data.clone()
    };
    ours.generate_tangents().expect("tangents");
    // Our MikkTSpace may split a few more vertices; compare per triangle corner.
    let mut agree = 0;
    let mut total = 0;
    for (corner, &index) in data.indices.iter().enumerate() {
        let theirs = data.tangents[index as usize];
        let mine = ours.tangents[ours.indices[corner] as usize];
        let dot: f32 = (0..3).map(|i| theirs[i] * mine[i]).sum();
        total += 1;
        if dot > 0.99 && theirs[3] == mine[3] {
            agree += 1;
        }
    }
    assert!(
        agree * 100 >= total * 98,
        "{agree} of {total} corners agree"
    );
}

#[test]
#[ignore = "slow: a 512k-triangle source and 1024 px bakes; run by hand with --nocapture"]
fn real_import_end_to_end() {
    let Some(blender) = blender() else { return };
    let dir = std::env::var_os("FERRO_E2E_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("ferro_e2e_import"));
    let _ = std::fs::remove_dir_all(&dir);
    let root = ContentRoot::new(dir.join("content"));
    let started = std::time::Instant::now();
    let model = textured_model(bumpy_sphere(400, 640), 2048, 0.5);
    root.write(
        &asset("raw/props/ball.glb"),
        &write_glb(&model).expect("glb"),
    )
    .expect("write source");
    println!("source written in {:?}", started.elapsed());
    let config = ImportConfig::default();
    let tools = MeshTools::Blender(blender.with_threads(8));
    let started = std::time::Instant::now();
    let report = import(&root, &prop_request(), &config, &tools, &dir.join("work"));
    println!("import took {:?}", started.elapsed());
    println!(
        "{}",
        serde_json::to_string_pretty(&report).expect("json report")
    );
    assert!(report.within_budget(), "{:?}", report.checks);
}
