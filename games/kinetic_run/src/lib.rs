//! Kinetic Run: a high-speed parkour FPS and speedrun time-trial demo built on Ferro.
//!
//! Showcases Ferro's 128 Hz deterministic Rapier physics (Quake/Source air-strafe character
//! controller, oscillating `Kinematic` moving platforms with rider carry, vermilion wall-running
//! and wall-jumping, boost & launch pads, air-dash with instant refresh on target kills),
//! sunlit Cascaded Shadow Maps, baked SH L2 light probes, GPU particle bursts, 3D spatial audio,
//! replayable speedrun timing with medals, and RON HUD/menus.
//!
//! ## System schedule (after engine systems of each phase)
//!
//! | Phase | Systems |
//! |-------|---------|
//! | `PreUpdate` | [`COURSE_INIT`], [`TRIGGER`] |
//! | `Gameplay` | [`MOVING_PLATFORMS`], [`PADS`], [`WALL_RUN`], [`AIR_DASH`], [`TARGETS_AND_GATES`], [`COURSE_FLOW`], [`FEEDBACK`], [`SOUNDS`] |

pub mod components;
pub mod course;
pub mod feedback;
pub mod hud;
pub mod parkour;
pub mod play;
pub mod settings;
pub mod sounds;
pub mod summary;
pub mod targets;
pub mod ticks;
pub mod weapon;

use ferro_app::{AppBuilder, Game, Phase};

pub use components::{
    AirDash, BoostPad, Checkpoint, CourseConfig, CoursePhase, CourseState, CourseTarget, LaunchPad,
    Medal, MovingPlatform, RunnerWall, TargetGate, WallRunState,
};
pub use course::{
    COURSE_FLOW, COURSE_INIT, CheckpointReached, PlayerRespawned, RESTART_ACTION, RunFinished,
    RunRestarted, RunStarted, course_flow, course_init,
};
pub use feedback::{FEEDBACK, Feedback, feedback};
pub use parkour::{
    AIR_DASH, BoostTriggered, DashTriggered, LaunchTriggered, MOVING_PLATFORMS, PADS, WALL_RUN,
    WallJumped, air_dash, moving_platforms, pads, wall_run,
};
pub use settings::Settings;
pub use sounds::{SOUNDS, sounds};
pub use summary::SpeedrunSummary;
pub use targets::{
    GateUnlocked, STOWED_Y, TARGETS_AND_GATES, TargetDestroyed, reset_targets_and_gates,
    targets_and_gates,
};
pub use weapon::{KineticPistol, PistolState, TRIGGER, pistol_of, trigger};

/// The Kinetic Run game linked into the `ferro` CLI.
pub const GAME: Game = Game {
    name: "kinetic_run",
    description: "Kinetic Run: high-speed parkour FPS and speedrun time-trial showcase",
    content_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/content"),
    setup,
};

/// Registers all Kinetic Run components, events, systems and window runner hooks.
pub fn setup(builder: &mut AppBuilder) {
    *builder.hooks_mut() = play::hooks();
    builder
        .register::<CourseConfig>()
        .register::<CourseState>()
        .register::<MovingPlatform>()
        .register::<BoostPad>()
        .register::<LaunchPad>()
        .register::<RunnerWall>()
        .register::<WallRunState>()
        .register::<AirDash>()
        .register::<CourseTarget>()
        .register::<TargetGate>()
        .register::<Checkpoint>()
        .register::<KineticPistol>()
        .register::<PistolState>()
        .register::<Feedback>()
        .register::<Settings>()
        .register_event::<BoostTriggered>()
        .register_event::<LaunchTriggered>()
        .register_event::<DashTriggered>()
        .register_event::<WallJumped>()
        .register_event::<TargetDestroyed>()
        .register_event::<GateUnlocked>()
        .register_event::<RunStarted>()
        .register_event::<CheckpointReached>()
        .register_event::<PlayerRespawned>()
        .register_event::<RunRestarted>()
        .register_event::<RunFinished>()
        .add_system(Phase::PreUpdate, COURSE_INIT, course_init)
        .add_system(Phase::PreUpdate, TRIGGER, trigger)
        .add_system(Phase::Gameplay, MOVING_PLATFORMS, moving_platforms)
        .add_system(Phase::Gameplay, PADS, pads)
        .add_system(Phase::Gameplay, WALL_RUN, wall_run)
        .add_system(Phase::Gameplay, AIR_DASH, air_dash)
        .add_system(Phase::Gameplay, TARGETS_AND_GATES, targets_and_gates)
        .add_system(Phase::Gameplay, COURSE_FLOW, course_flow)
        .add_system(Phase::Gameplay, FEEDBACK, feedback)
        .add_system(Phase::Gameplay, SOUNDS, sounds);
}
