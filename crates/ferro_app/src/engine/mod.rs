//! The engine's subsystems in every game's app (ADR-0140): physics (`ferro_physics`, ADR-0042),
//! input (`ferro_input`, ADR-0052) and audio (`ferro_audio`, ADR-0063), wired once here so
//! that every app built through [`crate::Game`] has them.
//!
//! # What a game's app gets
//!
//! [`crate::Game::builder`] is `App::builder()`, the scene content
//! ([`crate::add_scene_content`]), the engine's gameplay ([`crate::gameplay::add_gameplay`],
//! ADR-0121), [`add_subsystems`], the game's own setup, then [`add_audio_systems`].
//! [`crate::Game::scene_app_with`] builds an app from a scene file with
//! [`EngineOptions`]: the input source of every tick ([`EngineInput`]) and where sounds go
//! ([`AudioOutput`]); [`crate::Game::scene_app`] uses the defaults (no input, null audio).
//!
//! - The types of the three subsystems are registered right away (not by startup functions),
//!   so a scene file names `Collider`, `InputControlled` or `AudioEmitter` like any component.
//! - The audio engine is loaded from the content folder before the app is built
//!   ([`load_audio`]); the bindings are the game's `input/bindings.ron` or the engine's defaults
//!   ([`game_bindings`]); a [`Replay`] is checked against them and sets the tick rate.
//! - The physics world is derived state: the app rebuilds it from the components after its
//!   startup functions, and [`add_subsystems`] registers the restore hook [`PHYSICS_REBUILD`]
//!   (ADR-0097) so that every `App::restore` rebuilds it too. `App::tick` empties `DebugLines`
//!   at the start of every tick. [`event_lines`] are the lines of the event log of a tick, sound lines
//!   included.
//! - `App::restore` refuses, before anything changes, a snapshot without the `LookSettings` the
//!   input systems read every tick (one of an older build, of another game or of a `builtin:`
//!   scene) and, while the app replays a recording, one whose look settings turn the view
//!   differently from the recording's, which decide the replay (ADR-0051).
//! - An input-controlled character that loses its view gets the idle intent from
//!   [`input_bridge`]; whoever takes a character from the input drives it from then on.
//!
//! # Order of the systems
//!
//! Inside a phase systems run in the order they were added (ADR-0013). The engine's systems are
//! added before the game's setup, the gameplay systems first of all (ADR-0121), the audio
//! systems after the setup:
//!
//! | Phase | Order |
//! |-------|-------|
//! | `Input` | `gameplay_record_poses`, `input_read`, `input_record`, `input_look`, [`INPUT_BRIDGE`], the game's, `audio_begin_tick` |
//! | `PreUpdate`, `Gameplay` | `gameplay_eye_pitch` and `gameplay_fire_hitscan` first, then the game's: they see the tick's frame, view and `MoveIntent` and may change it before the physics |
//! | `Physics` | `physics_sync`, `physics_characters`, `physics_step`, `physics_write_back`, the game's |
//! | `PostUpdate` | `propagate_transforms`, `gameplay_shot_effects` (ADR-0155), the game's, `audio_listener`, `audio_requests`, `audio_emitters`, `audio_log` |
//! | `Extract` | `physics_debug_draw`, the game's |
//!
//! ```
//! use ferro_app::{Game, Phase};
//!
//! const GAME: Game = Game {
//!     name: "demo",
//!     description: "a game with one system of its own in the Input phase",
//!     content_dir: "content",
//!     setup: |builder| {
//!         builder.add_system(Phase::Input, "aim_assist", |_| {});
//!     },
//! };
//! let app = GAME.builder().build()?;
//! let input: Vec<String> = app
//!     .systems()
//!     .into_iter()
//!     .filter(|system| system.phase == Phase::Input)
//!     .map(|system| system.name)
//!     .collect();
//! assert_eq!(
//!     input,
//!     [
//!         "gameplay_record_poses",
//!         "input_read",
//!         "input_record",
//!         "input_look",
//!         "input_bridge",
//!         "aim_assist",
//!         "audio_begin_tick"
//!     ]
//! );
//! # Ok::<(), ferro_app::BuildError>(())
//! ```

mod audio;
mod bridge;
mod input;

use ferro_core::Diagnostic;
use ferro_ecs::World;
use ferro_input::InputSetupError;
use ferro_physics::PhysicsWorld;
use thiserror::Error;

pub use self::audio::{AudioOutput, event_lines, load_audio};
pub use self::bridge::{INPUT_BRIDGE, input_bridge};
pub use self::input::{
    BINDINGS_FILE, DEFAULT_BINDINGS, EngineInput, Replay, default_bindings, game_bindings,
};
pub(crate) use self::input::{InputSetup, check_snapshot};
use crate::builder::AppBuilder;
use crate::phase::Phase;

/// How the engine's subsystems of an app built from a scene file are set up: plain data, all
/// defaults for a headless run without input.
#[derive(Debug, Default)]
pub struct EngineOptions {
    /// Where the input of every tick comes from (default: nowhere, every frame is empty).
    pub input: EngineInput,
    /// Where the sounds go (default: the null backend; the event log has them all the same).
    pub audio: AudioOutput,
}

