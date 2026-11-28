//! `ferro_input` in the fixed-tick ECS loop (ADR-0052): the input of every tick as simulated
//! state, the source it comes from, recording, the view of the controlled entity, and the aim
//! and movement gameplay reads.
//!
//! Simulated state (registered by [`register`]): the [`InputFrame`] and [`LookSettings`]
//! resources and the [`ViewAngles`], [`TickStartView`] and [`InputControlled`] components. Not
//! simulated state: the [`ActiveSource`], the [`crate::Bindings`] and the optional
//! [`ActiveRecorder`]. The [`SYSTEMS`] run first in the `Input` phase of every tick:
//!
//! ```
//! use ferro_core::{SimTime, TickRate};
//! use ferro_ecs::World;
//! use ferro_input::{InputControlled, LookSettings, ScriptedInput, ViewAngles};
//!
//! let bindings = ferro_input::Bindings::from_ron(
//!     r#"Bindings(actions: [(name: "Look", kind: Axis2)],
//!                 bindings: [(action: "Look", input: MouseMotion)])"#,
//!     "input/bindings.ron",
//! )
//! .expect("valid bindings");
//! let script = ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
//!     .mouse(0, -1000.0, 0.0) // 1000 counts to the left: 28° at 0.028° per count
//!     .build(&bindings)
//!     .expect("valid script");
//!
//! let mut world = World::new();
//! world.insert_resource(SimTime::new(TickRate::DEFAULT)); // `ferro_app` does this
//! ferro_input::register(&mut world)?;
//! ferro_input::install_replay(&mut world, script).expect("same tick rate");
//! let player = world.spawn((InputControlled {}, ViewAngles::new(0.0, 0.0)))?;
//! for (_name, phase, system) in ferro_input::SYSTEMS {
//!     assert_eq!(*phase, "Input");
//!     system(&mut world);
//! }
//! let view = *world.get::<ViewAngles>(player).expect("view");
//! assert!((view.yaw - 28.0).abs() < 1e-4);
//! # Ok::<(), ferro_ecs::EcsError>(())
//! ```

mod components;
mod queries;
mod recorder;
mod sanitize;
mod setup;
mod source;
mod systems;

use ferro_ecs::{EcsError, World};

pub use components::{InputControlled, TickStartView};
pub use queries::{controlled_entity, fire_aims, move_intent, press_aims, shown_view};
pub use recorder::{ActiveRecorder, RecordingError};
pub use setup::{
    InputSetupError, finish_recording, install_custom, install_live, install_replay,
    start_recording,
};
pub use source::ActiveSource;
pub use systems::{input_look, input_read, input_record};

use crate::frame::InputFrame;
use crate::view::{LookSettings, ViewAngles};

/// Name of the phase every input system belongs to: `Input`, the first of the tick
/// (`ferro_app::Phase::Input`).
pub const INPUT_PHASE: &str = "Input";

/// One entry of [`SYSTEMS`]: the system's unique name, the name of its phase and the system.
pub type SystemEntry = (&'static str, &'static str, fn(&mut World));

/// The systems of `ferro_input` as `(name, phase, system)`, in the order they must run; add them
/// before the game's own systems of the same phase.
///
/// 1. `input_read` ([`input_read`]): the frame of the tick from the [`ActiveSource`];
/// 2. `input_record` ([`input_record`]): the frame into the [`ActiveRecorder`], if any;
/// 3. `input_look` ([`input_look`]): the views of the [`InputControlled`] entities.
pub const SYSTEMS: &[SystemEntry] = &[
    ("input_read", INPUT_PHASE, input_read),
    ("input_record", INPUT_PHASE, input_record),
    ("input_look", INPUT_PHASE, input_look),
];

/// Registers the simulated input state (the [`InputFrame`] and [`LookSettings`] resources and
/// the [`InputControlled`], [`ViewAngles`] and [`TickStartView`] components) and inserts, if
/// missing, the empty frame of tick 0 and the default [`LookSettings`]. Usable as a `ferro_app`
/// startup function; calling it twice changes nothing.
///
/// # Errors
///
/// If another registered type already uses one of these names.
pub fn register(world: &mut World) -> Result<(), EcsError> {
    world.register::<InputControlled>()?;
    world.register::<ViewAngles>()?;
    world.register::<TickStartView>()?;
    world.register_resource::<InputFrame>()?;
    world.register_resource::<LookSettings>()?;
    if !world.contains_resource::<InputFrame>() {
        world.insert_resource(InputFrame::default());
    }
    if !world.contains_resource::<LookSettings>() {
        world.insert_resource(LookSettings::default());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_ecs::{Component, World};
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    use super::{INPUT_PHASE, SYSTEMS, register};
    use crate::frame::InputFrame;
    use crate::view::LookSettings;

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
    #[component(name = "ViewAngles")]
    struct OtherView {}

    #[test]
    fn systems_run_first_in_the_input_phase_in_order() {
        let names: Vec<&str> = SYSTEMS.iter().map(|(name, _, _)| *name).collect();
        assert_eq!(names, ["input_read", "input_record", "input_look"]);
        assert!(SYSTEMS.iter().all(|(_, phase, _)| *phase == INPUT_PHASE));
        assert_eq!(INPUT_PHASE, "Input");
    }

    #[test]
    fn register_adds_the_simulated_state_once() {
        let mut world = World::new();
        register(&mut world).expect("register");
        world.insert_resource(LookSettings {
            invert_y: true,
            ..LookSettings::default()
        });
        register(&mut world).expect("twice is fine");
        assert!(world.resource::<LookSettings>().invert_y, "kept");
        assert_eq!(*world.resource::<InputFrame>(), InputFrame::empty(Tick(0)));
        let registry = world.registry();
        for name in ["InputControlled", "TickStartView", "ViewAngles"] {
            assert!(registry.contains(name), "{name}");
        }
        assert_eq!(registry.resource_names(), ["InputFrame", "LookSettings"]);
        let snapshot = world.snapshot().expect("snapshot");
        assert_eq!(
            snapshot.resources["LookSettings"],
            serde_json::json!({"sensitivity": 0.028, "invert_y": true, "max_pitch": 89.0})
        );
        assert_eq!(
            snapshot.resources["InputFrame"],
            serde_json::json!({"tick": 0})
        );
    }

    #[test]
    fn a_clashing_name_is_an_error() {
        let mut world = World::new();
        world.register::<OtherView>().expect("register");
        let error = register(&mut world).expect_err("ViewAngles twice");
        assert!(error.to_string().contains("`ViewAngles`"), "{error}");
    }
}
