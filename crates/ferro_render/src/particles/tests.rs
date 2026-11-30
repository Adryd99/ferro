//! GPU tests of the particles (ADR-0150, ADR-0151): the simulated particles are read back and
//! compared with the CPU reference, the images probed where the particles are. Without a usable
//! adapter every test reports `skipped` and passes, unless `FERRO_GPU_REQUIRE=1` (ADR-0023).

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::Transform;
use ferro_core::math::{Mat4, Quat, Vec3};

use super::gpu::GpuParticle;
use super::hash::emitter_seed;
use super::reference;
use super::{ParticleAssets, ParticleEffect, ParticleInstance};
use crate::capture::Capture;
use crate::error::RenderError;
use crate::handle::{MaterialHandle, ParticleEffectHandle};
use crate::material::{MaterialDesc, MaterialModel};
use crate::renderer::Renderer;
use crate::scene::{Camera, RenderInstance, RenderScene, Sky, Sun};
use crate::settings::{DebugView, RenderSettings, ShadowSettings, SsaoSettings, Tonemapper};
use crate::{procedural, test_support};

/// Size of the test frames.
const WIDTH: u32 = 160;
const HEIGHT: u32 = 90;

fn renderer() -> Option<Renderer> {
    test_support::gpu().map(|gpu| Renderer::new(gpu).expect("renderer on a working adapter"))
}

/// Settings that keep linear radiance as it is: no curve, post, shadows or SSAO.
fn linear() -> RenderSettings {
    RenderSettings {
        tonemapper: Tonemapper::None,
        shadows: ShadowSettings::disabled(),
        ssao: SsaoSettings::disabled(),
        ..RenderSettings::default().without_post()
    }
}

fn parse(text: &str) -> ParticleEffect {
    ParticleEffect::parse(text, "particles/test.ron").unwrap_or_else(|problems| {
        let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
        panic!("invalid test effect:\n{}", lines.join("\n"))
    })
}

fn upload(renderer: &mut Renderer, text: &str) -> (ParticleEffect, ParticleEffectHandle) {
    let effect = parse(text);
    let handle = renderer
        .add_particle_effect("particles/test.ron", &effect, &ParticleAssets::default())
        .expect("effect");
    (effect, handle)
}

/// A dark scene (black sky, no sun) seen from `eye` towards `target`.
fn dark_scene(eye: Vec3, target: Vec3) -> RenderScene {
    RenderScene {
        camera: Camera {
            fov_y_degrees: 50.0,
            ..Camera::look_at(eye, target)
        },
        sun: Sun {
            intensity: 0.0,
            ..Sun::default()
        },
        sky: Sky::uniform([0.0; 3]),
        ..RenderScene::default()
    }
}

fn capture(renderer: &mut Renderer, scene: &RenderScene, settings: &RenderSettings) -> Capture {
    renderer
        .capture(scene, settings, WIDTH, HEIGHT)
        .expect("capture")
}

fn particles(renderer: &Renderer) -> Vec<GpuParticle> {
    let gpu = renderer.gpu();
    renderer
        .particle_system()
        .read_particles(gpu.device(), gpu.queue())
}

/// Pixel of `point` in a `WIDTH` x `HEIGHT` frame of `scene`.
fn pixel_of(scene: &RenderScene, point: Vec3) -> (u32, u32) {
    let clip = scene.camera.view_projection(WIDTH as f32 / HEIGHT as f32) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    let x = (ndc.x * 0.5 + 0.5) * WIDTH as f32;
    let y = (0.5 - ndc.y * 0.5) * HEIGHT as f32;
    (x as u32, y as u32)
}

/// Linear value of an sRGB byte.
fn linear_of(byte: u8) -> f32 {
    let v = f32::from(byte) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// An unlit material of linear color `rgb`.
fn unlit(renderer: &mut Renderer, rgb: [f32; 3]) -> MaterialHandle {
    renderer
        .add_material(
            "test/unlit",
            &MaterialDesc::solid(MaterialModel::Unlit, rgb),
        )
        .expect("material")
}

/// A 6 x 6 m wall facing +Z at `z`, of `material`.
fn wall(renderer: &mut Renderer, material: MaterialHandle, z: f32) -> RenderInstance {
    let plane = renderer
        .add_mesh("test/wall", &procedural::plane(6.0, 6.0))
        .expect("mesh");
    let transform = Transform {
        translation: Vec3::new(0.0, 0.0, z),
        rotation: Quat::from_rotation_x(90f32.to_radians()),
        scale: Vec3::ONE,
    };
    RenderInstance::new(plane, material, transform.matrix())
}

/// A 20 x 20 m floor at y = 0, of `material`.
fn floor(renderer: &mut Renderer, material: MaterialHandle) -> RenderInstance {
    let plane = renderer
        .add_mesh("test/floor", &procedural::plane(20.0, 20.0))
        .expect("mesh");
    RenderInstance::new(plane, material, Mat4::IDENTITY)
}

const REFERENCE: &str = "ParticleEffect(emitters: [(
    max_particles: 64,
    seed: 3,
    duration: 1.0,
    looping: true,
    spawn: (rate: 40.0, bursts: [(time: 0.0, count: 5)]),
    lifetime: (0.5, 1.5),
    shape: Cone(axis: (0, 0, 1), half_angle_degrees: 35.0, radius: 0.2),
    speed: (1.0, 3.0),
    gravity: (0, -4, 0),
    drag: 0.7,
    size: [(0, 0.05), (0.5, 0.2), (1, 0.1)],
    size_scale: (0.5, 1.5),
    opacity: [(0, 0), (0.2, 1), (1, 0)],
    color: [(0, (4, 2, 1)), (1, (0.1, 0.2, 0.3))],
    rotation: (initial: (0, 360), speed: (-90, 90)),
    blend: Additive,
    emissive: 2.0,
)])";

