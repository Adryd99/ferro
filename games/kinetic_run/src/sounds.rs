//! Sound event dispatch (`PlaySound`) for Kinetic Run: crisp parkour movement,
//! target shatter chimes, laser gate unlocks, speed boosts and finish fanfare.

use ferro_audio::PlaySound;
use ferro_ecs::World;

use crate::course::{CheckpointReached, PlayerRespawned, RunFinished, RunRestarted, RunStarted};
use crate::parkour::{BoostTriggered, DashTriggered, LaunchTriggered, WallJumped};
use crate::targets::{GateUnlocked, TargetDestroyed};

/// Name of the [`sounds`] system.
pub const SOUNDS: &str = "kinetic_sounds";

/// Energy pistol shot (configured on `ShotEffects` in `prefabs/player.ron`).
pub const PISTOL_SHOT: &str = "sounds/pistol_shot.ron";
/// Cobalt target shattered + time bonus chime.
pub const TARGET_SHATTER: &str = "sounds/target_shatter.ron";
/// Laser gate unlocked chime (3D spatial at gate).
pub const GATE_UNLOCK: &str = "sounds/gate_unlock.ron";
/// Horizontal speed-boost strip surge (3D spatial at pad).
pub const SPEED_BOOST: &str = "sounds/speed_boost.ron";
/// Vertical jump-pad launch whoosh (3D spatial at pad).
pub const LAUNCH_PAD: &str = "sounds/launch_pad.ron";
/// Air-dash burst whoosh.
pub const AIR_DASH: &str = "sounds/air_dash.ron";
/// Wall-jump kick.
pub const WALL_JUMP: &str = "sounds/wall_jump.ron";
/// Start line timer beep.
pub const RUN_START: &str = "sounds/run_start.ron";
/// Checkpoint split ping.
pub const CHECKPOINT: &str = "sounds/checkpoint.ron";
/// Out-of-bounds respawn warp.
pub const RESPAWN: &str = "sounds/respawn.ron";
/// Quick restart snap.
pub const RESTART: &str = "sounds/restart.ron";
/// Finish arch victory fanfare.
pub const FINISH: &str = "sounds/finish.ron";

/// Every sound definition file used by Kinetic Run.
pub const ALL: [&str; 12] = [
    PISTOL_SHOT,
    TARGET_SHATTER,
    GATE_UNLOCK,
    SPEED_BOOST,
    LAUNCH_PAD,
    AIR_DASH,
    WALL_JUMP,
    RUN_START,
    CHECKPOINT,
    RESPAWN,
    RESTART,
    FINISH,
];

/// `kinetic_sounds` (`Gameplay`, last game system): emits `PlaySound` requests for tick events.
pub fn sounds(world: &mut World) {
    let mut requests = Vec::new();

    if world.contains_event::<TargetDestroyed>() {
        for ev in world.events::<TargetDestroyed>().iter() {
            requests.push(PlaySound::new(TARGET_SHATTER).with_emitter(ev.by));
        }
    }
    if world.contains_event::<GateUnlocked>() {
        for ev in world.events::<GateUnlocked>().iter() {
            requests.push(PlaySound::new(GATE_UNLOCK).with_emitter(ev.gate));
        }
    }
    if world.contains_event::<BoostTriggered>() {
        for ev in world.events::<BoostTriggered>().iter() {
            requests.push(PlaySound::new(SPEED_BOOST).with_emitter(ev.pad));
        }
    }
    if world.contains_event::<LaunchTriggered>() {
        for ev in world.events::<LaunchTriggered>().iter() {
            requests.push(PlaySound::new(LAUNCH_PAD).with_emitter(ev.pad));
        }
    }
    if world.contains_event::<DashTriggered>() {
        for ev in world.events::<DashTriggered>().iter() {
            requests.push(PlaySound::new(AIR_DASH).with_emitter(ev.by));
        }
    }
    if world.contains_event::<WallJumped>() {
        for ev in world.events::<WallJumped>().iter() {
            requests.push(PlaySound::new(WALL_JUMP).with_emitter(ev.by));
        }
    }
    if world.contains_event::<RunStarted>() && !world.events::<RunStarted>().is_empty() {
        requests.push(PlaySound::new(RUN_START));
    }
    if world.contains_event::<CheckpointReached>() {
        for ev in world.events::<CheckpointReached>().iter() {
            requests.push(PlaySound::new(CHECKPOINT).with_emitter(ev.by));
        }
    }
    if world.contains_event::<PlayerRespawned>() {
        for ev in world.events::<PlayerRespawned>().iter() {
            requests.push(PlaySound::new(RESPAWN).with_emitter(ev.by));
        }
    }
    if world.contains_event::<RunRestarted>() {
        for ev in world.events::<RunRestarted>().iter() {
            requests.push(PlaySound::new(RESTART).with_emitter(ev.by));
        }
    }
    if world.contains_event::<RunFinished>() && !world.events::<RunFinished>().is_empty() {
        requests.push(PlaySound::new(FINISH));
    }

    for req in requests {
        world.send_event(req);
    }
}
