//! Short-lived HUD feedback banners for Kinetic Run: target time bonus (`-1.5 s`),
//! dash refresh notice, gate unlock, checkpoint split and active wall-run badge.

use ferro_core::{SimTime, Tick};
use ferro_ecs::{Component, Entity, With, World};
use ferro_input::InputControlled;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::course::CheckpointReached;
use crate::targets::{GateUnlocked, TargetDestroyed};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`feedback`] system.
pub const FEEDBACK: &str = "kinetic_feedback";

const BONUS_BANNER_MS: u32 = 950;
const GATE_BANNER_MS: u32 = 1400;
const SPLIT_BANNER_MS: u32 = 1500;

/// Simulated HUD feedback state stored on the player entity.
#[derive(
    Component, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    /// Last tick the target bonus banner stays visible.
    pub bonus_until: Option<Tick>,
    /// Most recent bonus shaved off in milliseconds.
    pub last_bonus_ms: u32,
    /// Last tick the gate unlocked banner stays visible.
    pub gate_until: Option<Tick>,
    /// Last tick the checkpoint split banner stays visible.
    pub split_until: Option<Tick>,
    /// Most recent checkpoint split time in milliseconds.
    pub last_split_ms: u32,
}

impl Feedback {
    /// Whether the `-1.5 s` target bonus banner is active at `now`.
    pub fn show_bonus(&self, now: Tick) -> bool {
        self.bonus_until.is_some_and(|u| now <= u)
    }

    /// Whether the gate unlocked banner is active at `now`.
    pub fn show_gate(&self, now: Tick) -> bool {
        self.gate_until.is_some_and(|u| now <= u)
    }

    /// Whether the checkpoint split banner is active at `now`.
    pub fn show_split(&self, now: Tick) -> bool {
        self.split_until.is_some_and(|u| now <= u)
    }
}

/// `kinetic_feedback` (`Gameplay`, after `kinetic_course_flow`): updates HUD feedback timers.
pub fn feedback(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let players: Vec<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities();
    if players.is_empty() {
        return;
    }

    let bonus_until = after(now, ticks_for_ms(BONUS_BANNER_MS, time.rate));
    let gate_until = after(now, ticks_for_ms(GATE_BANNER_MS, time.rate));
    let split_until = after(now, ticks_for_ms(SPLIT_BANNER_MS, time.rate));

    let destroyed = if world.contains_event::<TargetDestroyed>() {
        world.events::<TargetDestroyed>().last().cloned()
    } else {
        None
    };
    let gate_opened =
        world.contains_event::<GateUnlocked>() && !world.events::<GateUnlocked>().is_empty();
    let split = if world.contains_event::<CheckpointReached>() {
        world.events::<CheckpointReached>().last().cloned()
    } else {
        None
    };

    for player in players {
        let mut fb = world.get::<Feedback>(player).map_or_default(|f| *f);
        let mut changed = false;

        if let Some(ref hit) = destroyed {
            fb.bonus_until = Some(bonus_until);
            fb.last_bonus_ms = hit.bonus_ms;
            changed = true;
        }
        if gate_opened {
            fb.gate_until = Some(gate_until);
            changed = true;
        }
        if let Some(ref cp) = split {
            fb.split_until = Some(split_until);
            fb.last_split_ms = cp.split_ms;
            changed = true;
        }
        if changed || !world.contains::<Feedback>(player) {
            let _ = world.insert(player, fb);
        }
    }
}
