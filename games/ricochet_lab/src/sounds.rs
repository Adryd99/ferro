//! Sound event dispatch (`PlaySound`) for Ricochet Lab: orb launches, 3D spatial ricochet pings,
//! shockwave blasts, core activations, pressure plate clicks, gravity shifts and solve fanfare.

use ferro_audio::PlaySound;
use ferro_ecs::World;

use crate::launcher::{GravityToggled, ImpulseFired, OrbLaunched};
use crate::objectives::{ChamberReset, ChamberSolved, PlatePressed, TargetActivated};
use crate::physics_lab::OrbBounced;

/// Name of the [`sounds`] system.
pub const SOUNDS: &str = "lab_sounds";

/// Ricochet orb launch pop.
pub const ORB_LAUNCH: &str = "sounds/orb_launch.ron";
/// 3D spatial ricochet bounce ping on the bouncing orb.
pub const ORB_BOUNCE: &str = "sounds/orb_bounce.ron";
/// Extra harmonic sparkle on multi-bounce ricochets (`bounces >= 2`).
pub const BOUNCE_COMBO: &str = "sounds/bounce_combo.ron";
/// Radial kinetic impulse blast.
pub const IMPULSE_BLAST: &str = "sounds/impulse_blast.ron";
/// Energy core target activation chime (3D spatial).
pub const TARGET_ACTIVATE: &str = "sounds/target_activate.ron";
/// Floor pressure plate mechanical latch + chime (3D spatial).
pub const PLATE_PRESS: &str = "sounds/plate_press.ron";
/// Chamber Moon/Low-Gravity field engaged.
pub const GRAVITY_ON: &str = "sounds/gravity_on.ron";
/// Chamber standard gravity restored.
pub const GRAVITY_OFF: &str = "sounds/gravity_off.ron";
/// Chamber physics reset snap.
pub const CHAMBER_RESET: &str = "sounds/chamber_reset.ron";
/// Chamber solved victory chord.
pub const CHAMBER_SOLVED: &str = "sounds/chamber_solved.ron";

/// Every sound definition file used by Ricochet Lab.
pub const ALL: [&str; 10] = [
    ORB_LAUNCH,
    ORB_BOUNCE,
    BOUNCE_COMBO,
    IMPULSE_BLAST,
    TARGET_ACTIVATE,
    PLATE_PRESS,
    GRAVITY_ON,
    GRAVITY_OFF,
    CHAMBER_RESET,
    CHAMBER_SOLVED,
];

/// `lab_sounds` (`Gameplay`, last game system): emits `PlaySound` requests for tick events.
pub fn sounds(world: &mut World) {
    let mut requests = Vec::new();

    if world.contains_event::<OrbLaunched>() {
        for ev in world.events::<OrbLaunched>().iter() {
            requests.push(PlaySound::new(ORB_LAUNCH).with_emitter(ev.by));
        }
    }
    if world.contains_event::<OrbBounced>() {
        for ev in world.events::<OrbBounced>().iter() {
            requests.push(PlaySound::new(ORB_BOUNCE).with_emitter(ev.orb));
            if ev.bounces >= 2 {
                requests.push(PlaySound::new(BOUNCE_COMBO).with_emitter(ev.orb));
            }
        }
    }
    if world.contains_event::<ImpulseFired>() {
        for ev in world.events::<ImpulseFired>().iter() {
            requests.push(PlaySound::new(IMPULSE_BLAST).with_emitter(ev.by));
        }
    }
    if world.contains_event::<TargetActivated>() {
        for ev in world.events::<TargetActivated>().iter() {
            requests.push(PlaySound::new(TARGET_ACTIVATE).with_emitter(ev.target));
        }
    }
    if world.contains_event::<PlatePressed>() {
        for ev in world.events::<PlatePressed>().iter() {
            requests.push(PlaySound::new(PLATE_PRESS).with_emitter(ev.plate));
        }
    }
    if world.contains_event::<GravityToggled>() {
        for ev in world.events::<GravityToggled>().iter() {
            let cue = if ev.low_gravity {
                GRAVITY_ON
            } else {
                GRAVITY_OFF
            };
            requests.push(PlaySound::new(cue).with_emitter(ev.by));
        }
    }
    if world.contains_event::<ChamberReset>() {
        for ev in world.events::<ChamberReset>().iter() {
            requests.push(PlaySound::new(CHAMBER_RESET).with_emitter(ev.by));
        }
    }
    if world.contains_event::<ChamberSolved>() && !world.events::<ChamberSolved>().is_empty() {
        requests.push(PlaySound::new(CHAMBER_SOLVED));
    }

    for req in requests {
        world.send_event(req);
    }
}
