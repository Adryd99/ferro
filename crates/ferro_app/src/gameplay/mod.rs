//! Engine gameplay shared by the games: sub-tick hitscan shooting (ADR-0009, ADR-0120).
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
//!   input-controlled entity and sends a [`Shot`] event, logged in `events.jsonl`.
//!
//! Damage, health, rate of fire and ammunition are game rules: they read the [`Shot`] events.
//! [`register`] adds the types and [`add_gameplay`] the systems in their places; the physics
//! and input state come from `ferro_physics::ecs::register` and `ferro_input::register`.
//!
//! ```
//! use ferro_app::{App, gameplay};
//!
//! let mut builder = App::builder();
//! gameplay::add_gameplay(&mut builder); // before any other Input or Gameplay system
//! let app = builder.build()?;
//! let names: Vec<String> = app.systems().into_iter().map(|system| system.name).collect();
//! assert_eq!(names, ["gameplay_record_poses", "gameplay_fire_hitscan", "apply_commands"]);
//! assert!(app.world().registry().contains("PoseHistory"));
//! # Ok::<(), ferro_app::BuildError>(())
//! ```

mod event;
mod history;
mod shot;
mod systems;
mod weapon;

use ferro_ecs::{EcsError, World};

pub use self::event::Shot;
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
    /// The phase it runs in, as the first system of that phase.
    pub phase: Phase,
    /// The system.
    pub run: fn(&mut World),
}

/// The gameplay systems, each the **first** of its phase (ADR-0120):
///
/// 1. `gameplay_record_poses` ([`record_poses`], `Input`): before the input systems and the
///    input-to-physics bridge, while the world is still the state after the previous tick;
/// 2. `gameplay_fire_hitscan` ([`fire_hitscan`], `Gameplay`): after the input and the bridge,
///    before the game's systems (which read the [`Shot`] events of the tick) and the physics.
pub const SYSTEMS: [GameplaySystem; 2] = [
    GameplaySystem {
        name: RECORD_POSES,
        phase: Phase::Input,
        run: record_poses,
    },
    GameplaySystem {
        name: FIRE_HITSCAN,
        phase: Phase::Gameplay,
        run: fire_hitscan,
    },
];

/// Registers the gameplay state: the [`PoseHistory`] and [`Hitscan`] components (simulated
/// state, in snapshots and hashes) and the [`Shot`] event (logged). Calling it twice changes
/// nothing.
///
/// # Errors
///
/// If another registered type already uses one of these names.
pub fn register(world: &mut World) -> Result<(), EcsError> {
    world.register::<PoseHistory>()?;
    world.register::<Hitscan>()?;
    world.register_event::<Shot>()?;
    Ok(())
}

/// Adds the gameplay to an app: [`register`] and the [`SYSTEMS`]. Call it before other systems
/// are added to the `Input` and `Gameplay` phases, so that the gameplay systems come first.
pub fn add_gameplay(builder: &mut AppBuilder) {
    builder.register_with(register);
    for system in SYSTEMS {
        builder.add_system(system.phase, system.name, system.run);
    }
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
                ("gameplay_fire_hitscan", Phase::Gameplay)
            ]
        );
        let mut world = World::new();
        register(&mut world).expect("register");
        register(&mut world).expect("twice is fine");
        let registry = world.registry();
        assert_eq!(registry.names(), ["Hitscan", "Name", "PoseHistory"]);
        assert_eq!(registry.event_names(), ["Shot"]);
        for name in ["Hitscan", "PoseHistory"] {
            assert!(registry.schema(name).is_ok(), "{name} has a schema");
        }
    }
}
