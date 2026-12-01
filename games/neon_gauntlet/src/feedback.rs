//! Short-lived HUD feedback timers: hit markers, crit markers, kill/blast banners, hurt flash
//! and wave transition notices.

use ferro_core::{SimTime, Tick};
use ferro_ecs::{Component, Entity, With, World};
use ferro_input::InputControlled;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::arena::WaveStarted;
use crate::combat::{CRIT_PART, Damage, Kill};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`feedback`] system.
pub const FEEDBACK: &str = "neon_feedback";

/// Hit marker duration in milliseconds.
pub const HIT_MARKER_MS: u32 = 140;

/// Kill banner duration in milliseconds.
pub const KILL_BANNER_MS: u32 = 850;

/// Red hurt flash duration in milliseconds.
pub const HURT_FLASH_MS: u32 = 240;

/// Wave-start banner duration in milliseconds.
pub const WAVE_BANNER_MS: u32 = 1600;

/// Simulated HUD feedback component stored on the player entity.
#[derive(
    Component, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    /// Last tick the hit marker stays visible.
    pub hit_until: Option<Tick>,
    /// Whether the most recent hit was a critical weak-point shot.
    pub hit_crit: bool,
    /// Last tick the kill banner stays visible.
    pub kill_until: Option<Tick>,
    /// Whether the most recent kill was a critical hit.
    pub kill_crit: bool,
    /// Whether the most recent kill came from an explosive barrel.
    pub kill_blast: bool,
    /// Last tick the red hurt vignette stays visible.
    pub hurt_until: Option<Tick>,
    /// Last tick the wave announcement banner stays visible.
    pub wave_until: Option<Tick>,
    /// Wave number announced by the banner.
    pub wave_number: u32,
}

impl Feedback {
    /// Whether a normal hit marker should be drawn at `now`.
    pub fn show_hit(&self, now: Tick) -> bool {
        !self.hit_crit && self.hit_until.is_some_and(|until| now <= until)
    }

    /// Whether a critical (magenta/gold) hit marker should be drawn at `now`.
    pub fn show_crit(&self, now: Tick) -> bool {
        self.hit_crit && self.hit_until.is_some_and(|until| now <= until)
    }

    /// Whether the kill banner is active at `now`.
    pub fn show_kill(&self, now: Tick) -> bool {
        self.kill_until.is_some_and(|until| now <= until)
    }

    /// Whether the critical kill sub-banner is active at `now`.
    pub fn show_kill_crit(&self, now: Tick) -> bool {
        self.kill_crit && self.show_kill(now)
    }

    /// Whether the barrel blast kill sub-banner is active at `now`.
    pub fn show_kill_blast(&self, now: Tick) -> bool {
        self.kill_blast && self.show_kill(now)
    }

    /// Whether the red damage flash is active at `now`.
    pub fn show_hurt(&self, now: Tick) -> bool {
        self.hurt_until.is_some_and(|until| now <= until)
    }

    /// Whether the wave announcement banner is active at `now`.
    pub fn show_wave(&self, now: Tick) -> bool {
        self.wave_until.is_some_and(|until| now <= until)
    }
}

/// `neon_feedback` (`Gameplay`, after `neon_arena_flow`): updates [`Feedback`] on the player
/// from the tick's [`Damage`], [`Kill`] and [`WaveStarted`] events.
pub fn feedback(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let players: Vec<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities();
    if players.is_empty() {
        return;
    }

    let hit_until = after(now, ticks_for_ms(HIT_MARKER_MS, time.rate));
    let kill_until = after(now, ticks_for_ms(KILL_BANNER_MS, time.rate));
    let hurt_until = after(now, ticks_for_ms(HURT_FLASH_MS, time.rate));
    let wave_until = after(now, ticks_for_ms(WAVE_BANNER_MS, time.rate));

    let damages = if world.contains_event::<Damage>() {
        world.events::<Damage>().to_vec()
    } else {
        Vec::new()
    };
    let kills = if world.contains_event::<Kill>() {
        world.events::<Kill>().to_vec()
    } else {
        Vec::new()
    };
    let wave_started = if world.contains_event::<WaveStarted>() {
        world.events::<WaveStarted>().last().map(|ev| ev.wave)
    } else {
        None
    };

    for player in players {
        let mut fb = world.get::<Feedback>(player).map_or_default(|f| *f);
        let mut changed = false;

        for dmg in &damages {
            if dmg.by == player && dmg.target != player {
                fb.hit_until = Some(hit_until);
                fb.hit_crit = dmg.part.as_deref() == Some(CRIT_PART);
                changed = true;
            }
            if dmg.target == player {
                fb.hurt_until = Some(hurt_until);
                changed = true;
            }
        }

        for kill in &kills {
            if kill.by == player && kill.target != player {
                fb.kill_until = Some(kill_until);
                fb.kill_crit = kill.part.as_deref() == Some(CRIT_PART);
                fb.kill_blast = kill.from_blast;
                changed = true;
            }
        }

        if let Some(wave) = wave_started {
            fb.wave_until = Some(wave_until);
            fb.wave_number = wave;
            changed = true;
        }

        if changed || !world.contains::<Feedback>(player) {
            let _ = world.insert(player, fb);
        }
    }
}
