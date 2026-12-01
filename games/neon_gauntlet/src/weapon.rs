//! The player's neon pulse weapon: rate of fire, automatic hold-to-fire, magazine and reload.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ferro_app::gameplay::Hitscan;
use ferro_core::{SimTime, Tick};
use ferro_ecs::{Component, Entity, Event, With, Without, World};
use ferro_input::{InputControlled, InputFrame, Press};
use ferro_scene::Attachment;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::Health;
use crate::ticks::after;

/// Name of the [`trigger`] system.
pub const TRIGGER: &str = "neon_trigger";

/// Default reload action name (`R` in `input/bindings.ron`).
pub const RELOAD: &str = "Reload";

/// Definition of the player's pulse rifle (`weapons/pulse_rifle.ron`).
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PulseWeapon {
    /// Base body damage per hit.
    pub damage: u32,
    /// Per-hitbox damage multipliers (e.g. `{"core": 3.0}`).
    #[serde(default)]
    pub multipliers: BTreeMap<String, f32>,
    /// Minimum ticks between consecutive shots.
    pub fire_interval_ticks: NonZeroU32,
    /// Magazine capacity.
    pub magazine: NonZeroU32,
    /// Reload duration in ticks.
    pub reload_ticks: u32,
    /// Reload button action name.
    #[serde(default = "default_reload")]
    pub reload_action: String,
    /// When true, holding `Fire` fires continuously at `fire_interval_ticks`.
    #[serde(default = "default_full_auto")]
    pub full_auto: bool,
}

fn default_reload() -> String {
    RELOAD.to_owned()
}

const fn default_full_auto() -> bool {
    true
}

impl PulseWeapon {
    /// Computes damage against `part` using the weapon's override or `hitbox_multiplier`.
    pub fn damage_on(&self, part: &str, hitbox_multiplier: f32) -> u32 {
        let mult = self
            .multipliers
            .get(part)
            .copied()
            .unwrap_or(hitbox_multiplier);
        let dmg = self.damage as f32 * mult;
        if dmg.is_nan() || dmg <= 0.0 {
            0
        } else {
            dmg.round() as u32
        }
    }
}

/// Simulated runtime state of a [`PulseWeapon`].
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WeaponState {
    /// Rounds currently loaded.
    pub ammo: u32,
    /// Earliest tick the next shot can fire.
    #[serde(default)]
    pub next_fire: Tick,
    /// Tick when an active reload finishes, or `None` when not reloading.
    #[serde(default)]
    pub reload_until: Option<Tick>,
}

impl WeaponState {
    /// A full magazine ready to fire at `now`.
    pub fn full(weapon: &PulseWeapon, now: Tick) -> Self {
        Self {
            ammo: weapon.magazine.get(),
            next_fire: now,
            reload_until: None,
        }
    }

    /// Completes a reload whose deadline has arrived.
    fn finish_reload(&mut self, weapon: &PulseWeapon, now: Tick) {
        if self.reload_until.is_some_and(|until| until <= now) {
            self.reload_until = None;
            self.ammo = weapon.magazine.get();
        }
    }

    /// Whether the shooter can trigger a manual reload right now.
    fn can_reload(&self, weapon: &PulseWeapon) -> bool {
        self.reload_until.is_none() && self.ammo < weapon.magazine.get()
    }
}

/// Emitted when the player starts reloading.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReloadStarted {
    /// The shooter entity.
    #[event(by)]
    pub by: Entity,
    /// The weapon entity.
    #[event(entity)]
    pub weapon: Entity,
    /// Tick the reload started.
    pub tick: Tick,
    /// Tick the magazine becomes full.
    pub until: Tick,
}

/// Finds the [`PulseWeapon`] on `shooter` or its first child with one.
pub fn weapon_of(world: &World, shooter: Entity) -> Option<Entity> {
    if world.contains::<PulseWeapon>(shooter) {
        return Some(shooter);
    }
    world
        .query_filtered::<&Attachment, With<PulseWeapon>>()
        .iter()
        .find(|(_, attachment)| attachment.parent == shooter)
        .map(|(entity, _)| entity)
}

/// Refills the weapon of `shooter` to a full magazine at `now`.
pub fn refill(world: &mut World, shooter: Entity, now: Tick) {
    let Some(weapon) = weapon_of(world, shooter) else {
        return;
    };
    let Some(def) = world.get::<PulseWeapon>(weapon).map(|w| w.clone()) else {
        return;
    };
    let _ = world.insert(weapon, WeaponState::full(&def, now));
}