#[test]
fn the_gpu_simulation_matches_the_cpu_reference() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let transform = Mat4::from_rotation_translation(
        Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-0.3),
        Vec3::new(0.5, 1.0, -2.0),
    );
    let cone = "Cone(axis: (0, 0, 1), half_angle_degrees: 35.0, radius: 0.2)";
    // Every emission shape: births from the hash on the GPU and on the CPU agree.
    for shape in [
        cone,
        "Point",
        "Sphere(radius: 0.3)",
        "Box(half_extents: (0.4, 0.1, 0.2), axis: (1, 1, 0), half_angle_degrees: 20.0)",
    ] {
        let (effect, handle) = upload(&mut renderer, &REFERENCE.replace(cone, shape));
        let mut scene = dark_scene(Vec3::new(0.0, 2.0, 6.0), Vec3::new(0.5, 0.5, -2.0));
        scene.time = 12.3;
        scene.particles = vec![ParticleInstance::new(handle, transform, 10.0).with_seed(7)];
        let capture = capture(&mut renderer, &scene, &linear());
        let slots = renderer.particle_system().slots().to_vec();
        let found = particles(&renderer);
        assert!(
            slots.len() > 40,
            "{shape}: a looping emitter at 40 per second: {}",
            slots.len()
        );
        assert_eq!(found.len(), slots.len());
        assert_eq!(capture.info.metrics.live_particles as usize, slots.len());
        let emitter = &effect.emitters[0];
        let seed = emitter_seed(7, 3, 0);
        for (slot, particle) in slots.iter().zip(&found) {
            let expected = reference::evaluate(
                emitter,
                &transform,
                seed,
                slot.index,
                slot.age,
                slot.lifetime,
            );
            let position = Vec3::from_slice(&particle.position_size[..3]);
            assert!(
                position.abs_diff_eq(expected.position, 1e-4 * (1.0 + expected.position.length())),
                "{shape}, particle {}: GPU {position}, CPU {}",
                slot.index,
                expected.position
            );
            let close = |a: f32, b: f32| (a - b).abs() <= 1e-4 * (1.0 + b.abs());
            assert!(
                close(particle.position_size[3], expected.size),
                "size {}",
                slot.index
            );
            for channel in 0..3 {
                assert!(
                    close(particle.color[channel], expected.color[channel] * 2.0),
                    "radiance {}: {:?} vs {:?}",
                    slot.index,
                    particle.color,
                    expected.color
                );
            }
            assert!(
                close(particle.color[3], expected.opacity),
                "opacity {}",
                slot.index
            );
            assert!(
                close(particle.axis_angle[3], expected.angle),
                "angle {}",
                slot.index
            );
            assert_eq!(particle.info[0], 0, "one emitter draw");
        }
        // Some of them are on screen and add light.
        let lit = capture
            .image
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 10)
            .count();
        assert!(lit > 20, "{shape}: {lit} lit pixels");
    }
}

const RATE_AND_BURST: &str = "ParticleEffect(emitters: [(
    max_particles: 64,
    duration: 1.0,
    looping: true,
    spawn: (rate: 20.0, bursts: [(time: 0.5, count: 10)]),
    lifetime: (0.4, 0.4),
    speed: (0.0, 0.0),
    blend: Additive,
)])";

#[test]
fn live_counts_follow_the_rate_the_bursts_and_the_pool() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, handle) = upload(&mut renderer, RATE_AND_BURST);
    let small = RATE_AND_BURST.replace("max_particles: 64", "max_particles: 12");
    let (_, small) = upload(&mut renderer, &small);
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
    // Ages chosen away from births and deaths: 20 per second, each living 0.4 s, plus 10 at
    // 0.5 s of every cycle.
    for (age, expected) in [(0.2, 5), (0.63, 18), (1.03, 8), (1.55, 18)] {
        scene.time = 100.0 + age;
        scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 100.0)];
        let frame = capture(&mut renderer, &scene, &linear());
        let metrics = &frame.info.metrics;
        assert_eq!(metrics.live_particles, expected, "age {age}");
        assert_eq!(metrics.particle_draw_calls, 1);
        let transparent = metrics.pass("transparent").expect("pass");
        assert_eq!(
            (transparent.draw_calls, transparent.triangles),
            (1, 2 * u64::from(expected))
        );
        let read = particles(&renderer);
        assert_eq!(read.len(), expected as usize, "read back from the GPU");
        assert!(
            read.iter()
                .all(|p| p.position_size.iter().all(|v| v.is_finite()))
        );
        // The pool of 12 keeps the 12 born most recently.
        scene.particles = vec![ParticleInstance::new(small, Mat4::IDENTITY, 100.0)];
        let capped = capture(&mut renderer, &scene, &linear());
        assert_eq!(
            capped.info.metrics.live_particles,
            expected.min(12),
            "age {age}"
        );
    }
    // Before the start nothing lives; the compute pass draws nothing and costs no draw call.
    scene.time = 99.0;
    let capture = capture(&mut renderer, &scene, &linear());
    let metrics = &capture.info.metrics;
    assert_eq!(
        (metrics.live_particles, metrics.particle_draw_calls),
        (0, 0)
    );
    let pass = metrics.pass("particles").expect("the particle pass runs");
    assert_eq!((pass.draw_calls, pass.triangles), (0, 0));
    assert_eq!(metrics.passes.len(), 10);
}

