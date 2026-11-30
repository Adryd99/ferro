//! The style reference scene as a content file (design §2, ADR-0106, ADR-0202):
//! `games/angle_trainer/content/scenes/style_reference.ron` with its materials and the files
//! generated from `ferro_render::reference` (textures and sky in KTX2, meshes in a GLB).
//!
//! - `write_style_reference_files` (ignored) writes the generated files. Run it in WSL, where
//!   the renderer's goldens are rendered (the generator uses the standard library's `sin`,
//!   `powf` and `acos`, whose last bit may differ between platforms):
//!   `cargo test -p ferro_cli --test style_reference -- --ignored write_style_reference_files`.
//! - The other tests check, without a GPU, that the files still are the code's (within a
//!   tolerance far below anything visible: ±1 on 8-bit channels, 1e-5 on meshes, 1 % on the
//!   HDR sky, whose sun disc edge amplifies the last bit of `acos`), that the scene has the
//!   code's cameras, lights, sun and sky, and that the trainer's goldens of the scene that the
//!   exposure of the game's look leaves alone (the `ao`, `shadow_cascades` and
//!   `light_clusters` views) match the renderer's own goldens within the tolerance of ADR-0070.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use ferro_assets::{
    MeshData, Model, TextureData, TextureFormat, load_gltf, read_ktx2, write_glb, write_ktx2,
};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, ContentRoot, Transform};
use ferro_render::reference::{self, ReferenceTextures};
use ferro_render::{Light, procedural};
use ferro_scene::SceneData;
use ferro_testkit::{ImageTolerance, compare_images};

/// The generated files, relative to the content folder.
const GENERATED: &str = "processed/style_reference";

/// The scene file.
const SCENE: &str = "scenes/style_reference.ron";

/// The trainer's content folder.
fn content() -> PathBuf {
    common::trainer_content()
}

/// The textures of the scene with their file names, as `reference::textures()` makes them.
fn textures() -> Vec<(&'static str, TextureData)> {
    let ReferenceTextures {
        floor,
        floor_normal,
        wall,
        letter,
        crate_planks,
        sign,
    } = reference::textures();
    vec![
        ("floor_albedo", floor),
        ("floor_normal", floor_normal),
        ("wall_albedo", wall),
        ("letter_albedo", letter),
        ("crate_albedo", crate_planks),
        ("sign_albedo", sign),
        ("sky", reference::sky_image(reference::SKY_WIDTH)),
    ]
}

/// Wall height and thickness of `reference::build`, in meters.
const WALL: (f32, f32) = (3.6, 0.4);

/// The meshes of `reference::build` that are not unit primitives, by name, with the tangents
/// the renderer generates on upload (the glTF reader keeps a file's tangents).
fn meshes() -> Vec<(&'static str, MeshData)> {
    let (height, thickness) = WALL;
    let block = |x: f32, y: f32, z: f32| procedural::block(Vec3::new(x, y, z));
    let mut meshes = vec![
        ("wall_long", block(16.0, height, thickness)),
        ("wall_side", block(thickness, height, 12.4)),
        ("wall_inner", block(thickness, height, 4.0)),
        ("wall_east", block(thickness, height, 6.0)),
        ("cover", block(2.4, 1.0, 0.6)),
        ("barrel", procedural::cylinder(0.35, 1.0, 32)),
        ("pipe", procedural::cylinder(0.06, 1.0, 16)),
        ("capsule", procedural::capsule(0.32, 1.16, 32, 12)),
    ];
    for (_, mesh) in &mut meshes {
        mesh.tangents = ferro_render::generate_tangents(mesh);
    }
    meshes
}

