//! GPU tests of the M4 lighting: sun shadows (ADR-0029) and clustered point and spot lights
//! (ADR-0100), checked by pixel properties. Without a usable adapter every test reports
//! `skipped` and passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

mod support;

use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_render::{
    DebugView, Light, MAX_LIGHTS, MaterialDesc, MaterialHandle, MaterialModel, MeshHandle,
    PointLight, RenderError, RenderScene, RenderSettings, Renderer, ShadowSettings, Sky, SpotLight,
    Sun, procedural,
};
use support::{
    HEIGHT, WIDTH, assert_rgb_near, instance, linear, linear_of, linear_with_shadows, lit, luma,
    pixel_of, renderer, scene,
};

/// A 40 m floor facing up and a rough white or gray material.
fn floor(renderer: &mut Renderer, albedo: f32) -> (MeshHandle, MaterialHandle) {
    let mesh = renderer
        .add_mesh("test/floor", &procedural::plane(40.0, 40.0))
        .expect("mesh");
    let material = lit(
        renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [albedo; 3]),
    );
    (mesh, material)
}

/// A scene lit only by local lights: no sun and a black sky, so no indirect light either.
fn dark(mut scene: RenderScene) -> RenderScene {
    scene.sun.intensity = 0.0;
    scene.sky = Sky::uniform([0.0; 3]);
    scene
}

#[test]
fn an_occluded_area_is_darker_than_a_lit_one() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (plane, gray) = floor(&mut renderer, 0.5);
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    // A box floating 1.5 m above the floor under a sun that shines almost straight down.
    let mut scene = scene(
        Vec3::new(0.0, 6.0, 6.0),
        Vec3::ZERO,
        vec![
            instance(plane, gray, Transform::IDENTITY),
            instance(
                cube,
                gray,
                Transform::from_translation(Vec3::new(0.0, 1.5, 0.0)),
            ),
        ],
    );
    scene.sun = Sun {
        direction: Vec3::new(0.05, -1.0, 0.02),
        intensity: 2.0,
        ..Sun::default()
    };
    let under = pixel_of(&scene, Vec3::ZERO);
    let open = pixel_of(&scene, Vec3::new(3.0, 0.0, 0.0));
    let shot = |renderer: &mut Renderer, settings: &RenderSettings| {
        let capture = renderer
            .capture(&scene, settings, WIDTH, HEIGHT)
            .expect("capture");
        (
            capture.image.pixel(under.0, under.1),
            capture.image.pixel(open.0, open.1),
        )
    };
    let settings = linear_with_shadows();
    let (shadowed, lit) = shot(&mut renderer, &settings);
    assert!(
        luma(lit) > luma(shadowed) + 40.0,
        "under the box {shadowed:?}, open floor {lit:?}"
    );
    assert!(
        luma(shadowed) > 40.0,
        "the ambient light keeps the shadow readable"
    );

    // Without shadows both points get the same light.
    let (a, b) = shot(&mut renderer, &linear());
    assert!((luma(a) - luma(b)).abs() < 2.0, "{a:?} vs {b:?}");
    // Shadow intensity 0 removes them; a shadow color tints them.
    let none = RenderSettings {
        shadows: ShadowSettings {
            intensity: 0.0,
            ..settings.shadows.clone()
        },
        ..settings.clone()
    };
    let (a, b) = shot(&mut renderer, &none);
    assert!((luma(a) - luma(b)).abs() < 2.0, "{a:?} vs {b:?}");
    let blue = RenderSettings {
        shadows: ShadowSettings {
            color: [0.0, 0.0, 1.0],
            ..settings.shadows.clone()
        },
        ..settings
    };
    let (tinted, _) = shot(&mut renderer, &blue);
    assert!(
        tinted[2] > shadowed[2] + 20 && tinted[0].abs_diff(shadowed[0]) <= 2,
        "blue shadow {tinted:?} vs black {shadowed:?}"
    );
}

