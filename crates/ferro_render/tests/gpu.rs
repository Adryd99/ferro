//! GPU tests of the renderer: small offscreen frames checked by pixel properties (not golden
//! images, see `ferro_testkit`). Without a usable adapter every test writes `skipped ...` on
//! the process stderr and passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

use std::cell::Cell;
use std::fmt::Display;
use std::io::Write;

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::Transform;
use ferro_core::math::{Mat3, Mat4, Quat, Vec3};
use ferro_render::{
    AdapterRequest, Camera, DebugView, FrameOutput, Gpu, MaterialDesc, MaterialHandle,
    MaterialModel, MeshHandle, RenderError, RenderInstance, RenderScene, RenderSettings, Renderer,
    Sky, StyleParams, Sun, TextureUploadError, Tonemapper, demo, procedural, wgpu,
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures (CI jobs with lavapipe); `0`,
/// `false`, empty or unset keeps them; anything else is a mistake worth failing on.
fn gpu_required() -> bool {
    match std::env::var("FERRO_GPU_REQUIRE") {
        Err(std::env::VarError::NotPresent) => false,
        Ok(value) => match value.trim() {
            "1" | "true" => true,
            "" | "0" | "false" => false,
            other => {
                panic!("FERRO_GPU_REQUIRE must be 1, true, 0, false or empty, found `{other}`")
            }
        },
        Err(err) => panic!("FERRO_GPU_REQUIRE: {err}"),
    }
}

/// Reports what a test could not check on this machine. The line goes straight to the process
/// stderr: libtest captures `println!` of passing tests, so a skip would look like a pass.
fn report_skip(reason: &dyn Display) {
    let test = std::thread::current()
        .name()
        .unwrap_or("a GPU test")
        .to_owned();
    // A failed write to stderr has nowhere else to go.
    let _ = writeln!(std::io::stderr(), "skipped {test}: {reason}");
}

/// Skips a test that found no usable adapter, or fails it if `FERRO_GPU_REQUIRE` is set.
fn no_adapter(err: &RenderError) {
    assert!(
        !gpu_required(),
        "FERRO_GPU_REQUIRE is set, but no adapter is usable: {err}"
    );
    report_skip(err);
}

/// A renderer on the adapter chosen by the environment, or `None` (after reporting the skip)
/// if the machine has no usable adapter.
fn renderer() -> Option<Renderer> {
    match Gpu::new(&AdapterRequest::from_env()) {
        Ok(gpu) => Some(Renderer::new(gpu).expect("renderer on a working adapter")),
        Err(err) if err.is_no_adapter() => {
            no_adapter(&err);
            None
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    }
}

/// Settings that store linear colors as they are (no tonemapping curve): exact values.
fn linear() -> RenderSettings {
    RenderSettings {
        tonemapper: Tonemapper::None,
        ..RenderSettings::default()
    }
}

fn unlit(renderer: &mut Renderer, rgb: [f32; 3]) -> MaterialHandle {
    renderer
        .add_material(
            "test/unlit",
            &MaterialDesc::solid(MaterialModel::Unlit, rgb),
        )
        .expect("material")
}

/// An unlit material emitting `radiance` (HDR values allowed).
fn emitter(renderer: &mut Renderer, radiance: [f32; 3]) -> MaterialHandle {
    renderer
        .add_material(
            "test/emitter",
            &MaterialDesc {
                emissive: radiance,
                ..MaterialDesc::solid(MaterialModel::Unlit, [0.0; 3])
            },
        )
        .expect("material")
}

fn lit(renderer: &mut Renderer, desc: MaterialDesc) -> MaterialHandle {
    renderer.add_material("test/lit", &desc).expect("material")
}

fn instance(mesh: MeshHandle, material: MaterialHandle, transform: Transform) -> RenderInstance {
    RenderInstance {
        mesh,
        material,
        transform: transform.matrix(),
    }
}

fn scene(eye: Vec3, target: Vec3, instances: Vec<RenderInstance>) -> RenderScene {
    RenderScene {
        camera: Camera {
            fov_y_degrees: 50.0,
            ..Camera::look_at(eye, target)
        },
        instances,
        ..RenderScene::default()
    }
}

/// Pixel (column, row) where `point` appears in a `WIDTH` x `HEIGHT` frame of `scene`.
fn pixel_of(scene: &RenderScene, point: Vec3) -> (u32, u32) {
    let clip = scene.camera.view_projection(WIDTH as f32 / HEIGHT as f32) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = (ndc.x * 0.5 + 0.5) * WIDTH as f32;
    let y = (0.5 - ndc.y * 0.5) * HEIGHT as f32;
    (x as u32, y as u32)
}

/// sRGB byte of a linear value, as an sRGB render target stores it.
fn srgb_byte(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let v = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

/// Byte a debug view stores for a unit vector component `n`.
fn normal_byte(n: f32) -> u8 {
    ((n * 0.5 + 0.5) * 255.0).round() as u8
}

/// Rec. 709 luminance of a pixel's bytes (for comparisons only).
fn luma(pixel: [u8; 4]) -> f32 {
    0.2126 * f32::from(pixel[0]) + 0.7152 * f32::from(pixel[1]) + 0.0722 * f32::from(pixel[2])
}

#[track_caller]
fn assert_rgb_near(actual: [u8; 4], expected: [u8; 3], tolerance: u8) {
    let close = actual[..3]
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance);
    assert!(
        close,
        "pixel {actual:?}, expected {expected:?} ± {tolerance}"
    );
}

/// AgX as in `shaders/tonemap.wgsl` (ADR-0024): display-referred linear output.
fn agx_reference(color: [f32; 3]) -> [f32; 3] {
    let inset = Mat3::from_cols_array_2d(&[
        [0.842_479_06, 0.042_328_24, 0.042_375_655],
        [0.078_433_6, 0.878_468_6, 0.078_433_6],
        [0.079_223_74, 0.079_166_13, 0.879_143],
    ]);
    let outset = Mat3::from_cols_array_2d(&[
        [1.196_879, -0.052_896_85, -0.052_971_635],
        [-0.098_020_88, 1.151_903_1, -0.098_043_45],
        [-0.099_029_74, -0.098_961_18, 1.151_073_7],
    ]);
    let (min_ev, max_ev) = (-12.473_93_f32, 4.026_069_f32);
    let encoded = (inset * Vec3::from(color))
        .to_array()
        .map(|v| (v.max(1e-10).log2().clamp(min_ev, max_ev) - min_ev) / (max_ev - min_ev));
    let curve = encoded.map(|x| {
        let (x2, x4) = (x * x, x * x * x * x);
        15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x
            - 0.00232
    });
    (outset * Vec3::from(curve))
        .to_array()
        .map(|v| v.max(0.0).powf(2.2))
}

/// ACES fitted as in `shaders/tonemap.wgsl` (Stephen Hill's fit, matrices listed by rows).
fn aces_reference(color: [f32; 3]) -> [f32; 3] {
    let to_aces = Mat3::from_cols_array_2d(&[
        [0.59719, 0.35458, 0.04823],
        [0.07600, 0.90834, 0.01566],
        [0.02840, 0.13383, 0.83777],
    ])
    .transpose();
    let from_aces = Mat3::from_cols_array_2d(&[
        [1.60475, -0.53108, -0.07367],
        [-0.10208, 1.10813, -0.00605],
        [-0.00327, -0.07276, 1.07602],
    ])
    .transpose();
    let v = to_aces * Vec3::from(color);
    let a = v * (v + 0.024_578_6) - 0.000_090_537;
    let b = v * (0.983_729 * v + 0.432_951) + 0.238_081;
    (from_aces * (a / b)).to_array().map(|c| c.clamp(0.0, 1.0))
}

#[test]
fn objects_cover_the_background() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let red = unlit(&mut renderer, [1.0, 0.0, 0.0]);
    let background = [0.3, 0.45, 0.7];
    let scene = RenderScene {
        sky: Sky::uniform(background),
        ..scene(
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::ZERO,
            vec![instance(cube, red, Transform::IDENTITY)],
        )
    };
    let capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let image = &capture.image;
    assert_eq!((image.width(), image.height()), (WIDTH, HEIGHT));
    assert_rgb_near(image.pixel(WIDTH / 2, HEIGHT / 2), [255, 0, 0], 1);
    for (x, y) in [
        (0, 0),
        (WIDTH - 1, 0),
        (0, HEIGHT - 1),
        (WIDTH - 1, HEIGHT - 1),
    ] {
        assert_rgb_near(image.pixel(x, y), background.map(srgb_byte), 1);
    }
    assert_eq!(image.pixel(WIDTH / 2, HEIGHT / 2)[3], 255, "opaque");
    let metrics = &capture.info.metrics;
    // One mesh draw plus the sky and tonemap fullscreen triangles.
    assert_eq!(
        (metrics.draw_calls, metrics.instances, metrics.triangles),
        (3, 1, 14)
    );
    let opaque = metrics.pass("opaque").expect("opaque pass");
    assert_eq!((opaque.draw_calls, opaque.triangles), (1, 12));
}

#[test]
fn depth_test_keeps_the_nearest_surface_in_any_draw_order() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    // Batches are drawn in material order: (red, green) draws far first, (green, red) near
    // first.
    let red_first = unlit(&mut renderer, [1.0, 0.0, 0.0]);
    let green_second = unlit(&mut renderer, [0.0, 1.0, 0.0]);
    let green_first = unlit(&mut renderer, [0.0, 1.0, 0.0]);
    let red_second = unlit(&mut renderer, [1.0, 0.0, 0.0]);
    let near = Transform::from_translation(Vec3::new(0.0, 0.0, 1.0)).with_scale(Vec3::splat(0.5));
    let far = Transform::from_translation(Vec3::new(0.0, 0.0, -1.0)).with_scale(Vec3::splat(2.0));
    for (near_material, far_material) in [(green_second, red_first), (green_first, red_second)] {
        let scene = scene(
            Vec3::new(0.0, 0.0, 4.0),
            Vec3::ZERO,
            vec![
                instance(cube, far_material, far),
                instance(cube, near_material, near),
            ],
        );
        let capture = renderer
            .capture(&scene, &linear(), WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(capture.image.pixel(WIDTH / 2, HEIGHT / 2), [0, 255, 0], 1);
        // Beside the small near cube the far one shows.
        assert_rgb_near(
            capture.image.pixel(WIDTH / 2 + 30, HEIGHT / 2),
            [255, 0, 0],
            1,
        );
        assert_eq!(
            capture.info.metrics.pass("opaque").map(|p| p.draw_calls),
            Some(2)
        );
    }
}

#[test]
fn equal_mesh_and_material_share_one_instanced_draw_call() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let red = unlit(&mut renderer, [1.0, 0.0, 0.0]);
    let background = [0.0, 0.0, 0.3];
    // Three cubes in a row, each with its own transform (the middle one smaller and turned).
    let transforms = [
        Transform::from_translation(Vec3::new(-1.5, 0.0, 0.0)),
        Transform::from_rotation(Quat::from_rotation_y(0.5)).with_scale(Vec3::splat(0.6)),
        Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)),
    ];
    let instances = transforms
        .iter()
        .map(|&transform| instance(cube, red, transform))
        .collect();
    let scene = RenderScene {
        sky: Sky::uniform(background),
        ..scene(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, instances)
    };
    let capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let metrics = &capture.info.metrics;
    let opaque = metrics.pass("opaque").expect("opaque pass");
    assert_eq!(
        (opaque.draw_calls, metrics.instances, opaque.triangles),
        (1, 3, 36)
    );
    // Every instance is drawn at its own place, with background between them.
    for transform in &transforms {
        let (x, y) = pixel_of(&scene, transform.translation);
        assert_rgb_near(capture.image.pixel(x, y), [255, 0, 0], 1);
    }
    for gap in [-0.67, 0.67, 2.7] {
        let (x, y) = pixel_of(&scene, Vec3::new(gap, 0.0, 0.0));
        assert_rgb_near(capture.image.pixel(x, y), background.map(srgb_byte), 1);
    }
}