/// The model of [`meshes`]: one named mesh and one node per mesh.
fn model() -> Model {
    let meshes = meshes();
    Model {
        nodes: meshes
            .iter()
            .enumerate()
            .map(|(index, (name, _))| ferro_assets::Node {
                name: Some((*name).to_owned()),
                mesh: Some(index),
                children: Vec::new(),
                transform: Transform::IDENTITY,
            })
            .collect(),
        scene: (0..meshes.len()).collect(),
        meshes: meshes
            .into_iter()
            .map(|(name, data)| ferro_assets::Mesh {
                name: Some(name.to_owned()),
                primitives: vec![ferro_assets::Primitive {
                    data,
                    material: None,
                }],
            })
            .collect(),
        materials: Vec::new(),
        images: Vec::new(),
        ignored: Default::default(),
    }
}

/// The bytes of a generated file, with an actionable failure for a Git LFS pointer.
fn read_generated(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path).unwrap_or_else(|error| {
        panic!(
            "cannot read `{}` ({error}): regenerate it with `cargo test -p ferro_cli --test \
             style_reference -- --ignored write_style_reference_files` in WSL",
            path.display()
        )
    });
    assert!(
        !bytes.starts_with(b"version https://git-lfs"),
        "`{}` is a Git LFS pointer: fetch the files with `git lfs pull`",
        path.display()
    );
    bytes
}

#[test]
#[ignore = "writes the generated files of the style reference scene; run it in WSL (ADR-0202)"]
fn write_style_reference_files() {
    let dir = content().join(GENERATED);
    fs::create_dir_all(&dir).expect("the folder of the generated files");
    for (name, texture) in textures() {
        let bytes = write_ktx2(&texture).expect("a KTX2 file");
        fs::write(dir.join(format!("{name}.ktx2")), bytes).expect("write the texture");
    }
    let glb = write_glb(&model()).expect("a GLB file");
    fs::write(dir.join("meshes.glb"), glb).expect("write the meshes");
}

/// Whether two 8-bit channels differ by at most one step.
fn close_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 1)
}

/// The largest difference between two arrays of little-endian `f32`, relative to the larger
/// value (at least 1); infinite for arrays of different lengths.
fn float_difference(a: &[u8], b: &[u8]) -> f32 {
    let floats = |bytes: &[u8]| -> Vec<f32> {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect()
    };
    let (a, b) = (floats(a), floats(b));
    if a.len() != b.len() {
        return f32::INFINITY;
    }
    a.iter()
        .zip(&b)
        .map(|(x, y)| (x - y).abs() / x.abs().max(y.abs()).max(1.0))
        .fold(0.0, f32::max)
}

#[test]
fn the_generated_textures_and_sky_are_the_codes() {
    let dir = content().join(GENERATED);
    for (name, expected) in textures() {
        let path = dir.join(format!("{name}.ktx2"));
        let found = read_ktx2(&read_generated(&path)).expect("a KTX2 texture");
        assert_eq!(
            (found.width, found.height, found.format, found.mips.len()),
            (
                expected.width,
                expected.height,
                expected.format,
                expected.mips.len()
            ),
            "{name}"
        );
        for (level, (a, b)) in found.mips.iter().zip(&expected.mips).enumerate() {
            if expected.format == TextureFormat::Rgba32Float {
                // The steep edge of the sun disc turns a last-bit difference of `acos` between
                // platforms into a few parts per thousand (3e-3 between Windows and Linux).
                let difference = float_difference(a, b);
                assert!(
                    difference <= 1e-2,
                    "{name}: mip {level} differs from the code by {difference:e} (relative)"
                );
            } else {
                assert!(
                    close_bytes(a, b),
                    "{name}: mip {level} differs from the code"
                );
            }
        }
    }
}

