//! Combat resolution: hitscan damage, explosive barrel chain reactions, enemy kills and
//! player death lock.

use ferro_app::gameplay::{PoseHistory, Shot};
use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::InputControlled;
use ferro_physics::{BodyVelocity, Hitboxes, MoveIntent};
use ferro_scene::{Attachment, Highlight, ParticleEmitter, PointLight};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{EnemyState, ExplosiveBarrel, Health};
use crate::movement::{STOWED_Y, set_child_point_lights};
use crate::ticks::ticks_for_ms;
use crate::weapon::{PulseWeapon, weapon_of};

/// Name of the [`damage`] system.
pub const DAMAGE: &str = "neon_damage";

/// Name of the [`barrel_blast`] system.
pub const BARREL_BLAST: &str = "neon_barrel_blast";

/// Name of the [`dead_player`] system.
pub const DEAD_PLAYER: &str = "neon_dead_player";

/// Hitbox part name that counts as a critical weak-point hit.
pub const CRIT_PART: &str = "core";

/// Duration in milliseconds that an exploded barrel's orange flash lingers before stowing.
pub const BARREL_FLASH_MS: u32 = 380;

/// Duration in milliseconds before an exploded barrel is stowed underground (after particles).
pub const BARREL_STOW_MS: u32 = 1200;

/// Damage dealt to an entity.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Damage {
    /// Attacker entity.
    #[event(by)]
    pub by: Entity,
    /// Target entity.
    #[event(entity)]
    pub target: Entity,
    /// Hitbox part hit (`core`, `body`, `barrel`), or `None` for AoE/enemy hits.
    pub part: Option<String>,
    /// Damage taken.
    pub amount: u32,
    /// Remaining hit points.
    pub health: u32,
    /// Whether this hit came from an explosive barrel blast.
    #[serde(default)]
    pub from_blast: bool,
    /// Tick of the hit.
    pub tick: Tick,
}

/// Entity reduced to zero hit points.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kill {
    /// Killer entity.
    #[event(by)]
    pub by: Entity,
    /// Killed entity.
    #[event(entity)]
    pub target: Entity,
    /// Hitbox part of the killing shot, if any.
    pub part: Option<String>,
    /// Whether this kill was caused by a barrel explosion.
    #[serde(default)]
    pub from_blast: bool,
    /// Tick of the kill.
    pub tick: Tick,
}

/// Emitted when an explosive plasma barrel detonates.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BarrelExploded {
    /// Who triggered the detonation (usually the player).
    #[event(by)]
    pub by: Entity,
    /// The barrel entity that exploded.
    #[event(entity)]
    pub barrel: Entity,
    /// World-space detonation center.
    pub position: [f32; 3],
    /// Tick of detonation.
    pub tick: Tick,
}

/// Emitted when an enemy fires a plasma bolt (drives 3D spatial sound).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnemyShot {
    /// Enemy entity firing.
    #[event(by)]
    pub by: Entity,
    /// Target entity (player).
    #[event(entity)]
    pub target: Entity,
    /// Whether the shot connected.
    pub hit: bool,
    /// Tick of the shot.
    pub tick: Tick,
}

/// Deals `amount` damage to `target` from `by`, emitting [`Damage`] and (on 0 HP) [`Kill`].
/// Returns `true` if this call killed `target`.
pub fn hurt(
    world: &mut World,
    by: Entity,
    target: Entity,
    part: Option<String>,
    amount: u32,
    from_blast: bool,
    tick: Tick,
) -> bool {
    let Some(health) = world.get_mut::<Health>(target) else {
        return false;
    };
    health.ensure_initialized();
    if !health.is_alive() {
        return false;
    }
    let left = health.take(amount);
    world.send_event(Damage {
        by,
        target,
        part: part.clone(),
        amount,
        health: left,
        from_blast,
        tick,
    });
    if left > 0 {
        return false;
    }
    world.send_event(Kill {
        by,
        target,
        part,
        from_blast,
        tick,
    });
    true
}

/// `neon_dead_player` (`PreUpdate`): keeps dead input-controlled players still until restart.
pub fn dead_player(world: &mut World) {
    let dead: Vec<Entity> = world
        .query_filtered::<&Health, With<InputControlled>>()
        .iter()
        .filter(|(_, health)| !health.is_alive())
        .map(|(entity, _)| entity)
        .collect();
    for player in dead {
        if let Some(intent) = world.get_mut::<MoveIntent>(player) {
            *intent = MoveIntent::default();
        }
    }
}

