//! Deterministic enemy AI for the three neon arena archetypes:
//! - [`EnemyKind::Striker`]: hovering cyber-drone orbiting/strafing in 3D space.
//! - [`EnemyKind::Sentinel`]: ground stalker advancing and weaving along lanes.
//! - [`EnemyKind::Bastion`]: armored elevated turret tracking the player with heavy fire.

use ferro_app::gameplay::PoseHistory;
use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, Tick, Transform, WorldRng};
use ferro_ecs::{Entity, With, World};
use ferro_input::InputControlled;
use ferro_physics::{Hitboxes, Layer, PhysicsWorld, QueryFilter, Ray};
use ferro_scene::{Attachment, Highlight, SpotLight};

use crate::arena::{ArenaConfig, ArenaState, DifficultyPreset};
use crate::combat::{EnemyShot, Kill, hurt, trigger_child_burst};
use crate::components::{Enemy, EnemyKind, EnemyState, Health};
use crate::movement::{STOWED_Y, set_child_point_lights};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`enemy_ai`] system.
pub const ENEMY_AI: &str = "neon_enemy_ai";

/// Arena playable half-extent (keeps moving enemies cleanly inside walls).
const ARENA_BOUND_M: f32 = 13.8;

/// Duration in milliseconds an enemy collapses/sparks before being stowed underground.
const DEATH_COLLAPSE_MS: u32 = 420;

/// Duration in milliseconds before a dead enemy is fully stowed (after explosion particles).
const DEATH_STOW_MS: u32 = 1100;

