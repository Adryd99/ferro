//! The bake input of a world without a GPU (ADR-0192): the extract on a CPU backend gives the
//! light probe bake the world-space triangles of what does not move, with the materials it is
//! drawn with, the sun, the static local lights and the sky; moving and transparent entities
//! are left out, and problems are issues as in a frame.

use std::fs;
use std::path::Path;

use ferro_app::render::{BakeInput, bake_input};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{AssetPath, ContentRoot, Transform};
use ferro_ecs::{Entity, Name, World};
use ferro_physics::{CharacterController, Hitboxes, RigidBody};
use ferro_render::bake::{self, BakeEnvironment, BakeMaterial, BakeSettings};
use ferro_render::{Light, procedural};
use ferro_scene::{
    Attachment, Environment, MeshRenderer, PointLight, Primitive, ProbeVolume, Sky, Sun,
};

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("create folders");
    fs::write(path, text).expect("write");
}

/// A content folder with the materials of the tests: gray, red, a textured wall (a 4 x 4 PNG,
/// half white and half black) and glass.
fn content() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary folder");
    write(
        dir.path(),
        "materials/gray.ron",
        "Material(albedo_tint: (0.5, 0.5, 0.5))",
    );
    write(
        dir.path(),
        "materials/red.ron",
        "Material(albedo_tint: (0.8, 0.1, 0.1))",
    );
    write(
        dir.path(),
        "materials/wall.ron",
        "Material(albedo: \"textures/half.png\", albedo_tint: (1.0, 0.5, 0.5))",
    );
    write(
        dir.path(),
        "materials/glass.ron",
        "Material(model: Transparent, opacity: 0.3)",
    );
    let texture = image::RgbaImage::from_fn(4, 4, |x, _| {
        if x < 2 {
            image::Rgba([255, 255, 255, 255])
        } else {
            image::Rgba([0, 0, 0, 255])
        }
    });
    let path = dir.path().join("textures/half.png");
    fs::create_dir_all(path.parent().expect("a folder")).expect("create folders");
    texture.save(path).expect("write png");
    dir
}

fn world() -> World {
    let mut world = World::new();
    ferro_scene::register(&mut world).expect("register the content types");
    ferro_physics::ecs::register(&mut world).expect("register the physics types");
    world.insert_resource(Environment::default());
    world
}

fn primitive(primitive: Primitive, material: &str) -> MeshRenderer {
    MeshRenderer {
        mesh: None,
        primitive: Some(primitive),
        material: asset(material),
    }
}

fn spawn_drawn(world: &mut World, name: &str, renderer: MeshRenderer, at: Transform) -> Entity {
    world.spawn((Name::new(name), renderer, at)).expect("spawn")
}

/// `child` attached to `parent` at its own world transform.
fn attach(world: &mut World, child: Entity, parent: Entity) {
    world
        .insert(
            child,
            Attachment {
                parent,
                local: Transform::IDENTITY,
            },
        )
        .expect("attach");
}

/// A range: a floor, a textured wall, a static and a dynamic crate, a bot with a body and a
/// lamp, a player with a mesh, a glass pane and a lamp on the wall.
fn range(world: &mut World) {
    spawn_drawn(
        world,
        "floor",
        primitive(Primitive::Plane, "materials/gray.ron"),
        Transform {
            scale: Vec3::new(10.0, 1.0, 10.0),
            ..Transform::IDENTITY
        },
    );
    spawn_drawn(
        world,
        "wall",
        primitive(Primitive::Cube, "materials/wall.ron"),
        Transform::from_translation(Vec3::new(0.0, 1.5, -4.0)),
    );
    let bot = world
        .spawn((
            Name::new("bot"),
            Hitboxes::default(),
            Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)),
        ))
        .expect("spawn");
    let body = spawn_drawn(
        world,
        "bot/body",
        primitive(Primitive::Cube, "materials/red.ron"),
        Transform::from_translation(Vec3::new(2.0, 0.75, 0.0)),
    );
    attach(world, body, bot);
    let held = world
        .spawn((
            Name::new("bot/lamp"),
            PointLight::default(),
            Transform::from_translation(Vec3::new(2.0, 1.5, 0.0)),
        ))
        .expect("spawn");
    attach(world, held, bot);
    let player = spawn_drawn(
        world,
        "player",
        primitive(Primitive::Sphere, "materials/red.ron"),
        Transform::IDENTITY,
    );
    world
        .insert(player, CharacterController::default())
        .expect("a character");
    let fixed = spawn_drawn(
        world,
        "crate_fixed",
        primitive(Primitive::Cube, "materials/gray.ron"),
        Transform::from_translation(Vec3::new(-2.0, 0.5, 0.0)),
    );
    world.insert(fixed, RigidBody::fixed()).expect("a body");
    let thrown = spawn_drawn(
        world,
        "crate_thrown",
        primitive(Primitive::Cube, "materials/gray.ron"),
        Transform::from_translation(Vec3::new(-2.0, 2.0, 0.0)),
    );
    world.insert(thrown, RigidBody::dynamic()).expect("a body");
    spawn_drawn(
        world,
        "glass",
        primitive(Primitive::Plane, "materials/glass.ron"),
        Transform::from_translation(Vec3::new(0.0, 1.0, 2.0)),
    );
    world
        .spawn((
            Name::new("wall_lamp"),
            PointLight {
                intensity: 20.0,
                range: 6.0,
                ..PointLight::default()
            },
            Transform::from_translation(Vec3::new(0.0, 2.5, -3.0)),
        ))
        .expect("spawn");
}

