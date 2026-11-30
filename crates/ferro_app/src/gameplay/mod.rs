//! Engine gameplay shared by the games: sub-tick hitscan shooting (ADR-0009, ADR-0120), the eye
//! of the FPS controller (ADR-0121) and the effects and sound of the shots (ADR-0155).
//!
//! A shot leaves where the crosshair was at the click and tests the targets where the screen
//! showed them, so a hit depends on what the player saw, not on where the targets are at the
//! end of the tick:
//!
//! - [`PoseHistory`] (simulated state) keeps the poses of every entity with `Hitboxes` (targets)
//!   or [`Hitscan`] (shooters) at the start of the last [`POSE_HISTORY_LEN`] ticks, recorded by
//!   [`record_poses`], the first system of the tick;
//! - [`shown_pose`] interpolates them for the shown tick and `alpha` of a press
//!   (`ferro_input::Aim`, ADR-0050) exactly as the renderer draws between two ticks;
//! - [`evaluate_shot`] casts the ray from the eye along the aim against the world geometry and
//!   the hitboxes at their shown poses and returns the nearest [`ShotImpact`];
//! - [`fire_hitscan`] fires one shot per press of the [`Hitscan`] weapon of each
//!   input-controlled entity and sends a [`Shot`] event, logged in `events.jsonl`;
//! - [`shot_effects`] turns the shots of shooters with a `ShotEffects` (muzzle flash, tracer,
//!   impact or blood, bullet hole) into presentation records the renderer's extract shows
//!   ([`ShotEffectsState`], never simulated state, forgotten by the restore hook
//!   [`reset_shot_effects`]) and requests their sound (`PlaySound`).
//!
//! The FPS controller is data: a scene or prefab gives the player a `CharacterController`,
//! `InputControlled`, `ViewAngles`, a [`Hitscan`] and a child marked [`Eye`] at the weapon's
//! eye height (the trainer's `prefabs/player.ron`). The engine's input-to-physics bridge turns
//! the body to the view's yaw (ADR-0140) and [`eye_pitch`] tilts the eye to its pitch, so the
//! camera on the eye looks along the view.
//!
//! Damage, health, rate of fire and ammunition are game rules: they read the [`Shot`] events.
//! [`register`] adds the gameplay types and [`add_gameplay`] the systems in their places;
//! `Game::builder` calls it for every game, before the engine's subsystems, whose types the
//! systems read (`ferro_physics::ecs::register`, `ferro_input::register`).
//!
//! ```
//! use ferro_app::{App, gameplay};
//!
//! let mut builder = App::builder();
//! gameplay::add_gameplay(&mut builder); // before any other Input, PreUpdate or Gameplay system
//! let app = builder.build()?;
//! let names: Vec<String> = app.systems().into_iter().map(|system| system.name).collect();
//! assert_eq!(
//!     names,
//!     [
//!         "gameplay_record_poses",
//!         "gameplay_eye_pitch",
//!         "gameplay_fire_hitscan",
//!         "gameplay_shot_effects",
//!         "apply_commands"
//!     ]
//! );
//! assert_eq!(app.restore_hooks(), ["gameplay_shot_effects_reset"]);
//! assert!(app.world().registry().contains("PoseHistory"));
//! # Ok::<(), ferro_app::BuildError>(())
//! ```

mod effects;
mod event;
mod eye;
mod history;
mod shot;
mod systems;
mod weapon;

use ferro_ecs::{EcsError, World};

pub use self::effects::{
    HitEffect, HitKind, MAX_SHOT_RECORDS, SHOT_EFFECTS, SHOT_EFFECTS_RESET, ShotEffectsState,
    ShotRecord, event_time, muzzle, reset_shot_effects, shot_effects,
};
pub use self::event::Shot;
pub use self::eye::{EYE_PITCH, Eye, eye_pitch, eye_rotation};
pub use self::history::{
    MAX_TICKS_BEHIND, POSE_HISTORY_LEN, PoseHistory, interpolate_pose, shown_pose,
};
pub use self::shot::{ShotImpact, evaluate_shot, shot_filter};
pub use self::systems::{FIRE_HITSCAN, RECORD_POSES, fire_hitscan, record_poses};
pub use self::weapon::{DEFAULT_EYE_HEIGHT, Hitscan};
use crate::builder::AppBuilder;
use crate::phase::Phase;

