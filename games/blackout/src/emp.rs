//! Silenced EMP sidearm (`EmpPistol`), tactical flashlight (`F`), EMP device disable
//! (`SecurityCamera` / `PatrolDrone`) and exposed [`SecurityCore`] destruction.

use ferro_app::gameplay::{Hitscan, PoseHistory, Shot};
use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::{InputControlled, InputFrame};
use ferro_physics::Hitboxes;
use ferro_scene::{Attachment, Highlight, ParticleEmitter, PointLight, SpotLight};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{
    EmpPistol, Flashlight, MissionPhase, MissionState, PatrolDrone, SecurityCamera, SecurityCore,
};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`emp_trigger`] system (`PreUpdate`).
pub const EMP_TRIGGER: &str = "blackout_emp_trigger";
/// Name of the [`emp_and_flashlight`] system (`Gameplay`).
pub const EMP_AND_FLASHLIGHT: &str = "blackout_emp_and_flashlight";

/// Action toggling the player's tactical flashlight (`F`).
pub const FLASHLIGHT_ACTION: &str = "ToggleFlashlight";

/// Duration in milliseconds a camera or patrol drone stays EMP-disabled when hit.
pub const EMP_DISABLE_MS: u32 = 8_000;

/// Y coordinate where destroyed security core meshes are stowed.
pub const STOWED_Y: f32 = -80.0;

const COLOR_CORE_CLEARED: [f32; 3] = [0.08, 1.0, 0.48];

/// Emitted when an EMP shot disables a [`SecurityCamera`] or [`PatrolDrone`].
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceDisabled {
    /// Player who fired.
    #[event(by)]
    pub by: Entity,
    /// Security device disabled.
    #[event(entity)]
    pub device: Entity,
    /// Tick disabled.
    pub tick: Tick,
}

/// Emitted when an EMP shot permanently shatters an exposed [`SecurityCore`].
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoreDestroyed {
    /// Player who fired.
    #[event(by)]
    pub by: Entity,
    /// Security core shattered.
    #[event(entity)]
    pub core: Entity,
    /// Tick destroyed.
    pub tick: Tick,
}

/// Emitted when the player toggles their tactical flashlight (`F`).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlashlightToggled {
    /// Player who toggled.
    #[event(by)]
    pub by: Entity,
    /// New flashlight state.
    pub on: bool,
    /// Tick toggled.
    pub tick: Tick,
}

/// Emitted when the player pulls the trigger with zero EMP charges remaining.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmpEmpty {
    /// Player entity.
    #[event(by)]
    pub by: Entity,
    /// Tick attempted.
    pub tick: Tick,
}

/// `blackout_emp_trigger` (`PreUpdate`): gates `Fire` presses against `EmpPistol` cooldown and
/// charges before `gameplay_fire_hitscan` fires.
pub fn emp_trigger(world: &mut World) {
    let now = world.resource::<SimTime>().tick;
    let current = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now);
    if !current {
        return;
    }

    let extracted = world
        .query::<&MissionState>()
        .iter()
        .any(|(_, s)| s.phase == MissionPhase::Extracted);

    let shooters: Vec<(Entity, String)> = world
        .query_filtered::<&Hitscan, With<InputControlled>>()
        .iter()
        .map(|(entity, hitscan)| (entity, hitscan.fire_action.clone()))
        .collect();

    for (shooter, fire_action) in shooters {
        let Some(mut pistol) = world.get::<EmpPistol>(shooter).map(|p| p.clone()) else {
            continue;
        };
        let mut fired = false;
        let mut empty_click = false;

        let mut frame = world.resource_mut::<InputFrame>();
        frame.presses.retain(|press| {
            if press.action != fire_action {
                return true;
            }
            if extracted {
                return false;
            }
            if !fired && now >= pistol.next_fire {
                if pistol.charges > 0 {
                    fired = true;
                    pistol.charges -= 1;
                    pistol.next_fire = after(now, pistol.fire_interval_ticks.get());
                    true
                } else {
                    empty_click = true;
                    false
                }
            } else {
                false
            }
        });
        drop(frame);

        if fired && let Some(stored) = world.get_mut::<EmpPistol>(shooter) {
            *stored = pistol;
        }
        if empty_click {
            world.send_event(EmpEmpty {
                by: shooter,
                tick: now,
            });
        }
    }
}