#[test]
fn the_generated_meshes_are_the_codes_with_their_tangents() {
    let path = content().join(GENERATED).join("meshes.glb");
    let model = load_gltf(&read_generated(&path), &mut |file| {
        Err(format!("no external file `{file}`"))
    })
    .expect("a GLB model");
    let close = |a: &[f32], b: &[f32]| {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1e-5)
    };
    for (name, expected) in meshes() {
        let mesh = model
            .meshes
            .iter()
            .find(|mesh| mesh.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("no mesh `{name}` in {}", path.display()));
        assert_eq!(mesh.primitives.len(), 1, "{name}");
        let found = &mesh.primitives[0].data;
        assert_eq!(found.indices, expected.indices, "{name}");
        assert!(
            close(
                found.positions.as_flattened(),
                expected.positions.as_flattened()
            ),
            "{name}"
        );
        assert!(
            close(
                found.normals.as_flattened(),
                expected.normals.as_flattened()
            ),
            "{name}"
        );
        assert!(
            close(found.uvs.as_flattened(), expected.uvs.as_flattened()),
            "{name}"
        );
        assert!(
            close(
                found.tangents.as_flattened(),
                expected.tangents.as_flattened()
            ),
            "{name}: the renderer's tangents, not MikkTSpace ones"
        );
    }
}

/// The style reference scene loaded with the trainer's types.
fn scene() -> SceneData {
    let root = ContentRoot::new(content());
    let path = AssetPath::parse(SCENE).expect("a content path");
    ferro_scene::load_scene(&root, &angle_trainer::GAME.registry(), &path)
        .unwrap_or_else(|error| panic!("{SCENE} does not load: {:?}", error.diagnostics))
}

/// The world transform of the entity `name` of `scene`.
fn transform(scene: &SceneData, name: &str) -> Transform {
    scene
        .entities
        .iter()
        .find(|entity| entity.name == name)
        .map(|entity| entity.world)
        .unwrap_or_else(|| panic!("{SCENE} has no entity `{name}`"))
}

/// The component `component` of the entity `name` of `scene`, as JSON.
fn component(scene: &SceneData, name: &str, component: &str) -> serde_json::Value {
    scene
        .entities
        .iter()
        .find(|entity| entity.name == name)
        .and_then(|entity| entity.components.get(component).cloned())
        .unwrap_or_else(|| panic!("`{name}` has no `{component}`"))
}

/// The `color` of a light component, as the renderer reads it.
fn rgb(json: &serde_json::Value) -> [f32; 3] {
    serde_json::from_value(json["color"].clone()).expect("a color")
}

#[test]
fn the_scene_has_the_codes_cameras_lights_sun_and_sky() {
    let scene = scene();
    for camera in reference::cameras() {
        let name = format!("cam_{}", camera.name);
        let found = transform(&scene, &name);
        let expected = camera.camera.transform;
        assert_eq!(found.translation, expected.translation, "{name}");
        assert!(
            found.forward().abs_diff_eq(expected.forward(), 1e-6)
                && found.up().abs_diff_eq(expected.up(), 1e-6),
            "{name}: forward {} up {}, expected {} {}",
            found.forward(),
            found.up(),
            expected.forward(),
            expected.up()
        );
        let fov = component(&scene, &name, "Camera")["fov_y_degrees"].as_f64();
        assert_eq!(fov, Some(f64::from(camera.camera.fov_y_degrees)), "{name}");
    }
    assert_eq!(
        component(&scene, "cam_overview", "Camera")["primary"],
        true,
        "the first camera of the code is the default one"
    );
    for light in reference::lights() {
        match light {
            Light::Point(point) => {
                let found = transform(&scene, "lamp_warm_light");
                assert_eq!(found.translation, point.position);
                let json = component(&scene, "lamp_warm_light", "PointLight");
                assert_eq!(json["intensity"].as_f64(), Some(f64::from(point.intensity)));
                assert_eq!(json["range"].as_f64(), Some(f64::from(point.range)));
                assert_eq!(rgb(&json), point.color);
            }
            Light::Spot(spot) => {
                let found = transform(&scene, "spot_light");
                assert_eq!(found.translation, spot.position);
                let direction = spot.direction.normalize();
                assert!(
                    found.forward().abs_diff_eq(direction, 1e-6),
                    "{} vs {direction}",
                    found.forward()
                );
                let json = component(&scene, "spot_light", "SpotLight");
                assert_eq!(json["intensity"].as_f64(), Some(f64::from(spot.intensity)));
                assert_eq!(
                    json["outer_angle_degrees"].as_f64(),
                    Some(f64::from(spot.outer_angle_degrees))
                );
                assert_eq!(
                    json["inner_angle_degrees"].as_f64(),
                    Some(f64::from(spot.inner_angle_degrees))
                );
                assert_eq!(rgb(&json), spot.color);
            }
        }
    }
    let environment = &scene.environment;
    let sun = reference::sun();
    assert_eq!(environment.sun.direction, sun.direction.to_array());
    assert_eq!(
        (environment.sun.color, environment.sun.intensity),
        (sun.color, sun.intensity)
    );
    let sky = reference::sky_colors();
    assert_eq!(
        (
            environment.sky.zenith,
            environment.sky.horizon,
            environment.sky.ground,
            environment.sky.intensity
        ),
        (sky.zenith, sky.horizon, sky.ground, sky.intensity)
    );
    assert_eq!(
        environment.sky_hdri.as_ref().map(ToString::to_string),
        Some(format!("{GENERATED}/sky.ktx2"))
    );
}

