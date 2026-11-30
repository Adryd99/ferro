//! The effects of a world on the GPU (ADR-0154, ADR-0155): the frame the extract builds from a
//! scene emitter, a static decal and a shot's bullet hole is drawn by the renderer, checked with
//! its metrics and pixel probes. Without a usable adapter every test writes `skipped ...` on the
//! process stderr and passes; with `FERRO_GPU_REQUIRE=1` it fails instead (ADR-0023).

use std::fs;
use std::io::Write as _;
use std::path::Path;

use ferro_app::gameplay::{self, ShotImpact};
use ferro_app::render::{Offscreen, ShotSpec};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, ContentRoot, SimTime, Tick, TickRate, Transform};
use ferro_ecs::{Name, World};
use ferro_input::Aim;
use ferro_render::{AdapterRequest, Camera as RenderCamera, Image};
use ferro_scene::{
    BulletHole, Camera, Decal, DecalCell, DecalImage, Environment, MeshRenderer, ParticleEmitter,
    Primitive, ShotEffects,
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
fn offscreen(content: &Path) -> Option<Offscreen> {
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

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
    fs::write(path, text).expect("write");
}

/// The camera: at eye height 6 m in front of the wall, looking at it.
fn view() -> RenderCamera {
    RenderCamera::look_at(Vec3::new(0.0, 1.6, 2.0), Vec3::new(0.0, 1.2, -3.85))
}

/// Where the shot hits the wall's face (z = -3.85).
const HIT: Vec3 = Vec3::new(0.6, 1.5, -3.85);
/// The center of the glowing burst.
const GLOW: Vec3 = Vec3::new(-1.2, 1.2, -2.5);
/// The middle of the painted arrow on the floor.
const ARROW: Vec3 = Vec3::new(-0.4, 0.0, -1.0);

/// A floor, a wall, an emitter of a long glowing burst, an arrow painted on the floor and a
/// shooter whose shot at tick 2 has left a bullet hole on the wall; the clock after tick 63.
fn range(content: &Path) -> World {
    write(
        content,
        "materials/plaster.ron",
        "Material(albedo_tint: (0.55, 0.55, 0.55), roughness_scale: 0.9)",
    );
    write(
        content,
        "particles/glow.ron",
        "ParticleEffect(emitters: [(duration: 1.0, spawn: (bursts: [(time: 0.0, count: 16)]), \
         lifetime: (5.0, 5.0), shape: Sphere(radius: 0.12), speed: (0.0, 0.0), size: [(0.0, \
         0.25)], color: [(0.0, (20.0, 18.0, 12.0))], blend: Additive)])\n",
    );
    let mut world = World::new();
    ferro_scene::register(&mut world).expect("scene content");
    ferro_input::register(&mut world).expect("input");
    ferro_audio::register(&mut world).expect("audio");
    gameplay::register(&mut world).expect("gameplay");
    world.insert_resource(Environment::default());
    world.insert_resource(SimTime::new(TickRate::DEFAULT));
    let plaster = asset("materials/plaster.ron");
    let solid = |primitive| MeshRenderer {
        mesh: None,
        primitive: Some(primitive),
        material: plaster.clone(),
    };
    world
        .spawn((
            Name::new("floor"),
            solid(Primitive::Plane),
            Transform::IDENTITY.with_scale(Vec3::new(40.0, 1.0, 40.0)),
        ))
        .expect("floor");
    world
        .spawn((
            Name::new("wall"),
            solid(Primitive::Cube),
            Transform::from_translation(Vec3::new(0.0, 1.5, -4.0))
                .with_scale(Vec3::new(8.0, 3.0, 0.3)),
        ))
        .expect("wall");
    world
        .spawn((Name::new("cam"), Camera::default(), view().transform))
        .expect("camera");
    world
        .spawn((
            Name::new("glow"),
            ParticleEmitter::new(asset("particles/glow.ron")),
            Transform::from_translation(GLOW),
        ))
        .expect("emitter");
    let arrow = Decal {
        size: [0.6, 0.3, 0.9],
        ..Decal::new(DecalImage::Cell(DecalCell::Arrow))
    };
    world
        .spawn((
            Name::new("arrow"),
            arrow,
            Transform::from_translation(ARROW),
        ))
        .expect("decal");
    let effects = ShotEffects {
        hole: Some(BulletHole {
            size: 0.25,
            ..BulletHole::default()
        }),
        ..ShotEffects::default()
    };
    let shooter = world
        .spawn((Name::new("player"), Transform::IDENTITY, effects))
        .expect("shooter");
    let wall = world.find_by_name("wall").expect("wall");
    let eye = Vec3::new(0.0, 1.62, 0.0);
    let aim = Aim {
        yaw: 0.0,
        pitch: 0.0,
        forward: (HIT - eye).normalize(),
        at: 0.0,
        shown_tick: Some(Tick(1)),
        alpha: 1.0,
    };
    let impact = ShotImpact {
        entity: wall,
        part: None,
        point: HIT,
        normal: Vec3::Z,
        distance: (HIT - eye).length(),
    };
    world.resource_mut::<SimTime>().tick = Tick(2);
    world.send_event(gameplay::Shot::new(
        shooter,
        Tick(2),
        &aim,
        eye,
        Some(impact),
    ));
    gameplay::shot_effects(&mut world);
    world.resource_mut::<SimTime>().tick = Tick(64);
    world
}

fn brightness(image: &Image, (x, y): (u32, u32)) -> i32 {
    let [r, g, b, _] = image.pixel(x, y);
    i32::from(r) + i32::from(g) + i32::from(b)
}

/// The pixel of a `width` x `height` image where the camera projects `point`.
fn pixel_of((width, height): (u32, u32), point: Vec3) -> (u32, u32) {
    let clip = view().view_projection(width as f32 / height as f32) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = ((ndc.x * 0.5 + 0.5) * width as f32) as u32;
    let y = ((0.5 - ndc.y * 0.5) * height as f32) as u32;
    (x, y)
}

#[test]
fn emitters_decals_and_holes_reach_the_image() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let world = range(dir.path());
    let Some(mut offscreen) = offscreen(dir.path()) else {
        return;
    };
    let size = (480, 270);
    let spec = ShotSpec {
        width: size.0,
        height: size.1,
        ..ShotSpec::default()
    };
    let shot = offscreen.capture(&world, &spec).expect("a frame");
    assert!(shot.warnings.is_empty(), "{:?}", shot.warnings);
    let info = &shot.capture.info;
    assert_eq!(
        info.time,
        64.0 / 128.0,
        "the scene time of the state after tick 63"
    );
    assert_eq!(info.metrics.live_particles, 16, "{:?}", info.metrics);
    assert_eq!(info.metrics.particle_draw_calls, 1);
    assert_eq!(info.metrics.visible_decals, 2, "the arrow and the hole");
    if let Ok(dir) = std::env::var("FERRO_EFFECTS_OUT") {
        let file = Path::new(&dir).join("effects_extract.png");
        shot.capture.write(&file).expect("write the image");
    }

    let image = &shot.capture.image;
    let hole = brightness(image, pixel_of(size, HIT));
    let plaster = brightness(image, pixel_of(size, HIT + Vec3::new(0.6, 0.0, 0.0)));
    assert!(
        hole + 60 < plaster,
        "the hole is dark on the plaster: {hole} vs {plaster}"
    );
    let glow = brightness(image, pixel_of(size, GLOW));
    assert!(glow > 600, "the burst glows: {glow}");
    let at = |point: Vec3| {
        let (x, y) = pixel_of(size, point);
        image.pixel(x, y)
    };
    let [r, g, b, _] = at(ARROW);
    let floor = at(ARROW + Vec3::new(1.2, 0.0, 0.0));
    assert!(
        i32::from(r) - i32::from(b) > i32::from(floor[0]) - i32::from(floor[2]) + 20,
        "the painted arrow is yellow on the gray floor: {:?} vs {floor:?}",
        [r, g, b]
    );
}