/// `neon_enemy_ai` (`Gameplay`, after `neon_barrel_blast`): processes deaths (triggering GPU
/// explosion bursts and removing hitboxes), animates active enemies, checks deterministic line
/// of sight against the player, and fires plasma shots.
pub fn enemy_ai(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let dt = time.dt();
    let secs = time.elapsed_secs() as f32;

    // 1. Handle kills of active enemies from this tick.
    if world.contains_event::<Kill>() {
        let killed: Vec<Entity> = world
            .events::<Kill>()
            .iter()
            .map(|kill| kill.target)
            .collect();
        for entity in killed {
            let is_active_enemy = world
                .get::<EnemyState>(entity)
                .is_some_and(|state| state.active && !state.defeated);
            if !is_active_enemy {
                continue;
            }
            let pos = world
                .get::<Transform>(entity)
                .map_or(Vec3::ZERO, |t| t.translation);
            let hitboxes = world.remove::<Hitboxes>(entity);
            let highlight = world.remove::<Highlight>(entity);
            world.remove::<PoseHistory>(entity);
            if let Some(state) = world.get_mut::<EnemyState>(entity) {
                state.active = false;
                state.defeated = true;
                state.died_at = Some(now);
                state.death_pos = pos.to_array();
                if hitboxes.is_some() {
                    state.saved_hitboxes = hitboxes;
                }
                if highlight.is_some() {
                    state.saved_highlight = highlight;
                }
            }
            trigger_child_burst(
                world,
                entity,
                secs,
                (now.0 as u32).wrapping_add(entity.index()),
            );
            set_child_point_lights(world, entity, 45.0);
            set_child_spot_lights(world, entity, 0.0);
        }
    }

    // 2. Collapse and stow defeated enemies.
    let collapse_ticks = ticks_for_ms(DEATH_COLLAPSE_MS, time.rate).max(1);
    let stow_ticks = ticks_for_ms(DEATH_STOW_MS, time.rate);
    let dead_enemies: Vec<(Entity, Tick, Vec3)> = world
        .query::<&EnemyState>()
        .iter()
        .filter_map(|(entity, state)| {
            (state.defeated).then_some(
                state
                    .died_at
                    .map(|tick| (entity, tick, Vec3::from_array(state.death_pos))),
            )?
        })
        .collect();
    for (entity, died_at, death_pos) in dead_enemies {
        let elapsed = now.0.saturating_sub(died_at.0);
        if elapsed < u64::from(collapse_ticks) {
            let p = elapsed as f32 / collapse_ticks as f32;
            set_child_point_lights(world, entity, 45.0 * (1.0 - p) * (1.0 - p));
            if let Some(transform) = world.get_mut::<Transform>(entity) {
                transform.translation = death_pos - Vec3::Y * (p * 0.65);
                transform.rotation = Quat::from_rotation_x(p * 1.4);
            }
        } else {
            set_child_point_lights(world, entity, 0.0);
            if elapsed >= u64::from(stow_ticks)
                && let Some(transform) = world.get_mut::<Transform>(entity)
            {
                transform.translation.y = STOWED_Y;
            }
        }
    }

    // 3. Find alive player target.
    let player = world
        .query_filtered::<&Transform, With<InputControlled>>()
        .iter()
        .find(|(entity, _)| {
            world
                .get::<Health>(*entity)
                .as_deref()
                .is_none_or(Health::is_alive)
        })
        .map(|(entity, transform)| (entity, transform.translation));

    // 4. Move, aim and fire active enemies.
    let active_enemies: Vec<(Entity, Enemy, EnemyState, Transform)> = world
        .query::<(&Enemy, &EnemyState, &Transform)>()
        .iter()
        .filter(|(_, (_, state, _))| state.active && !state.defeated)
        .map(|(entity, (cfg, state, transform))| (entity, cfg.clone(), state.clone(), *transform))
        .collect();

    for (entity, cfg, state, mut transform) in active_enemies {
        let active_secs =
            (now.0.saturating_sub(state.activated_at.0) as f64 / f64::from(time.rate.hz())) as f32;
        let home = Vec3::from_array(cfg.home);

        match cfg.kind {
            EnemyKind::Striker => {
                // Smooth figure-8 / orbital hover pattern around home.
                let angle =
                    active_secs * (cfg.move_speed / cfg.patrol_radius.max(1.0)) + cfg.phase_offset;
                let tx = home.x + libm::cosf(angle) * cfg.patrol_radius;
                let tz = home.z + libm::sinf(angle * 0.85) * cfg.patrol_radius * 0.75;
                let ty = cfg.hover_height + libm::sinf(active_secs * 2.8 + cfg.phase_offset) * 0.42;
                let desired = Vec3::new(
                    tx.clamp(-ARENA_BOUND_M, ARENA_BOUND_M),
                    ty,
                    tz.clamp(-ARENA_BOUND_M, ARENA_BOUND_M),
                );
                let delta = desired - transform.translation;
                let max_step = cfg.move_speed * dt * 1.4;
                if delta.length() > max_step {
                    transform.translation += delta.normalize_or_zero() * max_step;
                } else {
                    transform.translation = desired;
                }
            }
            EnemyKind::Sentinel => {
                // Ground stalker: weaves laterally while closing to optimal range (7.5 m).
                if let Some((_, player_pos)) = player {
                    let to_player = Vec3::new(
                        player_pos.x - transform.translation.x,
                        0.0,
                        player_pos.z - transform.translation.z,
                    );
                    let dist = to_player.length();
                    let forward = to_player.try_normalize().unwrap_or(Vec3::NEG_Z);
                    let right = Vec3::new(-forward.z, 0.0, forward.x);
                    let advance = if dist > 8.5 {
                        1.0
                    } else if dist < 5.0 {
                        -0.6
                    } else {
                        0.0
                    };
                    let weave = libm::sinf(active_secs * 2.2 + cfg.phase_offset);
                    let step_dir = (forward * advance + right * weave * 0.85).normalize_or_zero();
                    let candidate = transform.translation + step_dir * (cfg.move_speed * dt);
                    // Avoid walking through central dais or walls via simple horizontal raycast.
                    let blocked = is_horizontal_blocked(world, transform.translation, candidate);
                    if !blocked {
                        transform.translation.x = candidate.x.clamp(-ARENA_BOUND_M, ARENA_BOUND_M);
                        transform.translation.z = candidate.z.clamp(-ARENA_BOUND_M, ARENA_BOUND_M);
                    }
                    transform.translation.y = home.y;
                }
            }
            EnemyKind::Bastion => {
                // Armored elevated turret: anchors at home and tracks player smoothly.
                transform.translation = home;
            }
        }

        // Orient enemy toward player (-Z faces forward).
        if let Some((_, player_pos)) = player {
            let dx = player_pos.x - transform.translation.x;
            let dz = player_pos.z - transform.translation.z;
            if dx * dx + dz * dz > 1e-4 {
                let yaw = libm::atan2f(-dx, -dz);
                transform.rotation = Quat::from_rotation_y(yaw);
            }
        }

        if let Some(stored) = world.get_mut::<Transform>(entity) {
            *stored = transform;
        }

        // Firing logic: requires alive player, cooldown elapsed, and unobstructed line of sight.
        let Some((player_entity, player_pos)) = player else {
            continue;
        };
        if now < state.next_fire {
            continue;
        }
        let enemy_eye = transform.translation
            + Vec3::Y
                * match cfg.kind {
                    EnemyKind::Striker => 0.0,
                    EnemyKind::Sentinel => 1.55,
                    EnemyKind::Bastion => 1.25,
                };
        let player_eye = player_pos + Vec3::Y * 1.45;
        if !has_line_of_sight(world, enemy_eye, player_eye) {
            // Re-check soon without wasting a shot into a wall.
            let retry = ticks_for_ms(220, time.rate);
            if let Some(stored) = world.get_mut::<EnemyState>(entity) {
                stored.next_fire = after(now, retry);
            }
            continue;
        }

        // Fire plasma shot! Scale damage/accuracy/interval from difficulty & endless tier.
        let (difficulty, wave) = world
            .query::<(&ArenaConfig, &ArenaState)>()
            .iter()
            .next()
            .map_or((DifficultyPreset::Veteran, 1), |(_, (c, s))| {
                (c.difficulty, s.wave)
            });
        let loop_tier = wave.saturating_sub(1) / 5;
        let loop_scale = 1.0 + 0.15 * loop_tier as f32;
        let dist = enemy_eye.distance(player_eye);
        let range_factor = (1.0 - (dist / 42.0).clamp(0.0, 0.45)).max(0.4);
        let hit_chance =
            (cfg.accuracy * difficulty.accuracy_scale() * range_factor).clamp(0.05, 0.95);
        let hit = world
            .resource_mut::<WorldRng>()
            .stream("neon_enemy_fire")
            .chance(hit_chance);

        let scaled_ms = ((cfg.fire_interval_ms as f32) * difficulty.fire_interval_scale())
            .round()
            .max(350.0) as u32;
        let interval = ticks_for_ms(scaled_ms, time.rate).max(1);
        if let Some(stored) = world.get_mut::<EnemyState>(entity) {
            stored.next_fire = after(now, interval);
        }

        let scaled_dmg = ((cfg.damage as f32) * difficulty.damage_scale() * loop_scale)
            .round()
            .max(1.0) as u32;

        world.send_event(EnemyShot {
            by: entity,
            target: player_entity,
            hit,
            tick: now,
        });
        if hit {
            hurt(world, entity, player_entity, None, scaled_dmg, false, now);
        }
    }
}

