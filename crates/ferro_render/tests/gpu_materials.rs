//! GPU tests of the M4 material models, the enemy highlight, frustum culling and the overdraw
//! and wireframe views (ADR-0101), checked by pixel properties. Without a usable adapter every
//! test reports `skipped` and passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

mod support;

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use ferro_render::{
    DebugView, Highlight, MaterialDesc, MaterialHandle, MaterialModel, RenderScene, RenderSettings,
    Renderer, Sky, SsaoSettings, Sun, procedural,
};
use support::{
    HEIGHT, WIDTH, assert_rgb_near, instance, linear, linear_with_shadows, lit, luma, pixel_of,
    renderer, scene, srgb_byte,
};

/// A 4x4 texture whose left half is transparent and right half opaque `rgb` (sRGB bytes).
fn half_cut_texture(rgb: [u8; 3]) -> TextureData {
    let [r, g, b] = rgb;
    let mut pixels = Vec::new();
    for _ in 0..4 {
        for x in 0..4 {
            pixels.extend([r, g, b, if x < 2 { 0 } else { 255 }]);
        }
    }
    TextureData {
        width: 4,
        height: 4,
        layers: 1,
        cube: false,
        format: TextureFormat::Rgba8UnormSrgb,
        mips: vec![pixels],
    }
}

/// A quad facing +Z through the origin, 2 x 2 m (U along +X).
fn quad_facing_camera(z: f32, scale: f32) -> Transform {
    Transform {
        translation: Vec3::new(0.0, 0.0, z),
        rotation: Quat::from_rotation_x(90f32.to_radians()),
        scale: Vec3::splat(scale),
    }
}

/// A material that shows only its emission (`StandardPbr`-shaded models with a black albedo
/// in a scene without light).
fn glowing(
    renderer: &mut Renderer,
    model: MaterialModel,
    rgb: [f32; 3],
    opacity: f32,
) -> MaterialHandle {
    lit(
        renderer,
        MaterialDesc {
            emissive: rgb,
            opacity,
            ..MaterialDesc::solid(model, [0.0; 3])
        },
    )
}

/// No sun and a black sky, so no indirect light either.
fn dark(mut scene: RenderScene) -> RenderScene {
    scene.sun.intensity = 0.0;
    scene.sky = Sky::uniform([0.0; 3]);
    scene
}

#[test]
fn foliage_alpha_test_cuts_and_draws_both_faces() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let plane = renderer
        .add_mesh("test/plane", &procedural::plane(2.0, 2.0))
        .expect("mesh");
    let leaves = renderer
        .add_texture("test/leaves", &half_cut_texture([40, 200, 40]))
        .expect("texture");
    let foliage = lit(
        &mut renderer,
        MaterialDesc {
            albedo: Some(leaves),
            ..MaterialDesc::solid(MaterialModel::Foliage, [1.0; 3])
        },
    );
    // A gray-blue sky: the background of the cut half and the indirect light of the back face.
    let background = [0.25, 0.25, 0.3];
    // The cut half is at world x < 0 whichever side the quad is seen from; from behind (eye
    // at -Z) the back face shows, mirrored on screen.
    let (cut_x, kept_x) = (-0.5, 0.5);
    for eye in [3.0, -3.0] {
        let scene = RenderScene {
            sky: Sky::uniform(background),
            ..scene(
                Vec3::new(0.0, 0.0, eye),
                Vec3::ZERO,
                vec![instance(plane, foliage, quad_facing_camera(0.0, 1.0))],
            )
        };
        let capture = renderer
            .capture(&scene, &linear(), WIDTH, HEIGHT)
            .expect("capture");
        let at = |x: f32| {
            let (px, py) = pixel_of(&scene, Vec3::new(x, 0.0, 0.0));
            capture.image.pixel(px, py)
        };
        assert_rgb_near(at(cut_x), background.map(srgb_byte), 1);
        let kept = at(kept_x);
        assert!(
            kept[1] > kept[0] + 30 && kept[1] > kept[2] + 30,
            "eye at z = {eye}: the opaque half is drawn {kept:?}"
        );
        // Each side faces its viewer: +Z from the front, -Z from behind.
        let normals = renderer
            .capture(
                &scene,
                &RenderSettings::with_view(DebugView::Normals),
                WIDTH,
                HEIGHT,
            )
            .expect("capture");
        let (px, py) = pixel_of(&scene, Vec3::new(kept_x, 0.0, 0.0));
        let z = if eye > 0.0 { 255 } else { 0 };
        assert_rgb_near(normals.image.pixel(px, py), [128, 128, z], 1);
        // The wireframe shows the faces the other passes draw, both of them here, as whole
        // triangles: the gray fill of a vertical face (0.18 + 0.12 * 0.5) on both halves.
        let wireframe = renderer
            .capture(
                &scene,
                &RenderSettings::with_view(DebugView::Wireframe),
                WIDTH,
                HEIGHT,
            )
            .expect("capture");
        let fill = (0.24_f32 * 255.0).round() as u8;
        for x in [kept_x, cut_x] {
            let (px, py) = pixel_of(&scene, Vec3::new(x, 0.0, 0.0));
            assert_rgb_near(wireframe.image.pixel(px, py), [fill; 3], 1);
        }
    }

    // The alpha test cuts the shadow too: a leaf sheet 1 m above the floor, the sun above it.
    let floor = renderer
        .add_mesh("test/floor", &procedural::plane(20.0, 20.0))
        .expect("mesh");
    let gray = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3]),
    );
    let mut scene = scene(
        Vec3::new(0.0, 0.5, 4.0),
        Vec3::new(0.0, 0.0, 0.0),
        vec![
            instance(floor, gray, Transform::IDENTITY),
            instance(
                plane,
                foliage,
                Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
            ),
        ],
    );
    scene.sun = Sun {
        direction: Vec3::new(0.0, -1.0, 0.01),
        intensity: 2.0,
        ..Sun::default()
    };
    let capture = renderer
        .capture(&scene, &linear_with_shadows(), WIDTH, HEIGHT)
        .expect("capture");
    let at = |x: f32| {
        let (px, py) = pixel_of(&scene, Vec3::new(x, 0.0, 0.0));
        luma(capture.image.pixel(px, py))
    };
    assert!(
        at(-0.5) > at(0.5) + 40.0,
        "light passes the cut half ({}) but not the opaque one ({})",
        at(-0.5),
        at(0.5)
    );
}