#[test]
fn lit_side_is_brighter_than_the_shadowed_side() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let gray = lit(
        &mut renderer,
        MaterialDesc {
            roughness_scale: 0.8,
            ..MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3])
        },
    );
    // The sun shines from +X and a little from above: +X faces it, +Y gets it at a grazing
    // angle, +Z only receives the ambient light.
    let mut scene = scene(
        Vec3::new(2.5, 2.0, 3.0),
        Vec3::ZERO,
        vec![instance(cube, gray, Transform::IDENTITY)],
    );
    scene.sun = Sun {
        direction: Vec3::new(-1.0, -0.3, 0.0),
        ..Sun::default()
    };
    let faces = [Vec3::X, Vec3::Y, Vec3::Z].map(|n| pixel_of(&scene, n * 0.5));
    let capture = renderer
        .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
        .expect("capture");
    let [sunlit, grazing, shadowed] = faces.map(|(x, y)| luma(capture.image.pixel(x, y)));
    assert!(
        sunlit > grazing && grazing > shadowed,
        "luminance +X {sunlit}, +Y {grazing}, +Z {shadowed}"
    );
    assert!(sunlit - shadowed > 40.0, "{sunlit} vs {shadowed}");
    assert!(
        shadowed > 30.0,
        "the ambient light keeps shadows readable: {shadowed}"
    );

    // Without sun the lit face falls back to the ambient level of the shadowed one.
    scene.sun.intensity = 0.0;
    let dark = renderer
        .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
        .expect("capture");
    let [x_face, _, z_face] = faces.map(|(x, y)| luma(dark.image.pixel(x, y)));
    assert!((x_face - z_face).abs() < 3.0, "{x_face} vs {z_face}");
}

