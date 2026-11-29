//! Offscreen captures of a world on the GPU (ADR-0110, ADR-0111, ADR-0113), checked with pixel
//! probes.
//! Without a usable adapter every test writes `skipped ...` on the process stderr and passes;
//! with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

use std::fs;
use std::io::Write as _;

use ferro_app::render::{CameraChoice, Offscreen, ShotError, ShotSpec, View};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, ContentRoot, Transform};
use ferro_ecs::{Name, World};
use ferro_render::{AdapterRequest, Camera as RenderCamera};
use ferro_scene::{
    Camera, Environment, Highlight, MeshRenderer, PointLight, Primitive, Sky, Style, Sun,
};

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures.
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

/// An offscreen renderer of `content`, or `None` after reporting the skip.
fn offscreen(content: &std::path::Path) -> Option<Offscreen> {
    match Offscreen::new(&AdapterRequest::from_env(), ContentRoot::new(content)) {
        Ok(offscreen) => Some(offscreen),
        Err(err) if err.is_no_adapter() => {
            assert!(
                !gpu_required(),
                "FERRO_GPU_REQUIRE is set, but no adapter is usable: {err}"
            );
            let test = std::thread::current()
                .name()
                .unwrap_or("a GPU test")
                .to_owned();
            // A failed write to stderr has nowhere else to go.
            let _ = writeln!(std::io::stderr(), "skipped {test}: {err}");
            None
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    }
}

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

/// A content folder with a red and a gray material.
fn content() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary folder");
    fs::create_dir_all(dir.path().join("materials")).expect("folder");
    fs::write(
        dir.path().join("materials/red.ron"),
        "Material(albedo_tint: (0.8, 0.05, 0.05), roughness_scale: 0.8)",
    )
    .expect("write");
    fs::write(
        dir.path().join("materials/gray.ron"),
        "Material(albedo_tint: (0.5, 0.5, 0.5), roughness_scale: 0.9)",
    )
    .expect("write");
    dir
}

/// A 40 x 40 m floor, a 1 m red cube on it at (0, 0.5, 0) and a camera 6 m away at eye
/// height, looking at the cube.
fn range() -> World {
    let mut world = World::new();
    ferro_scene::register(&mut world).expect("register");
    world.insert_resource(Environment::default());
    world
        .spawn((
            Name::new("floor"),
            MeshRenderer {
                mesh: None,
                primitive: Some(Primitive::Plane),
                material: asset("materials/gray.ron"),
            },
            Transform::IDENTITY.with_scale(Vec3::new(40.0, 1.0, 40.0)),
        ))
        .expect("spawn");
    world
        .spawn((
            Name::new("box"),
            MeshRenderer {
                mesh: None,
                primitive: Some(Primitive::Cube),
                material: asset("materials/red.ron"),
            },
            Transform::from_translation(Vec3::new(0.0, 0.5, 0.0)),
        ))
        .expect("spawn");
    let eye = RenderCamera::look_at(Vec3::new(0.0, 1.6, 6.0), Vec3::new(0.0, 0.5, 0.0));
    world
        .spawn((Name::new("cam"), Camera::default(), eye.transform))
        .expect("spawn");
    world
}

fn rgb(image: &ferro_render::Image, x: u32, y: u32) -> [i32; 3] {
    let [r, g, b, _] = image.pixel(x, y);
    [i32::from(r), i32::from(g), i32::from(b)]
}

/// The pixel of a `width` x `height` image where `camera` projects `point`.
fn pixel_of(camera: &RenderCamera, (width, height): (u32, u32), point: Vec3) -> (u32, u32) {
    let clip = camera.view_projection(width as f32 / height as f32) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = ((ndc.x * 0.5 + 0.5) * width as f32) as u32;
    let y = ((0.5 - ndc.y * 0.5) * height as f32) as u32;
    (x, y)
}

/// The sum of the channels of a pixel.
fn brightness([r, g, b]: [i32; 3]) -> i32 {
    r + g + b
}

#[test]
fn a_capture_shows_sky_above_floor_below_and_the_box_in_the_middle() {
    let content = content();
    let Some(mut offscreen) = offscreen(content.path()) else {
        return;
    };
    let world = range();
    let spec = ShotSpec {
        width: 160,
        height: 90,
        ..ShotSpec::default()
    };
    let shot = offscreen.capture(&world, &spec).expect("shot");
    assert_eq!(shot.camera, "cam");
    let image = &shot.capture.image;
    assert_eq!((image.width(), image.height()), (160, 90));
    let [r, g, b] = rgb(image, 80, 2);
    assert!(b > r + 20 && b > g, "sky at the top: {:?}", [r, g, b]);
    let [r, g, b] = rgb(image, 80, 87);
    assert!(
        (r - g).abs() < 16 && (g - b).abs() < 16 && r > 40,
        "gray floor at the bottom: {:?}",
        [r, g, b]
    );
    // The box center, projected by the camera of the frame.
    let camera = shot.capture.info.camera;
    let clip = camera.view_projection(160.0 / 90.0) * Vec3::new(0.0, 0.5, 0.0).extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = ((ndc.x * 0.5 + 0.5) * 160.0) as u32;
    let y = ((0.5 - ndc.y * 0.5) * 90.0) as u32;
    let [r, g, b] = rgb(image, x, y);
    assert!(
        r > g + 40 && r > b + 40,
        "red box at ({x}, {y}): {:?}",
        [r, g, b]
    );
    assert!(shot.warnings.is_empty(), "{:?}", shot.warnings);
    assert_eq!(shot.capture.info.metrics.instances, 2);

    // The albedo view of the same frame: the box is its albedo, the sky black (ADR-0024).
    let albedo = offscreen
        .capture(
            &world,
            &ShotSpec {
                view: "albedo".parse::<View>().expect("a view"),
                ..spec.clone()
            },
        )
        .expect("albedo shot");
    let image = &albedo.capture.image;
    assert_eq!(rgb(image, 80, 2), [0, 0, 0], "debug views have a black sky");
    let [r, g, b] = rgb(image, x, y);
    // sRGB of linear 0.8 and 0.05.
    assert!(
        (r - 231).abs() <= 3 && (g - 63).abs() <= 3 && (b - 63).abs() <= 3,
        "{:?}",
        [r, g, b]
    );
}