/// Why the subsystems of an app could not be set up from the game's content.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum EngineError {
    /// The sound definitions or the audio files under `sounds/` have problems.
    #[error("the sounds cannot be loaded: {}", summary(.0))]
    Sounds(Vec<Diagnostic>),
    /// The game's `input/bindings.ron` has problems.
    #[error("the input bindings cannot be loaded: {}", summary(.0))]
    Bindings(Vec<Diagnostic>),
    /// The recording to replay does not fit the game's bindings.
    #[error("the recording cannot be replayed: {}", summary(.0))]
    Recording(Vec<Diagnostic>),
    /// The input source could not be installed.
    #[error(transparent)]
    Input(InputSetupError),
}

impl EngineError {
    /// The problems as diagnostics: those of the content, or the installation error as one.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::Sounds(diagnostics)
            | Self::Bindings(diagnostics)
            | Self::Recording(diagnostics) => diagnostics.clone(),
            Self::Input(error) => vec![Diagnostic::error(error.to_string())],
        }
    }
}

/// `N problem(s), first: <diagnostic>`.
fn summary(diagnostics: &[Diagnostic]) -> String {
    let first = diagnostics
        .first()
        .map_or_else(|| "none".to_owned(), ToString::to_string);
    format!("{} problem(s), first: {first}", diagnostics.len())
}

/// Name of the restore hook that rebuilds the physics world after `App::restore` (ADR-0097).
pub const PHYSICS_REBUILD: &str = "physics_rebuild";

/// Adds what the engine's subsystems need before the game's setup: the physics, input and audio
/// types (registered right away, so that scene files can name them), in this order the input
/// systems (`Input`), the [`input_bridge`] (`Input`) and the physics systems (`Physics`, and
/// `physics_debug_draw` in `Extract`), and the restore hook [`PHYSICS_REBUILD`]. The engine's
/// systems of a phase thus run before the game's.
pub fn add_subsystems(builder: &mut AppBuilder) {
    builder
        .register_with(ferro_physics::ecs::register)
        .register_with(ferro_input::register)
        .register_with(ferro_audio::register);
    for &(name, phase, system) in ferro_input::SYSTEMS {
        builder.add_system_in(phase, name, system);
    }
    builder.add_system(Phase::Input, INPUT_BRIDGE, input_bridge);
    for system in ferro_physics::ecs::SYSTEMS {
        builder.add_system_in(system.phase, system.name, system.run);
    }
    builder.add_restore(PHYSICS_REBUILD, rebuild_derived_state);
}

/// Adds the audio systems after the game's setup (ADR-0063): `audio_begin_tick` last in
/// `Input`, before the phases that request sounds, and the others last in `PostUpdate`, so
/// that they see every request of the tick.
pub fn add_audio_systems(builder: &mut AppBuilder) {
    for system in ferro_audio::SYSTEMS {
        builder.add_system_in(system.phase, system.name, system.run);
    }
}

/// Rebuilds the derived state no snapshot holds from the components of `world`: the physics
/// world, when the app has one (ADR-0042). The app calls it after its startup functions, and
/// [`add_subsystems`] registers it as a restore hook, so a fresh and a restored world build it
/// the same way. It changes no simulated state (only the unregistered `PhysicsWorld`), as the
/// restore hooks must.
pub(crate) fn rebuild_derived_state(world: &mut World) {
    if world.contains_resource::<PhysicsWorld>() {
        ferro_physics::ecs::rebuild(world);
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Diagnostic;
    use ferro_input::ActionKind;

    use super::{EngineError, default_bindings};
    use crate::app::App;
    use crate::builder::SetupError;
    use crate::phase::UnknownPhase;

    #[test]
    fn the_default_bindings_declare_the_actions_of_the_helpers() {
        let bindings = default_bindings();
        for (name, kind) in [
            (ferro_input::FIRE, ActionKind::Button),
            (ferro_input::JUMP, ActionKind::Button),
            (ferro_input::CROUCH, ActionKind::Button),
            (ferro_input::WALK, ActionKind::Button),
            (ferro_input::MOVE_FORWARD, ActionKind::Axis1),
            (ferro_input::MOVE_RIGHT, ActionKind::Axis1),
            (ferro_input::LOOK, ActionKind::Axis2),
        ] {
            assert_eq!(bindings.kind(name), Some(kind), "{name}");
        }
        assert_eq!(bindings.actions().len(), 7);
        assert_eq!(bindings.mouse_motion_action(), Some(ferro_input::LOOK));
    }

    #[test]
    fn a_listed_system_with_an_unknown_phase_is_a_setup_error() {
        let mut builder = App::builder();
        builder.add_system_in("Physic", "broken_list", |_| {});
        let error = builder.build().expect_err("unknown phase");
        assert_eq!(
            error.errors,
            [SetupError::UnknownPhase {
                name: "broken_list".to_owned(),
                error: UnknownPhase {
                    name: "Physic".to_owned()
                }
            }]
        );
        assert!(
            error.to_string().contains(
                "system `broken_list`: unknown phase `Physic` (did you mean `Physics`?); the \
                 phases are Input"
            ),
            "{error}"
        );
    }

    #[test]
    fn engine_errors_are_diagnostics() {
        let problem = Diagnostic::error("bad volume").in_file("sounds/shot.ron");
        let error = EngineError::Sounds(vec![problem.clone()]);
        assert_eq!(error.diagnostics(), [problem]);
        assert_eq!(
            error.to_string(),
            "the sounds cannot be loaded: 1 problem(s), first: sounds/shot.ron: error: bad volume"
        );
        let install = EngineError::Input(ferro_input::InputSetupError::NotRecording);
        assert_eq!(install.diagnostics().len(), 1);
    }
}