#[test]
fn transparents_blend_back_to_front_in_any_input_order() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let plane = renderer
        .add_mesh("test/plane", &procedural::plane(2.0, 2.0))
        .expect("mesh");
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let red = glowing(
        &mut renderer,
        MaterialModel::Transparent,
        [1.0, 0.0, 0.0],
        0.5,
    );
    let blue = glowing(
        &mut renderer,
        MaterialModel::Transparent,
        [0.0, 0.0, 1.0],
        0.5,
    );
    let white = glowing(&mut renderer, MaterialModel::StandardPbr, [1.0; 3], 1.0);
    let near = instance(plane, red, quad_facing_camera(0.5, 0.5));
    // The far quad is larger, so it also shows alone around the near one.
    let far = instance(plane, blue, quad_facing_camera(-0.5, 1.0));
    let mut images = Vec::new();
    for instances in [vec![near, far], vec![far, near]] {
        let scene = dark(scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO, instances));
        let capture = renderer
            .capture(&scene, &linear(), WIDTH, HEIGHT)
            .expect("capture");
        // Far blue (0, 0, 0.5), then near red over it: (0.5, 0, 0.25).
        let overlap = capture.image.pixel(WIDTH / 2, HEIGHT / 2);
        assert_rgb_near(overlap, [srgb_byte(0.5), 0, srgb_byte(0.25)], 2);
        let (x, y) = pixel_of(&scene, Vec3::new(0.75, 0.0, -0.5));
        assert_rgb_near(capture.image.pixel(x, y), [0, 0, srgb_byte(0.5)], 2);
        assert_eq!(
            capture
                .info
                .metrics
                .pass("transparent")
                .map(|p| p.draw_calls),
            Some(2)
        );
        images.push(capture.image);
    }
    assert!(images[0] == images[1], "the input order does not matter");

    // An opaque box in front hides them; one behind them shows through.
    for (z, hidden) in [(1.5, true), (-1.5, false)] {
        let occluder = instance(
            cube,
            white,
            Transform::from_translation(Vec3::new(0.0, 0.0, z)).with_scale(Vec3::splat(0.4)),
        );
        let scene = dark(scene(
            Vec3::new(0.0, 0.0, 3.0),
            Vec3::ZERO,
            vec![near, far, occluder],
        ));
        let capture = renderer
            .capture(&scene, &linear(), WIDTH, HEIGHT)
            .expect("capture");
        let center = capture.image.pixel(WIDTH / 2, HEIGHT / 2);
        if hidden {
            assert_rgb_near(center, [255, 255, 255], 1);
        } else {
            // White behind blue and red: ((1 * 0.5 + 0) * 0.5 + 0.5, 0.25, ...) mixes, never white.
            assert!(center[0] < 250 && center[0] > srgb_byte(0.5), "{center:?}");
        }
    }
}