/// Index of the cascade color written by the shadow cascades view (0 red, 1 green, 2 blue,
/// 3 yellow, 4 gray for none), or `None` for black.
fn cascade_of(pixel: [u8; 4]) -> Option<usize> {
    let [r, g, b, _] = pixel.map(f32::from);
    if r + g + b < 30.0 {
        return None;
    }
    let colors: [[f32; 3]; 5] = [
        [1.0, 0.2, 0.2],
        [0.2, 1.0, 0.2],
        [0.25, 0.4, 1.0],
        [1.0, 0.9, 0.2],
        [0.5, 0.5, 0.5],
    ];
    let scale = r.max(g).max(b);
    let normalized = [r / scale, g / scale, b / scale];
    colors
        .iter()
        .map(|c| {
            let peak = c[0].max(c[1]).max(c[2]);
            (0..3)
                .map(|i| (c[i] / peak - normalized[i]).powi(2))
                .sum::<f32>()
        })
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

#[test]
fn cascades_cover_the_view_from_near_to_the_shadow_distance() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let plane = renderer
        .add_mesh("test/floor", &procedural::plane(400.0, 400.0))
        .expect("mesh");
    let gray = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3]),
    );
    // Standing on a large floor, looking at the horizon.
    let scene = scene(
        Vec3::new(0.0, 1.7, 0.0),
        Vec3::new(0.0, 1.2, -10.0),
        vec![instance(plane, gray, Transform::IDENTITY)],
    );
    let settings = RenderSettings {
        shadows: ShadowSettings {
            resolution: 1024,
            distance: 40.0,
            ..ShadowSettings::default()
        },
        ..RenderSettings::with_view(DebugView::ShadowCascades)
    };
    let capture = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    // From the bottom of the frame (near) up to the horizon (far).
    let column: Vec<Option<usize>> = (0..HEIGHT)
        .rev()
        .map(|y| cascade_of(capture.image.pixel(WIDTH / 2, y)))
        .collect();
    let floor: Vec<usize> = column.iter().flatten().copied().collect();
    assert_eq!(
        floor.first(),
        Some(&0),
        "the nearest floor is in cascade 0: {column:?}"
    );
    assert!(
        floor.windows(2).all(|w| w[1] >= w[0]),
        "cascades grow with distance: {floor:?}"
    );
    for cascade in 0..4 {
        assert!(
            floor.contains(&cascade),
            "cascade {cascade} is used: {floor:?}"
        );
    }
    assert_eq!(floor.last(), Some(&4), "beyond the shadow distance: none");
    // The sky stays black.
    assert_eq!(column.last(), Some(&None));
}

#[test]
fn a_point_light_lights_only_within_its_range() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (plane, white) = floor(&mut renderer, 1.0);
    let mut scene = dark(scene(
        Vec3::new(0.0, 5.0, 7.0),
        Vec3::ZERO,
        vec![instance(plane, white, Transform::IDENTITY)],
    ));
    // Two lights of range 2 at 1 m above the floor, 8 m apart.
    let light = |x: f32| {
        Light::Point(PointLight {
            position: Vec3::new(x, 1.0, 0.0),
            color: [1.0, 1.0, 1.0],
            intensity: 1.0,
            range: 2.0,
        })
    };
    scene.lights = vec![light(-4.0), light(4.0)];
    let below = pixel_of(&scene, Vec3::new(-4.0, 0.0, 0.0));
    let between = pixel_of(&scene, Vec3::ZERO);
    let capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    // Irradiance 1 (1 m below, window 0.9375²): about 1/π of radiance off the white floor.
    let lit = linear_of(capture.image.pixel(below.0, below.1)[0]);
    let expected =
        scene.lights[0].irradiance_at(Vec3::new(-4.0, 0.0, 0.0))[0] / std::f32::consts::PI;
    assert!(
        (lit - expected).abs() < 0.2 * expected,
        "radiance {lit}, Lambert estimate {expected}"
    );
    assert_rgb_near(capture.image.pixel(between.0, between.1), [0, 0, 0], 0);
    assert_eq!(capture.info.metrics.visible_lights, 2);

    // The clusters under each light hold it; between them they are empty.
    let clusters = renderer
        .capture(
            &scene,
            &RenderSettings::with_view(DebugView::LightClusters),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    let one_light = [0, 64, 255];
    assert_rgb_near(clusters.image.pixel(below.0, below.1), one_light, 1);
    let right = pixel_of(&scene, Vec3::new(4.0, 0.0, 0.0));
    assert_rgb_near(clusters.image.pixel(right.0, right.1), one_light, 1);
    assert_rgb_near(clusters.image.pixel(between.0, between.1), [0, 0, 0], 0);
}

