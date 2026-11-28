//! GPU tests of the indirect light (ADR-0102: HDR environments, the procedural sky baked as
//! one, light probes) and of the screen-space ambient occlusion (ADR-0103), checked by pixel
//! properties and exact values. Without a usable adapter every test reports `skipped` and
//! passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

mod support;

use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_render::{
    Camera, DebugView, Environment, MaterialDesc, MaterialModel, ProbeGrid, RenderError,
    RenderScene, RenderSettings, Renderer, Sky, SsaoSettings, Sun, procedural, sh,
};
use support::{
    HEIGHT, WIDTH, assert_rgb_near, instance, linear, linear_of, lit, luma, pixel_of, renderer,
    scene, srgb_byte,
};

/// A point of the sphere of radius `radius` around the origin, on the side facing +Z.
fn on_sphere(radius: f32, x: f32, y: f32) -> Vec3 {
    Vec3::new(x, y, (radius * radius - x * x - y * y).sqrt())
}

/// `linear` settings showing `view`.
fn linear_view(view: DebugView) -> RenderSettings {
    RenderSettings {
        debug_view: view,
        ..linear()
    }
}

#[test]
fn a_uniform_environment_lights_a_white_surface_to_its_own_radiance() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(0.5, 64, 32))
        .expect("mesh");
    let white = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [1.0; 3]),
    );
    let map = renderer
        .add_environment("test/gray", &procedural::equirect(64, |_| [0.25; 3]))
        .expect("environment");
    let mut scene = scene(
        Vec3::new(0.0, 0.0, 2.5),
        Vec3::ZERO,
        vec![instance(sphere, white, Transform::IDENTITY)],
    );
    scene.sun.intensity = 0.0;
    // Intensity 2 doubles the map for the background and the light alike.
    scene.environment = Some(Environment {
        intensity: 2.0,
        ..Environment::new(map)
    });
    let expected = [srgb_byte(0.5); 3];
    let points = [
        on_sphere(0.5, 0.0, 0.0),
        on_sphere(0.5, 0.3, 0.3),
        on_sphere(0.5, -0.45, 0.0),
        on_sphere(0.5, 0.1, -0.46),
    ];
    let mut furnace = |scene: &RenderScene, what: &str| {
        let capture = renderer
            .capture(scene, &linear(), WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(capture.image.pixel(2, 2), expected, 1);
        for point in points {
            let (x, y) = pixel_of(scene, point);
            let pixel = capture.image.pixel(x, y);
            assert!(
                pixel[..3].iter().all(|c| c.abs_diff(expected[0]) <= 2),
                "{what}: the white sphere at {point} is {pixel:?}, the furnace {expected:?}"
            );
        }
    };
    furnace(&scene, "HDR environment");
    // The procedural sky lights the scene through the same bake (ADR-0102).
    scene.environment = None;
    scene.sky = Sky::uniform([0.5; 3]);
    furnace(&scene, "procedural sky");
}

#[test]
fn indirect_intensity_scales_the_indirect_light_and_not_the_background() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(0.5, 64, 32))
        .expect("mesh");
    let white = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [1.0; 3]),
    );
    // The furnace of the test above: a white sphere in a uniform sky of radiance 0.5, no sun.
    let mut scene = scene(
        Vec3::new(0.0, 0.0, 2.5),
        Vec3::ZERO,
        vec![instance(sphere, white, Transform::IDENTITY)],
    );
    scene.sun.intensity = 0.0;
    scene.sky = Sky::uniform([0.5; 3]);
    let points = [
        on_sphere(0.5, 0.0, 0.0),
        on_sphere(0.5, 0.3, 0.3),
        on_sphere(0.5, -0.45, 0.0),
    ];
    // The "no IBL" switch of the contact sheet is 0; the sky behind stays as it is.
    for (intensity, radiance) in [(1.0, 0.5), (0.5, 0.25), (0.0, 0.0)] {
        let settings = RenderSettings {
            indirect_intensity: intensity,
            ..linear()
        };
        let capture = renderer
            .capture(&scene, &settings, WIDTH, HEIGHT)
            .expect("capture");
        assert_rgb_near(capture.image.pixel(2, 2), [srgb_byte(0.5); 3], 1);
        let expected = srgb_byte(radiance);
        for point in points {
            let (x, y) = pixel_of(&scene, point);
            let pixel = capture.image.pixel(x, y);
            assert!(
                pixel[..3].iter().all(|c| c.abs_diff(expected) <= 2),
                "indirect intensity {intensity}: the sphere at {point} is {pixel:?}, expected \
                 {expected}"
            );
        }
    }
}