#[test]
fn unlit_materials_ignore_the_lights() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let orange = unlit(&mut renderer, [0.8, 0.4, 0.1]);
    let mut scene = scene(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        vec![instance(cube, orange, Transform::IDENTITY)],
    );
    let bright = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    scene.sun.intensity = 0.0;
    scene.ambient.intensity = 0.0;
    let dark = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let center = (WIDTH / 2, HEIGHT / 2);
    assert_eq!(
        bright.image.pixel(center.0, center.1),
        dark.image.pixel(center.0, center.1)
    );
    assert_rgb_near(
        dark.image.pixel(center.0, center.1),
        [0.8, 0.4, 0.1].map(srgb_byte),
        1,
    );
}

#[test]
fn sky_goes_from_ground_through_horizon_to_zenith() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sky = Sky {
        zenith: [0.0, 0.1, 0.9],
        horizon: [0.8, 0.8, 0.8],
        ground: [0.3, 0.2, 0.1],
        intensity: 1.0,
    };
    // Looking at the horizon with a 90° vertical field of view: the top row is 45° up.
    let scene = RenderScene {
        camera: Camera {
            fov_y_degrees: 90.0,
            ..Camera::look_at(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 1.0, -1.0))
        },
        sky,
        ..RenderScene::default()
    };
    let capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let image = &capture.image;
    let center_x = WIDTH / 2;
    assert_rgb_near(
        image.pixel(center_x, HEIGHT / 2),
        sky.horizon.map(srgb_byte),
        3,
    );
    assert_rgb_near(
        image.pixel(center_x, HEIGHT - 1),
        sky.ground.map(srgb_byte),
        1,
    );
    let top = image.pixel(center_x, 0);
    assert!(
        top[2] > 200 && top[0] < 100,
        "45° up is almost the zenith color: {top:?}"
    );
    // Blue grows monotonically from the horizon upwards.
    let blues: Vec<u8> = (0..HEIGHT / 2)
        .rev()
        .map(|y| image.pixel(center_x, y)[2])
        .collect();
    assert!(blues.windows(2).all(|w| w[1] >= w[0]), "{blues:?}");
    let reds: Vec<u8> = (0..HEIGHT / 2)
        .rev()
        .map(|y| image.pixel(center_x, y)[0])
        .collect();
    assert!(reds.windows(2).all(|w| w[1] <= w[0]), "{reds:?}");
}

/// Renders `patches` HDR radiances as unlit squares in a 3x3 grid and returns the center pixel
/// of each, for `settings`.
fn render_patches(
    renderer: &mut Renderer,
    patches: &[[f32; 3]],
    settings: &RenderSettings,
) -> Vec<[u8; 4]> {
    assert!(patches.len() <= 9, "a 3x3 grid");
    let plane = renderer
        .add_mesh("test/patch", &procedural::plane(1.0, 1.0))
        .expect("mesh");
    let facing_camera = Quat::from_rotation_x(90f32.to_radians());
    let centers: Vec<Vec3> = (0..patches.len())
        .map(|i| {
            let (column, row) = ((i % 3) as f32 - 1.0, (i / 3) as f32 - 1.0);
            Vec3::new(column * 1.4, -row * 1.4, 0.0)
        })
        .collect();
    let instances = patches
        .iter()
        .zip(&centers)
        .map(|(&radiance, &center)| {
            let material = emitter(renderer, radiance);
            let transform = Transform {
                rotation: facing_camera,
                ..Transform::from_translation(center)
            };
            instance(plane, material, transform)
        })
        .collect();
    let scene = RenderScene {
        sky: Sky::uniform([0.0; 3]),
        ..scene(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, instances)
    };
    let capture = renderer
        .capture(&scene, settings, WIDTH, HEIGHT)
        .expect("capture");
    centers
        .iter()
        .map(|&center| {
            let (x, y) = pixel_of(&scene, center);
            capture.image.pixel(x, y)
        })
        .collect()
}

#[test]
fn tonemappers_follow_their_reference_curves() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let patches = [
        [0.02; 3],
        [0.18; 3],
        [0.5; 3],
        [1.0; 3],
        [2.0; 3],
        [4.0; 3],
        [16.0; 3],
        [2.0, 0.5, 0.1],
        [0.05, 0.3, 1.2],
    ];
    type Curve = fn([f32; 3]) -> [f32; 3];
    let references: [(Tonemapper, Curve); 3] = [
        (Tonemapper::None, |c| c.map(|v| v.clamp(0.0, 1.0))),
        (Tonemapper::Agx, agx_reference),
        (Tonemapper::AcesFitted, aces_reference),
    ];
    for (tonemapper, reference) in references {
        let settings = RenderSettings {
            tonemapper,
            ..RenderSettings::default()
        };
        let pixels = render_patches(&mut renderer, &patches, &settings);
        for (patch, pixel) in patches.iter().zip(&pixels) {
            let expected = reference(*patch).map(srgb_byte);
            assert!(
                pixel[..3]
                    .iter()
                    .zip(expected)
                    .all(|(a, e)| a.abs_diff(e) <= 2),
                "{tonemapper}: radiance {patch:?} gave {pixel:?}, expected {expected:?}"
            );
        }
        // Brighter gray in, brighter out; AgX and ACES never clip 16 to the same as 4.
        let grays: Vec<f32> = pixels[..7].iter().map(|p| luma(*p)).collect();
        assert!(
            grays.windows(2).all(|w| w[1] >= w[0]),
            "{tonemapper}: {grays:?}"
        );
        if tonemapper != Tonemapper::None {
            assert!(grays[6] > grays[5], "{tonemapper} keeps highlight detail");
        }
    }
}