/// Pixels along `row` from `from` to `to` (inclusive, either order) whose luma lies strictly
/// inside the middle 80% between `low` and `high`: the width of an edge.
fn edge_width(
    image: &ferro_render::Image,
    row: u32,
    (from, to): (u32, u32),
    low: f32,
    high: f32,
) -> usize {
    let span = high - low;
    (from.min(to)..=from.max(to))
        .map(|x| luma(image.pixel(x, row)))
        .filter(|&l| l > low + 0.1 * span && l < high - 0.1 * span)
        .count()
}

#[test]
fn shadow_softness_widens_the_penumbra() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (plane, gray) = floor(&mut renderer, 0.5);
    let wall = renderer
        .add_mesh("test/wall", &procedural::block(Vec3::new(0.2, 3.0, 12.0)))
        .expect("mesh");
    // A 3 m wall along z under a sun 45 degrees high from +x: the shadow of its top edge falls
    // on the floor along x = -3.1, seen from above.
    let mut scene = scene(
        Vec3::new(-3.0, 6.0, 3.0),
        Vec3::new(-3.0, 0.0, 0.0),
        vec![
            instance(plane, gray, Transform::IDENTITY),
            instance(
                wall,
                gray,
                Transform::from_translation(Vec3::new(0.0, 1.5, 0.0)),
            ),
        ],
    );
    scene.sun = Sun {
        direction: Vec3::new(-1.0, -1.0, 0.0),
        intensity: 2.0,
        ..Sun::default()
    };
    scene.sky = Sky::uniform([0.1; 3]);
    let shaded = pixel_of(&scene, Vec3::new(-1.6, 0.0, 0.0));
    let open = pixel_of(&scene, Vec3::new(-4.8, 0.0, 0.0));
    assert_eq!(shaded.1, open.1, "the scan runs along one row");
    let mut widths = Vec::new();
    for softness in [0.0, 1.0, 4.0] {
        // One coarse cascade, so a texel covers a few pixels.
        let settings = RenderSettings {
            shadows: ShadowSettings {
                cascades: 1,
                resolution: 256,
                distance: 12.0,
                softness,
                ..ShadowSettings::default()
            },
            ..linear()
        };
        let image = renderer
            .capture(&scene, &settings, WIDTH, HEIGHT)
            .expect("capture")
            .image;
        let (low, high) = (
            luma(image.pixel(shaded.0, shaded.1)),
            luma(image.pixel(open.0, open.1)),
        );
        assert!(
            high > low + 60.0,
            "softness {softness}: shadow {low}, light {high}"
        );
        widths.push(edge_width(&image, open.1, (shaded.0, open.0), low, high));
    }
    // The PCF taps sit `softness` texels apart: the edge widens with them.
    assert!(
        widths[0] <= widths[1] && widths[1] < widths[2] && widths[2] >= widths[0] + 6,
        "penumbra widths in pixels for softness 0, 1 and 4: {widths:?}"
    );
}

