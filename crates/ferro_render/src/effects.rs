//! The effects reference scene (design §6, ADR-0152): the engine's reference particle effects
//! (`content/particles/`: the set the angle trainer needs) and decals (the engine's atlas,
//! ADR-0153) placed in a small range at frozen times, for the renderer's golden images and the
//! `effects` example.
//!
//! A shot is fired at time 0 from a rifle on the left: the muzzle flash and the tracer leave the
//! barrel, the round hits the wall [`hit_time`] seconds later (sparks, dust and a bullet hole
//! among the holes of earlier shots, the oldest fading), a second hit draws blood from the dummy
//! on the right (a character: its material takes no decals, so its hole does not show), and a
//! column of smoke has been rising for three seconds from a scorch mark on the ground. A painted
//! arrow on the floor points at the wall and dirt lines the foot of the wall.
//! [`EffectsScene::at`] gives the scene at any time, with the tracer removed once its round has
//! arrived, as the game does (ADR-0150: destroying an effect is removing its instance);
//! [`EffectsScene::frame`] picks one of its two cameras.
//!
//! ```no_run
//! use ferro_render::{AdapterRequest, Gpu, RenderSettings, Renderer, effects};
//!
//! let mut renderer = Renderer::new(Gpu::new(&AdapterRequest::from_env())?)?;
//! let scene = effects::build(&mut renderer)?;
//! for (camera, tick) in effects::FRAMES {
//!     let frame = scene.frame(camera, effects::tick_time(tick)).expect("a scene camera");
//!     let capture = renderer.capture(&frame, &RenderSettings::default(), 960, 540)?;
//!     capture.write(format!("out/{camera}_{tick}.png"))?;
//! }
//! # Ok::<(), ferro_render::RenderError>(())
//! ```

use ferro_core::math::{Mat4, Quat, Vec3};

use crate::decals::{ATLAS_CELL, AtlasDecal, DecalAtlas, DecalDesc, DecalFade, DecalRing};
use crate::error::RenderError;
use crate::handle::ParticleEffectHandle;
use crate::material::{MaterialDesc, MaterialModel};
use crate::particles::{ParticleAssets, ParticleEffect, ParticleInstance};
use crate::procedural;
use crate::renderer::Renderer;
use crate::scene::{Camera, RenderInstance, RenderScene, Sky, Sun};

/// Name of the scene: the folder of its golden images.
pub const SCENE: &str = "effects";
/// Ticks per second of the frozen frames: the trainer's simulation rate (design §4).
pub const TICK_RATE: f64 = 128.0;
/// The cameras of the scene: `shot` sees the range, `decals` the bullet holes from close by.
pub const CAMERAS: [&str; 2] = ["shot", "decals"];
/// The golden frames, `(camera, tick)`: the flash with the tracer in flight, the impact a few
/// frames later, the sparks, dust and blood falling, and the holes on the wall five seconds
/// later.
pub const FRAMES: [(&str, u64); 4] = [("shot", 1), ("shot", 5), ("shot", 40), ("decals", 640)];
/// Speed of the tracer round in m/s (`particles/tracer.ron`).
pub const TRACER_SPEED: f32 = 250.0;
/// Seconds the smoke has been rising when the shot is fired.
pub const SMOKE_AGE: f64 = 3.0;
/// Edge of a bullet hole's box, in meters.
pub const HOLE_SIZE: f32 = 0.07;
/// Seconds a bullet hole lasts, the last [`HOLE_FADE_OUT`] of them fading.
pub const HOLE_LIFETIME: f32 = 45.0;
/// Seconds a bullet hole takes to fade out.
pub const HOLE_FADE_OUT: f32 = 15.0;