#[test]
fn stopping_ends_births_and_restarting_starts_over() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, handle) = upload(&mut renderer, RATE_AND_BURST);
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
    let mut instance = ParticleInstance::new(handle, Mat4::IDENTITY, 0.0);
    instance.stop(0.33);
    scene.particles = vec![instance];
    // Births at 0.2, 0.25 and 0.3 s are alive at 0.56 s; nothing is born after the stop.
    scene.time = 0.56;
    assert_eq!(
        capture(&mut renderer, &scene, &linear())
            .info
            .metrics
            .live_particles,
        3
    );
    scene.time = 0.9;
    assert_eq!(
        capture(&mut renderer, &scene, &linear())
            .info
            .metrics
            .live_particles,
        0
    );
    // 0.12 s into a new start (away from the births at 0, 0.05 and 0.1 s).
    scene.particles[0].restart(0.78);
    assert_eq!(scene.particles[0].stop_time, None);
    let restarted = capture(&mut renderer, &scene, &linear());
    assert_eq!(restarted.info.metrics.live_particles, 3, "a new start");
    // Destroying is removing the instance.
    scene.particles.clear();
    assert_eq!(
        capture(&mut renderer, &scene, &linear())
            .info
            .metrics
            .live_particles,
        0
    );
}

const SPARKS: &str = "ParticleEffect(emitters: [(
    max_particles: 16,
    duration: 0.1,
    spawn: (bursts: [(time: 0.0, count: 16)]),
    lifetime: (2.0, 2.0),
    shape: Cone(axis: (0, -1, 0), half_angle_degrees: 15.0),
    speed: (2.0, 3.0),
    gravity: (0, -9.81, 0),
    size: [(0, 0.02)],
    render: Stretched(scale: 0.02),
    blend: Additive,
    color: [(0, (6, 3, 1))],
    collision: (restitution: 0.5, friction: 0.1),
)])";

#[test]
fn sparks_bounce_off_the_depth_buffer() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, bouncing) = upload(&mut renderer, SPARKS);
    let through = SPARKS.replace("collision: (restitution: 0.5, friction: 0.1),", "");
    let (_, falling) = upload(&mut renderer, &through);
    let gray = unlit(&mut renderer, [0.2; 3]);
    let mut scene = dark_scene(Vec3::new(0.0, 2.0, 4.0), Vec3::ZERO);
    scene.instances = vec![floor(&mut renderer, gray)];
    let origin = Mat4::from_translation(Vec3::new(0.0, 0.6, 0.0));
    scene.particles = vec![ParticleInstance::new(bouncing, origin, 0.0)];
    // Thrown down at 2 to 3 m/s from 60 cm, they hit the floor after 0.16 to 0.2 s and come
    // back up at half their speed: at 0.3 s every one is rising again.
    scene.time = 0.3;
    let capture = capture(&mut renderer, &scene, &linear());
    let depth = capture
        .info
        .metrics
        .pass("depth_prepass")
        .expect("pass")
        .draw_calls;
    assert_eq!(depth, 1, "collisions need the depth prepass");
    let bounced = particles(&renderer);
    assert_eq!(bounced.len(), 16);
    for particle in &bounced {
        let y = particle.position_size[1];
        assert!(y > -0.01 && y < 0.6, "a spark stays above the floor: {y}");
        // The streak points from the head down to the tail: the spark flies up.
        assert!(
            particle.axis_angle[1] < 0.0,
            "rising after the bounce: {particle:?}"
        );
    }
    // Much later they have bounced again and again, and lie on the floor.
    scene.time = 1.9;
    capture_only(&mut renderer, &scene);
    for particle in particles(&renderer) {
        let y = particle.position_size[1];
        assert!(y > -0.01 && y < 0.3, "{y}");
    }

    scene.particles = vec![ParticleInstance::new(falling, origin, 0.0)];
    scene.time = 0.3;
    capture_only(&mut renderer, &scene);
    for particle in particles(&renderer) {
        let y = particle.position_size[1];
        assert!(y < -0.3, "without collisions they fall through: {y}");
    }
}

fn capture_only(renderer: &mut Renderer, scene: &RenderScene) {
    renderer
        .capture(scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
}

/// A single particle that stays where it is born, `offset` from the emitter, for `life` s.
fn still(blend: &str, extra: &str) -> String {
    format!(
        "ParticleEffect(emitters: [(
            max_particles: 1,
            duration: 0.1,
            spawn: (bursts: [(time: 0.0, count: 1)]),
            lifetime: (10.0, 10.0),
            speed: (0.0, 0.0),
            size: [(0, 0.6)],
            blend: {blend},
            {extra}
        )])"
    )
}

#[test]
fn soft_particles_fade_where_they_meet_the_scene() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, hard) = upload(&mut renderer, &still("Alpha", ""));
    let (_, soft) = upload(&mut renderer, &still("Alpha", "soft_fade: 0.5,"));
    let gray = unlit(&mut renderer, [0.5; 3]);
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.instances = vec![wall(&mut renderer, gray, 0.0)];
    scene.time = 1.0;
    // 5 cm in front of the wall: a tenth of the fade distance.
    let near_wall = Mat4::from_translation(Vec3::new(0.0, 0.0, 0.05));
    let center = pixel_of(&scene, Vec3::new(0.0, 0.0, 0.05));
    let shade = |renderer: &mut Renderer, scene: &RenderScene| {
        let image = capture(renderer, scene, &linear()).image;
        linear_of(image.pixel(center.0, center.1)[0])
    };
    scene.particles = vec![ParticleInstance::new(hard, near_wall, 0.0)];
    let hard_value = shade(&mut renderer, &scene);
    scene.particles = vec![ParticleInstance::new(soft, near_wall, 0.0)];
    let soft_value = shade(&mut renderer, &scene);
    assert!(
        (hard_value - 1.0).abs() < 0.02,
        "an opaque white sprite: {hard_value}"
    );
    // alpha 0.1: 0.9 of the gray wall and 0.1 of white.
    assert!((soft_value - 0.55).abs() < 0.03, "soft: {soft_value}");
    // Far from the wall the soft sprite is as opaque as the hard one.
    scene.particles = vec![ParticleInstance::new(
        soft,
        Mat4::from_translation(Vec3::new(0.0, 0.0, 1.0)),
        0.0,
    )];
    let away = pixel_of(&scene, Vec3::new(0.0, 0.0, 1.0));
    let image = capture(&mut renderer, &scene, &linear()).image;
    let value = linear_of(image.pixel(away.0, away.1)[0]);
    assert!((value - 1.0).abs() < 0.02, "1 m from the wall: {value}");
}