#[test]
fn emissive_surfaces_emit_albedo_times_emission_unlit() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let sign = lit(
        &mut renderer,
        MaterialDesc {
            emissive: [2.0; 3],
            ..MaterialDesc::solid(MaterialModel::Emissive, [0.5, 0.25, 1.0])
        },
    );
    let mut scene = scene(
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::ZERO,
        vec![instance(cube, sign, Transform::IDENTITY)],
    );
    // Radiance (1, 0.5, 2) one stop down: (0.5, 0.25, 1).
    let settings = RenderSettings {
        exposure_ev: -1.0,
        ..linear()
    };
    let expected = [srgb_byte(0.5), srgb_byte(0.25), 255];
    let lit_scene = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    assert_rgb_near(lit_scene.image.pixel(WIDTH / 2, HEIGHT / 2), expected, 1);
    scene = dark(scene);
    let dark_scene = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    assert_eq!(
        lit_scene.image.pixel(WIDTH / 2, HEIGHT / 2),
        dark_scene.image.pixel(WIDTH / 2, HEIGHT / 2),
        "lights do not change it"
    );
    let view = renderer
        .capture(
            &scene,
            &RenderSettings::with_view(DebugView::Albedo),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    assert_rgb_near(
        view.image.pixel(WIDTH / 2, HEIGHT / 2),
        [0.5_f32, 0.25, 1.0].map(srgb_byte),
        1,
    );
}

#[test]
fn highlights_tint_and_outline_the_instance() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(0.5, 64, 32))
        .expect("mesh");
    let gray = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.4; 3]),
    );
    let background = [0.1, 0.1, 0.1];
    let make = |highlight: Option<Highlight>| {
        let mut enemy = instance(sphere, gray, Transform::IDENTITY);
        enemy.highlight = highlight;
        RenderScene {
            sky: Sky::uniform(background),
            ..scene(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, vec![enemy])
        }
    };
    // The silhouette is 24 pixels from the center; 2 pixels outside it is background.
    let outside = (WIDTH / 2, HEIGHT / 2 - 26);
    let plain = renderer
        .capture(&make(None), &linear(), WIDTH, HEIGHT)
        .expect("capture");
    assert_rgb_near(
        plain.image.pixel(outside.0, outside.1),
        background.map(srgb_byte),
        1,
    );
    assert_eq!(
        plain.info.metrics.pass("opaque").map(|p| p.draw_calls),
        Some(1)
    );

    let tinted = renderer
        .capture(
            &make(Some(Highlight {
                color: [1.0, 0.0, 0.0],
                tint: 1.0,
                outline_px: 0.0,
            })),
            &linear(),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    assert_rgb_near(tinted.image.pixel(WIDTH / 2, HEIGHT / 2), [255, 0, 0], 1);
    assert_rgb_near(
        tinted.image.pixel(outside.0, outside.1),
        background.map(srgb_byte),
        1,
    );

    let outlined = renderer
        .capture(
            &make(Some(Highlight {
                color: [1.0, 0.5, 0.0],
                tint: 0.0,
                outline_px: 4.0,
            })),
            &linear(),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    assert_rgb_near(
        outlined.image.pixel(outside.0, outside.1),
        [255, srgb_byte(0.5), 0],
        2,
    );
    // The inside keeps its shading; the outline is one more draw call.
    assert_eq!(
        outlined.image.pixel(WIDTH / 2, HEIGHT / 2),
        plain.image.pixel(WIDTH / 2, HEIGHT / 2)
    );
    assert_eq!(
        outlined.info.metrics.pass("opaque").map(|p| p.draw_calls),
        Some(2)
    );
    // Debug views show surfaces only.
    let albedo = renderer
        .capture(
            &make(Some(Highlight::default())),
            &RenderSettings::with_view(DebugView::Albedo),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    assert_rgb_near(albedo.image.pixel(outside.0, outside.1), [0, 0, 0], 0);
}

#[test]
fn transparent_instances_take_the_tint_but_no_outline() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sphere = renderer
        .add_mesh("test/sphere", &procedural::uv_sphere(0.5, 64, 32))
        .expect("mesh");
    // Black glass in a dark scene: only what the highlight adds can show through it.
    let glass = lit(
        &mut renderer,
        MaterialDesc {
            opacity: 0.2,
            ..MaterialDesc::solid(MaterialModel::Transparent, [0.0; 3])
        },
    );
    let make = |highlight: Highlight| {
        let mut enemy = instance(sphere, glass, Transform::IDENTITY);
        enemy.highlight = Some(highlight);
        dark(scene(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, vec![enemy]))
    };
    let green = |tint: f32, outline_px: f32| Highlight {
        color: [0.0, 1.0, 0.0],
        tint,
        outline_px,
    };
    let capture = |scene: &RenderScene, renderer: &mut Renderer| {
        renderer
            .capture(scene, &linear(), WIDTH, HEIGHT)
            .expect("capture")
    };
    // The outline's hull would be drawn in the opaque pass, before the glass, and fill the
    // whole silhouette with the highlight color (ADR-0101): a transparent instance has none.
    let plain = capture(&make(green(0.0, 0.0)), &mut renderer);
    let outlined = capture(&make(green(0.0, 3.0)), &mut renderer);
    assert_rgb_near(outlined.image.pixel(WIDTH / 2, HEIGHT / 2), [0, 0, 0], 0);
    assert!(
        outlined.image == plain.image,
        "the outline changed the image"
    );
    assert_eq!(
        outlined.info.metrics.pass("opaque").map(|p| p.draw_calls),
        Some(0)
    );
    // The tint still applies: half way to green, then 20% opaque over black.
    let tinted = capture(&make(green(0.5, 3.0)), &mut renderer);
    assert_rgb_near(
        tinted.image.pixel(WIDTH / 2, HEIGHT / 2),
        [0, srgb_byte(0.5 * 0.2), 0],
        1,
    );
}

#[test]
fn frustum_culling_drops_off_screen_instances() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let gray = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3]),
    );
    let at = |x: f32, z: f32| {
        instance(
            cube,
            gray,
            Transform::from_translation(Vec3::new(x, 0.0, z)),
        )
    };
    let scene = scene(
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::ZERO,
        vec![at(0.0, 0.0), at(100.0, 0.0), at(0.0, 10.0)],
    );
    // With SSAO, so the depth prepass draws too.
    let settings = RenderSettings {
        ssao: SsaoSettings::default(),
        ..linear()
    };
    let capture = renderer
        .capture(&scene, &settings, WIDTH, HEIGHT)
        .expect("capture");
    let metrics = &capture.info.metrics;
    assert_eq!((metrics.instances, metrics.culled_instances), (1, 2));
    for name in ["depth_prepass", "opaque"] {
        let pass = metrics.pass(name).expect("pass");
        assert_eq!((pass.draw_calls, pass.triangles), (1, 12), "{name}");
    }
}