/// The muzzle of the rifle, in world space (meters).
pub const MUZZLE: Vec3 = Vec3::new(-0.9, 1.3, 0.3);
/// Where the round hits the wall (its face is the plane z = -2, facing +Z).
pub const IMPACT: Vec3 = Vec3::new(0.25, 0.85, -2.0);
/// Center of the target dummy, a box whose front face is the plane z = -1.
pub const DUMMY: Vec3 = Vec3::new(1.35, 0.9, -1.2);
/// Where the second round hits the dummy's front face.
pub const BLOOD: Vec3 = Vec3::new(1.25, 1.35, -1.0);
/// Where the smoke rises from, 20 cm above the ground (the radius of its emission ball).
pub const SMOKE: Vec3 = Vec3::new(-2.0, 0.2, -1.5);
/// The scorch mark on the ground under the smoke.
pub const SCORCH: Vec3 = Vec3::new(-2.0, 0.0, -1.5);
/// The middle of the painted arrow on the floor.
pub const ARROW: Vec3 = Vec3::new(0.55, 0.0, -0.75);
/// The earlier hits on the wall, oldest first: offset from [`IMPACT`] (x, y) and seconds before
/// the shot. The oldest two are fading out at time 0.
pub const EARLIER_HITS: [(f32, f32, f64); 10] = [
    (-0.32, 0.18, 40.0),
    (-0.21, 0.26, 35.0),
    (0.12, 0.31, 28.0),
    (-0.08, -0.14, 21.0),
    (0.29, 0.08, 16.0),
    (-0.36, -0.05, 11.0),
    (0.18, -0.22, 7.0),
    (-0.15, 0.09, 4.0),
    (0.05, 0.17, 2.0),
    (-0.27, -0.19, 1.0),
];

/// Seconds the round takes from the muzzle to the wall: when the tracer is removed, and the
/// impact effects and the bullet hole start.
pub fn hit_time() -> f64 {
    f64::from(MUZZLE.distance(IMPACT) / TRACER_SPEED)
}

/// One reference effect: its name, its file in the content folder and its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceEffect {
    /// Name of the effect (the file stem).
    pub name: &'static str,
    /// Path relative to the content folder.
    pub file: &'static str,
    /// The RON text.
    pub text: &'static str,
}

macro_rules! effect {
    ($name:literal) => {
        ReferenceEffect {
            name: $name,
            file: concat!("particles/", $name, ".ron"),
            text: include_str!(concat!("../content/particles/", $name, ".ron")),
        }
    };
}

/// The reference effects (design §6): muzzle flash, tracer, impact sparks, dust, smoke and
/// stylized blood.
pub const EFFECTS: [ReferenceEffect; 6] = [
    effect!("muzzle_flash"),
    effect!("tracer"),
    effect!("impact_sparks"),
    effect!("dust"),
    effect!("smoke"),
    effect!("blood"),
];

/// The reference effect called `name`, parsed and validated.
///
/// # Panics
///
/// If the embedded file is invalid: a unit test parses every one.
pub fn effect(name: &str) -> Option<ParticleEffect> {
    let reference = EFFECTS.iter().find(|effect| effect.name == name)?;
    let parsed = ParticleEffect::parse(reference.text, reference.file);
    Some(parsed.unwrap_or_else(|problems| {
        let first = problems
            .first()
            .map(ToString::to_string)
            .unwrap_or_default();
        panic!(
            "the reference effect {} is invalid: {first}",
            reference.file
        )
    }))
}

/// Scene time of tick `tick` of the frozen frames (the shot is fired at time 0).
pub fn tick_time(tick: u64) -> f64 {
    tick as f64 / TICK_RATE
}

/// The `shot` camera: at eye height behind and to the right of the rifle, looking at the wall
/// 3.7 m away.
pub fn camera() -> Camera {
    Camera {
        fov_y_degrees: 60.0,
        ..Camera::look_at(Vec3::new(0.15, 1.55, 1.7), Vec3::new(0.1, 0.95, -2.0))
    }
}

/// The `decals` camera: 1.1 m in front of the wall, a little to the right of the impact and
/// above it, framing the bullet holes.
pub fn close_up() -> Camera {
    Camera {
        fov_y_degrees: 40.0,
        ..Camera::look_at(
            IMPACT + Vec3::new(0.3, 0.25, 1.1),
            IMPACT + Vec3::new(-0.05, 0.03, 0.0),
        )
    }
}

/// The camera called `name` (one of [`CAMERAS`]).
pub fn camera_named(name: &str) -> Option<Camera> {
    match name {
        "shot" => Some(camera()),
        "decals" => Some(close_up()),
        _ => None,
    }
}

/// The emitter-to-world matrix at `position` turning `from` (an axis of the emitter) to `to`.
fn oriented(position: Vec3, from: Vec3, to: Vec3) -> Mat4 {
    Mat4::from_rotation_translation(Quat::from_rotation_arc(from, to.normalize()), position)
}

