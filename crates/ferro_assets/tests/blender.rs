//! The import pipeline with Blender headless (ADR-0032): cleanup, decimation and bake twice
//! with the same bytes, bake sanity, tangents that match MikkTSpace, locked seams. Without
//! Blender these tests print a `skipped` line and pass. `real_import_end_to_end` (ignored)
//! imports a 512k-triangle textured sphere as a prop, prints the report and writes decoded
//! textures, raw bakes and two software renders to `<FERRO_E2E_DIR>/looks/` (default: the
//! system temp folder): `cargo test -p ferro_assets --test blender -- --ignored --nocapture`.

mod common;

use std::path::Path;

use block_compression::decode::decompress_blocks_as_rgba8;
use block_compression::{BC7Settings, CompressionVariant};
use common::{bumpy_sphere, test_license, textured_model};
use ferro_assets::pipeline::maps::read_raw_map;
use ferro_assets::pipeline::{
    Blender, ImportConfig, ImportOptions, ImportReport, MeshTools, ModelImport, TextureRole,
    TriangleBudget, default_output, import_model,
};
use ferro_assets::{
    AssetMeta, ContentRoot, ImportProfile, ImportSettings, Mesh, MeshData, Rgba8Image,
    TextureFormat, load_gltf_file, read_ktx2, write_content, write_glb,
};
use ferro_core::AssetPath;

