//! Ricochet Lab: a first-person Rapier 3D physics puzzle, bouncing ricochet orb and demolition
//! sandbox demo built on Ferro.
//!
//! Showcases Ferro's 128 Hz deterministic Rapier 3D rigid-body physics (high-restitution CCD
//! bouncing spheres, multi-story dynamic crate towers, domino chain reactions, radial shockwave
//! force impulses, chamber-wide Moon/Low-Gravity toggle, localized buoyancy zones, floor pressure
//! plates and instant physics reset), clean-room laboratory lighting with baked SH L2 probes,
//! GPU particle sparks & shockwaves, 3D spatial audio, and RON UI/HUD.
//!
//! ## System schedule (after engine systems of each phase)
//!
//! | Phase | Systems |
//! |-------|---------|
//! | `PreUpdate` | [`LAB_INIT`] |
//! | `Gameplay` | [`LAUNCHER`], [`ORB_AND_ZONES`], [`LAB_FLOW`], [`FEEDBACK`], [`SOUNDS`] |

pub mod components;
pub mod feedback;
pub mod hud;
pub mod launcher;
pub mod objectives;
pub mod physics_lab;
pub mod play;
pub mod settings;
pub mod sounds;
pub mod summary;
pub mod ticks;

use ferro_app::{AppBuilder, Game, Phase};

pub use components::{
    ChamberConfig, ChamberPhase, ChamberState, LabGrade, LabProp, LabTarget, LowGravityZone,
    OrbLauncher, PressurePlate, RicochetOrb,
};
pub use feedback::{FEEDBACK, Feedback, feedback};
pub use launcher::{
    FIRE_ACTION, GRAVITY_ACTION, GravityToggled, IMPULSE_ACTION, ImpulseFired, LAUNCHER,
    OrbLaunched, launcher, view_forward,
};
pub use objectives::{
    ChamberReset, ChamberSolved, LAB_FLOW, LAB_INIT, PlatePressed, RESTART_ACTION, TargetActivated,
    lab_flow, lab_init, reset_chamber,
};
pub use physics_lab::{ORB_AND_ZONES, OrbBounced, STOWED_Y, orb_and_zones, stow_orb};
pub use settings::Settings;
pub use sounds::{SOUNDS, sounds};
pub use summary::LabSummary;

/// The Ricochet Lab game linked into the `ferro` CLI.
pub const GAME: Game = Game {
    name: "ricochet_lab",
    description: "Ricochet Lab: first-person Rapier 3D physics puzzle, ricochet orbs and demolition sandbox",
    content_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/content"),
    setup,
};

/// Registers all Ricochet Lab components, events, systems and window runner hooks.
pub fn setup(builder: &mut AppBuilder) {
    *builder.hooks_mut() = play::hooks();
    builder
        .register::<ChamberConfig>()
        .register::<ChamberState>()
        .register::<OrbLauncher>()
        .register::<RicochetOrb>()
        .register::<LabProp>()
        .register::<LabTarget>()
        .register::<PressurePlate>()
        .register::<LowGravityZone>()
        .register::<Feedback>()
        .register::<Settings>()
        .register_event::<OrbLaunched>()
        .register_event::<ImpulseFired>()
        .register_event::<GravityToggled>()
        .register_event::<OrbBounced>()
        .register_event::<TargetActivated>()
        .register_event::<PlatePressed>()
        .register_event::<ChamberReset>()
        .register_event::<ChamberSolved>()
        .add_system(Phase::PreUpdate, LAB_INIT, lab_init)
        .add_system(Phase::Gameplay, LAUNCHER, launcher)
        .add_system(Phase::Gameplay, ORB_AND_ZONES, orb_and_zones)
        .add_system(Phase::Gameplay, LAB_FLOW, lab_flow)
        .add_system(Phase::Gameplay, FEEDBACK, feedback)
        .add_system(Phase::Gameplay, SOUNDS, sounds);
}