#[test]
fn additive_light_stays_hdr_and_alpha_covers() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, glow) = upload(
        &mut renderer,
        &still("Additive", "color: [(0, (8, 8, 8))],"),
    );
    let (_, smoke) = upload(&mut renderer, &still("Alpha", "color: [(0, (0, 0, 0))],"));
    let gray = unlit(&mut renderer, [0.25; 3]);
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.instances = vec![wall(&mut renderer, gray, 0.0)];
    scene.time = 1.0;
    let left = Vec3::new(-0.8, 0.0, 0.2);
    let right = Vec3::new(0.8, 0.0, 0.2);
    scene.particles = vec![
        ParticleInstance::new(glow, Mat4::from_translation(left), 0.0),
        ParticleInstance::new(smoke, Mat4::from_translation(right), 0.0),
    ];
    // Three stops down: the wall is 0.25 / 8, the glow (8 + 0.25) / 8 > 1, clamped at white.
    let settings = RenderSettings {
        exposure_ev: -3.0,
        ..linear()
    };
    let capture = capture(&mut renderer, &scene, &settings);
    let at = |point: Vec3| {
        let (x, y) = pixel_of(&scene, point);
        capture.image.pixel(x, y)
    };
    assert_eq!(
        at(left)[..3],
        [255, 255, 255],
        "HDR radiance above 1 survives to the tonemap"
    );
    let wall_value = linear_of(at(Vec3::new(0.0, 1.0, 0.0))[0]);
    assert!((wall_value - 0.25 / 8.0).abs() < 0.005, "{wall_value}");
    // The default soft disc is all but opaque at its center (its mips average in a little of
    // the edge): an opaque black sprite hides the wall behind it.
    let covered = linear_of(at(right)[0]);
    assert!(
        covered < 0.05 * wall_value,
        "{covered} over a wall of {wall_value}"
    );
    assert_eq!(capture.info.metrics.particle_draw_calls, 2);
}

#[test]
fn alpha_particles_are_sorted_far_to_near_on_the_gpu() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let text = "ParticleEffect(emitters: [(
        max_particles: 300,
        duration: 0.1,
        spawn: (bursts: [(time: 0.0, count: 300)]),
        lifetime: (5.0, 5.0),
        shape: Box(half_extents: (0.5, 0.5, 2.0)),
        speed: (0.0, 0.0),
        size: [(0, 0.05)],
    )])";
    let (_, handle) = upload(&mut renderer, text);
    let mut scene = dark_scene(Vec3::new(0.3, 0.2, 6.0), Vec3::ZERO);
    scene.time = 1.0;
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    renderer
        .capture(&scene, &linear(), WIDTH, HEIGHT)
        .expect("capture");
    let gpu = renderer.gpu();
    let order = renderer
        .particle_system()
        .read_order(gpu.device(), gpu.queue());
    let read = particles(&renderer);
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..300).collect::<Vec<u32>>(), "a permutation");
    let depths: Vec<f32> = order
        .iter()
        .map(|&index| f32::from_bits(read[index as usize].info[2]))
        .collect();
    assert!(
        depths.windows(2).all(|pair| pair[0] >= pair[1]),
        "farthest first: {depths:?}"
    );
    assert!(
        depths[0] - depths[299] > 3.0,
        "the box is 4 m deep along the view"
    );
}

#[test]
fn lit_particles_take_the_ambient_and_the_sun() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, lit) = upload(
        &mut renderer,
        &still("Alpha", "lighting: Lit, emissive: 0.0,"),
    );
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.sky = Sky::uniform([0.25; 3]);
    scene.time = 1.0;
    scene.particles = vec![ParticleInstance::new(lit, Mat4::IDENTITY, 0.0)];
    let center = pixel_of(&scene, Vec3::ZERO);
    let value = |renderer: &mut Renderer, scene: &RenderScene| {
        let image = capture(renderer, scene, &linear()).image;
        linear_of(image.pixel(center.0, center.1)[1])
    };
    // A uniform sky of radiance L lights a white surface to L (ADR-0102), whatever it faces.
    let ambient = value(&mut renderer, &scene);
    assert!((ambient - 0.25).abs() < 0.02, "{ambient}");
    // The sun behind the camera adds its wrapped diffuse light.
    scene.sun = Sun {
        direction: Vec3::new(0.0, 0.0, -1.0),
        color: [1.0; 3],
        intensity: 1.0,
    };
    let sunny = value(&mut renderer, &scene);
    let expected = 0.25 + 1.0 / std::f32::consts::PI;
    assert!((sunny - expected).abs() < 0.03, "{sunny} vs {expected}");
}

