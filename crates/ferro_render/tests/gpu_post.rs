//! GPU tests of the post chain (ADR-0104): bloom, 3D LUT grading, vignette and sharpening,
//! checked by pixel properties and exact values. Without a usable adapter every test reports
//! `skipped` and passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

mod support;

use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use ferro_render::{
    BloomSettings, Lut3d, MaterialHandle, MeshHandle, RenderError, RenderScene, RenderSettings,
    Renderer, Sky, demo, procedural,
};
use support::{HEIGHT, WIDTH, emitter, instance, linear, luma, renderer, scene, srgb_byte, unlit};

/// A `size` x `size` quad facing the camera of [`scene`] at `x` along the X axis.
fn quad(renderer: &mut Renderer, size: f32) -> MeshHandle {
    renderer
        .add_mesh("test/quad", &procedural::plane(size, size))
        .expect("mesh")
}

fn facing_camera(x: f32) -> Transform {
    Transform {
        translation: Vec3::new(x, 0.0, 0.0),
        rotation: Quat::from_rotation_x(90f32.to_radians()),
        scale: Vec3::ONE,
    }
}

/// A dark scene with one quad of `material` at the center, seen from 1.5 m.
fn spot(mesh: MeshHandle, material: MaterialHandle) -> RenderScene {
    let mut scene = scene(
        Vec3::new(0.0, 0.0, 1.5),
        Vec3::ZERO,
        vec![instance(mesh, material, facing_camera(0.0))],
    );
    scene.sky = Sky::uniform([0.0; 3]);
    scene.sun.intensity = 0.0;
    scene
}

#[test]
fn bloom_spreads_energy_around_a_bright_spot_and_not_below_the_threshold() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = quad(&mut renderer, 0.1);
    let blazing = emitter(&mut renderer, [40.0; 3]);
    let dim = emitter(&mut renderer, [0.5; 3]);
    let bloom = RenderSettings {
        bloom: BloomSettings {
            intensity: 1.0,
            threshold: 1.0,
            knee: 0.5,
        },
        ..linear()
    };
    let center = (WIDTH / 2, HEIGHT / 2);
    // The quad covers about 11 pixels around the center: look 12 pixels further out.
    // The frame center is a pixel boundary: columns `c + k` and `c - 1 - k` mirror each other.
    let near = [
        (center.0 + 18, center.1),
        (center.0 - 19, center.1),
        (center.0, center.1 + 18),
    ];
    let far = (4, 4);
    let shot = |renderer: &mut Renderer, scene: &RenderScene, settings: &RenderSettings| {
        renderer
            .capture(scene, settings, WIDTH, HEIGHT)
            .expect("capture")
            .image
    };

    let scene = spot(mesh, blazing);
    let without = shot(&mut renderer, &scene, &linear());
    let with = shot(&mut renderer, &scene, &bloom);
    for (x, y) in near {
        assert_eq!(
            without.pixel(x, y)[..3],
            [0, 0, 0],
            "no light at ({x}, {y})"
        );
        assert!(
            luma(with.pixel(x, y)) > 20.0,
            "bloom reaches ({x}, {y}): {:?}",
            with.pixel(x, y)
        );
    }
    let glow: Vec<f32> = near.iter().map(|&(x, y)| luma(with.pixel(x, y))).collect();
    assert!(
        (glow[0] - glow[1]).abs() < 4.0,
        "the glow is symmetric: {glow:?}"
    );
    assert!(
        luma(with.pixel(far.0, far.1)) < luma(with.pixel(near[0].0, near[0].1)),
        "the glow fades with distance"
    );

    // Below the threshold nothing blooms: the image is unchanged.
    let scene = spot(mesh, dim);
    assert_eq!(
        shot(&mut renderer, &scene, &bloom),
        shot(&mut renderer, &scene, &linear())
    );
}

