//! Lightweight kinetic energy pistol: instant infinite-ammo fire for shooting targets mid-air
//! without ever interrupting parkour flow with reloads.

use std::num::NonZeroU32;

use ferro_app::gameplay::Hitscan;
use ferro_core::{SimTime, Tick};
use ferro_ecs::{Component, Entity, With, Without, World};
use ferro_input::{InputControlled, InputFrame};
use ferro_scene::Attachment;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ticks::after;

/// Name of the [`trigger`] system.
pub const TRIGGER: &str = "kinetic_trigger";

/// Definition of the runner's kinetic energy pistol (`weapons/kinetic_pistol.ron`).
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KineticPistol {
    /// Minimum ticks between consecutive shots.
    pub fire_interval_ticks: NonZeroU32,
}

/// Simulated cooldown state of a [`KineticPistol`].
#[derive(
    Component, Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct PistolState {
    /// Earliest tick the next shot can fire.
    pub next_fire: Tick,
}

/// Finds the [`KineticPistol`] on `shooter` or its first child with one.
pub fn pistol_of(world: &World, shooter: Entity) -> Option<Entity> {
    if world.contains::<KineticPistol>(shooter) {
        return Some(shooter);
    }
    world
        .query_filtered::<&Attachment, With<KineticPistol>>()
        .iter()
        .find(|(_, attachment)| attachment.parent == shooter)
        .map(|(entity, _)| entity)
}

/// `kinetic_trigger` (`PreUpdate`): enforces fire rate on `Fire` presses before
/// `gameplay_fire_hitscan` runs.
pub fn trigger(world: &mut World) {
    let now = world.resource::<SimTime>().tick;
    let new_pistols: Vec<Entity> = world
        .query_filtered::<&KineticPistol, Without<PistolState>>()
        .entities();
    for entity in new_pistols {
        let _ = world.insert(entity, PistolState { next_fire: now });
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
        let Some(pistol) = pistol_of(world, shooter) else {
            continue;
        };
        let Some(interval) = world
            .get::<KineticPistol>(pistol)
            .map(|p| p.fire_interval_ticks.get())
        else {
            continue;
        };
        let mut next_fire = world
            .get::<PistolState>(pistol)
            .map_or(now, |s| s.next_fire);

        let mut frame = world.resource_mut::<InputFrame>();
        let mut fired = false;
        frame.presses.retain(|press| {
            if press.action != fire_action {
                return true;
            }
            if !fired && now >= next_fire {
                fired = true;
                next_fire = after(now, interval);
                true
            } else {
                false
            }
        });
        drop(frame);

        if fired && let Some(state) = world.get_mut::<PistolState>(pistol) {
            state.next_fire = next_fire;
        }
    }
}
