//! GPU tests of the renderer: small offscreen frames checked by pixel properties (not golden
//! images, see `ferro_testkit`). Without a usable adapter every test prints `skipped: ...`
//! and passes (ADR-0023).

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::Transform;
use ferro_core::math::{Mat4, Quat, Vec3};
use ferro_render::{
    AdapterRequest, Camera, DebugView, Gpu, MaterialDesc, MaterialHandle, MaterialModel,
    MeshHandle, RenderError, RenderInstance, RenderScene, RenderSettings, Renderer,
    TextureUploadError, demo, procedural,
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// A renderer on the adapter chosen by the environment, or `None` (with a printed line) if
/// the machine has no usable adapter.
fn renderer() -> Option<Renderer> {
    match Gpu::new(&AdapterRequest::from_env()) {
        Ok(gpu) => Some(Renderer::new(gpu).expect("renderer on a working adapter")),
        Err(err) if err.is_no_adapter() => {
            println!("skipped: {err}");
            None
        }
        Err(err) => panic!("GPU setup failed: {err}"),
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

/// sRGB byte of a linear value, as an sRGB render target stores it.
fn srgb_byte(linear: f32) -> u8 {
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

#[test]
fn objects_cover_the_background() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let red = unlit(&mut renderer, [1.0, 0.0, 0.0]);
    let scene = scene(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        vec![instance(cube, red, Transform::IDENTITY)],
    );
    let settings = RenderSettings::default();
    let capture = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    let image = &capture.image;
    assert_eq!((image.width(), image.height()), (WIDTH, HEIGHT));
    assert_rgb_near(image.pixel(WIDTH / 2, HEIGHT / 2), [255, 0, 0], 1);
    let background = settings.clear_color.map(srgb_byte);
    for (x, y) in [
        (0, 0),
        (WIDTH - 1, 0),
        (0, HEIGHT - 1),
        (WIDTH - 1, HEIGHT - 1),
    ] {
        assert_rgb_near(image.pixel(x, y), background, 1);
    }
    assert_eq!(image.pixel(WIDTH / 2, HEIGHT / 2)[3], 255, "opaque");
    let metrics = &capture.info.metrics;
    assert_eq!(
        (metrics.draw_calls, metrics.instances, metrics.triangles),
        (1, 1, 12)
    );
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
            .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(capture.image.pixel(WIDTH / 2, HEIGHT / 2), [0, 255, 0], 1);
        // Beside the small near cube the far one shows.
        assert_rgb_near(
            capture.image.pixel(WIDTH / 2 + 30, HEIGHT / 2),
            [255, 0, 0],
            1,
        );
        assert_eq!(capture.info.metrics.draw_calls, 2);
    }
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
    let plane = renderer
        .add_mesh("test/wall", &procedural::plane(2.0, 2.0))
        .expect("mesh");
    let facing_camera = Transform::from_rotation(Quat::from_rotation_x(90f32.to_radians()));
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
    let cases = [
        ([normal_byte(tilt), 128, normal_byte(z)], [tilt, 0.0, z]),
        ([128, normal_byte(tilt), normal_byte(z)], [0.0, tilt, z]),
    ];
    for (encoded, expected) in cases {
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
        let scene = wall(&mut renderer, material);
        let capture = renderer
            .capture(&scene, &settings, WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(
            capture.image.pixel(WIDTH / 2, HEIGHT / 2),
            expected.map(normal_byte),
            3,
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
        println!("skipped: the adapter has no BC texture support (error checked)");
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
        texture
            .mips
            .push(vec![0; format.level_size(w, h) * layers as usize]);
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
    assert_eq!(info.metrics.draw_calls, 8);
    assert_eq!(info.metrics.passes.len(), 1);
    assert_eq!(info.metrics.passes[0].name, "opaque");
    assert_eq!(
        info.metrics.passes[0].gpu_ms.is_some(),
        info.gpu_features.timestamp_queries
    );
    if let Some(ms) = info.metrics.passes[0].gpu_ms {
        assert!((0.0..10_000.0).contains(&ms), "{ms} ms");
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
        .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
        .expect("capture");
    renderer
        .update_material(
            material,
            &MaterialDesc::solid(MaterialModel::Unlit, [0.0, 0.0, 1.0]),
        )
        .expect("update");
    let after = renderer
        .capture(&scene, &RenderSettings::default(), WIDTH, HEIGHT)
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

    let linear = renderer
        .add_texture(
            "textures/linear.png",
            &solid_texture(TextureFormat::Rgba8Unorm, [255; 4]),
        )
        .expect("texture");
    let err = renderer
        .add_material(
            "materials/wrong.ron",
            &MaterialDesc {
                albedo: Some(linear),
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
        assert_eq!(capture.info.metrics.draw_calls, 0);
    }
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
        Err(err) if err.is_no_adapter() => println!("skipped: {err}"),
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
    for view in [DebugView::Final, DebugView::Albedo, DebugView::Normals] {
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
