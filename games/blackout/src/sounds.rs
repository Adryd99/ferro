//! 3D spatial and tactical stealth audio event dispatch (`PlaySound`) for Blackout:
//! silenced EMP bolt, 3D drone sonar hum, 3D alert siren, EMP device shutdown, exposed core
//! shatter, terminal hack chime, hydraulic vault door slide, flashlight click and extraction.

use ferro_audio::PlaySound;
use ferro_ecs::World;

use crate::emp::{CoreDestroyed, DeviceDisabled, EmpEmpty, FlashlightToggled};
use crate::mission::{MissionExtracted, MissionReset, TerminalHacked, VaultUnlocked};
use crate::stealth::{AlertTriggered, DronePing};

/// Name of the [`sounds`] system.
pub const SOUNDS: &str = "blackout_sounds";

/// Silenced EMP pistol shot (configured on `ShotEffects` in `prefabs/player.ron`).
pub const EMP_SHOT: &str = "sounds/emp_shot.ron";
/// Empty EMP cell click.
pub const EMP_EMPTY: &str = "sounds/emp_empty.ron";
/// 3D spatial electric power-down when a camera or drone is EMP-disabled.
pub const EMP_DISABLE: &str = "sounds/emp_disable.ron";
/// 3D spatial shatter when an exposed security core is destroyed.
pub const CORE_DESTROY: &str = "sounds/core_destroy.ron";
/// 3D spatial terminal hack confirmation chirp.
pub const TERMINAL_HACK: &str = "sounds/terminal_hack.ron";
/// 3D spatial heavy hydraulic vault door opening.
pub const VAULT_OPEN: &str = "sounds/vault_open.ron";
/// 3D spatial security spotlight alert siren.
pub const ALERT_SIREN: &str = "sounds/alert_siren.ron";
/// 3D spatial patrolling drone sonar ping (lets players track drones through walls!).
pub const DRONE_PING: &str = "sounds/drone_ping.ron";
/// Tactical flashlight mechanical switch click.
pub const FLASHLIGHT_CLICK: &str = "sounds/flashlight_click.ron";
/// Mission reset snap.
pub const MISSION_RESET: &str = "sounds/mission_reset.ron";
/// Stealth extraction success chord.
pub const EXTRACTED: &str = "sounds/extracted.ron";

/// Every sound definition file used by Blackout.
pub const ALL: [&str; 11] = [
    EMP_SHOT,
    EMP_EMPTY,
    EMP_DISABLE,
    CORE_DESTROY,
    TERMINAL_HACK,
    VAULT_OPEN,
    ALERT_SIREN,
    DRONE_PING,
    FLASHLIGHT_CLICK,
    MISSION_RESET,
    EXTRACTED,
];

/// `blackout_sounds` (`Gameplay`, last game system): emits `PlaySound` requests for tick events.
pub fn sounds(world: &mut World) {
    let mut requests = Vec::new();

    if world.contains_event::<EmpEmpty>() {
        for ev in world.events::<EmpEmpty>().iter() {
            requests.push(PlaySound::new(EMP_EMPTY).with_emitter(ev.by));
        }
    }
    if world.contains_event::<DeviceDisabled>() {
        for ev in world.events::<DeviceDisabled>().iter() {
            requests.push(PlaySound::new(EMP_DISABLE).with_emitter(ev.device));
        }
    }
    if world.contains_event::<CoreDestroyed>() {
        for ev in world.events::<CoreDestroyed>().iter() {
            requests.push(PlaySound::new(CORE_DESTROY).with_emitter(ev.core));
        }
    }
    if world.contains_event::<TerminalHacked>() {
        for ev in world.events::<TerminalHacked>().iter() {
            requests.push(PlaySound::new(TERMINAL_HACK).with_emitter(ev.terminal));
        }
    }
    if world.contains_event::<VaultUnlocked>() {
        for ev in world.events::<VaultUnlocked>().iter() {
            requests.push(PlaySound::new(VAULT_OPEN).with_emitter(ev.door));
        }
    }
    if world.contains_event::<AlertTriggered>() {
        for ev in world.events::<AlertTriggered>().iter() {
            requests.push(PlaySound::new(ALERT_SIREN).with_emitter(ev.detector));
        }
    }
    if world.contains_event::<DronePing>() {
        for ev in world.events::<DronePing>().iter() {
            requests.push(PlaySound::new(DRONE_PING).with_emitter(ev.drone));
        }
    }
    if world.contains_event::<FlashlightToggled>() {
        for ev in world.events::<FlashlightToggled>().iter() {
            requests.push(PlaySound::new(FLASHLIGHT_CLICK).with_emitter(ev.by));
        }
    }
    if world.contains_event::<MissionReset>() {
        for ev in world.events::<MissionReset>().iter() {
            requests.push(PlaySound::new(MISSION_RESET).with_emitter(ev.by));
        }
    }
    if world.contains_event::<MissionExtracted>() && !world.events::<MissionExtracted>().is_empty()
    {
        requests.push(PlaySound::new(EXTRACTED));
    }

    for req in requests {
        world.send_event(req);
    }
}