/// `neon_damage` (`Gameplay`, after `gameplay_fire_hitscan`): applies hitscan [`Shot`] hits
/// against enemies and explosive barrels.
pub fn damage(world: &mut World) {
    if !world.contains_event::<Shot>() {
        return;
    }
    let tick = world.resource::<SimTime>().tick;
    let shots: Vec<Shot> = world.events::<Shot>().to_vec();
    for shot in shots {
        let (Some(target), Some(part)) = (shot.entity, shot.part) else {
            continue;
        };
        let Some(weapon) = weapon_of(world, shot.by) else {
            continue;
        };
        let Some(amount) = world.get::<PulseWeapon>(weapon).map(|def| {
            let mult = world
                .get::<Hitboxes>(target)
                .and_then(|hitboxes| hitboxes.get(&part).map(|hb| hb.damage_multiplier))
                .unwrap_or(1.0);
            def.damage_on(&part, mult)
        }) else {
            continue;
        };
        hurt(world, shot.by, target, Some(part), amount, false, tick);
    }
}

/// `neon_barrel_blast` (`Gameplay`, after [`damage`]): detonates barrels whose health reached
/// zero, supporting instant chain reactions with nearby barrels, AoE damage on active enemies,
/// dynamic physics knockback on surviving barrels, explosion GPU particles and flash decay.
pub fn barrel_blast(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let secs = time.elapsed_secs() as f32;

    // Collect barrels killed this tick.
    let mut queue: Vec<(Entity, Entity)> = Vec::new();
    if world.contains_event::<Kill>() {
        for kill in world.events::<Kill>().iter() {
            if let Some(barrel) = world.get::<ExplosiveBarrel>(kill.target)
                && !barrel.exploded
            {
                queue.push((kill.target, kill.by));
            }
        }
    }

    let mut idx = 0;
    while idx < queue.len() {
        let (barrel_entity, trigger_by) = queue[idx];
        idx += 1;
        let Some(barrel_cfg) = world
            .get::<ExplosiveBarrel>(barrel_entity)
            .map(|b| b.clone())
        else {
            continue;
        };
        if barrel_cfg.exploded {
            continue;
        }
        let blast_pos = world
            .get::<Transform>(barrel_entity)
            .map_or(Vec3::from_array(barrel_cfg.home), |t| t.translation);

        // Mark barrel detonated, stash its hitboxes/highlight and trigger GPU explosion burst.
        let hitboxes = world.remove::<Hitboxes>(barrel_entity);
        let highlight = world.remove::<Highlight>(barrel_entity);
        world.remove::<PoseHistory>(barrel_entity);

        if let Some(stored) = world.get_mut::<ExplosiveBarrel>(barrel_entity) {
            stored.exploded = true;
            stored.exploded_at = Some(now);
            stored.blast_pos = blast_pos.to_array();
            if hitboxes.is_some() {
                stored.saved_hitboxes = hitboxes;
            }
            if highlight.is_some() {
                stored.saved_highlight = highlight;
            }
        }

        // Hide visual barrel body child immediately while keeping emitter at blast_pos.
        set_barrel_body_visible(world, barrel_entity, false);
        trigger_child_burst(world, barrel_entity, secs, now.0 as u32);
        // Bright detonation flash light.
        set_child_point_lights(world, barrel_entity, 85.0);

        world.send_event(BarrelExploded {
            by: trigger_by,
            barrel: barrel_entity,
            position: blast_pos.to_array(),
            tick: now,
        });

        // AoE damage to active enemies within blast_radius.
        let radius = barrel_cfg.blast_radius.max(0.1);
        let enemy_targets: Vec<(Entity, Vec3)> = world
            .query::<(&EnemyState, &Transform)>()
            .iter()
            .filter(|(_, (state, _))| state.active && !state.defeated)
            .map(|(entity, (_, transform))| (entity, transform.translation))
            .collect();
        for (enemy, pos) in enemy_targets {
            let dist = pos.distance(blast_pos);
            if dist <= radius {
                let falloff = 1.0 - 0.65 * (dist / radius);
                let dmg = ((barrel_cfg.blast_damage as f32) * falloff)
                    .round()
                    .max(1.0) as u32;
                hurt(world, trigger_by, enemy, None, dmg, true, now);
            }
        }

        // Chain-detonate or launch other unexploded barrels nearby.
        let other_barrels: Vec<(Entity, Vec3)> = world
            .query::<(&ExplosiveBarrel, &Transform)>()
            .iter()
            .filter(|(entity, (other, _))| *entity != barrel_entity && !other.exploded)
            .map(|(entity, (_, transform))| (entity, transform.translation))
            .collect();
        for (other, pos) in other_barrels {
            let delta = pos - blast_pos;
            let dist = delta.length();
            if dist <= radius * 0.85 {
                if hurt(world, trigger_by, other, None, 200, true, now) {
                    queue.push((other, trigger_by));
                }
            } else if dist <= radius * 1.6 {
                let push_dir = (delta.normalize_or_zero() + Vec3::Y * 0.65).normalize_or_zero();
                let impulse = push_dir * (9.5 * (1.0 - dist / (radius * 1.6)));
                let _ = world.insert(
                    other,
                    BodyVelocity {
                        linear: impulse,
                        angular: Vec3::new(3.0, 1.5, -2.5),
                    },
                );
            }
        }

        // Light self-damage if player stands right next to the barrel (capped to keep it fun).
        let players: Vec<(Entity, Vec3)> = world
            .query_filtered::<&Transform, With<InputControlled>>()
            .iter()
            .map(|(entity, transform)| (entity, transform.translation))
            .collect();
        for (player, pos) in players {
            let dist = pos.distance(blast_pos);
            if dist <= radius * 0.5 {
                let dmg = (20.0 * (1.0 - dist / (radius * 0.5))).round() as u32;
                if dmg > 0 {
                    hurt(world, barrel_entity, player, None, dmg, true, now);
                }
            }
        }
    }

    // Update flash decay and stow exploded barrels once particles finish.
    let flash_ticks = ticks_for_ms(BARREL_FLASH_MS, time.rate).max(1);
    let stow_ticks = ticks_for_ms(BARREL_STOW_MS, time.rate);
    let exploded_list: Vec<(Entity, Tick)> = world
        .query::<&ExplosiveBarrel>()
        .iter()
        .filter_map(|(entity, barrel)| {
            barrel
                .exploded
                .then_some(barrel.exploded_at.map(|tick| (entity, tick)))?
        })
        .collect();
    for (entity, detonated_at) in exploded_list {
        let elapsed = now.0.saturating_sub(detonated_at.0);
        if elapsed < u64::from(flash_ticks) {
            let frac = 1.0 - (elapsed as f32 / flash_ticks as f32);
            set_child_point_lights(world, entity, 85.0 * frac * frac);
        } else {
            set_child_point_lights(world, entity, 0.0);
        }
        if elapsed >= u64::from(stow_ticks)
            && let Some(transform) = world.get_mut::<Transform>(entity)
        {
            transform.translation.y = STOWED_Y;
        }
    }
}