#[test]
fn lit_particles_in_the_shadow_of_an_occluder_lose_the_sun() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, lit) = upload(
        &mut renderer,
        &still("Alpha", "lighting: Lit, emissive: 0.0,"),
    );
    let cube = renderer
        .add_mesh("test/slab", &procedural::cube(1.0))
        .expect("mesh");
    let concrete = renderer
        .add_material(
            "test/concrete",
            &MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3]),
        )
        .expect("material");
    // The sun straight down, no sky light; a slab 1.2 m above the left particle shades it, the
    // right one stands in the sun.
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.sun = Sun {
        direction: Vec3::NEG_Y,
        color: [1.0; 3],
        intensity: 3.0,
    };
    let slab = Mat4::from_scale_rotation_translation(
        Vec3::new(1.4, 0.1, 1.4),
        Quat::IDENTITY,
        Vec3::new(-0.8, 1.2, 0.0),
    );
    scene.instances = vec![RenderInstance::new(cube, concrete, slab)];
    let shaded_point = Vec3::new(-0.8, 0.0, 0.0);
    let sunny_point = Vec3::new(0.8, 0.0, 0.0);
    scene.time = 1.0;
    scene.particles = [shaded_point, sunny_point]
        .map(|point| ParticleInstance::new(lit, Mat4::from_translation(point), 0.0))
        .to_vec();
    let values = |renderer: &mut Renderer, settings: &RenderSettings| {
        let image = capture(renderer, &scene, settings).image;
        [shaded_point, sunny_point].map(|point| {
            let (x, y) = pixel_of(&scene, point);
            linear_of(image.pixel(x, y)[1])
        })
    };
    let shadows = RenderSettings {
        shadows: ShadowSettings::default(),
        ..linear()
    };
    let [shaded, sunny] = values(&mut renderer, &shadows);
    // The wrapped sun of a particle whose camera-facing normal is at right angles to it.
    let expected = 3.0 * 0.5 / std::f32::consts::PI;
    assert!((sunny - expected).abs() < 0.03, "{sunny} vs {expected}");
    assert!(
        shaded < 0.1 * sunny,
        "a full shadow (the default style) removes the sun: {shaded} vs {sunny}"
    );
    let [unshadowed, also] = values(&mut renderer, &linear());
    assert!(
        (unshadowed - also).abs() < 0.01 && (also - sunny).abs() < 0.01,
        "without shadows both are in the sun: {unshadowed}, {also}"
    );
}

#[test]
fn stretched_particles_trail_their_velocity_from_the_birth_point() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let text = "ParticleEffect(emitters: [(
        max_particles: 1,
        duration: 0.1,
        spawn: (bursts: [(time: 0.0, count: 1)]),
        lifetime: (5.0, 5.0),
        shape: Cone(axis: (1, 0, 0), half_angle_degrees: 0.0),
        speed: (5.0, 5.0),
        size: [(0, 0.08)],
        render: Stretched(scale: 0.1),
        blend: Additive,
        color: [(0, (1, 1, 1))],
    )])";
    let (_, handle) = upload(&mut renderer, text);
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    let lit = |renderer: &mut Renderer, scene: &RenderScene, x: f32| {
        let (px, py) = pixel_of(scene, Vec3::new(x, 0.0, 0.0));
        let image = capture(renderer, scene, &linear()).image;
        image.pixel(px, py)[0] > 40
    };
    // At 0.2 s the head is at x = 1 and the streak 0.5 m long.
    scene.time = 0.2;
    assert!(lit(&mut renderer, &scene, 0.75), "on the streak");
    assert!(!lit(&mut renderer, &scene, 1.3), "ahead of the head");
    assert!(!lit(&mut renderer, &scene, 0.3), "behind the tail");
    // At 0.05 s it has travelled 0.25 m: the streak stops at the birth point.
    scene.time = 0.05;
    assert!(lit(&mut renderer, &scene, 0.12));
    assert!(
        !lit(&mut renderer, &scene, -0.12),
        "never past the birth point"
    );
}

#[test]
fn mesh_particles_draw_their_mesh() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let cube = renderer
        .add_mesh("meshes/chunk", &procedural::cube(1.0))
        .expect("mesh");
    let path = ferro_core::AssetPath::parse("meshes/chunk.glb").expect("path");
    let effect = parse(
        "ParticleEffect(emitters: [(
            max_particles: 4,
            duration: 0.1,
            spawn: (bursts: [(time: 0.0, count: 4)]),
            lifetime: (5.0, 5.0),
            shape: Box(half_extents: (1.0, 0.5, 0.0)),
            speed: (0.0, 0.0),
            size: [(0, 0.3)],
            rotation: (initial: (0, 360)),
            render: Mesh(\"meshes/chunk.glb\"),
            color: [(0, (0, 1, 0))],
        )])",
    );
    let missing =
        renderer.add_particle_effect("particles/m.ron", &effect, &ParticleAssets::default());
    assert!(
        matches!(&missing, Err(RenderError::ParticleEffect { problems, .. })
            if problems[0].field.as_deref() == Some("emitters[0].render")),
        "{missing:?}"
    );
    let mut assets = ParticleAssets::default();
    assets.meshes.insert(path, cube);
    let handle = renderer
        .add_particle_effect("particles/m.ron", &effect, &assets)
        .expect("effect");
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
    scene.time = 1.0;
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    let capture = capture(&mut renderer, &scene, &linear());
    let transparent = capture.info.metrics.pass("transparent").expect("pass");
    assert_eq!((transparent.draw_calls, transparent.triangles), (1, 4 * 12));
    let green = capture
        .image
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[1] > 200 && p[0] < 30)
        .count();
    assert!(green > 30, "{green} green pixels");
}