/// Linear RGB of the horizon directions of [`compass`].
const TOWARDS_NEG_Z: [f32; 3] = [0.8, 0.1, 0.1];
const TOWARDS_POS_X: [f32; 3] = [0.1, 0.8, 0.1];
const TOWARDS_POS_Z: [f32; 3] = [0.1, 0.1, 0.8];
const TOWARDS_NEG_X: [f32; 3] = [0.8, 0.1, 0.8];

/// A sky with a color per horizon direction, white above 45° and black below -45°.
fn compass(d: Vec3) -> [f32; 3] {
    if d.y > 0.7 {
        return [1.0; 3];
    }
    if d.y < -0.7 {
        return [0.0; 3];
    }
    match (d.z.abs() > d.x.abs(), d.z < 0.0, d.x > 0.0) {
        (true, true, _) => TOWARDS_NEG_Z,
        (true, false, _) => TOWARDS_POS_Z,
        (false, _, true) => TOWARDS_POS_X,
        (false, _, false) => TOWARDS_NEG_X,
    }
}

#[test]
fn environment_maps_follow_the_directions_and_rotate() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let map = renderer
        .add_environment("test/compass", &procedural::equirect(256, compass))
        .expect("environment");
    let look = |direction: Vec3, rotation_degrees: f32| RenderScene {
        camera: Camera {
            fov_y_degrees: 30.0,
            ..Camera::look_at(Vec3::ZERO, direction)
        },
        environment: Some(Environment {
            rotation_degrees,
            ..Environment::new(map)
        }),
        ..RenderScene::default()
    };
    let cases = [
        (Vec3::NEG_Z, 0.0, TOWARDS_NEG_Z),
        (Vec3::X, 0.0, TOWARDS_POS_X),
        (Vec3::Z, 0.0, TOWARDS_POS_Z),
        (Vec3::NEG_X, 0.0, TOWARDS_NEG_X),
        (Vec3::Y, 0.0, [1.0; 3]),
        (Vec3::NEG_Y, 0.0, [0.0; 3]),
        // Rotated 90° counterclockwise seen from above: what was at +X is now at -Z.
        (Vec3::NEG_Z, 90.0, TOWARDS_POS_X),
        (Vec3::X, 90.0, TOWARDS_POS_Z),
    ];
    for (direction, rotation, color) in cases {
        let capture = renderer
            .capture(&look(direction, rotation), &linear(), WIDTH, HEIGHT)
            .expect("capture");
        let pixel = capture.image.pixel(WIDTH / 2, HEIGHT / 2);
        let expected = color.map(srgb_byte);
        assert!(
            pixel[..3]
                .iter()
                .zip(expected)
                .all(|(a, e)| a.abs_diff(e) <= 2),
            "looking along {direction} with rotation {rotation}: {pixel:?}, expected {expected:?}"
        );
    }

    // The diffuse light follows the map too: on a sphere seen from +Z, the side facing +X is
    // green, the side facing -X magenta, and rotating the map turns them blue and red.
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(0.5, 48, 24))
        .expect("mesh");
    let white = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [1.0; 3]),
    );
    let mut lit_scene = scene(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        vec![instance(sphere, white, Transform::IDENTITY)],
    );
    lit_scene.environment = Some(Environment::new(map));
    let right = pixel_of(&lit_scene, on_sphere(0.5, 0.45, 0.0));
    let left = pixel_of(&lit_scene, on_sphere(0.5, -0.45, 0.0));
    let probes = linear_view(DebugView::Probes);
    let capture = renderer
        .capture(&lit_scene, &probes, WIDTH, HEIGHT)
        .expect("capture");
    let (r, l) = (
        capture.image.pixel(right.0, right.1),
        capture.image.pixel(left.0, left.1),
    );
    assert!(r[1] > r[0] + 20 && r[1] > r[2] + 20, "+X side {r:?}");
    assert!(l[0] > l[1] + 20 && l[2] > l[1] + 20, "-X side {l:?}");
    lit_scene.environment = Some(Environment {
        rotation_degrees: 90.0,
        ..Environment::new(map)
    });
    let capture = renderer
        .capture(&lit_scene, &probes, WIDTH, HEIGHT)
        .expect("capture");
    let (r, l) = (
        capture.image.pixel(right.0, right.1),
        capture.image.pixel(left.0, left.1),
    );
    assert!(
        r[2] > r[0] + 20 && r[2] > r[1] + 20,
        "rotated +X side {r:?}"
    );
    assert!(
        l[0] > l[1] + 20 && l[0] > l[2] + 20,
        "rotated -X side {l:?}"
    );
}