/// The renderer's golden of the trainer's golden `file`: `cam_overview-ao_0.png` is
/// `overview-ao_0.png`.
fn renderer_golden(file: &str) -> PathBuf {
    let name = file.strip_prefix("cam_").unwrap_or(file);
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ferro_render/content/golden")
        .join(reference::SCENE)
        .join(name)
}

/// The trainer's goldens of the scene that the exposure of the style changes: the final image of
/// the four cameras and the `lighting` view (the tonemap pass applies the exposure to the final
/// view and the light views, and none to the other diagnostic views, ADR-0024).
fn exposed(file: &str) -> bool {
    !file.contains('-') || file.ends_with("-lighting_0.png")
}

#[test]
fn the_trainer_goldens_of_the_scene_match_the_renderers() {
    let style = fs::read_to_string(content().join("style/default.ron")).expect("the style");
    let style = ferro_render::Style::parse(&style, "style/default.ron").expect("a style");
    // The scene shows the game's look (ADR-0202). Since the look pass of M9 (2026-11-30) the
    // trainer's style is the engine's default look of the renderer's goldens but for the
    // exposure, -0.8 EV: the views the exposure changes have the trainer's own references,
    // compared by `ferro golden`; the others still are the renderer's images.
    let default = ferro_render::Style::default();
    assert_eq!(
        ferro_render::Style {
            exposure_ev: default.exposure_ev,
            ..style.clone()
        },
        default,
        "the trainer's look differs from the engine's default look of the renderer's goldens in \
         more than the exposure: decide again which views of the style reference stay the \
         renderer's (this test and ADR-0202)"
    );
    assert_eq!(
        style.exposure_ev, -0.8,
        "the exposure of the look pass of M9"
    );
    let dir = content().join("golden").join(reference::SCENE);
    let mut files: Vec<String> = fs::read_dir(&dir)
        .expect("the goldens of the style reference")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".png"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 8, "four cameras and four views: {files:?}");
    let unexposed: Vec<&String> = files.iter().filter(|file| !exposed(file)).collect();
    assert_eq!(
        unexposed,
        [
            "cam_overview-ao_0.png",
            "cam_overview-light_clusters_0.png",
            "cam_overview-shadow_cascades_0.png"
        ],
        "the views without exposure"
    );
    for file in unexposed {
        let ours = ferro_testkit::image_io::load_rgba(&dir.join(file)).expect("a golden");
        let theirs =
            ferro_testkit::image_io::load_rgba(&renderer_golden(file)).expect("the renderer's");
        let comparison =
            compare_images(&theirs, &ours, &ImageTolerance::default()).expect("same size");
        assert!(
            comparison.result.passed,
            "{file}: {} pixels above ΔE 2.3 (max ΔE {:.2}) against the renderer's golden",
            comparison.result.differing_pixels, comparison.result.max_delta_e
        );
    }
}