/// A 2 x 2 atlas of four solid frames: red, green, blue, white (sRGB).
fn atlas_texture() -> TextureData {
    let size = 16_usize;
    let mut pixels = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let frame = (y / 8) * 2 + x / 8;
            let rgb = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]][frame];
            pixels.extend([rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    TextureData {
        width: 16,
        height: 16,
        layers: 1,
        cube: false,
        format: TextureFormat::Rgba8UnormSrgb,
        mips: vec![pixels],
    }
}

#[test]
fn atlas_frames_follow_the_life() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let texture = renderer
        .add_texture("textures/atlas.png", &atlas_texture())
        .expect("texture");
    let mut assets = ParticleAssets::default();
    assets.textures.insert(
        ferro_core::AssetPath::parse("textures/atlas.png").expect("path"),
        texture,
    );
    let effect = parse(
        "ParticleEffect(emitters: [(
            max_particles: 1,
            duration: 0.1,
            spawn: (bursts: [(time: 0.0, count: 1)]),
            lifetime: (1.0, 1.0),
            speed: (0.0, 0.0),
            size: [(0, 0.6)],
            texture: \"textures/atlas.png\",
            atlas: (columns: 2, rows: 2, animation: OverLife),
        )])",
    );
    let handle = renderer
        .add_particle_effect("particles/atlas.ron", &effect, &assets)
        .expect("effect");
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    let center = pixel_of(&scene, Vec3::ZERO);
    for (age, frame, rgb) in [
        (0.1, 0, [255, 0, 0]),
        (0.3, 1, [0, 255, 0]),
        (0.6, 2, [0, 0, 255]),
        (0.9, 3, [255, 255, 255]),
    ] {
        scene.time = age;
        let image = capture(&mut renderer, &scene, &linear()).image;
        assert_eq!(particles(&renderer)[0].info[1], frame, "age {age}");
        // The center of the quad shows the center of its frame.
        let pixel = image.pixel(center.0, center.1);
        let close = pixel[..3]
            .iter()
            .zip(rgb)
            .all(|(&a, b): (&u8, u8)| a.abs_diff(b) < 40);
        assert!(close, "age {age}: {pixel:?}, expected {rgb:?}");
    }
    // Fps(10): a frame every 0.1 s, in a loop over the four.
    let looping = parse(
        &FRAMES_EFFECT
            .replace("ANIMATION", "Fps(10.0)")
            .replace("COUNT", "1"),
    );
    let handle = renderer
        .add_particle_effect("particles/fps.ron", &looping, &assets)
        .expect("effect");
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    for (age, frame) in [(0.05, 0), (0.15, 1), (0.35, 3), (0.45, 0), (0.75, 3)] {
        scene.time = age;
        capture(&mut renderer, &scene, &linear());
        assert_eq!(particles(&renderer)[0].info[1], frame, "age {age}");
    }
    // Random: one of the four frames per particle, kept for its whole life.
    let random = parse(
        &FRAMES_EFFECT
            .replace("ANIMATION", "Random")
            .replace("COUNT", "32"),
    );
    let handle = renderer
        .add_particle_effect("particles/random.ron", &random, &assets)
        .expect("effect");
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    let frames_at = |renderer: &mut Renderer, scene: &mut RenderScene, time: f64| {
        scene.time = time;
        capture(renderer, scene, &linear());
        let mut frames: Vec<(u32, u32)> = renderer
            .particle_system()
            .slots()
            .iter()
            .zip(particles(renderer))
            .map(|(slot, particle)| (slot.index, particle.info[1]))
            .collect();
        frames.sort_unstable();
        frames
    };
    let early = frames_at(&mut renderer, &mut scene, 0.1);
    let late = frames_at(&mut renderer, &mut scene, 0.8);
    assert_eq!(early.len(), 32);
    assert_eq!(early, late, "each particle keeps its frame");
    let used: std::collections::BTreeSet<u32> = early.iter().map(|&(_, frame)| frame).collect();
    assert_eq!(used.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3]);
}

#[test]
fn particle_textures_must_be_filterable_colors() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let solid = |format: TextureFormat, texel: Vec<u8>| TextureData {
        width: 1,
        height: 1,
        layers: 1,
        cube: false,
        format,
        mips: vec![texel],
    };
    // An HDR image loaded as it is: it uploads, but no adapter filters it without a feature.
    let float = solid(
        TextureFormat::Rgba32Float,
        [1.0_f32, 0.5, 0.25, 1.0]
            .iter()
            .flat_map(|c| c.to_le_bytes())
            .collect(),
    );
    // The same color in f16: 1, 0.5, 0.25, 1.
    let half = solid(
        TextureFormat::Rgba16Float,
        [0x3c00_u16, 0x3800, 0x3400, 0x3c00]
            .iter()
            .flat_map(|c| c.to_le_bytes())
            .collect(),
    );
    let path = ferro_core::AssetPath::parse("textures/flash.exr").expect("path");
    let effect = parse(&still("Additive", "texture: \"textures/flash.exr\","));
    let add = |renderer: &mut Renderer, label: &str, data: &TextureData| {
        let texture = renderer.add_texture(label, data).expect("texture");
        let mut assets = ParticleAssets::default();
        assets.textures.insert(path.clone(), texture);
        renderer.add_particle_effect("particles/flash.ron", &effect, &assets)
    };
    let rejected = add(&mut renderer, "textures/flash.exr", &float);
    let Err(RenderError::ParticleEffect { problems, .. }) = &rejected else {
        panic!("expected a particle effect error, got {rejected:?}");
    };
    assert_eq!(problems.len(), 1, "{problems:#?}");
    assert_eq!(problems[0].field.as_deref(), Some("emitters[0].texture"));
    assert_eq!(
        problems[0].found.as_deref(),
        Some("`textures/flash.exr`: Rgba32Float, 1 layer")
    );
    let handle = add(&mut renderer, "textures/flash_half.exr", &half).expect("Rgba16Float");
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.time = 1.0;
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    let center = pixel_of(&scene, Vec3::ZERO);
    // The first frame and the next ones draw it: nothing failed is kept between frames.
    for frame in 0..2 {
        let image = capture(&mut renderer, &scene, &linear()).image;
        let [r, g, b, _] = image.pixel(center.0, center.1);
        let rgb = [r, g, b].map(linear_of);
        let close = rgb
            .iter()
            .zip([1.0, 0.5, 0.25])
            .all(|(found, expected)| (found - expected).abs() < 0.03);
        assert!(close, "frame {frame}: {rgb:?}");
    }
}

/// A burst of COUNT still particles living a second, textured with the 2 x 2 atlas animated by
/// ANIMATION.
const FRAMES_EFFECT: &str = "ParticleEffect(emitters: [(
    max_particles: 32,
    duration: 0.1,
    spawn: (bursts: [(time: 0.0, count: COUNT)]),
    lifetime: (1.0, 1.0),
    speed: (0.0, 0.0),
    shape: Box(half_extents: (1.0, 0.5, 0.0)),
    size: [(0, 0.2)],
    texture: \"textures/atlas.png\",
    atlas: (columns: 2, rows: 2, animation: ANIMATION),
)])";