#[test]
fn sh_irradiance_of_a_bright_hemisphere_is_one_plus_cos_over_two() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let map = renderer
        .add_environment(
            "test/hemisphere",
            &procedural::equirect(128, |d| if d.y > 0.0 { [1.0; 3] } else { [0.0; 3] }),
        )
        .expect("environment");
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let white = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [1.0; 3]),
    );
    let mut scene = scene(
        Vec3::new(1.5, 2.0, 3.0),
        Vec3::ZERO,
        vec![instance(cube, white, Transform::IDENTITY)],
    );
    scene.environment = Some(Environment::new(map));
    let capture = renderer
        .capture(&scene, &linear_view(DebugView::Probes), WIDTH, HEIGHT)
        .expect("capture");
    // E/π = L (1 + cos θ) / 2: 1 facing up, 1/2 facing the horizon (exact in SH L2).
    for (face, expected) in [
        (Vec3::new(0.0, 0.5, 0.0), 1.0),
        (Vec3::new(0.0, 0.0, 0.5), 0.5),
        (Vec3::new(0.5, 0.0, 0.0), 0.5),
    ] {
        let (x, y) = pixel_of(&scene, face);
        assert_rgb_near(capture.image.pixel(x, y), [srgb_byte(expected); 3], 3);
    }
}

#[test]
fn probes_replace_the_environment_inside_their_grid() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let floor = renderer
        .add_mesh("test/floor", &procedural::plane(40.0, 40.0))
        .expect("mesh");
    let white = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [1.0; 3]),
    );
    // Two probes 4 m apart along x, red and green; a single probe along y and z.
    let grid = ProbeGrid {
        min: [-2.0, 0.0, 0.0],
        max: [2.0, 0.0, 0.0],
        counts: [2, 1, 1],
        coefficients: vec![sh::uniform([0.8, 0.0, 0.0]), sh::uniform([0.0, 0.8, 0.0])],
    };
    let probes = renderer.add_probe_grid("test/probes", &grid).expect("grid");
    let mut scene = scene(
        Vec3::new(0.0, 7.0, 7.0),
        Vec3::ZERO,
        vec![instance(floor, white, Transform::IDENTITY)],
    );
    scene.sky = Sky::uniform([0.0; 3]);
    scene.sun.intensity = 0.0;
    scene.probes = Some(probes);
    let capture = renderer
        .capture(&scene, &linear_view(DebugView::Probes), WIDTH, HEIGHT)
        .expect("capture");
    let at = |x: f32| {
        let (px, py) = pixel_of(&scene, Vec3::new(x, 0.0, 1.0));
        capture.image.pixel(px, py)
    };
    let cases = [
        (-2.0, [0.8, 0.0, 0.0]),
        (2.0, [0.0, 0.8, 0.0]),
        (0.0, [0.4, 0.4, 0.0]),
        (1.0, [0.2, 0.6, 0.0]),
        // Outside the grid the probes fade out over half the spacing, back to the black sky.
        (-3.0, [0.4, 0.0, 0.0]),
        (-4.5, [0.0, 0.0, 0.0]),
    ];
    // Compared in linear light: a pixel center is a few centimeters off the exact position,
    // which the sRGB curve magnifies near black.
    for (x, expected) in cases {
        let pixel = at(x);
        let linear = [pixel[0], pixel[1], pixel[2]].map(linear_of);
        assert!(
            linear
                .iter()
                .zip(expected)
                .all(|(a, e)| (a - e).abs() < 0.012),
            "x = {x}: {linear:?}, expected {expected:?}"
        );
    }
    // The final image is lit by them too.
    let lit_capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let (px, py) = pixel_of(&scene, Vec3::new(-2.0, 0.0, 1.0));
    let red = lit_capture.image.pixel(px, py);
    assert!(red[0] > 150 && red[1] < 30, "lit by the red probe: {red:?}");

    // An unknown grid is an error naming the scene field, a malformed one names its own field.
    scene.probes = Some(serde_json::from_str("7").expect("handle"));
    match renderer.capture(&scene, &linear(), WIDTH, HEIGHT) {
        Err(RenderError::InvalidScene { field, .. }) => assert_eq!(field, "probes"),
        other => panic!("expected an invalid scene, got {other:?}"),
    }
    let mut broken = grid.clone();
    broken.coefficients.pop();
    match renderer.add_probe_grid("baked/broken.probes", &broken) {
        Err(RenderError::ProbeGrid { label, source }) => {
            assert_eq!(label, "baked/broken.probes");
            assert_eq!(source.field, "coefficients");
        }
        other => panic!("expected a probe grid error, got {other:?}"),
    }
}