/// Checks whether a ray from `from` to `to` is unobstructed by `World` geometry.
pub fn has_line_of_sight(world: &World, from: Vec3, to: Vec3) -> bool {
    let delta = to - from;
    let dist = delta.length();
    if dist < 0.05 {
        return true;
    }
    let Some(physics) = world.get_resource::<PhysicsWorld>() else {
        return true;
    };
    let filter = QueryFilter::from(Layer::World);
    physics
        .raycast(Ray::new(from, delta / dist), dist - 0.05, &filter)
        .is_none()
}

fn is_horizontal_blocked(world: &World, from: Vec3, to: Vec3) -> bool {
    let delta = Vec3::new(to.x - from.x, 0.0, to.z - from.z);
    let dist = delta.length();
    if dist < 1e-4 {
        return false;
    }
    let Some(physics) = world.get_resource::<PhysicsWorld>() else {
        return false;
    };
    let origin = Vec3::new(from.x, from.y + 0.7, from.z);
    let filter = QueryFilter::from(Layer::World);
    physics
        .raycast(Ray::new(origin, delta / dist), dist + 0.55, &filter)
        .is_some()
}

/// Sets the intensity of every `SpotLight` on `parent` or its direct children.
pub(crate) fn set_child_spot_lights(world: &mut World, parent: Entity, intensity: f32) {
    if let Some(light) = world.get_mut::<SpotLight>(parent) {
        light.intensity = intensity;
    }
    let children: Vec<Entity> = world
        .query_filtered::<&Attachment, With<SpotLight>>()
        .iter()
        .filter(|(_, attachment)| attachment.parent == parent)
        .map(|(entity, _)| entity)
        .collect();
    for child in children {
        if let Some(light) = world.get_mut::<SpotLight>(child) {
            light.intensity = intensity;
        }
    }
}