#[test]
fn particles_show_only_in_the_final_and_overdraw_views() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, handle) = upload(&mut renderer, &still("Additive", ""));
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.time = 1.0;
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    let albedo = capture(
        &mut renderer,
        &scene,
        &RenderSettings::with_view(DebugView::Albedo),
    );
    assert_eq!(albedo.info.metrics.live_particles, 0);
    let overdraw = capture(
        &mut renderer,
        &scene,
        &RenderSettings::with_view(DebugView::Overdraw),
    );
    assert_eq!(overdraw.info.metrics.live_particles, 1);
    let (x, y) = pixel_of(&scene, Vec3::ZERO);
    assert!(
        overdraw.image.pixel(x, y)[2] > 100,
        "one fragment: blue on the ramp"
    );
    // Off screen the emitter is culled.
    scene.particles[0].transform = Mat4::from_translation(Vec3::new(0.0, 0.0, 50.0));
    let behind = capture(&mut renderer, &scene, &linear());
    assert_eq!(behind.info.metrics.live_particles, 0);
}

#[test]
fn images_depend_only_on_the_time_not_on_the_frame_history() {
    let smoke = still("Alpha", "lighting: Lit, soft_fade: 0.3,");
    let effects = [SPARKS, REFERENCE, smoke.as_str()];
    let build = |renderer: &mut Renderer| {
        let gray = unlit(renderer, [0.3; 3]);
        let mut scene = dark_scene(Vec3::new(0.0, 2.0, 4.0), Vec3::ZERO);
        scene.sky = Sky::default();
        scene.sun = Sun::default();
        scene.instances = vec![floor(renderer, gray)];
        for (index, text) in effects.iter().enumerate() {
            let (_, handle) = upload(renderer, text);
            let at = Mat4::from_translation(Vec3::new(index as f32 * 0.7 - 0.7, 0.6, 0.0));
            scene
                .particles
                .push(ParticleInstance::new(handle, at, 0.0).with_seed(index as u32));
        }
        scene
    };
    let Some(mut first) = renderer() else {
        return;
    };
    let Some(mut second) = renderer() else {
        return;
    };
    let mut scene = build(&mut first);
    let scene_b = build(&mut second);
    assert_eq!(scene, scene_b);
    let settings = RenderSettings::default();
    scene.time = 0.37;
    let direct = capture(&mut second, &scene, &settings);
    for time in [0.05, 0.2, 3.0] {
        scene.time = time;
        capture(&mut first, &scene, &settings);
    }
    scene.time = 0.37;
    let after_history = capture(&mut first, &scene, &settings);
    assert!(direct.info.metrics.live_particles > 20);
    assert_eq!(
        direct.image.pixels(),
        after_history.image.pixels(),
        "same bytes from two renderers and different frame histories"
    );
}

#[test]
fn bad_scenes_name_the_particle_field() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.particles = vec![ParticleInstance::new(
        ParticleEffectHandle::new(3),
        Mat4::IDENTITY,
        0.0,
    )];
    let field = |renderer: &mut Renderer, scene: &RenderScene| match renderer.capture(
        scene,
        &linear(),
        WIDTH,
        HEIGHT,
    ) {
        Err(RenderError::InvalidScene { field, .. }) => field,
        other => panic!("expected an invalid scene, got {other:?}"),
    };
    assert_eq!(field(&mut renderer, &scene), "particles[0].effect");
    let (_, handle) = upload(&mut renderer, &still("Alpha", ""));
    scene.particles[0].effect = handle;
    scene.time = f64::INFINITY;
    assert_eq!(field(&mut renderer, &scene), "time");
    scene.time = 1.0;
    let renderer_ok = renderer.capture(&scene, &linear(), WIDTH, HEIGHT);
    assert!(renderer_ok.is_ok(), "{renderer_ok:?}");
}

#[test]
fn hot_reload_replaces_an_effect_in_place() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let (_, handle) = upload(&mut renderer, RATE_AND_BURST);
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
    scene.time = 0.63;
    scene.particles = vec![ParticleInstance::new(handle, Mat4::IDENTITY, 0.0)];
    let live = |renderer: &mut Renderer, scene: &RenderScene| {
        capture(renderer, scene, &linear())
            .info
            .metrics
            .live_particles
    };
    assert_eq!(live(&mut renderer, &scene), 18);
    // The same handle now spawns 30 at the half cycle instead of 10.
    let bigger = parse(&RATE_AND_BURST.replace("count: 10", "count: 30"));
    renderer
        .update_particle_effect(handle, &bigger, &ParticleAssets::default())
        .expect("valid update");
    assert_eq!(
        live(&mut renderer, &scene),
        38,
        "the instance follows the new file"
    );
    // An invalid update names the effect's label and the field, and changes nothing.
    let broken = ParticleEffect {
        emitters: Vec::new(),
    };
    let err = renderer
        .update_particle_effect(handle, &broken, &ParticleAssets::default())
        .expect_err("no emitters");
    assert!(
        matches!(&err, RenderError::ParticleEffect { label, problems }
            if label == "particles/test.ron"
                && problems[0].field.as_deref() == Some("emitters")),
        "{err:?}"
    );
    assert_eq!(live(&mut renderer, &scene), 38);
    let unknown = renderer.update_particle_effect(
        ParticleEffectHandle::new(7),
        &bigger,
        &ParticleAssets::default(),
    );
    assert!(
        matches!(unknown, Err(RenderError::UnknownHandle { index: 7, .. })),
        "{unknown:?}"
    );
}