/// One gameplay system with the phase it belongs to.
#[derive(Debug, Clone, Copy)]
pub struct GameplaySystem {
    /// Unique system name, as listed in metrics and logs.
    pub name: &'static str,
    /// The phase it runs in: as the first system of that phase, but the shot effects, which
    /// follow `propagate_transforms`.
    pub phase: Phase,
    /// The system.
    pub run: fn(&mut World),
}

/// The gameplay systems (ADR-0120, ADR-0121, ADR-0155), the first three the **first** of their
/// phase:
///
/// 1. `gameplay_record_poses` ([`record_poses`], `Input`): before the input systems and the
///    input-to-physics bridge, while the world is still the state after the previous tick;
/// 2. `gameplay_eye_pitch` ([`eye_pitch`], `PreUpdate`): after the input turned the views,
///    before the game's systems and `propagate_transforms` (first of `PostUpdate`);
/// 3. `gameplay_fire_hitscan` ([`fire_hitscan`], `Gameplay`): after the input and the bridge,
///    before the game's systems (which read the [`Shot`] events of the tick) and the physics;
/// 4. `gameplay_shot_effects` ([`shot_effects`], `PostUpdate`): right after
///    `propagate_transforms` (the scene content is added before the gameplay), so it sees the
///    shots of the engine and of the game's systems up to the physics, and before the game's
///    `PostUpdate` systems and the audio, which plays its sound requests in the same tick.
pub const SYSTEMS: [GameplaySystem; 4] = [
    GameplaySystem {
        name: RECORD_POSES,
        phase: Phase::Input,
        run: record_poses,
    },
    GameplaySystem {
        name: EYE_PITCH,
        phase: Phase::PreUpdate,
        run: eye_pitch,
    },
    GameplaySystem {
        name: FIRE_HITSCAN,
        phase: Phase::Gameplay,
        run: fire_hitscan,
    },
    GameplaySystem {
        name: SHOT_EFFECTS,
        phase: Phase::PostUpdate,
        run: shot_effects,
    },
];

/// Registers the gameplay state: the [`PoseHistory`], [`Hitscan`] and [`Eye`] components
/// (simulated state, in snapshots and hashes) and the [`Shot`] event (logged). Calling it twice
/// changes nothing. The physics and the input it builds on register with their own functions
/// (`ferro_physics::ecs::register`, `ferro_input::register`), which `Game::builder` runs.
///
/// # Errors
///
/// If another registered type already uses one of these names.
pub fn register(world: &mut World) -> Result<(), EcsError> {
    world.register::<PoseHistory>()?;
    world.register::<Hitscan>()?;
    world.register::<Eye>()?;
    world.register_event::<Shot>()?;
    Ok(())
}

/// Adds the gameplay to an app: [`register`], the [`SYSTEMS`] and the restore hook
/// [`SHOT_EFFECTS_RESET`] ([`reset_shot_effects`], ADR-0155). Call it before other systems are
/// added to the `Input`, `PreUpdate` and `Gameplay` phases, so that the gameplay systems come
/// first, and after the scene content (`propagate_transforms` before the shot effects):
/// `Game::builder` calls it right after the engine's scene content and before the engine's
/// subsystems (ADR-0121).
pub fn add_gameplay(builder: &mut AppBuilder) {
    builder.register_with(register);
    for system in SYSTEMS {
        builder.add_system(system.phase, system.name, system.run);
    }
    builder.add_restore(SHOT_EFFECTS_RESET, reset_shot_effects);
}

#[cfg(test)]
mod tests {
    use ferro_ecs::World;

    use super::{SYSTEMS, register};
    use crate::phase::Phase;

    #[test]
    fn systems_and_registrations() {
        let entries: Vec<(&str, Phase)> = SYSTEMS.iter().map(|s| (s.name, s.phase)).collect();
        assert_eq!(
            entries,
            [
                ("gameplay_record_poses", Phase::Input),
                ("gameplay_eye_pitch", Phase::PreUpdate),
                ("gameplay_fire_hitscan", Phase::Gameplay),
                ("gameplay_shot_effects", Phase::PostUpdate)
            ]
        );
        let mut world = World::new();
        register(&mut world).expect("register");
        register(&mut world).expect("twice is fine");
        let registry = world.registry();
        assert_eq!(registry.names(), ["Eye", "Hitscan", "Name", "PoseHistory"]);
        assert_eq!(registry.event_names(), ["Shot"]);
        for name in ["Eye", "Hitscan", "PoseHistory"] {
            assert!(registry.schema(name).is_ok(), "{name} has a schema");
        }
    }
}