#[test]
fn exposure_scales_radiance_in_stops() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let patches = [[0.25; 3], [1.0; 3]];
    let brighter = RenderSettings {
        exposure_ev: 1.0,
        ..linear()
    };
    let darker = RenderSettings {
        exposure_ev: -1.0,
        ..linear()
    };
    let up = render_patches(&mut renderer, &patches, &brighter);
    let down = render_patches(&mut renderer, &patches, &darker);
    assert_rgb_near(up[0], [srgb_byte(0.5); 3], 1);
    assert_rgb_near(down[1], [srgb_byte(0.5); 3], 1);
    assert_rgb_near(down[0], [srgb_byte(0.125); 3], 1);
}

#[test]
fn msaa_smooths_silhouette_edges() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let white = unlit(&mut renderer, [1.0; 3]);
    // A slanted edge crosses pixels at every coverage.
    let tilted = Transform::from_rotation(Quat::from_rotation_z(0.4));
    let scene = RenderScene {
        sky: Sky::uniform([0.0; 3]),
        ..scene(
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::ZERO,
            vec![instance(cube, white, tilted)],
        )
    };
    let capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let pixels = capture.image.pixels().as_chunks::<4>().0;
    let partial = pixels.iter().filter(|p| p[0] > 20 && p[0] < 235).count();
    let covered = pixels.iter().filter(|p| p[0] >= 235).count();
    assert!(covered > 1000, "the cube is drawn: {covered} pixels");
    assert!(
        partial > 100,
        "edge pixels blend the cube and the background: {partial}"
    );
}

#[test]
fn normals_view_encodes_world_normals() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(1.0, 64, 32))
        .expect("mesh");
    let gray = unlit(&mut renderer, [0.5, 0.5, 0.5]);
    let settings = RenderSettings::with_view(DebugView::Normals);
    let flat = [normal_byte(0.0), normal_byte(0.0), normal_byte(1.0)];

    // Front face of a cube, plain and mirrored: both show +Z.
    let mirrored = Transform::IDENTITY.with_scale(Vec3::new(-1.0, 1.0, 1.0));
    for transform in [Transform::IDENTITY, mirrored] {
        let scene = scene(
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::ZERO,
            vec![instance(cube, gray, transform)],
        );
        let capture = renderer
            .capture(&scene, &settings, WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(capture.image.pixel(WIDTH / 2, HEIGHT / 2), flat, 1);
        assert_rgb_near(capture.image.pixel(2, 2), [0, 0, 0], 0);
    }

    // Top face seen from above: +Y.
    let scene_top = scene(
        Vec3::new(0.0, 3.0, 0.0),
        Vec3::ZERO,
        vec![instance(cube, gray, Transform::IDENTITY)],
    );
    let capture = renderer
        .capture(&scene_top, &settings, WIDTH, HEIGHT)
        .expect("capture");
    let up = [normal_byte(0.0), normal_byte(1.0), normal_byte(0.0)];
    assert_rgb_near(capture.image.pixel(WIDTH / 2, HEIGHT / 2), up, 1);

    // A sphere: normals point right on the right side and up at the top (screen orientation).
    let scene_sphere = scene(
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::ZERO,
        vec![instance(sphere, gray, Transform::IDENTITY)],
    );
    let capture = renderer
        .capture(&scene_sphere, &settings, WIDTH, HEIGHT)
        .expect("capture");
    let image = &capture.image;
    assert_rgb_near(image.pixel(WIDTH / 2, HEIGHT / 2), flat, 4);
    let right = image.pixel(WIDTH / 2 + 40, HEIGHT / 2);
    let top = image.pixel(WIDTH / 2, HEIGHT / 2 - 40);
    assert!(
        right[0] > 180 && right[1].abs_diff(128) <= 4,
        "right side {right:?}"
    );
    assert!(
        top[1] > 180 && top[0].abs_diff(128) <= 4,
        "top side {top:?}"
    );
}

/// A plane facing +Z (the camera) that fills the frame, with U to the right and V down.
fn wall(renderer: &mut Renderer, material: MaterialHandle) -> RenderScene {
    scaled_wall(renderer, material, Vec3::ONE)
}

/// [`wall`] with `scale` applied in the plane's own space (X: along U; -1 mirrors it).
fn scaled_wall(renderer: &mut Renderer, material: MaterialHandle, scale: Vec3) -> RenderScene {
    let plane = renderer
        .add_mesh("test/wall", &procedural::plane(2.0, 2.0))
        .expect("mesh");
    let facing_camera =
        Transform::from_rotation(Quat::from_rotation_x(90f32.to_radians())).with_scale(scale);
    scene(
        Vec3::new(0.0, 0.0, 1.5),
        Vec3::ZERO,
        vec![instance(plane, material, facing_camera)],
    )
}

/// A 4x4 single-color RGBA8 texture.
fn solid_texture(format: TextureFormat, rgba: [u8; 4]) -> TextureData {
    TextureData {
        width: 4,
        height: 4,
        layers: 1,
        cube: false,
        format,
        mips: vec![rgba.repeat(16)],
    }
}

#[test]
fn normal_maps_tilt_along_tangent_and_bitangent() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let settings = RenderSettings::with_view(DebugView::Normals);
    // Tangent-space normals tilted towards +U (right) and towards up in the image (+V up).
    let tilt = 0.5_f32;
    let z = (1.0 - tilt * tilt).sqrt();
    let (red, green) = (
        [normal_byte(tilt), 128, normal_byte(z)],
        [128, normal_byte(tilt), normal_byte(z)],
    );
    // Mirrored along U the image is flipped left to right: +U now points to world -X, while
    // the image's up is still world +Y (the bitangent sign follows the determinant, ADR-0021).
    let plain = Vec3::ONE;
    let mirrored = Vec3::new(-1.0, 1.0, 1.0);
    let cases = [
        (plain, red, [tilt, 0.0, z]),
        (plain, green, [0.0, tilt, z]),
        (mirrored, red, [-tilt, 0.0, z]),
        (mirrored, green, [0.0, tilt, z]),
    ];
    for (scale, encoded, expected) in cases {
        let [r, g, b] = encoded;
        let map = renderer
            .add_texture(
                "test/normal",
                &solid_texture(TextureFormat::Rgba8Unorm, [r, g, b, 255]),
            )
            .expect("texture");
        let material = renderer
            .add_material(
                "test/normal_mapped",
                &MaterialDesc {
                    normal: Some(map),
                    ..MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3])
                },
            )
            .expect("material");
        let scene = scaled_wall(&mut renderer, material, scale);
        let capture = renderer
            .capture(&scene, &settings, WIDTH, HEIGHT)
            .expect("capture");
        let pixel = capture.image.pixel(WIDTH / 2, HEIGHT / 2);
        let close = pixel[..3]
            .iter()
            .zip(expected.map(normal_byte))
            .all(|(a, e)| a.abs_diff(e) <= 3);
        assert!(
            close,
            "scale {scale}, map {encoded:?}: pixel {pixel:?}, expected normal {expected:?}"
        );
    }
}