/// `neon_trigger` (`PreUpdate`): initializes `WeaponState`, finishes reloads, gates clicks
/// against rate of fire and ammo, and injects synthetic presses for full-auto hold-to-fire
/// before the engine's `gameplay_fire_hitscan` runs.
pub fn trigger(world: &mut World) {
    let now = world.resource::<SimTime>().tick;
    let new_weapons: Vec<(Entity, WeaponState)> = world
        .query_filtered::<&PulseWeapon, Without<WeaponState>>()
        .iter()
        .map(|(entity, def)| (entity, WeaponState::full(def, now)))
        .collect();
    for (entity, state) in new_weapons {
        let _ = world.insert(entity, state);
    }
    for (_, (def, state)) in &mut world.query::<(&PulseWeapon, &mut WeaponState)>() {
        state.finish_reload(def, now);
    }
    let current = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now);
    if !current {
        return;
    }
    let shooters: Vec<(Entity, String)> = world
        .query_filtered::<&Hitscan, With<InputControlled>>()
        .iter()
        .map(|(entity, hitscan)| (entity, hitscan.fire_action.clone()))
        .collect();
    for (shooter, fire_action) in shooters {
        if let Some(weapon) = weapon_of(world, shooter) {
            process_shooter(world, shooter, weapon, &fire_action, now);
        }
    }
}

fn process_shooter(
    world: &mut World,
    shooter: Entity,
    weapon: Entity,
    fire_action: &str,
    now: Tick,
) {
    let Some(def) = world.get::<PulseWeapon>(weapon).map(|w| w.clone()) else {
        return;
    };
    let Some(mut state) = world.get::<WeaponState>(weapon).map(|s| s.clone()) else {
        return;
    };
    let alive = world
        .get::<Health>(shooter)
        .is_none_or(|health| health.is_alive());

    let (presses, held_fire) = {
        let frame = world.resource::<InputFrame>();
        let actions: Vec<String> = frame.presses.iter().map(|p| p.action.clone()).collect();
        (actions, frame.is_held(fire_action))
    };

    let mut keep_flags = vec![true; presses.len()];
    let mut fired_this_tick = false;
    let mut started_reload: Option<Tick> = None;

    for (idx, action) in presses.iter().enumerate() {
        if action == &def.reload_action {
            if alive && state.can_reload(&def) {
                let until = after(now, def.reload_ticks);
                state.reload_until = Some(until);
                started_reload = Some(until);
            }
        } else if action == fire_action {
            if alive
                && state.reload_until.is_none()
                && state.ammo > 0
                && now >= state.next_fire
                && !fired_this_tick
            {
                state.ammo -= 1;
                state.next_fire = after(now, def.fire_interval_ticks.get());
                fired_this_tick = true;
                if state.ammo == 0 && state.can_reload(&def) {
                    let until = after(now, def.reload_ticks);
                    state.reload_until = Some(until);
                    started_reload = Some(until);
                }
            } else {
                keep_flags[idx] = false;
            }
        }
    }

    // Remove disallowed fire presses so `gameplay_fire_hitscan` only fires valid shots.
    {
        let mut frame = world.resource_mut::<InputFrame>();
        let mut idx = 0;
        frame.presses.retain(|_| {
            let keep = keep_flags.get(idx).copied().unwrap_or(true);
            idx += 1;
            keep
        });
        // Full-auto: if Fire is held and ready, inject one press this tick.
        if def.full_auto
            && held_fire
            && alive
            && !fired_this_tick
            && state.reload_until.is_none()
            && state.ammo > 0
            && now >= state.next_fire
        {
            state.ammo -= 1;
            state.next_fire = after(now, def.fire_interval_ticks.get());
            frame.presses.push(Press::new(fire_action));
            if state.ammo == 0 && state.can_reload(&def) {
                let until = after(now, def.reload_ticks);
                state.reload_until = Some(until);
                started_reload = Some(until);
            }
        }
    }

    if let Some(until) = started_reload {
        world.send_event(ReloadStarted {
            by: shooter,
            weapon,
            tick: now,
            until,
        });
    }
    if let Some(stored) = world.get_mut::<WeaponState>(weapon) {
        *stored = state;
    }
}
