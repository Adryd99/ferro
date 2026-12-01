//! Short-lived HUD feedback banners for Ricochet Lab: ricochet bounce callouts, energy core
//! activation, pressure plate latches, shockwave hits and gravity toggle alerts.

use ferro_core::{SimTime, Tick};
use ferro_ecs::{Component, Entity, With, World};
use ferro_input::InputControlled;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::launcher::{GravityToggled, ImpulseFired};
use crate::objectives::{PlatePressed, TargetActivated};
use crate::physics_lab::OrbBounced;
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`feedback`] system.
pub const FEEDBACK: &str = "lab_feedback";

const BANNER_MS: u32 = 1_300;
const BOUNCE_MS: u32 = 950;

/// Simulated HUD feedback timers stored on the player entity.
#[derive(
    Component, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    /// Last tick the ricochet bounce banner stays visible.
    pub bounce_until: Option<Tick>,
    /// Most recent orb bounce count displayed (`RICOCHET ×N!`).
    pub last_bounces: u32,
    /// Last tick the energy core activated banner stays visible.
    pub target_until: Option<Tick>,
    /// Last tick the pressure plate latched banner stays visible.
    pub plate_until: Option<Tick>,
    /// Last tick the shockwave impulse hit banner stays visible.
    pub impulse_until: Option<Tick>,
    /// Bodies pushed by the most recent shockwave.
    pub last_pushed: u32,
    /// Last tick the gravity toggle banner stays visible.
    pub gravity_until: Option<Tick>,
}

impl Feedback {
    /// Whether the ricochet bounce callout is visible at `now`.
    pub fn show_bounce(&self, now: Tick) -> bool {
        self.bounce_until.is_some_and(|u| now <= u)
    }

    /// Whether the core activated callout is visible at `now`.
    pub fn show_target(&self, now: Tick) -> bool {
        self.target_until.is_some_and(|u| now <= u)
    }

    /// Whether the pressure plate callout is visible at `now`.
    pub fn show_plate(&self, now: Tick) -> bool {
        self.plate_until.is_some_and(|u| now <= u)
    }

    /// Whether the shockwave impulse callout is visible at `now`.
    pub fn show_impulse(&self, now: Tick) -> bool {
        self.impulse_until.is_some_and(|u| now <= u)
    }

    /// Whether the gravity toggle callout is visible at `now`.
    pub fn show_gravity(&self, now: Tick) -> bool {
        self.gravity_until.is_some_and(|u| now <= u)
    }
}

/// `lab_feedback` (`Gameplay`, after `lab_flow`): updates HUD feedback timers from tick events.
pub fn feedback(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let players: Vec<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities();
    if players.is_empty() {
        return;
    }

    let banner_until = after(now, ticks_for_ms(BANNER_MS, time.rate));
    let bounce_until = after(now, ticks_for_ms(BOUNCE_MS, time.rate));

    let last_bounce = if world.contains_event::<OrbBounced>() {
        world.events::<OrbBounced>().iter().map(|e| e.bounces).max()
    } else {
        None
    };
    let target_hit =
        world.contains_event::<TargetActivated>() && !world.events::<TargetActivated>().is_empty();
    let plate_hit =
        world.contains_event::<PlatePressed>() && !world.events::<PlatePressed>().is_empty();
    let impulse_pushed = if world.contains_event::<ImpulseFired>() {
        world
            .events::<ImpulseFired>()
            .last()
            .filter(|e| e.bodies_pushed > 0)
            .map(|e| e.bodies_pushed)
    } else {
        None
    };
    let gravity_changed =
        world.contains_event::<GravityToggled>() && !world.events::<GravityToggled>().is_empty();

    for player in players {
        let mut fb = world.get::<Feedback>(player).map_or_default(|f| *f);
        let mut changed = false;

        if let Some(bounces) = last_bounce {
            fb.bounce_until = Some(bounce_until);
            fb.last_bounces = bounces;
            changed = true;
        }
        if target_hit {
            fb.target_until = Some(banner_until);
            changed = true;
        }
        if plate_hit {
            fb.plate_until = Some(banner_until);
            changed = true;
        }
        if let Some(pushed) = impulse_pushed {
            fb.impulse_until = Some(banner_until);
            fb.last_pushed = pushed;
            changed = true;
        }
        if gravity_changed {
            fb.gravity_until = Some(banner_until);
            changed = true;
        }
        if changed || !world.contains::<Feedback>(player) {
            let _ = world.insert(player, fb);
        }
    }
}