#[test]
fn albedo_view_shows_upright_textures_times_tint() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (a, b) = ([220, 40, 40], [40, 40, 220]);
    let checker = renderer
        .add_texture("test/checker", &procedural::checker_texture(64, 2, a, b))
        .expect("texture");
    let plain = renderer
        .add_material(
            "test/checker",
            &MaterialDesc {
                albedo: Some(checker),
                ..MaterialDesc::default()
            },
        )
        .expect("material");
    let tinted = renderer
        .add_material(
            "test/tinted",
            &MaterialDesc {
                albedo: Some(checker),
                albedo_tint: [0.5, 1.0, 1.0],
                ..MaterialDesc::default()
            },
        )
        .expect("material");
    let settings = RenderSettings::with_view(DebugView::Albedo);
    let quarter = (WIDTH / 2 - 20, HEIGHT / 2 - 20);
    let scene_plain = wall(&mut renderer, plain);
    let capture = renderer
        .capture(&scene_plain, &settings, WIDTH, HEIGHT)
        .expect("capture");
    // Top-left of the texture at the top-left of the wall, top-right is the other color.
    assert_rgb_near(capture.image.pixel(quarter.0, quarter.1), a, 1);
    assert_rgb_near(capture.image.pixel(WIDTH / 2 + 20, quarter.1), b, 1);

    let scene_tinted = wall(&mut renderer, tinted);
    let capture = renderer
        .capture(&scene_tinted, &settings, WIDTH, HEIGHT)
        .expect("capture");
    let decoded = demo::srgb(a[0], a[1], a[2]);
    let expected = [
        srgb_byte(decoded[0] * 0.5),
        srgb_byte(decoded[1]),
        srgb_byte(decoded[2]),
    ];
    assert_rgb_near(capture.image.pixel(quarter.0, quarter.1), expected, 1);
}

#[test]
fn roughness_and_metallic_views_show_scaled_orm_channels() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let orm = renderer
        .add_texture(
            "test/orm",
            &solid_texture(TextureFormat::Rgba8Unorm, [255, 200, 100, 255]),
        )
        .expect("texture");
    let material = renderer
        .add_material(
            "test/orm",
            &MaterialDesc {
                orm: Some(orm),
                roughness_scale: 0.25,
                metallic_scale: 1.0,
                ..MaterialDesc::default()
            },
        )
        .expect("material");
    let scene = wall(&mut renderer, material);
    for (view, value) in [
        (DebugView::Roughness, 200.0 / 255.0 * 0.25),
        (DebugView::Metallic, 100.0 / 255.0),
    ] {
        let capture = renderer
            .capture(&scene, &RenderSettings::with_view(view), WIDTH, HEIGHT)
            .expect("capture");
        let byte = (value * 255.0_f32).round() as u8;
        assert_rgb_near(capture.image.pixel(WIDTH / 2, HEIGHT / 2), [byte; 3], 1);
    }
}

#[test]
fn lighting_view_ignores_albedo_and_has_a_black_sky() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let red = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.8, 0.1, 0.1]),
    );
    let blue = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.1, 0.1, 0.8]),
    );
    let flat = unlit(&mut renderer, [0.2, 0.9, 0.2]);
    let eye = Vec3::new(2.0, 1.5, 3.0);
    let view = RenderSettings::with_view(DebugView::Lighting);
    let mut pixels = Vec::new();
    for material in [red, blue, flat] {
        let scene = scene(
            eye,
            Vec3::ZERO,
            vec![instance(cube, material, Transform::IDENTITY)],
        );
        let (x, y) = pixel_of(&scene, Vec3::new(0.0, 0.0, 0.5));
        let lighting = renderer
            .capture(&scene, &view, WIDTH, HEIGHT)
            .expect("capture");
        let shaded = renderer
            .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(lighting.image.pixel(1, 1), [0, 0, 0], 0);
        pixels.push((lighting.image.pixel(x, y), shaded.image.pixel(x, y)));
    }
    let [
        (red_light, red_final),
        (blue_light, blue_final),
        (unlit_light, _),
    ] = pixels[..]
    else {
        panic!("three materials");
    };
    assert_rgb_near(red_light, [blue_light[0], blue_light[1], blue_light[2]], 1);
    assert!(red_final[0] > red_final[2] && blue_final[2] > blue_final[0]);
    // Unlit surfaces show white, through the same tonemapper as the final image.
    let white = agx_reference([1.0; 3]).map(srgb_byte);
    assert_rgb_near(unlit_light, white, 2);
}

/// A unit sphere at the origin seen from +Z, lit by a sun travelling along `sun_direction`.
fn sphere_scene(
    renderer: &mut Renderer,
    material: MaterialHandle,
    sun_direction: Vec3,
) -> RenderScene {
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(1.0, 96, 48))
        .expect("mesh");
    let mut scene = RenderScene {
        sky: Sky::uniform([0.0; 3]),
        ..scene(
            Vec3::new(0.0, 0.0, 4.0),
            Vec3::ZERO,
            vec![instance(sphere, material, Transform::IDENTITY)],
        )
    };
    scene.sun.direction = sun_direction;
    scene
}

/// Pixel of `point` on the sphere rendered with `style` (gray, rough, dielectric).
fn styled_sphere_pixel(renderer: &mut Renderer, style: StyleParams, points: &[Vec3]) -> Vec<f32> {
    let material = lit(
        renderer,
        MaterialDesc {
            roughness_scale: 0.9,
            style,
            ..MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3])
        },
    );
    let scene = sphere_scene(renderer, material, Vec3::NEG_X);
    let capture = renderer
        .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
        .expect("capture");
    points
        .iter()
        .map(|&point| {
            let (x, y) = pixel_of(&scene, point);
            luma(capture.image.pixel(x, y))
        })
        .collect()
}

#[test]
fn wrap_lights_past_the_terminator() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // The sun shines from +X: this point is 10° past the terminator, in shadow.
    let angle = 100f32.to_radians();
    let shadowed = Vec3::new(angle.cos(), 0.0, angle.sin());
    let plain = styled_sphere_pixel(&mut renderer, StyleParams::default(), &[shadowed]);
    let wrapped = styled_sphere_pixel(
        &mut renderer,
        StyleParams {
            wrap: 0.5,
            ..StyleParams::default()
        },
        &[shadowed],
    );
    assert!(
        wrapped[0] > plain[0] + 10.0,
        "{} vs {}",
        wrapped[0],
        plain[0]
    );
}