#[test]
fn ambient_occlusion_darkens_inner_corners_and_never_the_sun() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let floor = renderer
        .add_mesh("test/floor", &procedural::plane(20.0, 20.0))
        .expect("mesh");
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let gray = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.6; 3]),
    );
    // A corner: a back wall along x and a left wall along z, their inner faces at -1.9.
    let mut scene = scene(
        Vec3::new(2.0, 2.5, 4.0),
        Vec3::new(-1.0, 0.3, -1.0),
        vec![
            instance(floor, gray, Transform::IDENTITY),
            instance(
                cube,
                gray,
                Transform::from_translation(Vec3::new(0.0, 1.5, -2.0))
                    .with_scale(Vec3::new(8.0, 3.0, 0.2)),
            ),
            instance(
                cube,
                gray,
                Transform::from_translation(Vec3::new(-2.0, 1.5, 0.0))
                    .with_scale(Vec3::new(0.2, 3.0, 8.0)),
            ),
        ],
    );
    let corner = pixel_of(&scene, Vec3::new(-1.78, 0.0, -1.78));
    let open = pixel_of(&scene, Vec3::new(1.5, 0.0, 1.0));
    let ao_view = RenderSettings::with_view(DebugView::Ao);
    let capture = renderer
        .capture(&scene, &ao_view, WIDTH, HEIGHT)
        .expect("capture");
    let (in_corner, in_open) = (
        capture.image.pixel(corner.0, corner.1),
        capture.image.pixel(open.0, open.1),
    );
    assert!(
        luma(in_corner) + 40.0 < luma(in_open),
        "corner {in_corner:?}, open floor {in_open:?}"
    );
    assert!(
        luma(in_open) > 240.0,
        "open floor is unoccluded: {in_open:?}"
    );

    // Switched off, the view is white everywhere there is geometry.
    let off = RenderSettings {
        ssao: SsaoSettings::disabled(),
        ..ao_view
    };
    let capture = renderer
        .capture(&scene, &off, WIDTH, HEIGHT)
        .expect("capture");
    assert_eq!(capture.image.pixel(corner.0, corner.1)[..3], [255; 3]);

    // The SSAO darkens the indirect light only: with the sun alone (black sky) it changes
    // nothing, with the sky it darkens the corner.
    scene.sky = Sky::uniform([0.0; 3]);
    scene.sun = Sun {
        direction: Vec3::new(-0.3, -1.0, -0.2),
        ..Sun::default()
    };
    let with = RenderSettings {
        ssao: SsaoSettings::default(),
        ..linear()
    };
    let shot = |renderer: &mut Renderer, scene: &RenderScene, settings: &RenderSettings| {
        let capture = renderer
            .capture(scene, settings, WIDTH, HEIGHT)
            .expect("capture");
        capture.image.pixel(corner.0, corner.1)
    };
    assert_eq!(
        shot(&mut renderer, &scene, &with),
        shot(&mut renderer, &scene, &linear()),
        "the sun is never occluded by the SSAO"
    );
    scene.sun.intensity = 0.0;
    scene.sky = Sky::uniform([0.8; 3]);
    let occluded = shot(&mut renderer, &scene, &with);
    let open_sky = shot(&mut renderer, &scene, &linear());
    assert!(
        luma(occluded) + 10.0 < luma(open_sky),
        "the sky light is occluded in the corner: {occluded:?} vs {open_sky:?}"
    );
}
