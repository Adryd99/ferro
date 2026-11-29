//! The effects reference scene (design §6, ADR-0152): the engine's reference particle effects
//! (`content/particles/`: the set the angle trainer needs) placed in a small range at frozen
//! times, for the renderer's golden images and the `effects` example.
//!
//! A shot is fired at time 0 from a rifle on the left: the muzzle flash and the tracer leave the
//! barrel, the round hits the wall [`hit_time`] seconds later (sparks and dust), a second hit
//! draws blood from the dummy on the right, and a column of smoke has been rising from the
//! ground for three seconds. [`EffectsScene::at`] gives the scene at any time, with the tracer
//! removed once its round has arrived, as the game does (ADR-0150: destroying an effect is
//! removing its instance).
//!
//! ```no_run
//! use ferro_render::{AdapterRequest, Gpu, RenderSettings, Renderer, effects};
//!
//! let mut renderer = Renderer::new(Gpu::new(&AdapterRequest::from_env())?)?;
//! let scene = effects::build(&mut renderer)?;
//! for (name, tick) in effects::FRAMES {
//!     let frame = scene.at(effects::tick_time(tick));
//!     let capture = renderer.capture(&frame, &RenderSettings::default(), 960, 540)?;
//!     capture.write(format!("out/{name}_{tick}.png"))?;
//! }
//! # Ok::<(), ferro_render::RenderError>(())
//! ```

use ferro_core::math::{Mat4, Quat, Vec3};

use crate::error::RenderError;
use crate::handle::ParticleEffectHandle;
use crate::material::{MaterialDesc, MaterialModel};
use crate::particles::{ParticleAssets, ParticleEffect, ParticleInstance};
use crate::procedural;
use crate::renderer::Renderer;
use crate::scene::{Camera, RenderInstance, RenderScene, Sky, Sun};

/// Name of the scene: the folder of its golden images.
pub const SCENE: &str = "particles";
/// Ticks per second of the frozen frames: the trainer's simulation rate (design §4).
pub const TICK_RATE: f64 = 128.0;
/// The golden frames, `(name, tick)`: the flash with the tracer in flight, the impact a few
/// frames later, and the sparks, dust and blood falling.
pub const FRAMES: [(&str, u64); 3] = [("shot", 1), ("shot", 5), ("shot", 40)];
/// Speed of the tracer round in m/s (`particles/tracer.ron`).
pub const TRACER_SPEED: f32 = 250.0;
/// Seconds the smoke has been rising when the shot is fired.
pub const SMOKE_AGE: f64 = 3.0;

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

/// Seconds the round takes from the muzzle to the wall: when the tracer is removed and the
/// impact effects start.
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

/// The camera of the scene: at eye height behind and to the right of the rifle, looking at the
/// wall 3.7 m away.
pub fn camera() -> Camera {
    Camera {
        fov_y_degrees: 60.0,
        ..Camera::look_at(Vec3::new(0.15, 1.55, 1.7), Vec3::new(0.1, 0.95, -2.0))
    }
}

/// The emitter-to-world matrix at `position` turning `from` (an axis of the emitter) to `to`.
fn oriented(position: Vec3, from: Vec3, to: Vec3) -> Mat4 {
    Mat4::from_rotation_translation(Quat::from_rotation_arc(from, to.normalize()), position)
}

/// The reference scene uploaded to a renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectsScene {
    /// The scene at time 0, with every effect instance.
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

    /// Index in `scene.particles` of the instance of effect `name`.
    pub fn instance(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|&n| n == name)
    }
}

/// Uploads the meshes, materials and effects of the scene and places them.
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
    let dummy = material(renderer, "effects/dummy", [0.12, 0.13, 0.14], 0.7)?;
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
        ("muzzle_flash", gun, 0.0),
        ("tracer", gun, 0.0),
        ("impact_sparks", oriented(IMPACT, Vec3::Y, wall_normal), hit),
        ("dust", oriented(IMPACT, Vec3::Y, wall_normal), hit),
        ("blood", oriented(BLOOD, Vec3::Y, towards_shooter), 0.0),
        ("smoke", Mat4::from_translation(SMOKE), -SMOKE_AGE),
    ];
    let particles = (1..)
        .zip(&placed)
        .map(|(seed, &(name, transform, start))| {
            ParticleInstance::new(handle(name), transform, start).with_seed(seed)
        })
        .collect();
    let names = placed.iter().map(|&(name, ..)| name).collect();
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
            ..RenderScene::default()
        },
        names,
    })
}

#[cfg(test)]
mod tests {
    use super::{EFFECTS, FRAMES, TRACER_SPEED, effect, hit_time, tick_time};
    use crate::particles::{Blend, Lighting, RenderMode};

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
    }
}