fn input(world: &World, dir: &tempfile::TempDir) -> BakeInput {
    bake_input(world, &ContentRoot::new(dir.path()))
}

#[test]
fn what_does_not_move_is_baked_with_its_materials_lights_and_sky() {
    let dir = content();
    let mut world = world();
    world.insert_resource(Environment {
        sun: Sun {
            direction: [0.0, -1.0, -0.5],
            intensity: 4.0,
            ..Sun::default()
        },
        sky: Sky {
            intensity: 0.5,
            ..Sky::default()
        },
        probe_volume: Some(ProbeVolume::new([-4.0, 0.25, -3.0], [4.0, 2.25, 3.0])),
        ..Environment::default()
    });
    range(&mut world);
    let input = input(&world, &dir);
    assert!(input.is_complete(), "{:?}", input.issues);
    assert!(input.issues.is_empty(), "{:?}", input.issues);
    assert_eq!(input.baked, ["floor", "wall", "crate_fixed"]);
    let left_out: Vec<(&str, &str)> = input
        .left_out
        .iter()
        .map(|left| (left.entity.as_str(), left.reason.as_str()))
        .collect();
    assert_eq!(
        left_out,
        [
            ("bot/body", "moves (`Hitboxes` on `bot`)"),
            ("bot/lamp", "moves (`Hitboxes` on `bot`)"),
            ("player", "moves (`CharacterController` on `player`)"),
            (
                "crate_thrown",
                "moves (`RigidBody (Dynamic)` on `crate_thrown`)"
            ),
            (
                "glass",
                "transparent material `materials/glass.ron` (no shadow, no bounce)"
            ),
        ]
    );

    // A plane, two cubes: the triangles of the renderer's primitives, placed by the transforms.
    let scene = &input.scene;
    let cube = procedural::cube(1.0).indices.len() / 3;
    assert_eq!(scene.triangles.len(), 2 + 2 * cube);
    let (min, max) = scene.bounds().expect("bounds");
    assert_eq!((min, max), ([-5.0, 0.0, -5.0], [5.0, 2.0, 5.0]));
    // One material per material file, in the order of first use; the wall's is the mean of its
    // texture (half white, half black) times its tint.
    assert_eq!(scene.materials.len(), 2);
    assert_eq!(scene.materials[0], BakeMaterial::diffuse([0.5; 3]));
    let wall = scene.materials[1];
    for (found, expected) in wall.albedo.iter().zip([0.5, 0.25, 0.25]) {
        assert!((found - expected).abs() < 1e-6, "{:?}", wall.albedo);
    }
    let materials: Vec<u32> = scene.triangles.iter().map(|t| t.material).collect();
    assert_eq!(materials[..2], [0, 0], "the floor");
    assert!(materials[2..2 + cube].iter().all(|&m| m == 1), "the wall");
    assert!(
        materials[2 + cube..].iter().all(|&m| m == 0),
        "the fixed crate"
    );

    // The sun and sky of the environment, the static lamp only.
    assert_eq!(scene.sun.direction, Vec3::new(0.0, -1.0, -0.5));
    assert_eq!(scene.sun.intensity, 4.0);
    let BakeEnvironment::Sky(sky) = &scene.environment else {
        panic!("the procedural sky: {:?}", scene.environment);
    };
    assert_eq!(sky.intensity, 0.5);
    assert_eq!(scene.lights.len(), 1);
    let Light::Point(lamp) = scene.lights[0] else {
        panic!("a point light");
    };
    assert_eq!(lamp.position, Vec3::new(0.0, 2.5, -3.0));
    assert_eq!((lamp.intensity, lamp.range), (20.0, 6.0));
    assert_eq!(
        input.volume,
        Some(ProbeVolume::new([-4.0, 0.25, -3.0], [4.0, 2.25, 3.0]))
    );

    // The same world gives the same input; it bakes.
    let again = bake_input(&world, &ContentRoot::new(dir.path()));
    assert_eq!(again, input);
    let volume = input.volume.expect("a volume");
    let settings = BakeSettings {
        samples_per_probe: 16,
        bounces: 1,
        threads: 1,
        ..BakeSettings::new(volume.min, volume.max, volume.counts(4.0))
    };
    assert_eq!(settings.counts, [3, 2, 3]);
    let grid = bake::bake(&input.scene, &settings).expect("a bake");
    assert_eq!(grid.coefficients.len(), 18);
    assert_eq!(
        bake::input_hash(&input.scene, &settings),
        bake::input_hash(&again.scene, &settings)
    );
}

