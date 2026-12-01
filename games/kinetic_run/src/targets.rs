//! Energy targets and linked laser barrier gates:
//! shooting a [`CourseTarget`] shaves time off the run, instantly refreshes [`AirDash`],
//! triggers a GPU shatter burst, and unlocks any [`TargetGate`] whose lock targets are cleared.

use ferro_app::gameplay::{PoseHistory, Shot};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_physics::Hitboxes;
use ferro_scene::{Attachment, Highlight, ParticleEmitter, PointLight};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{AirDash, CourseState, CourseTarget, TargetGate};
use crate::ticks::ticks_for_ms;

/// Name of the [`targets_and_gates`] system.
pub const TARGETS_AND_GATES: &str = "kinetic_targets_and_gates";

/// Y coordinate where destroyed targets are stowed after their burst completes.
pub const STOWED_Y: f32 = -80.0;

/// Duration in milliseconds a destroyed target stays in place for its shatter burst.
const TARGET_STOW_MS: u32 = 900;

/// Emitted when a [`CourseTarget`] is shot and destroyed.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetDestroyed {
    /// Player entity who shot the target.
    #[event(by)]
    pub by: Entity,
    /// Target entity destroyed.
    #[event(entity)]
    pub target: Entity,
    /// Time bonus shaved off the run in milliseconds.
    pub bonus_ms: u32,
    /// Tick of destruction.
    pub tick: Tick,
}

/// Emitted when all targets linked to a [`TargetGate`] are destroyed and the gate unlocks.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GateUnlocked {
    /// Gate entity that unlocked.
    #[event(entity)]
    pub gate: Entity,
    /// Linked gate identifier.
    pub gate_id: String,
    /// Tick unlocked.
    pub tick: Tick,
}

/// `kinetic_targets_and_gates` (`Gameplay`, after `gameplay_fire_hitscan`): resolves target hits,
/// refreshes `AirDash`, animates floating targets, and smoothly slides open unlocked gates.
pub fn targets_and_gates(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let dt = time.dt();
    let secs = time.elapsed_secs() as f32;

    // 1. Process hitscan shots against active CourseTargets.
    let mut touched_gates: Vec<String> = Vec::new();
    if world.contains_event::<Shot>() {
        let shots: Vec<Shot> = world.events::<Shot>().to_vec();
        for shot in shots {
            let Some(target_entity) = shot.entity else {
                continue;
            };
            let Some(target_cfg) = world.get::<CourseTarget>(target_entity).map(|t| t.clone())
            else {
                continue;
            };
            if target_cfg.destroyed {
                continue;
            }

            let hitboxes = world.remove::<Hitboxes>(target_entity);
            let highlight = world.remove::<Highlight>(target_entity);
            world.remove::<PoseHistory>(target_entity);

            if let Some(stored) = world.get_mut::<CourseTarget>(target_entity) {
                stored.destroyed = true;
                stored.destroyed_at = Some(now);
                if hitboxes.is_some() {
                    stored.saved_hitboxes = hitboxes;
                }
                if highlight.is_some() {
                    stored.saved_highlight = highlight;
                }
            }

            // Hide target mesh children while keeping shatter ParticleEmitter in place.
            set_target_visual_visible(world, target_entity, false);
            trigger_child_burst(world, target_entity, secs, now.0 as u32);
            set_child_point_lights(world, target_entity, 0.0);

            // Instant AirDash refresh on target kill!
            if let Some(dash) = world.get_mut::<AirDash>(shot.by) {
                dash.ready_at = now;
            }

            // Apply time bonus to CourseState.
            for (_, state) in &mut world.query::<&mut CourseState>() {
                state.targets_hit = state.targets_hit.saturating_add(1);
                state.bonus_ms = state.bonus_ms.saturating_add(target_cfg.bonus_ms);
            }

            if let Some(gate_id) = target_cfg.gate_id {
                touched_gates.push(gate_id);
            }

            world.send_event(TargetDestroyed {
                by: shot.by,
                target: target_entity,
                bonus_ms: target_cfg.bonus_ms,
                tick: now,
            });
        }
    }

    // 2. Check if any locked TargetGate now has zero remaining targets.
    for gate_id in touched_gates {
        let remaining = world
            .query::<&CourseTarget>()
            .iter()
            .filter(|(_, t)| !t.destroyed && t.gate_id.as_deref() == Some(gate_id.as_str()))
            .count();
        if remaining == 0 {
            let gates: Vec<Entity> = world
                .query::<&TargetGate>()
                .iter()
                .filter(|(_, g)| !g.open && g.gate_id == gate_id)
                .map(|(entity, _)| entity)
                .collect();
            for gate_entity in gates {
                if let Some(g) = world.get_mut::<TargetGate>(gate_entity) {
                    g.open = true;
                }
                world.send_event(GateUnlocked {
                    gate: gate_entity,
                    gate_id: gate_id.clone(),
                    tick: now,
                });
            }
        }
    }

    // 3. Spin and bob active targets; stow destroyed ones after shatter burst finishes.
    let stow_ticks = ticks_for_ms(TARGET_STOW_MS, time.rate);
    let targets: Vec<(Entity, CourseTarget)> = world
        .query::<&CourseTarget>()
        .iter()
        .map(|(entity, t)| (entity, t.clone()))
        .collect();
    for (entity, t) in targets {
        if t.destroyed {
            if let Some(at) = t.destroyed_at
                && now.0.saturating_sub(at.0) >= u64::from(stow_ticks)
                && let Some(tr) = world.get_mut::<Transform>(entity)
            {
                tr.translation.y = STOWED_Y;
            }
            continue;
        }
        let home = Vec3::from_array(t.home);
        let bob = libm::sinf(secs * t.bob_speed + home.x * 0.5 + home.z * 0.3) * t.bob_amp;
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            tr.translation = Vec3::new(home.x, home.y + bob, home.z);
            tr.rotation = Quat::from_rotation_y(secs * 2.1);
        }
    }

    // 4. Smoothly animate open TargetGates (sliding Kinematic barrier out of the path).
    let gates: Vec<(Entity, TargetGate)> = world
        .query::<&TargetGate>()
        .iter()
        .map(|(entity, g)| (entity, g.clone()))
        .collect();
    for (entity, mut g) in gates {
        if g.open && g.progress < 1.0 {
            g.progress = (g.progress + dt * 2.6).min(1.0);
            let ease = g.progress * g.progress * (3.0 - 2.0 * g.progress);
            let closed = Vec3::from_array(g.closed_pos);
            let offset = Vec3::from_array(g.open_offset);
            if let Some(tr) = world.get_mut::<Transform>(entity) {
                tr.translation = closed + offset * ease;
            }
            if let Some(stored) = world.get_mut::<TargetGate>(entity) {
                *stored = g;
            }
        }
    }
}