/// `blackout_emp_and_flashlight` (`Gameplay`, after `gameplay_fire_hitscan`): toggles the
/// player's tactical flashlight (`F`), applies EMP disable hits to cameras/drones, and destroys
/// exposed [`SecurityCore`] targets.
pub fn emp_and_flashlight(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let secs = time.elapsed_secs() as f32;
    let disable_ticks = ticks_for_ms(EMP_DISABLE_MS, time.rate);

    // 1. Tactical flashlight toggle (`F`).
    let toggle_flash = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now && frame.is_pressed(FLASHLIGHT_ACTION));
    if toggle_flash {
        let player = world
            .query_filtered::<&InputControlled, With<InputControlled>>()
            .entities()
            .into_iter()
            .next();
        if let Some(player_entity) = player {
            let mut new_on = false;
            let lights: Vec<(Entity, bool, f32)> = world
                .query::<&Flashlight>()
                .iter()
                .map(|(e, f)| (e, !f.on, f.intensity))
                .collect();
            for (entity, on, intensity) in lights {
                new_on = on;
                if let Some(fl) = world.get_mut::<Flashlight>(entity) {
                    fl.on = on;
                }
                if let Some(spot) = world.get_mut::<SpotLight>(entity) {
                    spot.intensity = if on { intensity } else { 0.0 };
                }
            }
            for (_, state) in &mut world.query::<&mut MissionState>() {
                state.flashlight_on = new_on;
            }
            world.send_event(FlashlightToggled {
                by: player_entity,
                on: new_on,
                tick: now,
            });
        }
    }

    // 2. Resolve EMP hitscan shots.
    if !world.contains_event::<Shot>() {
        return;
    }
    let shots: Vec<Shot> = world.events::<Shot>().to_vec();
    for shot in shots {
        let Some(hit_entity) = shot.entity else {
            continue;
        };

        // Case A: SecurityCamera EMP disable.
        if world.contains::<SecurityCamera>(hit_entity) {
            if let Some(cam) = world.get_mut::<SecurityCamera>(hit_entity) {
                cam.disabled_until = after(now, disable_ticks);
                cam.suspicion = 0.0;
                cam.alerted = false;
            }
            set_child_spot_light(world, hit_entity, [0.2, 0.7, 1.0], 0.0);
            trigger_child_burst(world, hit_entity, secs, now.0 as u32);
            for (_, state) in &mut world.query::<&mut MissionState>() {
                state.emp_disables = state.emp_disables.saturating_add(1);
            }
            world.send_event(DeviceDisabled {
                by: shot.by,
                device: hit_entity,
                tick: now,
            });
            continue;
        }

        // Case B: PatrolDrone EMP disable.
        if world.contains::<PatrolDrone>(hit_entity) {
            if let Some(drone) = world.get_mut::<PatrolDrone>(hit_entity) {
                drone.disabled_until = after(now, disable_ticks);
                drone.suspicion = 0.0;
                drone.alerted = false;
            }
            set_child_spot_light(world, hit_entity, [0.2, 0.7, 1.0], 0.0);
            trigger_child_burst(world, hit_entity, secs, (now.0 as u32).wrapping_add(11));
            for (_, state) in &mut world.query::<&mut MissionState>() {
                state.emp_disables = state.emp_disables.saturating_add(1);
            }
            world.send_event(DeviceDisabled {
                by: shot.by,
                device: hit_entity,
                tick: now,
            });
            continue;
        }

        // Case C: Exposed SecurityCore destruction!
        let core_active = world
            .get::<SecurityCore>(hit_entity)
            .is_some_and(|c| !c.destroyed);
        if core_active {
            let hitboxes = world.remove::<Hitboxes>(hit_entity);
            let highlight = world.remove::<Highlight>(hit_entity);
            world.remove::<PoseHistory>(hit_entity);
            if let Some(core) = world.get_mut::<SecurityCore>(hit_entity) {
                core.destroyed = true;
                if hitboxes.is_some() {
                    core.saved_hitboxes = hitboxes;
                }
                if highlight.is_some() {
                    core.saved_highlight = highlight;
                }
            }
            // Hide core crystal child and turn local glow emerald to mark cleared node.
            set_core_crystal_visible(world, hit_entity, false);
            set_child_point_light(world, hit_entity, COLOR_CORE_CLEARED, 14.0);
            trigger_child_burst(world, hit_entity, secs, (now.0 as u32).wrapping_add(23));
            for (_, state) in &mut world.query::<&mut MissionState>() {
                state.cores_destroyed = state.cores_destroyed.saturating_add(1);
            }
            world.send_event(CoreDestroyed {
                by: shot.by,
                core: hit_entity,
                tick: now,
            });
        }
    }
}