#[test]
fn overdraw_counts_the_fragments_of_each_pixel() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let plane = renderer
        .add_mesh("test/plane", &procedural::plane(2.0, 2.0))
        .expect("mesh");
    let glass = glowing(&mut renderer, MaterialModel::Transparent, [0.2; 3], 0.3);
    // Three stacked panes of decreasing size: 3 fragments at the center, 1 at the edge.
    let panes = [(0.0, 0.25), (-0.5, 0.5), (-1.0, 1.0)]
        .map(|(z, scale)| instance(plane, glass, quad_facing_camera(z, scale)));
    let scene = scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO, panes.to_vec());
    let capture = renderer
        .capture(
            &scene,
            &RenderSettings::with_view(DebugView::Overdraw),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    // Count ramp: 3 yellow (1, 0.9, 0), 1 blue (0, 0.25, 1), none black.
    assert_rgb_near(capture.image.pixel(WIDTH / 2, HEIGHT / 2), [255, 230, 0], 1);
    let (x, y) = pixel_of(&scene, Vec3::new(0.75, 0.0, -1.0));
    assert_rgb_near(capture.image.pixel(x, y), [0, 64, 255], 1);
    assert_rgb_near(capture.image.pixel(1, 1), [0, 0, 0], 0);
}

#[test]
fn wireframe_shows_triangle_edges_over_gray_surfaces() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("test/cube", &procedural::cube(1.0))
        .expect("mesh");
    let red = lit(
        &mut renderer,
        MaterialDesc::solid(MaterialModel::StandardPbr, [1.0, 0.0, 0.0]),
    );
    let scene = scene(
        Vec3::new(0.0, 0.0, 2.5),
        Vec3::ZERO,
        vec![instance(cube, red, Transform::IDENTITY)],
    );
    let capture = renderer
        .capture(
            &scene,
            &RenderSettings::with_view(DebugView::Wireframe),
            WIDTH,
            HEIGHT,
        )
        .expect("capture");
    // The front face's diagonal runs through its center; off the edges the fill is gray
    // (0.18 + 0.12 * 0.5 for a normal facing the camera).
    assert!(capture.image.pixel(WIDTH / 2, HEIGHT / 2)[0] > 200);
    let (x, y) = pixel_of(&scene, Vec3::new(0.25, 0.25, 0.5));
    let fill = (0.24_f32 * 255.0).round() as u8;
    assert_rgb_near(capture.image.pixel(x, y), [fill; 3], 1);
    assert_rgb_near(capture.image.pixel(1, 1), [0, 0, 0], 0);
    assert_eq!(
        capture.info.metrics.pass("opaque").map(|p| p.triangles),
        Some(12)
    );
}