#[test]
fn rim_brightens_silhouettes_only() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // The camera at distance 4 sees the sphere up to ~75° from the view axis.
    let angle = 65f32.to_radians();
    let points = [Vec3::Z, Vec3::new(0.0, angle.sin(), angle.cos())];
    let plain = styled_sphere_pixel(&mut renderer, StyleParams::default(), &points);
    let rimmed = styled_sphere_pixel(
        &mut renderer,
        StyleParams {
            rim: 1.0,
            ..StyleParams::default()
        },
        &points,
    );
    assert!(
        (rimmed[0] - plain[0]).abs() < 1.5,
        "facing the camera: {} vs {}",
        rimmed[0],
        plain[0]
    );
    assert!(
        rimmed[1] > plain[1] + 10.0,
        "near the silhouette: {} vs {}",
        rimmed[1],
        plain[1]
    );
}

#[test]
fn specular_clamp_caps_highlights() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let brightest = |renderer: &mut Renderer, specular_clamp: f32| {
        let material = lit(
            renderer,
            MaterialDesc {
                metallic_scale: 1.0,
                roughness_scale: 0.15,
                style: StyleParams {
                    specular_clamp,
                    ..StyleParams::default()
                },
                ..MaterialDesc::solid(MaterialModel::StandardPbr, [0.9; 3])
            },
        );
        // The sun comes from behind the camera, up and to the right: the highlight is visible.
        let scene = sphere_scene(renderer, material, Vec3::new(-0.5, -0.5, -1.0));
        let capture = renderer
            .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
            .expect("capture");
        capture
            .image
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| luma(*p))
            .fold(0.0_f32, f32::max)
    };
    let full = brightest(&mut renderer, 1.0);
    let capped = brightest(&mut renderer, 0.05);
    assert!(full > capped + 20.0, "highlight {full} vs capped {capped}");
}

#[test]
fn saturation_moves_albedo_towards_its_luminance() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let albedo = [0.8, 0.1, 0.1];
    let luminance = 0.2126 * albedo[0] + 0.7152 * albedo[1] + 0.0722 * albedo[2];
    let view = RenderSettings::with_view(DebugView::Albedo);
    for (saturation, expected) in [
        (1.0, albedo.map(srgb_byte)),
        (0.0, [srgb_byte(luminance); 3]),
        (2.0, [255, 0, 0]),
    ] {
        let material = lit(
            &mut renderer,
            MaterialDesc {
                style: StyleParams {
                    saturation,
                    ..StyleParams::default()
                },
                ..MaterialDesc::solid(MaterialModel::StandardPbr, albedo)
            },
        );
        let scene = wall(&mut renderer, material);
        let capture = renderer
            .capture(&scene, &view, WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(capture.image.pixel(WIDTH / 2, HEIGHT / 2), expected, 1);
    }
}

/// Packs `fields` (value, bit count) LSB-first into a 16-byte block.
fn pack_bits(fields: &[(u32, u32)]) -> [u8; 16] {
    let mut block = [0u8; 16];
    let mut position = 0;
    for &(value, bits) in fields {
        for bit in 0..bits {
            if value >> bit & 1 == 1 {
                block[position / 8] |= 1 << (position % 8);
            }
            position += 1;
        }
    }
    block
}

#[test]
fn bc_textures_decode_or_fail_with_a_clear_error() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // BC7 mode 6 block of one color: all indices 0, so every texel is endpoint 0, whose
    // channels are (7 bits << 1) | p-bit.
    let (r7, g7, b7, a7) = (100u32, 30u32, 120u32, 127u32);
    let bc7 = pack_bits(&[
        (1 << 6, 7),
        (r7, 7),
        (0, 7),
        (g7, 7),
        (0, 7),
        (b7, 7),
        (0, 7),
        (a7, 7),
        (0, 7),
        (1, 1),
        (0, 1),
    ]);
    // BC5: two BC4 blocks (red, green) with both endpoints equal and all indices 0.
    let bc5 = [[200u8, 200, 0, 0, 0, 0, 0, 0], [128, 128, 0, 0, 0, 0, 0, 0]].concat();
    let texture = |format, block: &[u8]| TextureData {
        width: 4,
        height: 4,
        layers: 1,
        cube: false,
        format,
        mips: vec![block.to_vec()],
    };
    let albedo = renderer.add_texture("test/bc7", &texture(TextureFormat::Bc7RgbaUnormSrgb, &bc7));
    if !renderer.gpu().features().bc_textures {
        match albedo {
            Err(RenderError::Texture {
                source: TextureUploadError::MissingFeature { fallback, .. },
                ..
            }) => assert_eq!(fallback, TextureFormat::Rgba8UnormSrgb),
            other => panic!("expected a missing-feature error, got {other:?}"),
        }
        report_skip(&"the adapter has no BC texture support (the error was checked)");
        return;
    }
    let albedo = albedo.expect("BC7 upload");
    let normal = renderer
        .add_texture("test/bc5", &texture(TextureFormat::Bc5RgUnorm, &bc5))
        .expect("BC5 upload");
    let material = renderer
        .add_material(
            "test/bc",
            &MaterialDesc {
                albedo: Some(albedo),
                normal: Some(normal),
                ..MaterialDesc::default()
            },
        )
        .expect("material");
    let scene = wall(&mut renderer, material);
    let center = (WIDTH / 2, HEIGHT / 2);
    let capture = renderer
        .capture(
            &scene,
            &RenderSettings::with_view(DebugView::Albedo),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    let expected = [r7 << 1 | 1, g7 << 1 | 1, b7 << 1 | 1].map(|v| v as u8);
    assert_rgb_near(capture.image.pixel(center.0, center.1), expected, 1);

    let capture = renderer
        .capture(
            &scene,
            &RenderSettings::with_view(DebugView::Normals),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    let x = 200.0_f32 / 255.0 * 2.0 - 1.0;
    let z = (1.0 - x * x).sqrt();
    let n = Vec3::new(x, 0.0, z).normalize();
    assert_rgb_near(
        capture.image.pixel(center.0, center.1),
        [normal_byte(n.x), normal_byte(n.y), normal_byte(n.z)],
        3,
    );
}

/// An 8x8 texture of `format` with a full mip chain and `layers` layers, all bytes zero.
fn blank_texture(format: TextureFormat, layers: u32, cube: bool) -> TextureData {
    let mut texture = TextureData {
        width: 8,
        height: 8,
        layers,
        cube,
        format,
        mips: Vec::new(),
    };
    for level in 0..TextureData::full_mip_count(8, 8) {
        let (w, h) = texture.level_extent(level);
        texture.mips.push(vec![
            0;
            format
                .level_size(w, h)
                .expect("test texture sizes fit in usize")
                * layers as usize
        ]);
    }
    texture
}

#[test]
fn every_texture_format_uploads() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let bc = renderer.gpu().features().bc_textures;
    let formats = [
        TextureFormat::Rgba8Unorm,
        TextureFormat::Rgba8UnormSrgb,
        TextureFormat::Bc5RgUnorm,
        TextureFormat::Bc7RgbaUnorm,
        TextureFormat::Bc7RgbaUnormSrgb,
        TextureFormat::Rgba16Float,
        TextureFormat::Rgba32Float,
    ];
    for format in formats {
        for (layers, cube) in [(1, false), (3, false), (6, true)] {
            let result = renderer.add_texture("test/blank", &blank_texture(format, layers, cube));
            match result {
                Ok(_) => assert!(bc || !format.is_compressed(), "{format:?} without BC"),
                Err(RenderError::Texture {
                    source: TextureUploadError::MissingFeature { .. },
                    ..
                }) if !bc && format.is_compressed() => {}
                Err(err) => panic!("{format:?}, {layers} layers: {err}"),
            }
        }
    }
}