#[test]
fn a_full_cluster_keeps_its_first_lights() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (plane, white) = floor(&mut renderer, 1.0);
    let base = dark(scene(
        Vec3::new(0.0, 5.0, 7.0),
        Vec3::ZERO,
        vec![instance(plane, white, Transform::IDENTITY)],
    ));
    // 130 lights around the same point, more than a cluster holds (ADR-0100: 127, the lowest
    // indices first): 127 dim white ones, then three bright red ones that must be left out.
    let light = |i: usize, color: [f32; 3], intensity: f32| {
        let angle = i as f32 * 0.7;
        Light::Point(PointLight {
            position: Vec3::new(0.05 * angle.cos(), 1.0, 0.05 * angle.sin()),
            color,
            intensity,
            range: 3.0,
        })
    };
    let kept: Vec<Light> = (0..127).map(|i| light(i, [1.0; 3], 0.005)).collect();
    let mut crowded = base.clone();
    crowded.lights = kept.clone();
    crowded
        .lights
        .extend((127..130).map(|i| light(i, [1.0, 0.0, 0.0], 1.0)));
    let mut first_only = base;
    first_only.lights = kept;
    let below = pixel_of(&crowded, Vec3::ZERO);
    let render = |renderer: &mut Renderer, scene: &RenderScene, settings: &RenderSettings| {
        renderer
            .capture(scene, settings, WIDTH, HEIGHT)
            .expect("capture")
    };
    let full = render(&mut renderer, &crowded, &linear());
    assert_eq!(full.info.metrics.visible_lights, 130);
    let pixel = full.image.pixel(below.0, below.1);
    assert!(
        pixel[0] > 20 && pixel[0].abs_diff(pixel[1]) <= 1 && pixel[1] == pixel[2],
        "the floor below is lit by the white lights only: {pixel:?}"
    );
    let reference = render(&mut renderer, &first_only, &linear());
    assert_eq!(
        pixel,
        reference.image.pixel(below.0, below.1),
        "the same light as the first 127 lights alone"
    );
    // The light clusters view shows a full cluster in white.
    let clusters = RenderSettings::with_view(DebugView::LightClusters);
    let view = render(&mut renderer, &crowded, &clusters);
    assert_rgb_near(view.image.pixel(below.0, below.1), [255; 3], 0);
}

#[test]
fn a_spot_light_lights_its_cone_only() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (plane, white) = floor(&mut renderer, 1.0);
    let mut scene = dark(scene(
        Vec3::new(0.0, 5.0, 7.0),
        Vec3::ZERO,
        vec![instance(plane, white, Transform::IDENTITY)],
    ));
    scene.lights = vec![Light::Spot(SpotLight {
        position: Vec3::new(0.0, 3.0, 0.0),
        direction: Vec3::NEG_Y,
        intensity: 9.0,
        range: 6.0,
        inner_angle_degrees: 10.0,
        outer_angle_degrees: 20.0,
        ..SpotLight::default()
    })];
    let capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let at = |x: f32| {
        let (px, py) = pixel_of(&scene, Vec3::new(x, 0.0, 0.0));
        capture.image.pixel(px, py)
    };
    // 9.5° off the axis: inside the inner cone; 34° off the axis: outside the cone.
    let inside = at(0.5);
    assert!(inside[0] > 100, "inside the cone {inside:?}");
    assert_rgb_near(at(2.0), [0, 0, 0], 0);
    assert!(
        luma(at(0.0)) >= luma(inside) - 2.0,
        "the axis is the brightest"
    );
}

#[test]
fn lights_up_to_the_budget_render_and_lights_out_of_view_are_culled() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (plane, white) = floor(&mut renderer, 1.0);
    let mut scene = dark(scene(
        Vec3::new(0.0, 5.0, 7.0),
        Vec3::ZERO,
        vec![instance(plane, white, Transform::IDENTITY)],
    ));
    // A 32 x 32 grid of small lights; those far behind the camera are out of view.
    scene.lights = (0..MAX_LIGHTS)
        .map(|i| {
            let (x, z) = ((i % 32) as f32 - 15.5, (i / 32) as f32 - 15.5);
            Light::Point(PointLight {
                position: Vec3::new(x * 2.0, 0.5, z * 2.0),
                color: [1.0, 0.8, 0.6],
                intensity: 0.2,
                range: 2.5,
            })
        })
        .collect();
    let capture = renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let visible = capture.info.metrics.visible_lights;
    assert!(
        visible > 100 && (visible as usize) < MAX_LIGHTS,
        "{visible} visible lights"
    );
    let center = capture.image.pixel(WIDTH / 2, HEIGHT / 2);
    assert!(luma(center) > 0.0, "the floor is lit: {center:?}");

    scene.lights.push(scene.lights[0]);
    match renderer.capture(&scene, &linear(), WIDTH, HEIGHT) {
        Err(RenderError::InvalidScene { field, .. }) => assert_eq!(field, "lights"),
        other => panic!("expected the light budget error, got {other:?}"),
    }
}