fn blender() -> Option<Blender> {
    match Blender::locate() {
        Ok(blender) => Some(blender),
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
    write_content(
        &root,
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

/// Size of the AO bake for maps of `size` (ADR-0032: half, at least 32).
fn ao_size(size: u32) -> u32 {
    (size / 2).max(32).min(size)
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
    // A convex ball occludes itself only in its small bumps (AO is baked at half size).
    let (ao_mean, _) = channel_stats(&work.join("ferro_mat_0_ao.f32"), ao_size(size), 0);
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
fn locked_seams_stay_on_the_seam() {
    let Some(blender) = blender() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    let root = content(dir.path(), 32, 64, 32);
    let tools = MeshTools::Blender(blender);
    // The UV sphere's seam is the meridian at z = 0 (u = 0 on one side, u = 1 on the other).
    let seam_drift = |config: &ImportConfig, work: &str| {
        let report = import(
            &root,
            &prop_request(),
            config,
            &tools,
            &dir.path().join(work),
        );
        assert!(report.lods[0].triangles <= 1500, "{:?}", report.lods);
        let lod0 = load_gltf_file(&dir.path().join(work).join("lod0.glb")).expect("lod0");
        let data = &lod0.meshes[0].primitives[0].data;
        data.positions
            .iter()
            .zip(&data.uvs)
            .filter(|(_, uv)| uv[0] < 1e-4 || uv[0] > 1.0 - 1e-4)
            .map(|(p, _)| p[2].abs())
            .fold(0.0f32, f32::max)
    };
    let mut locked = small_config(1500);
    locked.cleanup.lock_seams = true;
    let drift = seam_drift(&locked, "locked");
    assert!(
        drift < 1e-4,
        "locked seam vertices moved off the seam by {drift}"
    );
    let free = seam_drift(&small_config(1500), "free");
    println!("seam drift: locked {drift}, free {free}");
}

#[test]
fn materials_without_uvs_are_not_baked() {
    let Some(blender) = blender() else { return };
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ContentRoot::new(dir.path().join("content"));
    let source = asset("raw/props/spheres.glb");
    // Material 0 and the primitives without material have UVs, material 1 has none.
    write_content(
        &root,
        &source,
        &write_glb(&common::three_spheres(true, false)).expect("glb"),
    )
    .expect("write source");
    let mut config = small_config(1500);
    config.bake.ao_samples = 4;
    config.bake.normal_samples = 2;
    // Small maps for the untextured primitives too (their size comes from the density alone).
    config.texel_density = 64.0;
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
    let work = dir.path().join("work");
    let report = import(
        &root,
        &request,
        &config,
        &MeshTools::Blender(blender),
        &work,
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w == "material 1 has no UV map: no normal or AO bake"),
        "{:?}",
        report.warnings
    );
    let textures: Vec<(Option<usize>, TextureRole, &str)> = report
        .textures
        .iter()
        .map(|t| (t.material, t.role, t.path.path()))
        .collect();
    let has = |material: Option<usize>, role: TextureRole| {
        textures.iter().any(|&(m, r, _)| m == material && r == role)
    };
    assert!(
        has(Some(0), TextureRole::Normal) && has(None, TextureRole::Normal),
        "baked: {textures:?}"
    );
    assert!(
        has(Some(1), TextureRole::Albedo) && !has(Some(1), TextureRole::Normal),
        "not baked: {textures:?}"
    );
    assert!(
        textures
            .iter()
            .any(|&(_, _, path)| path == "processed/props/spheres_mnone_normal.ktx2"),
        "{textures:?}"
    );
    assert!(work.join("ferro_mat_0_normal.f32").is_file());
    assert!(!work.join("ferro_mat_1_normal.f32").exists());
    let meta = AssetMeta::load(&root, &report.manifest).expect("manifest");
    assert_eq!(meta.textures.len(), report.textures.len());
    assert_eq!(meta.verify(&root, "m"), vec![]);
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
    write_content(
        &root,
        &asset("raw/props/ball.glb"),
        &write_glb(&model).expect("glb"),
    )
    .expect("write source");
    println!("source written in {:?}", started.elapsed());
    let config = ImportConfig::default();
    let tools = MeshTools::Blender(blender);
    let started = std::time::Instant::now();
    let report = import(&root, &prop_request(), &config, &tools, &dir.join("work"));
    println!("import took {:?}", started.elapsed());
    println!(
        "{}",
        serde_json::to_string_pretty(&report).expect("json report")
    );
    assert!(report.within_budget(), "{:?}", report.checks);

    // Images to look at: decoded textures, the raw bakes and two software renders of LOD0.
    let looks = dir.join("looks");
    std::fs::create_dir_all(&looks).expect("looks folder");
    for texture in &report.textures {
        let image = decoded(&root, &texture.path);
        std::fs::write(
            looks.join(format!("{}.png", texture.role)),
            common::png(&image),
        )
        .expect("png");
    }
    let size = report.textures[0].size;
    for (name, file, size) in [
        ("baked_normal", "ferro_mat_0_normal.f32", size),
        ("baked_ao", "ferro_mat_0_ao.f32", ao_size(size)),
    ] {
        let bytes = std::fs::read(dir.join("work").join(file)).expect("raw map");
        let map = read_raw_map(&bytes, size, size).expect("map");
        let image = map.to_rgba8(ferro_assets::ColorSpace::Linear);
        std::fs::write(looks.join(format!("{name}.png")), common::png(&image)).expect("png");
    }
    let output = load_gltf_file(&root.resolve(&report.outputs[0].path).expect("written"))
        .expect("output glb");
    let albedo = decoded(&root, &report.textures[0].path);
    for (name, side) in [("render_front", false), ("render_side", true)] {
        let image = render(&output.meshes[0], &albedo, side, 512);
        std::fs::write(looks.join(format!("{name}.png")), common::png(&image)).expect("png");
    }
    println!("images written to {}", looks.display());
}

/// Level 0 of a BC7 or BC5 KTX2 decoded to RGBA8 (for BC5, Z is rebuilt into blue).
fn decoded(root: &ContentRoot, path: &AssetPath) -> Rgba8Image {
    let texture = read_ktx2(&root.read(path).expect("read")).expect("ktx2");
    let (width, height) = (texture.width, texture.height);
    let bc5 = texture.format == TextureFormat::Bc5RgUnorm;
    let variant = if bc5 {
        CompressionVariant::BC5
    } else {
        CompressionVariant::BC7(BC7Settings::opaque_basic())
    };
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    decompress_blocks_as_rgba8(variant, width, height, &texture.mips[0], &mut rgba);
    if bc5 {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let x = f32::from(pixel[0]) / 127.5 - 1.0;
            let y = f32::from(pixel[1]) / 127.5 - 1.0;
            let z = (1.0 - x * x - y * y).max(0.0).sqrt();
            pixel[2] = ((z * 0.5 + 0.5) * 255.0).round() as u8;
            pixel[3] = 255;
        }
    }
    Rgba8Image::new(width, height, rgba).expect("decoded image")
}

/// A tiny orthographic software render of `mesh` with `albedo` and one directional light,
/// from the front (looking along -Z) or the side (along -X): a way to look at an import
/// before the renderer's contact sheet exists.
fn render(mesh: &Mesh, albedo: &Rgba8Image, side: bool, size: u32) -> Rgba8Image {
    let project = |p: [f32; 3]| if side { [-p[2], p[1], p[0]] } else { p };
    let (min, max) = mesh.bounds().expect("bounds");
    let extent = (0..3).map(|i| max[i] - min[i]).fold(0.0f32, f32::max) * 1.1;
    let center = project([0, 1, 2].map(|i| (min[i] + max[i]) * 0.5));
    let n = size as usize;
    let screen = |p: [f32; 3]| {
        let q = project(p);
        [
            ((q[0] - center[0]) / extent + 0.5) * size as f32,
            (0.5 - (q[1] - center[1]) / extent) * size as f32,
            q[2],
        ]
    };
    let light = project([0.4, 0.6, 0.7].map(|c: f32| c / 1.0247));
    let (width, height) = (albedo.width() as usize, albedo.height() as usize);
    let mut depth = vec![f32::MIN; n * n];
    let mut color = vec![[40u8, 44, 52, 255]; n * n];
    for primitive in &mesh.primitives {
        let data = &primitive.data;
        for triangle in data.indices.as_chunks::<3>().0 {
            let v = triangle.map(|i| i as usize);
            let s = v.map(|i| screen(data.positions[i]));
            let area = (s[1][0] - s[0][0]) * (s[2][1] - s[0][1])
                - (s[1][1] - s[0][1]) * (s[2][0] - s[0][0]);
            if area.abs() < 1e-12 {
                continue;
            }
            let lo = |axis: usize| s.iter().map(|p| p[axis]).fold(f32::MAX, f32::min);
            let hi = |axis: usize| s.iter().map(|p| p[axis]).fold(f32::MIN, f32::max);
            let (x0, x1) = (
                lo(0).floor().max(0.0) as usize,
                (hi(0).ceil() as usize).min(n),
            );
            let (y0, y1) = (
                lo(1).floor().max(0.0) as usize,
                (hi(1).ceil() as usize).min(n),
            );
            for y in y0..y1 {
                for x in x0..x1 {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let edge = |a: [f32; 3], b: [f32; 3]| {
                        ((a[0] - px) * (b[1] - py) - (a[1] - py) * (b[0] - px)) / area
                    };
                    let w = [edge(s[1], s[2]), edge(s[2], s[0]), edge(s[0], s[1])];
                    if w.iter().any(|&w| w < 0.0) {
                        continue;
                    }
                    let z = w[0] * s[0][2] + w[1] * s[1][2] + w[2] * s[2][2];
                    let at = y * n + x;
                    if z <= depth[at] {
                        continue;
                    }
                    depth[at] = z;
                    let blend = |values: &[[f32; 3]], c: usize| {
                        w[0] * values[v[0]][c] + w[1] * values[v[1]][c] + w[2] * values[v[2]][c]
                    };
                    let normal = project([0, 1, 2].map(|c| blend(&data.normals, c)));
                    let length = normal.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-6);
                    let dot: f32 = (0..3).map(|c| normal[c] * light[c]).sum::<f32>() / length;
                    let lit = 0.3 + 0.7 * dot.max(0.0);
                    let uv = [0, 1].map(|c| {
                        w[0] * data.uvs[v[0]][c]
                            + w[1] * data.uvs[v[1]][c]
                            + w[2] * data.uvs[v[2]][c]
                    });
                    let tx = ((uv[0].rem_euclid(1.0) * width as f32) as usize).min(width - 1);
                    let ty = ((uv[1].rem_euclid(1.0) * height as f32) as usize).min(height - 1);
                    let texel = &albedo.pixels()[(ty * width + tx) * 4..][..3];
                    color[at] = [
                        (f32::from(texel[0]) * lit) as u8,
                        (f32::from(texel[1]) * lit) as u8,
                        (f32::from(texel[2]) * lit) as u8,
                        255,
                    ];
                }
            }
        }
    }
    Rgba8Image::new(size, size, color.concat()).expect("render")
}
