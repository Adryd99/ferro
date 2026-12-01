//! Blackout: a first-person stealth and dynamic `SpotLight` infiltration demo built on Ferro.
//!
//! Showcases Ferro's moving Forward+ `SpotLight` cones (sweeping ceiling security cameras,
//! corridor-patrolling drones and a toggleable tactical flashlight), dark noir PBR lighting with
//! baked SH L2 probes and bloom, deterministic Rapier 3D raycast line-of-sight stealth detection,
//! a silenced EMP sidearm (`Hitscan` + `Hitboxes` + `ShotEffects`), 3D spatialized drone sonar
//! pings and sirens, hackable security terminals, kinematic vault doors, and RON UI/HUD.
//!
//! ## System schedule (after engine systems of each phase)
//!
//! | Phase | Systems |
//! |-------|---------|
//! | `PreUpdate` | [`MISSION_INIT`], [`EMP_TRIGGER`] |
//! | `Gameplay` | [`EMP_AND_FLASHLIGHT`], [`STEALTH_PATROL`], [`MISSION_FLOW`], [`FEEDBACK`], [`SOUNDS`] |

pub mod components;
pub mod emp;
pub mod feedback;
pub mod hud;
pub mod mission;
pub mod play;
pub mod settings;
pub mod sounds;
pub mod stealth;
pub mod summary;
pub mod ticks;

use ferro_app::{AppBuilder, Game, Phase};

pub use components::{
    EmpPistol, ExtractionZone, Flashlight, HackTerminal, MissionConfig, MissionPhase, MissionState,
    PatrolDrone, SecurityCamera, SecurityCore, StealthRating, VaultDoor,
};
pub use emp::{
    CoreDestroyed, DeviceDisabled, EMP_AND_FLASHLIGHT, EMP_DISABLE_MS, EMP_TRIGGER, EmpEmpty,
    FLASHLIGHT_ACTION, FlashlightToggled, STOWED_Y, emp_and_flashlight, emp_trigger,
};
pub use feedback::{FEEDBACK, Feedback, feedback};
pub use mission::{
    INTERACT_ACTION, MISSION_FLOW, MISSION_INIT, MissionExtracted, MissionReset, RESTART_ACTION,
    TerminalHacked, VaultUnlocked, mission_flow, mission_init, reset_mission,
};
pub use settings::Settings;
pub use sounds::{SOUNDS, sounds};
pub use stealth::{AlertTriggered, DronePing, STEALTH_PATROL, stealth_patrol};
pub use summary::MissionSummary;

/// The Blackout game linked into the `ferro` CLI.
pub const GAME: Game = Game {
    name: "blackout",
    description: "Blackout: first-person stealth infiltration with moving SpotLights, EMP pistol & LoS",
    content_dir: concat!(env!("CARGO_MANIFEST_DIR"), "/content"),
    setup,
};

/// Registers all Blackout components, events, systems and window runner hooks.
pub fn setup(builder: &mut AppBuilder) {
    *builder.hooks_mut() = play::hooks();
    builder
        .register::<MissionConfig>()
        .register::<MissionState>()
        .register::<EmpPistol>()
        .register::<Flashlight>()
        .register::<SecurityCamera>()
        .register::<PatrolDrone>()
        .register::<SecurityCore>()
        .register::<HackTerminal>()
        .register::<VaultDoor>()
        .register::<ExtractionZone>()
        .register::<Feedback>()
        .register::<Settings>()
        .register_event::<DeviceDisabled>()
        .register_event::<CoreDestroyed>()
        .register_event::<FlashlightToggled>()
        .register_event::<EmpEmpty>()
        .register_event::<AlertTriggered>()
        .register_event::<DronePing>()
        .register_event::<TerminalHacked>()
        .register_event::<VaultUnlocked>()
        .register_event::<MissionExtracted>()
        .register_event::<MissionReset>()
        .add_system(Phase::PreUpdate, MISSION_INIT, mission_init)
        .add_system(Phase::PreUpdate, EMP_TRIGGER, emp_trigger)
        .add_system(Phase::Gameplay, EMP_AND_FLASHLIGHT, emp_and_flashlight)
        .add_system(Phase::Gameplay, STEALTH_PATROL, stealth_patrol)
        .add_system(Phase::Gameplay, MISSION_FLOW, mission_flow)
        .add_system(Phase::Gameplay, FEEDBACK, feedback)
        .add_system(Phase::Gameplay, SOUNDS, sounds);
}