#[test]
fn rendering_twice_gives_identical_bytes() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = demo::build(&mut renderer).expect("demo scene");
    let settings = RenderSettings::default();
    let first = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    let second = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    assert!(
        first.image == second.image,
        "two renders of the same scene differ"
    );
    assert_eq!(
        first.image.encode_png().expect("png"),
        second.image.encode_png().expect("png")
    );
    // A fresh renderer on the same adapter produces the same image too.
    let mut other = renderer_on(renderer.gpu());
    let scene = demo::build(&mut other).expect("demo scene");
    let third = other
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    assert!(first.image == third.image, "a second renderer differs");
}

fn renderer_on(gpu: &Gpu) -> Renderer {
    Renderer::new(gpu.clone()).expect("renderer")
}

#[test]
fn demo_metrics_and_sidecar() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = demo::build(&mut renderer).expect("demo scene");
    let capture = renderer
        .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
        .expect("capture");
    let info = &capture.info;
    assert_eq!(info.metrics.instances, 8);
    // Two red boxes share a batch only if both are unmirrored: one of them is mirrored.
    let names: Vec<&str> = info
        .metrics
        .passes
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["opaque", "sky", "tonemap"]);
    assert_eq!(info.metrics.pass("opaque").map(|p| p.draw_calls), Some(8));
    assert_eq!(info.metrics.draw_calls, 10);
    for pass in &info.metrics.passes {
        assert_eq!(
            pass.gpu_ms.is_some(),
            info.gpu_features.timestamp_queries,
            "{}",
            pass.name
        );
        if let Some(ms) = pass.gpu_ms {
            assert!((0.0..10_000.0).contains(&ms), "{}: {ms} ms", pass.name);
        }
    }
    assert_eq!(info.adapter, *renderer.adapter_info());

    let dir = tempfile::tempdir().expect("tempdir");
    let sidecar = capture
        .write(dir.path().join("demo.png"))
        .expect("write capture");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sidecar).expect("read")).expect("json");
    assert_eq!(json["adapter"]["name"], info.adapter.name.as_str());
    assert_eq!(json["camera"]["fov_y_degrees"], 55.0);
    assert_eq!(json["width"], WIDTH);
    assert_eq!(json["settings"]["tonemapper"], "agx");
    assert_eq!(json["metrics"]["passes"][2]["name"], "tonemap");
    let png = image::open(dir.path().join("demo.png")).expect("png");
    assert_eq!((png.width(), png.height()), (WIDTH, HEIGHT));
}

#[test]
fn material_updates_show_in_the_next_frame() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let material = unlit(&mut renderer, [1.0, 0.0, 0.0]);
    let scene = scene(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        vec![instance(cube, material, Transform::IDENTITY)],
    );
    let before = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    renderer
        .update_material(
            material,
            &MaterialDesc::solid(MaterialModel::Unlit, [0.0, 0.0, 1.0]),
        )
        .expect("update");
    let after = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    assert_rgb_near(before.image.pixel(WIDTH / 2, HEIGHT / 2), [255, 0, 0], 1);
    assert_rgb_near(after.image.pixel(WIDTH / 2, HEIGHT / 2), [0, 0, 255], 1);
    assert_eq!(
        renderer.material(material).map(|m| m.albedo_tint),
        Some([0.0, 0.0, 1.0])
    );
}

#[test]
fn invalid_input_is_rejected_with_context() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let material = unlit(&mut renderer, [1.0; 3]);
    let settings = RenderSettings::default();

    let stray: MeshHandle = serde_json::from_str("42").expect("handle");
    let mut bad = scene(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        vec![instance(stray, material, Transform::IDENTITY)],
    );
    match renderer.capture(&bad, &settings, WIDTH, HEIGHT) {
        Err(RenderError::InvalidScene { field, .. }) => assert_eq!(field, "instances[0].mesh"),
        other => panic!("expected an invalid scene, got {other:?}"),
    }
    bad.instances[0].mesh = cube;
    bad.instances[0].transform = Mat4::from_scale(Vec3::splat(f32::NAN));
    assert!(matches!(
        renderer.capture(&bad, &settings, WIDTH, HEIGHT),
        Err(RenderError::InvalidScene { .. })
    ));
    assert!(matches!(
        renderer.capture(&RenderScene::default(), &settings, 0, HEIGHT),
        Err(RenderError::InvalidSize { width: 0, .. })
    ));
    let overexposed = RenderSettings {
        exposure_ev: 40.0,
        ..RenderSettings::default()
    };
    assert!(matches!(
        renderer.capture(&RenderScene::default(), &overexposed, WIDTH, HEIGHT),
        Err(RenderError::InvalidSettings {
            field: "exposure_ev",
            ..
        })
    ));

    let linear_texture = renderer
        .add_texture(
            "textures/linear.png",
            &solid_texture(TextureFormat::Rgba8Unorm, [255; 4]),
        )
        .expect("texture");
    let err = renderer
        .add_material(
            "materials/wrong.ron",
            &MaterialDesc {
                albedo: Some(linear_texture),
                ..MaterialDesc::default()
            },
        )
        .expect_err("linear albedo");
    let message = err.to_string();
    assert!(
        message.starts_with("material `materials/wrong.ron`: field `albedo`"),
        "{message}"
    );
    assert!(message.contains("textures/linear.png"), "{message}");

    let empty = ferro_assets::MeshData::default();
    let err = renderer
        .add_mesh("models/empty.glb", &empty)
        .expect_err("empty");
    assert_eq!(
        err.to_string(),
        "mesh `models/empty.glb`: the mesh has no triangles"
    );

    // A failed frame leaves the renderer usable.
    let good = scene(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        vec![instance(cube, material, Transform::IDENTITY)],
    );
    assert!(renderer.capture(&good, &settings, WIDTH, HEIGHT).is_ok());
}