/// Resets every explosive barrel back to its `home` position for a new wave.
pub fn reset_barrels(world: &mut World) {
    let barrels: Vec<(Entity, ExplosiveBarrel)> = world
        .query::<&ExplosiveBarrel>()
        .iter()
        .map(|(entity, barrel)| (entity, barrel.clone()))
        .collect();
    for (entity, mut barrel) in barrels {
        if let Some(health) = world.get_mut::<Health>(entity) {
            health.refill();
        }
        if let Some(transform) = world.get_mut::<Transform>(entity) {
            *transform = Transform::from_translation(Vec3::from_array(barrel.home));
        }
        let _ = world.insert(entity, BodyVelocity::default());
        if let Some(hitboxes) = barrel.saved_hitboxes.take() {
            let _ = world.insert(entity, hitboxes);
        }
        if let Some(highlight) = barrel.saved_highlight.take() {
            let _ = world.insert(entity, highlight);
        }
        barrel.exploded = false;
        barrel.exploded_at = None;
        if let Some(stored) = world.get_mut::<ExplosiveBarrel>(entity) {
            *stored = barrel.clone();
        }
        set_barrel_body_visible(world, entity, true);
        set_child_point_lights(world, entity, barrel.light_intensity);
    }
}

/// Triggers any child `ParticleEmitter` attached to `parent` at scene time `secs`.
pub(crate) fn trigger_child_burst(world: &mut World, parent: Entity, secs: f32, seed: u32) {
    let emitters: Vec<Entity> = world
        .query_filtered::<&Attachment, With<ParticleEmitter>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == parent)
        .map(|(entity, _)| entity)
        .collect();
    for emitter_entity in emitters {
        if let Some(emitter) = world.get_mut::<ParticleEmitter>(emitter_entity) {
            emitter.autoplay = true;
            emitter.start_delay = secs;
            emitter.seed = seed;
        }
    }
}

/// Shows or hides non-emitter child meshes of a barrel by moving their local attachment offset.
fn set_barrel_body_visible(world: &mut World, barrel: Entity, visible: bool) {
    let children: Vec<(Entity, Attachment)> = world
        .query::<&Attachment>()
        .iter()
        .filter(|(entity, attachment)| {
            attachment.parent == barrel
                && !world.contains::<ParticleEmitter>(*entity)
                && !world.contains::<PointLight>(*entity)
        })
        .map(|(entity, attachment)| (entity, *attachment))
        .collect();
    for (child, mut attachment) in children {
        let name = world.name_of(child).unwrap_or("");
        let rest_y = if name.ends_with("/ring") { 0.6 } else { 0.55 };
        attachment.local.translation.y = if visible { rest_y } else { STOWED_Y };
        if let Some(stored) = world.get_mut::<Attachment>(child) {
            *stored = attachment;
        }
    }
}