/// The reference scene uploaded to a renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectsScene {
    /// The scene at time 0, with every effect instance and decal, seen by the `shot` camera.
    pub scene: RenderScene,
    /// The effect of every particle instance (`names[i]` is `scene.particles[i]`).
    pub names: Vec<&'static str>,
}

impl EffectsScene {
    /// The scene at `time` seconds after the shot, without the tracer once its round has
    /// arrived.
    pub fn at(&self, time: f64) -> RenderScene {
        let mut scene = self.scene.clone();
        scene.time = time;
        if time >= hit_time() {
            let names = self.names.iter();
            let mut kept = names.map(|&name| name != "tracer");
            scene.particles.retain(|_| kept.next().unwrap_or(true));
        }
        scene
    }

    /// The scene at `time` seen by the camera called `camera` (one of [`CAMERAS`]).
    pub fn frame(&self, camera: &str, time: f64) -> Option<RenderScene> {
        let view = camera_named(camera)?;
        Some(RenderScene {
            camera: view,
            ..self.at(time)
        })
    }

    /// Index in `scene.particles` of the instance of effect `name`.
    pub fn instance(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|&n| n == name)
    }
}

/// A bullet hole of the scene on the surface at `point` facing `normal`, made at `start_time`.
fn bullet_hole(point: Vec3, normal: Vec3, start_time: f64, spin_degrees: f32) -> DecalDesc {
    DecalDesc {
        rect: AtlasDecal::BulletHole.rect(),
        roughness: Some(0.95),
        start_time,
        fade: DecalFade::lasting(HOLE_LIFETIME, HOLE_FADE_OUT),
        ..DecalDesc::on_surface(point, normal, Vec3::splat(HOLE_SIZE), spin_degrees)
    }
}

/// A flat decal of atlas cell `cell` lying on the floor around `center`, `size` meters wide (X)
/// and long (Z), turned by `spin_degrees`.
fn floor_decal(cell: AtlasDecal, center: Vec3, size: [f32; 2], spin_degrees: f32) -> DecalDesc {
    DecalDesc {
        rect: cell.rect(),
        normal_strength: 0.0,
        ..DecalDesc::on_surface(
            center,
            Vec3::Y,
            Vec3::new(size[0], 0.3, size[1]),
            spin_degrees,
        )
    }
}

/// The decals of the scene: an arrow, dirt and a scorch mark on the floor, and the bullet holes
/// on the wall and on the dummy, with the shot's own hole last.
fn decals() -> (Vec<DecalDesc>, DecalRing) {
    let painted = DecalDesc {
        roughness: Some(0.55),
        ..floor_decal(AtlasDecal::Arrow, ARROW, [0.45, 0.75], 0.0)
    };
    // The dirt's box reaches into the wall, which turns away from it: the angle fade keeps it
    // off the wall.
    let dirt = DecalDesc {
        roughness: Some(1.0),
        ..floor_decal(
            AtlasDecal::Dirt,
            Vec3::new(-0.8, 0.0, -1.85),
            [1.6, 0.8],
            0.0,
        )
    };
    let scorch = DecalDesc {
        roughness: Some(0.9),
        ..floor_decal(AtlasDecal::Scorch, SCORCH, [1.2, 1.2], 25.0)
    };
    let mut holes = DecalRing::default();
    for (index, (dx, dy, before)) in (0u8..).zip(EARLIER_HITS) {
        let point = IMPACT + Vec3::new(dx, dy, 0.0);
        holes.push(bullet_hole(
            point,
            Vec3::Z,
            -before,
            47.0 * f32::from(index),
        ));
    }
    holes.push(bullet_hole(BLOOD, Vec3::Z, 0.0, 0.0));
    holes.push(bullet_hole(IMPACT, Vec3::Z, hit_time(), 15.0));
    (vec![painted, dirt, scorch], holes)
}