#[test]
fn a_sky_image_is_baked_with_its_intensity_and_rotation() {
    let dir = content();
    let image = image::Rgb32FImage::from_pixel(16, 8, image::Rgb([2.0, 1.0, 0.5]));
    let path = dir.path().join("hdri/noon.hdr");
    fs::create_dir_all(path.parent().expect("a folder")).expect("create folders");
    image.save(&path).expect("write hdr");
    let mut world = world();
    world.insert_resource(Environment {
        sky_hdri: Some(asset("hdri/noon.hdr")),
        hdri_intensity: 0.75,
        hdri_rotation_degrees: 30.0,
        ..Environment::default()
    });
    let input = input(&world, &dir);
    assert!(input.issues.is_empty(), "{:?}", input.issues);
    let BakeEnvironment::Map {
        image,
        intensity,
        rotation_degrees,
    } = &input.scene.environment
    else {
        panic!("the sky image: {:?}", input.scene.environment);
    };
    assert_eq!((image.width, image.height), (16, 8));
    assert_eq!(image.texels[0], [2.0, 1.0, 0.5], "linear, as written");
    assert_eq!((*intensity, *rotation_degrees), (0.75, 30.0));
    assert!(input.scene.triangles.is_empty());
    assert_eq!(input.volume, None);
}

#[test]
fn problems_are_issues_and_moving_entities_never_fail_the_bake() {
    let dir = content();
    write(
        dir.path(),
        "materials/broken.ron",
        "Material(albedo_tint: (-1, 0, 0))",
    );
    let mut world = world();
    world.insert_resource(Environment {
        probe_volume: Some(ProbeVolume {
            spacing: 0.0,
            ..ProbeVolume::new([0.0; 3], [1.0; 3])
        }),
        ..Environment::default()
    });
    spawn_drawn(
        &mut world,
        "box",
        primitive(Primitive::Cube, "materials/broken.ron"),
        Transform::IDENTITY,
    );
    spawn_drawn(
        &mut world,
        "floor",
        primitive(Primitive::Plane, "materials/gray.ron"),
        Transform::IDENTITY,
    );
    // A bot with a material that does not load: left out, so not a problem of the bake.
    let bot = spawn_drawn(
        &mut world,
        "bot",
        primitive(Primitive::Cube, "materials/missing.ron"),
        Transform::IDENTITY,
    );
    world.insert(bot, Hitboxes::default()).expect("hitboxes");
    let input = input(&world, &dir);
    let targets: Vec<&str> = input.errors().map(|issue| issue.target.as_str()).collect();
    assert_eq!(
        targets,
        [
            "box:MeshRenderer.material",
            "Environment.probe_volume.spacing"
        ]
    );
    assert!(!input.is_complete());
    assert_eq!(input.baked, ["floor"]);
    assert_eq!(input.left_out.len(), 1);
    // The renderer's extract sees the same volume problem nowhere: it does not draw it.
    assert_eq!(input.scene.triangles.len(), 2);
}

#[test]
fn rotated_and_mirrored_entities_keep_their_front_faces() {
    let dir = content();
    let mut world = world();
    spawn_drawn(
        &mut world,
        "ceiling",
        primitive(Primitive::Plane, "materials/gray.ron"),
        Transform {
            translation: Vec3::new(0.0, 3.0, 0.0),
            rotation: Quat::from_rotation_x(std::f32::consts::PI),
            scale: Vec3::new(-4.0, 1.0, 4.0),
        },
    );
    let input = input(&world, &dir);
    assert_eq!(input.scene.triangles.len(), 2);
    for triangle in &input.scene.triangles {
        let [a, b, c] = triangle.positions.map(Vec3::from);
        let face = (b - a).cross(c - a).normalize();
        assert!(face.abs_diff_eq(Vec3::NEG_Y, 1e-5), "faces down: {face}");
    }
}

#[test]
fn the_probe_limit_is_the_renderer_s() {
    assert_eq!(
        ferro_scene::ProbeVolume::MAX_PROBES,
        ferro_render::MAX_PROBES as u64
    );
}