/// Largest difference of any channel between two images.
fn max_difference(a: &ferro_render::Image, b: &ferro_render::Image) -> u8 {
    a.pixels()
        .iter()
        .zip(b.pixels())
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

#[test]
fn the_identity_lut_changes_nothing_and_strength_mixes_a_grade() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = demo::build(&mut renderer).expect("demo scene");
    let settings = RenderSettings::default();
    let plain = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture")
        .image;
    let identity = renderer
        .add_lut("luts/identity.cube", &Lut3d::identity(33))
        .expect("lut");
    let graded = renderer
        .capture(
            &scene,
            &RenderSettings {
                lut: Some(identity),
                ..settings.clone()
            },
            WIDTH,
            HEIGHT,
        )
        .expect("capture")
        .image;
    assert!(
        max_difference(&plain, &graded) <= 1,
        "the identity LUT changes at most one level: {}",
        max_difference(&plain, &graded)
    );

    // A LUT that inverts the encoded color: full strength inverts the bytes, half strength
    // gives mid gray, zero strength leaves the image alone.
    let invert = renderer
        .add_lut(
            "luts/invert.cube",
            &Lut3d::from_fn(17, |c| c.map(|v| 1.0 - v)),
        )
        .expect("lut");
    let mesh = renderer
        .add_mesh("test/wall", &procedural::plane(4.0, 4.0))
        .expect("mesh");
    let color = [0.05, 0.2, 0.6];
    let material = unlit(&mut renderer, color);
    let wall = scene_with(mesh, material);
    let center = (WIDTH / 2, HEIGHT / 2);
    let pixel = |renderer: &mut Renderer, strength: f32| {
        let settings = RenderSettings {
            lut: Some(invert),
            lut_strength: strength,
            ..linear()
        };
        let image = renderer
            .capture(&wall, &settings, WIDTH, HEIGHT)
            .expect("capture")
            .image;
        image.pixel(center.0, center.1)
    };
    let original = color.map(srgb_byte);
    let inverted = pixel(&mut renderer, 1.0);
    for (i, o) in inverted[..3].iter().zip(original) {
        assert!(
            i.abs_diff(255 - o) <= 2,
            "inverted {inverted:?}, original {original:?}"
        );
    }
    let half = pixel(&mut renderer, 0.5);
    assert!(half[..3].iter().all(|c| c.abs_diff(128) <= 2), "{half:?}");
    let none = pixel(&mut renderer, 0.0);
    assert_eq!(none[..3], original);

    // An unknown LUT is a settings error naming the field.
    let bad = RenderSettings {
        lut: Some(serde_json::from_str("9").expect("handle")),
        ..linear()
    };
    match renderer.capture(&wall, &bad, WIDTH, HEIGHT) {
        Err(RenderError::InvalidSettings { field, .. }) => assert_eq!(field, "lut"),
        other => panic!("expected invalid settings, got {other:?}"),
    }
}

/// A wall of `material` filling the frame.
fn scene_with(mesh: MeshHandle, material: MaterialHandle) -> RenderScene {
    scene(
        Vec3::new(0.0, 0.0, 1.5),
        Vec3::ZERO,
        vec![instance(mesh, material, facing_camera(0.0))],
    )
}

#[test]
fn the_vignette_darkens_the_corners_and_not_the_center() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let scene = RenderScene {
        sky: Sky::uniform([0.5; 3]),
        ..RenderScene::default()
    };
    let settings = RenderSettings {
        vignette: 0.5,
        ..linear()
    };
    let image = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture")
        .image;
    let mid = srgb_byte(0.5);
    let center = image.pixel(WIDTH / 2, HEIGHT / 2);
    assert!(
        center[..3].iter().all(|c| c.abs_diff(mid) <= 1),
        "{center:?}"
    );
    // In the corner the radiance is about halved: 0.25.
    let corner = image.pixel(0, 0);
    assert!(
        corner[..3].iter().all(|c| c.abs_diff(srgb_byte(0.25)) <= 3),
        "{corner:?}"
    );
    let edge = image.pixel(WIDTH / 2, 0);
    assert!(
        edge[0] < center[0] && edge[0] > corner[0],
        "the darkening grows towards the corners: {edge:?}"
    );
}

#[test]
fn sharpening_raises_the_contrast_of_edges_only() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    // Two unlit halves meeting at x = 0, the middle of the frame (a pixel boundary).
    let mesh = quad(&mut renderer, 2.0);
    let dark = unlit(&mut renderer, [0.2; 3]);
    let bright = unlit(&mut renderer, [0.6; 3]);
    let scene = scene(
        Vec3::new(0.0, 0.0, 1.5),
        Vec3::ZERO,
        vec![
            instance(mesh, dark, facing_camera(-1.0)),
            instance(mesh, bright, facing_camera(1.0)),
        ],
    );
    let row = HEIGHT / 2;
    let columns = [WIDTH / 2 - 4, WIDTH / 2 - 1, WIDTH / 2, WIDTH / 2 + 3];
    let shot = |renderer: &mut Renderer, sharpening: f32| {
        let settings = RenderSettings {
            sharpening,
            ..linear()
        };
        let image = renderer
            .capture(&scene, &settings, WIDTH, HEIGHT)
            .expect("capture")
            .image;
        columns.map(|x| image.pixel(x, row)[0])
    };
    let soft = shot(&mut renderer, 0.0);
    assert_eq!(
        soft,
        [
            srgb_byte(0.2),
            srgb_byte(0.2),
            srgb_byte(0.6),
            srgb_byte(0.6)
        ]
    );
    let sharp = shot(&mut renderer, 1.0);
    assert!(sharp[1] < soft[1], "darker next to the edge: {sharp:?}");
    assert!(sharp[2] > soft[2], "brighter next to the edge: {sharp:?}");
    assert_eq!(
        [sharp[0], sharp[3]],
        [soft[0], soft[3]],
        "flat areas keep their value"
    );
}