/// Uploads the meshes, materials, effects and decal atlas of the scene and places them.
pub fn build(renderer: &mut Renderer) -> Result<EffectsScene, RenderError> {
    let mut handles: Vec<(&str, ParticleEffectHandle)> = Vec::new();
    for reference in &EFFECTS {
        let effect = ParticleEffect::parse(reference.text, reference.file).map_err(|problems| {
            RenderError::ParticleEffect {
                label: reference.file.to_owned(),
                problems,
            }
        })?;
        let handle =
            renderer.add_particle_effect(reference.file, &effect, &ParticleAssets::default())?;
        handles.push((reference.name, handle));
    }
    let handle = |name: &str| {
        handles
            .iter()
            .find(|(effect, _)| *effect == name)
            .map(|(_, handle)| *handle)
            .expect("every reference effect is uploaded")
    };

    let material = |renderer: &mut Renderer, label: &str, albedo: [f32; 3], roughness: f32| {
        renderer.add_material(
            label,
            &MaterialDesc {
                roughness_scale: roughness,
                ..MaterialDesc::solid(MaterialModel::StandardPbr, albedo)
            },
        )
    };
    let concrete = material(renderer, "effects/concrete", [0.14, 0.14, 0.135], 0.9)?;
    let plaster = material(renderer, "effects/plaster", [0.17, 0.16, 0.15], 0.85)?;
    // A character: decals do not show on it (ADR-0153).
    let dummy = renderer.add_material(
        "effects/dummy",
        &MaterialDesc {
            roughness_scale: 0.7,
            receive_decals: false,
            ..MaterialDesc::solid(MaterialModel::StandardPbr, [0.12, 0.13, 0.14])
        },
    )?;
    let gunmetal = material(renderer, "effects/gunmetal", [0.05, 0.05, 0.055], 0.45)?;
    let floor = renderer.add_mesh("effects/floor", &procedural::plane(30.0, 30.0))?;
    let wall = renderer.add_mesh("effects/wall", &procedural::block(Vec3::new(8.0, 3.2, 0.3)))?;
    let dummy_box = renderer.add_mesh(
        "effects/dummy",
        &procedural::block(Vec3::new(0.5, 1.8, 0.4)),
    )?;
    let barrel = renderer.add_mesh(
        "effects/barrel",
        &procedural::block(Vec3::new(0.04, 0.06, 0.7)),
    )?;
    let atlas = crate::decals::engine_atlas(ATLAS_CELL);
    let atlas = DecalAtlas {
        albedo: renderer.add_texture("textures/decal_atlas.png", &atlas.albedo)?,
        normal: Some(renderer.add_texture("textures/decal_atlas_normal.png", &atlas.normal)?),
    };

    let aim = IMPACT - MUZZLE;
    let gun = oriented(MUZZLE, Vec3::NEG_Z, aim);
    // The barrel ends at the muzzle.
    let barrel_transform = gun * Mat4::from_translation(Vec3::new(0.0, 0.0, 0.36));
    let instances = vec![
        RenderInstance::new(floor, concrete, Mat4::IDENTITY),
        RenderInstance::new(
            wall,
            plaster,
            Mat4::from_translation(Vec3::new(0.0, 1.6, -2.15)),
        ),
        RenderInstance::new(dummy_box, dummy, Mat4::from_translation(DUMMY)),
        RenderInstance::new(barrel, gunmetal, barrel_transform),
    ];

    let hit = hit_time();
    let wall_normal = Vec3::Z;
    // The second shooter stands near the camera: blood leaves the dummy towards them.
    let towards_shooter = Vec3::new(-0.6, 0.0, 1.0);
    let placed = [
        ParticleInstance::along(handle("muzzle_flash"), MUZZLE, aim, 0.0),
        ParticleInstance::along(handle("tracer"), MUZZLE, aim, 0.0),
        ParticleInstance::on_surface(handle("impact_sparks"), IMPACT, wall_normal, hit),
        ParticleInstance::on_surface(handle("dust"), IMPACT, wall_normal, hit),
        ParticleInstance::on_surface(handle("blood"), BLOOD, towards_shooter, 0.0),
        ParticleInstance::new(handle("smoke"), Mat4::from_translation(SMOKE), -SMOKE_AGE),
    ];
    let particles = (1..)
        .zip(placed)
        .map(|(seed, instance)| instance.with_seed(seed))
        .collect();
    let names = vec![
        "muzzle_flash",
        "tracer",
        "impact_sparks",
        "dust",
        "blood",
        "smoke",
    ];
    let (decals, bullet_holes) = decals();
    Ok(EffectsScene {
        scene: RenderScene {
            camera: camera(),
            sun: Sun {
                direction: Vec3::new(0.5, -0.8, -0.45),
                ..Sun::default()
            },
            sky: Sky::default(),
            instances,
            particles,
            decal_atlas: Some(atlas),
            decals,
            bullet_holes,
            ..RenderScene::default()
        },
        names,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        CAMERAS, EARLIER_HITS, EFFECTS, FRAMES, HOLE_FADE_OUT, HOLE_LIFETIME, TRACER_SPEED,
        camera_named, decals, effect, hit_time, tick_time,
    };
    use crate::particles::{Blend, Lighting, RenderMode};
    use crate::scene::RenderScene;

    #[test]
    fn every_reference_effect_is_valid_and_ends() {
        for reference in &EFFECTS {
            let parsed = effect(reference.name).expect("listed");
            assert_eq!(reference.file, format!("particles/{}.ron", reference.name));
            let end = parsed.end_time();
            if reference.name == "smoke" {
                assert_eq!(end, None, "the smoke loops until stopped");
            } else {
                assert!(
                    end.is_some_and(|end| end < 2.0),
                    "{}: {end:?}",
                    reference.name
                );
            }
            assert!(parsed.asset_paths().is_empty(), "no texture to load");
        }
        assert!(effect("unknown").is_none());
    }

    #[test]
    fn the_effects_use_the_render_paths_they_need() {
        let first = |name: &str| effect(name).expect("listed").emitters.remove(0);
        let flash = first("muzzle_flash");
        assert_eq!(
            (flash.blend, flash.lighting),
            (Blend::Additive, Lighting::Unlit)
        );
        assert!(flash.color.sample(0.0)[0] > 1.0, "HDR, for the bloom");
        let tracer = first("tracer");
        assert!(matches!(tracer.render, RenderMode::Stretched { .. }));
        assert_eq!(tracer.speed.min, TRACER_SPEED);
        let sparks = effect("impact_sparks").expect("listed").emitters.remove(1);
        assert!(matches!(sparks.render, RenderMode::Stretched { .. }));
        assert!(
            sparks.collision.is_some(),
            "sparks bounce on the depth buffer"
        );
        for name in ["dust", "smoke"] {
            let cloud = first(name);
            assert_eq!(
                (cloud.blend, cloud.lighting),
                (Blend::Alpha, Lighting::Lit),
                "{name}"
            );
            assert!(
                cloud.soft_fade > 0.0,
                "{name} fades where it meets the scene"
            );
        }
        assert_eq!(first("blood").blend, Blend::Alpha);
    }

    #[test]
    fn the_round_reaches_the_wall_between_the_first_frames() {
        let hit = hit_time();
        assert!(
            (hit - 2.61056 / f64::from(TRACER_SPEED)).abs() < 1e-6,
            "{hit}"
        );
        assert!(tick_time(FRAMES[0].1) < hit && hit < tick_time(FRAMES[1].1));
        assert_eq!(tick_time(64), 0.5);
        for (camera, _) in FRAMES {
            assert!(CAMERAS.contains(&camera) && camera_named(camera).is_some());
        }
        assert!(camera_named("orbit").is_none());
    }

    #[test]
    fn the_decals_are_valid_and_the_holes_come_in_the_order_of_their_shots() {
        let (decals, holes) = decals();
        let scene = RenderScene {
            decals,
            bullet_holes: holes.clone(),
            ..RenderScene::default()
        };
        assert!(scene.validate().is_ok());
        let starts: Vec<f64> = holes.iter().map(|hole| hole.start_time).collect();
        assert!(
            starts.windows(2).all(|pair| pair[0] <= pair[1]),
            "{starts:?}"
        );
        assert_eq!(holes.len(), EARLIER_HITS.len() + 2);
        assert_eq!(holes.newest().map(|hole| hole.start_time), Some(hit_time()));
        // The oldest hole is a third of the way through its fade at the shot and gone in the
        // close-up five seconds later.
        let oldest = holes.iter().next().expect("holes");
        let expected = (HOLE_LIFETIME as f64 - 40.0) / f64::from(HOLE_FADE_OUT);
        assert!((f64::from(oldest.opacity_at(0.0)) - expected).abs() < 1e-6);
        assert_eq!(oldest.opacity_at(tick_time(FRAMES[3].1)), 0.0);
    }
}