/// A renderer with a gray wall, an `Alpha` sprite with a soft fade, an `Additive` sprite and
/// mesh particles; returns the scene of the wall (no particles yet) and the three effects.
fn warm_up_scene(renderer: &mut Renderer) -> (RenderScene, [ParticleEffectHandle; 3]) {
    let (_, soft) = upload(renderer, &still("Alpha", "soft_fade: 0.5,"));
    let (_, glow) = upload(renderer, &still("Additive", ""));
    let cube = renderer
        .add_mesh("meshes/chunk", &procedural::cube(1.0))
        .expect("mesh");
    let mut assets = ParticleAssets::default();
    assets.meshes.insert(
        ferro_core::AssetPath::parse("meshes/chunk.glb").expect("path"),
        cube,
    );
    let chunks = parse(&still("Alpha", "render: Mesh(\"meshes/chunk.glb\"),"));
    let chunks = renderer
        .add_particle_effect("particles/chunks.ron", &chunks, &assets)
        .expect("effect");
    let gray = unlit(renderer, [0.5; 3]);
    let mut scene = dark_scene(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
    scene.instances = vec![wall(renderer, gray, -1.0)];
    scene.time = 1.0;
    (scene, [soft, glow, chunks])
}

/// The three effects of [`warm_up_scene`] side by side in front of the wall.
fn with_particles(scene: &RenderScene, effects: [ParticleEffectHandle; 3]) -> RenderScene {
    let at = |x: f32| Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
    RenderScene {
        particles: effects
            .iter()
            .zip([-0.8, 0.0, 0.8])
            .map(|(effect, x)| ParticleInstance::new(*effect, at(x), 0.0))
            .collect(),
        ..scene.clone()
    }
}

#[test]
fn warmed_up_effects_compile_nothing_in_their_first_frame() {
    let Some(mut cold) = renderer() else {
        return;
    };
    // Without the warm-up the first frame with the particles creates their pipelines (and the
    // prepass ones: without SSAO only the soft fade makes it draw).
    let (scene, effects) = warm_up_scene(&mut cold);
    capture_only(&mut cold, &scene);
    let before = cold.pipeline_count();
    let particles = with_particles(&scene, effects);
    capture_only(&mut cold, &particles);
    let compiled = cold.pipeline_count() - before;
    assert!(
        compiled >= 5,
        "simulation, sort, sprite and mesh draws and a prepass pipeline: {compiled}"
    );
    drop(cold);

    let Some(mut warm) = renderer() else {
        return;
    };
    let (scene, effects) = warm_up_scene(&mut warm);
    capture_only(&mut warm, &scene);
    let created = warm.warm_up(&effects).expect("warm-up");
    assert_eq!(
        created, 4,
        "simulation, sort (an `Alpha` emitter), sprite and mesh draws"
    );
    assert_eq!(warm.warm_up(&effects).expect("again"), 0, "kept");
    // The next frame without particles creates the prepass pipelines the soft fade will need.
    capture_only(&mut warm, &scene);
    let ready = warm.pipeline_count();
    let capture = capture(&mut warm, &with_particles(&scene, effects), &linear());
    assert_eq!(
        warm.pipeline_count(),
        ready,
        "the first frame with the particles compiles nothing"
    );
    assert_eq!(capture.info.metrics.live_particles, 3);
    assert_eq!(capture.info.metrics.particle_draw_calls, 3);

    let unknown = warm.warm_up(&[ParticleEffectHandle::new(9)]);
    assert!(
        matches!(unknown, Err(RenderError::UnknownHandle { index: 9, .. })),
        "{unknown:?}"
    );
    assert_eq!(warm.warm_up(&[]).expect("nothing to do"), 0);
}

#[test]
fn the_reference_sparks_and_chips_land_on_the_floor_of_the_effects_scene() {
    let Some(mut renderer) = renderer() else {
        return;
    };
    let effects = crate::effects::build(&mut renderer).expect("effects scene");
    // Before the round arrives the tracer flies; afterwards it is gone (ADR-0152).
    let before = effects.at(crate::effects::hit_time() * 0.5);
    let after = effects.at(crate::effects::hit_time());
    assert_eq!(before.particles.len(), after.particles.len() + 1);
    // Half a second after the shot the sparks and chips that are still alive have fallen
    // 85 cm from the impact and bounced on the floor: none of those on screen is below it.
    // Collisions are screen-space (ADR-0150): a particle that flies out of the frame (here
    // under its bottom edge, towards the camera) falls through.
    let mut scene = effects.at(0.55);
    scene.particles = effects
        .names
        .iter()
        .zip(&effects.scene.particles)
        .filter(|(name, _)| matches!(**name, "impact_sparks" | "dust"))
        .map(|(_, instance)| *instance)
        .collect();
    assert_eq!(scene.particles.len(), 2);
    let (width, height) = (480, 270);
    let capture = renderer
        .capture(&scene, &RenderSettings::default(), width, height)
        .expect("capture");
    assert!(capture.info.metrics.live_particles > 0);
    let view_projection = scene.camera.view_projection(width as f32 / height as f32);
    let slots = renderer.particle_system().slots().to_vec();
    let simulated = particles(&renderer);
    let mut landed = 0;
    for (slot, particle) in slots.iter().zip(&simulated) {
        let position = Vec3::from_slice(&particle.position_size[..3]);
        let clip = view_projection * position.extend(1.0);
        let on_screen =
            clip.w > 0.0 && clip.x.abs() < 0.95 * clip.w && clip.y.abs() < 0.95 * clip.w;
        if !on_screen {
            continue;
        }
        let y = position.y;
        assert!(
            y > -0.01,
            "particle {} of draw {} under the floor: {position}",
            slot.index,
            slot.draw
        );
        if y < 0.05 {
            landed += 1;
        }
    }
    assert!(landed >= 3, "{landed} particles on the floor");
}