pub(crate) fn set_child_spot_light(
    world: &mut World,
    parent: Entity,
    color: [f32; 3],
    intensity: f32,
) {
    if let Some(spot) = world.get_mut::<SpotLight>(parent) {
        spot.color = color;
        spot.intensity = intensity;
    }
    let children: Vec<Entity> = world
        .query_filtered::<&Attachment, With<SpotLight>>()
        .iter()
        .filter(|(_, att)| att.parent == parent)
        .map(|(e, _)| e)
        .collect();
    for child in children {
        if let Some(spot) = world.get_mut::<SpotLight>(child) {
            spot.color = color;
            spot.intensity = intensity;
        }
    }
}

pub(crate) fn set_child_point_light(
    world: &mut World,
    parent: Entity,
    color: [f32; 3],
    intensity: f32,
) {
    if let Some(light) = world.get_mut::<PointLight>(parent) {
        light.color = color;
        light.intensity = intensity;
    }
    let children: Vec<Entity> = world
        .query_filtered::<&Attachment, With<PointLight>>()
        .iter()
        .filter(|(_, att)| att.parent == parent)
        .map(|(e, _)| e)
        .collect();
    for child in children {
        if let Some(light) = world.get_mut::<PointLight>(child) {
            light.color = color;
            light.intensity = intensity;
        }
    }
}

pub(crate) fn trigger_child_burst(world: &mut World, parent: Entity, secs: f32, seed: u32) {
    let emitters: Vec<Entity> = world
        .query_filtered::<&Attachment, With<ParticleEmitter>>()
        .iter()
        .filter(|(_, att)| att.parent == parent)
        .map(|(e, _)| e)
        .collect();
    for entity in emitters {
        if let Some(em) = world.get_mut::<ParticleEmitter>(entity) {
            em.autoplay = true;
            em.start_delay = secs;
            em.seed = seed;
        }
    }
}

pub(crate) fn set_core_crystal_visible(world: &mut World, core: Entity, visible: bool) {
    let children: Vec<Entity> = world
        .query::<&Attachment>()
        .iter()
        .filter(|(e, att)| {
            att.parent == core
                && world
                    .name_of(*e)
                    .is_some_and(|name| name.ends_with("/crystal") || name.ends_with("/ring"))
        })
        .map(|(e, _)| e)
        .collect();
    for child in children {
        if let Some(att) = world.get_mut::<Attachment>(child) {
            att.local.translation = if visible {
                Vec3::ZERO
            } else {
                Vec3::new(0.0, STOWED_Y, 0.0)
            };
        }
    }
}
