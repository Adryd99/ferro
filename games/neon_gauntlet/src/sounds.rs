//! Sound event dispatch (`PlaySound`) for Neon Gauntlet: 2D combat feedback and 3D spatial
//! arena audio for drones, turrets, explosive barrels and jump pads.

use ferro_audio::PlaySound;
use ferro_ecs::World;
use ferro_input::InputControlled;

use crate::arena::{ArenaEnded, WaveCleared, WaveStarted};
use crate::combat::{BarrelExploded, CRIT_PART, Damage, EnemyShot, Kill};
use crate::components::Enemy;
use crate::movement::{DashUsed, JumpPadTriggered, PickupCollected};
use crate::weapon::ReloadStarted;

/// Name of the [`sounds`] system.
pub const SOUNDS: &str = "neon_sounds";

/// Player pulse rifle shot (configured in `prefabs/player.ron` `ShotEffects`).
pub const PULSE_SHOT: &str = "sounds/pulse_shot.ron";
/// Hit marker blip on enemy body.
pub const HIT: &str = "sounds/hit.ron";
/// High-pitched critical core hit chime.
pub const CRIT_HIT: &str = "sounds/crit_hit.ron";
/// Synthesized kill confirmation chord.
pub const KILL: &str = "sounds/kill.ron";
/// Pulse rifle energy cell reload.
pub const RELOAD: &str = "sounds/reload.ron";
/// 3D spatial plasma shot from an enemy drone/sentinel/turret.
pub const ENEMY_SHOT: &str = "sounds/enemy_shot.ron";
/// 3D spatial plasma barrel explosion boom.
pub const EXPLOSION: &str = "sounds/explosion.ron";
/// 3D spatial jump pad launch whoosh.
pub const JUMP_PAD: &str = "sounds/jump_pad.ron";
/// Cyber-dash burst whoosh.
pub const DASH: &str = "sounds/dash.ron";
/// Health pickup collection chime.
pub const PICKUP: &str = "sounds/pickup.ron";
/// Player hurt warning pulse.
pub const PLAYER_HURT: &str = "sounds/player_hurt.ron";
/// Wave start synth fanfare.
pub const WAVE_START: &str = "sounds/wave_start.ron";
/// Wave clear chime.
pub const WAVE_CLEAR: &str = "sounds/wave_clear.ron";
/// Victory / defeat end sting.
pub const RUN_END: &str = "sounds/run_end.ron";

/// Every sound definition file used by Neon Gauntlet.
pub const ALL: [&str; 14] = [
    PULSE_SHOT,
    HIT,
    CRIT_HIT,
    KILL,
    RELOAD,
    ENEMY_SHOT,
    EXPLOSION,
    JUMP_PAD,
    DASH,
    PICKUP,
    PLAYER_HURT,
    WAVE_START,
    WAVE_CLEAR,
    RUN_END,
];

/// `neon_sounds` (`Gameplay`, last game system): converts tick events into deterministic
/// `PlaySound` requests so both Kira 3D audio and headless event logs capture every cue.
pub fn sounds(world: &mut World) {
    let mut requests = Vec::new();

    if world.contains_event::<Damage>() {
        for dmg in world.events::<Damage>().iter() {
            if world.contains::<InputControlled>(dmg.by)
                && !world.contains::<InputControlled>(dmg.target)
                && !dmg.from_blast
            {
                let cue = if dmg.part.as_deref() == Some(CRIT_PART) {
                    CRIT_HIT
                } else {
                    HIT
                };
                requests.push(PlaySound::new(cue).with_emitter(dmg.by));
            } else if world.contains::<InputControlled>(dmg.target) {
                requests.push(PlaySound::new(PLAYER_HURT).with_emitter(dmg.target));
            }
        }
    }

    if world.contains_event::<Kill>() {
        for kill in world.events::<Kill>().iter() {
            if world.contains::<InputControlled>(kill.by) && world.contains::<Enemy>(kill.target) {
                requests.push(PlaySound::new(KILL).with_emitter(kill.by));
            }
        }
    }

    if world.contains_event::<BarrelExploded>() {
        for blast in world.events::<BarrelExploded>().iter() {
            requests.push(PlaySound::new(EXPLOSION).with_emitter(blast.barrel));
        }
    }

    if world.contains_event::<EnemyShot>() {
        for shot in world.events::<EnemyShot>().iter() {
            requests.push(PlaySound::new(ENEMY_SHOT).with_emitter(shot.by));
        }
    }

    if world.contains_event::<ReloadStarted>() {
        for reload in world.events::<ReloadStarted>().iter() {
            requests.push(PlaySound::new(RELOAD).with_emitter(reload.by));
        }
    }

    if world.contains_event::<JumpPadTriggered>() {
        for pad in world.events::<JumpPadTriggered>().iter() {
            requests.push(PlaySound::new(JUMP_PAD).with_emitter(pad.pad));
        }
    }

    if world.contains_event::<DashUsed>() {
        for dash in world.events::<DashUsed>().iter() {
            requests.push(PlaySound::new(DASH).with_emitter(dash.by));
        }
    }

    if world.contains_event::<PickupCollected>() {
        for pickup in world.events::<PickupCollected>().iter() {
            requests.push(PlaySound::new(PICKUP).with_emitter(pickup.by));
        }
    }

    if world.contains_event::<WaveStarted>() && !world.events::<WaveStarted>().is_empty() {
        requests.push(PlaySound::new(WAVE_START));
    }

    if world.contains_event::<WaveCleared>() && !world.events::<WaveCleared>().is_empty() {
        requests.push(PlaySound::new(WAVE_CLEAR));
    }

    if world.contains_event::<ArenaEnded>() && !world.events::<ArenaEnded>().is_empty() {
        requests.push(PlaySound::new(RUN_END));
    }

    for request in requests {
        world.send_event(request);
    }
}