/// Restores all targets and closes all gates (used by quick-restart `R`).
pub fn reset_targets_and_gates(world: &mut World) {
    let targets: Vec<(Entity, CourseTarget)> = world
        .query::<&CourseTarget>()
        .iter()
        .map(|(entity, t)| (entity, t.clone()))
        .collect();
    for (entity, mut t) in targets {
        if let Some(hb) = t.saved_hitboxes.take() {
            let _ = world.insert(entity, hb);
        }
        if let Some(hl) = t.saved_highlight.take() {
            let _ = world.insert(entity, hl);
        }
        t.destroyed = false;
        t.destroyed_at = None;
        let home = Vec3::from_array(t.home);
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            *tr = Transform::from_translation(home);
        }
        set_target_visual_visible(world, entity, true);
        set_child_point_lights(world, entity, t.light_intensity);
        if let Some(stored) = world.get_mut::<CourseTarget>(entity) {
            *stored = t;
        }
    }

    let gates: Vec<(Entity, TargetGate)> = world
        .query::<&TargetGate>()
        .iter()
        .map(|(entity, g)| (entity, g.clone()))
        .collect();
    for (entity, mut g) in gates {
        g.open = false;
        g.progress = 0.0;
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            tr.translation = Vec3::from_array(g.closed_pos);
        }
        if let Some(stored) = world.get_mut::<TargetGate>(entity) {
            *stored = g;
        }
    }
}

pub(crate) fn trigger_child_burst(world: &mut World, parent: Entity, secs: f32, seed: u32) {
    let emitters: Vec<Entity> = world
        .query_filtered::<&Attachment, With<ParticleEmitter>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == parent)
        .map(|(entity, _)| entity)
        .collect();
    for entity in emitters {
        if let Some(em) = world.get_mut::<ParticleEmitter>(entity) {
            em.autoplay = true;
            em.start_delay = secs;
            em.seed = seed;
        }
    }
}

pub(crate) fn set_child_point_lights(world: &mut World, parent: Entity, intensity: f32) {
    if let Some(light) = world.get_mut::<PointLight>(parent) {
        light.intensity = intensity;
    }
    let children: Vec<Entity> = world
        .query_filtered::<&Attachment, With<PointLight>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == parent)
        .map(|(entity, _)| entity)
        .collect();
    for child in children {
        if let Some(light) = world.get_mut::<PointLight>(child) {
            light.intensity = intensity;
        }
    }
}

fn set_target_visual_visible(world: &mut World, target: Entity, visible: bool) {
    let children: Vec<(Entity, Attachment)> = world
        .query::<&Attachment>()
        .iter()
        .filter(|(entity, attachment)| {
            attachment.parent == target
                && !world.contains::<ParticleEmitter>(*entity)
                && !world.contains::<PointLight>(*entity)
        })
        .map(|(entity, attachment)| (entity, *attachment))
        .collect();
    for (child, mut attachment) in children {
        attachment.local.translation.y = if visible { 0.0 } else { STOWED_Y };
        if let Some(stored) = world.get_mut::<Attachment>(child) {
            *stored = attachment;
        }
    }
}