#[test]
fn a_shot_of_a_broken_scene_fails_with_every_problem() {
    let content = content();
    let Some(mut offscreen) = offscreen(content.path()) else {
        return;
    };
    let mut world = range();
    world
        .spawn((
            Name::new("ghost"),
            MeshRenderer {
                mesh: None,
                primitive: Some(Primitive::Sphere),
                material: asset("materials/missing.ron"),
            },
            Transform::IDENTITY,
        ))
        .expect("spawn");
    let spec = ShotSpec {
        width: 32,
        height: 18,
        ..ShotSpec::default()
    };
    match offscreen.capture(&world, &spec) {
        Err(ShotError::Content(issues)) => {
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].target, "ghost:MeshRenderer.material");
        }
        other => panic!("expected content problems, got {other:?}"),
    }
    let named = ShotSpec {
        camera: CameraChoice::Named("nobody".to_owned()),
        ..spec
    };
    assert!(matches!(
        offscreen.capture(&world, &named),
        Err(ShotError::Camera(_))
    ));
}

#[test]
fn sky_images_styles_highlights_and_point_lights_reach_the_image() {
    let content = content();
    let sky = content.path().join("hdri/orange.hdr");
    fs::create_dir_all(sky.parent().expect("a folder")).expect("folder");
    image::Rgb32FImage::from_pixel(64, 32, image::Rgb([1.0, 0.4, 0.1]))
        .save(&sky)
        .expect("write hdr");
    fs::create_dir_all(content.path().join("style")).expect("folder");
    fs::write(
        content.path().join("style/dark.ron"),
        "Style(exposure_ev: -2.0)",
    )
    .expect("write");
    let Some(mut offscreen) = offscreen(content.path()) else {
        return;
    };
    let size = (160, 90);
    let spec = ShotSpec {
        width: size.0,
        height: size.1,
        ..ShotSpec::default()
    };
    let mut world = range();
    let base = offscreen.capture(&world, &spec).expect("shot");
    let camera = base.capture.info.camera;
    let floor = pixel_of(&camera, size, Vec3::new(-2.0, 0.0, 2.0));
    let center = pixel_of(&camera, size, Vec3::new(0.0, 0.5, 0.0));
    let at = |shot: &ferro_app::render::Shot, (x, y): (u32, u32)| rgb(&shot.capture.image, x, y);

    // The sky image is the background (and the light).
    world.insert_resource(Environment {
        sky_hdri: Some(asset("hdri/orange.hdr")),
        ..Environment::default()
    });
    let orange = offscreen.capture(&world, &spec).expect("shot");
    let [r, g, b] = at(&orange, (80, 2));
    assert!(r > g + 30 && g > b, "an orange sky: {:?}", [r, g, b]);
    assert!(orange.warnings.is_empty(), "{:?}", orange.warnings);

    // The style's exposure darkens everything.
    world.insert_resource(Environment::default());
    world.insert_resource(Style {
        file: asset("style/dark.ron"),
    });
    let dark = offscreen.capture(&world, &spec).expect("shot");
    assert_eq!(dark.capture.info.settings.exposure_ev, -2.0);
    assert!(
        brightness(at(&dark, floor)) + 60 < brightness(at(&base, floor)),
        "darker floor: {:?} vs {:?}",
        at(&dark, floor),
        at(&base, floor)
    );
    world.remove_resource::<Style>();

    // A green highlight with full tint on the box.
    let cube = world.find_by_name("box").expect("the box");
    world
        .insert(
            cube,
            Highlight {
                color: [0.0, 1.0, 0.0],
                tint: 1.0,
                outline_px: 0.0,
            },
        )
        .expect("highlight");
    let green = offscreen.capture(&world, &spec).expect("shot");
    let [r, g, b] = at(&green, center);
    assert!(g > r + 60 && g > b + 60, "a green box: {:?}", [r, g, b]);
    world.remove::<Highlight>(cube);

    // In the dark, a point light lights the floor around it only.
    world.insert_resource(Environment {
        sun: Sun {
            intensity: 0.0,
            ..Sun::default()
        },
        sky: Sky {
            intensity: 0.02,
            ..Sky::default()
        },
        ..Environment::default()
    });
    world
        .spawn((
            Name::new("lamp"),
            PointLight {
                intensity: 20.0,
                range: 3.0,
                ..PointLight::default()
            },
            Transform::from_translation(Vec3::new(2.0, 0.5, 2.0)),
        ))
        .expect("spawn");
    let lit = offscreen.capture(&world, &spec).expect("shot");
    assert_eq!(lit.capture.info.metrics.visible_lights, 1);
    let near = at(&lit, pixel_of(&camera, size, Vec3::new(2.0, 0.0, 2.0)));
    let far = at(&lit, floor);
    assert!(
        brightness(near) > brightness(far) + 120,
        "lit under the lamp {near:?}, dark beyond its range {far:?}"
    );
}