#[test]
fn empty_scenes_and_size_changes_work() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let settings = RenderSettings::with_view(DebugView::Normals);
    for (width, height) in [(64, 64), (65, 33), (1, 1)] {
        let capture = renderer
            .capture(&RenderScene::default(), &settings, width, height)
            .expect("capture");
        assert_eq!(capture.image.pixels().len(), (width * height * 4) as usize);
        assert!(
            capture
                .image
                .pixels()
                .chunks(4)
                .all(|p| p == [0, 0, 0, 255])
        );
        assert_eq!(
            capture.info.metrics.pass("opaque").map(|p| p.draw_calls),
            Some(0)
        );
    }
}

/// A fullscreen triangle of the color in a uniform buffer: the stand-in for a HUD in the
/// overlay tests.
const OVERLAY_SHADER: &str = r"
@group(0) @binding(0) var<uniform> color: vec4<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_color() -> @location(0) vec4<f32> {
    return color;
}
";

/// Records a pass over `output` that paints the `size` pixels at its top-left corner magenta
/// and keeps the rest, with a pipeline built for `pipeline_format`. The color reaches the
/// shader through `queue.write_buffer`, as the UI's data does (ADR-0027): the buffer starts
/// zeroed, so a write applied after the frame would paint black.
fn paint_corner(output: FrameOutput<'_>, size: (u32, u32), pipeline_format: wgpu::TextureFormat) {
    let device = output.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("test overlay"),
        source: wgpu::ShaderSource::Wgsl(OVERLAY_SHADER.into()),
    });
    let magenta: Vec<u8> = [1.0_f32, 0.0, 1.0, 1.0]
        .iter()
        .flat_map(|v| v.to_ne_bytes())
        .collect();
    let color = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test overlay color"),
        size: magenta.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    output.queue.write_buffer(&color, 0, &magenta);
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("test overlay"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_fullscreen"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_color"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(pipeline_format.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("test overlay color"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: color.as_entire_binding(),
        }],
    });
    let mut pass = output
        .encoder
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("test overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.set_scissor_rect(0, 0, size.0, size.1);
    pass.draw(0..3, 0..1);
}

#[test]
fn overlays_draw_on_top_of_the_finished_frame() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let red = unlit(&mut renderer, [1.0, 0.0, 0.0]);
    let background = [0.3, 0.45, 0.7];
    let scene = RenderScene {
        sky: Sky::uniform(background),
        ..scene(
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::ZERO,
            vec![instance(cube, red, Transform::IDENTITY)],
        )
    };
    let corner = (40, 30);
    let calls = Cell::new(0);
    let capture = renderer
        .capture_with(&scene, &linear(), WIDTH, HEIGHT, |output| {
            calls.set(calls.get() + 1);
            assert_eq!(output.size, (WIDTH, HEIGHT));
            assert!(output.format.is_srgb(), "{:?}", output.format);
            let format = output.format;
            paint_corner(output, corner, format);
        })
        .expect("capture with an overlay");
    assert_eq!(calls.get(), 1, "the overlay runs once per frame");
    let image = &capture.image;
    assert_rgb_near(image.pixel(0, 0), [255, 0, 255], 0);
    assert_rgb_near(image.pixel(corner.0 - 1, corner.1 - 1), [255, 0, 255], 0);

    // Everywhere else the frame is the one rendered without the overlay.
    let plain = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    assert_rgb_near(plain.image.pixel(WIDTH / 2, HEIGHT / 2), [255, 0, 0], 1);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if x >= corner.0 || y >= corner.1 {
                assert_eq!(image.pixel(x, y), plain.image.pixel(x, y), "({x}, {y})");
            }
        }
    }
    // The overlay's passes are not counted in the metrics.
    let counters = |metrics: &ferro_render::FrameMetrics| {
        (metrics.draw_calls, metrics.triangles, metrics.passes.len())
    };
    assert_eq!(
        counters(&capture.info.metrics),
        counters(&plain.info.metrics)
    );

    // A broken overlay (a pipeline for another format) is a GPU error, not a panic, and the
    // renderer stays usable.
    let broken = renderer.capture_with(&scene, &linear(), WIDTH, HEIGHT, |output| {
        paint_corner(output, corner, wgpu::TextureFormat::Rgba16Float);
    });
    // wgpu's message names the overlay's own pipeline.
    assert!(
        matches!(&broken, Err(RenderError::Gpu { message, .. }) if message.contains("test overlay")),
        "{broken:?}"
    );
    let after = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture after a failed overlay");
    assert!(
        after.image == plain.image,
        "the frame after a failed overlay differs"
    );
    let timed = after.info.metrics.passes.iter().all(|p| p.gpu_ms.is_some());
    assert_eq!(timed, renderer.gpu().features().timestamp_queries);
}

#[test]
fn forced_software_adapter_is_a_cpu_adapter() {
    match Gpu::new(&AdapterRequest::from_env().software()) {
        Ok(gpu) => {
            assert!(gpu.info().is_software(), "{:?}", gpu.info());
            let mut renderer = Renderer::new(gpu).expect("renderer");
            let capture = renderer
                .capture(&RenderScene::default(), &RenderSettings::default(), 8, 8)
                .expect("capture");
            assert_eq!(capture.image.width(), 8);
        }
        Err(err) if err.is_no_adapter() => no_adapter(&err),
        Err(err) => panic!("software adapter setup failed: {err}"),
    }
}

#[test]
#[ignore = "golden output for ferro_testkit: run with `cargo test -- --ignored golden`"]
fn golden_demo_scene_960x540() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = demo::build(&mut renderer).expect("demo scene");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let out = target.join("golden-output").join("ferro_render");
    let views = [
        DebugView::Final,
        DebugView::Albedo,
        DebugView::Normals,
        DebugView::Lighting,
    ];
    for view in views {
        let capture = renderer
            .capture(&scene, &RenderSettings::with_view(view), 960, 540)
            .expect("capture");
        let name = match view {
            DebugView::Final => "demo.png".to_owned(),
            other => format!("demo-{other}.png"),
        };
        let sidecar = capture.write(out.join(&name)).expect("write");
        println!(
            "wrote {} and {}",
            out.join(&name).display(),
            sidecar.display()
        );
    }
}
