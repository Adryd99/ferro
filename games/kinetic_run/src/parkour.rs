//! High-speed parkour movement systems:
//! - [`moving_platforms`]: oscillates `Kinematic` platforms and smoothly carries grounded riders.
//! - [`pads`]: horizontal speed-boost strips ([`BoostPad`]) and vertical [`LaunchPad`]s.
//! - [`wall_run`]: vermilion runner wall-running and wall-jumping via Rapier raycasts.
//! - [`air_dash`]: directional burst refreshed instantly on target kills.

use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::{InputControlled, InputFrame, ViewAngles};
use ferro_physics::{Layer, MoveState, PhysicsWorld, QueryFilter, Ray};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{AirDash, BoostPad, LaunchPad, MovingPlatform, RunnerWall, WallRunState};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`moving_platforms`] system.
pub const MOVING_PLATFORMS: &str = "kinetic_moving_platforms";

/// Name of the [`pads`] system.
pub const PADS: &str = "kinetic_pads";

/// Name of the [`wall_run`] system.
pub const WALL_RUN: &str = "kinetic_wall_run";

/// Name of the [`air_dash`] system.
pub const AIR_DASH: &str = "kinetic_air_dash";

/// Emitted when a horizontal speed-boost strip accelerates the player.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoostTriggered {
    /// Player entity boosted.
    #[event(by)]
    pub by: Entity,
    /// Boost pad entity.
    #[event(entity)]
    pub pad: Entity,
    /// Tick of boost.
    pub tick: Tick,
}

/// Emitted when a vertical/arcing launch pad launches the player.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LaunchTriggered {
    /// Player entity launched.
    #[event(by)]
    pub by: Entity,
    /// Launch pad entity.
    #[event(entity)]
    pub pad: Entity,
    /// Launch velocity applied in m/s.
    pub velocity: [f32; 3],
    /// Tick of launch.
    pub tick: Tick,
}

/// Emitted when the player uses [`AirDash`].
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DashTriggered {
    /// Player entity that dashed.
    #[event(by)]
    pub by: Entity,
    /// Horizontal unit dash direction.
    pub direction: [f32; 3],
    /// Tick of dash.
    pub tick: Tick,
}

/// Emitted when the player kicks off a [`RunnerWall`] with a wall-jump.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WallJumped {
    /// Player entity that wall-jumped.
    #[event(by)]
    pub by: Entity,
    /// `-1` = left wall, `+1` = right wall.
    pub side: i8,
    /// Tick of wall-jump.
    pub tick: Tick,
}

/// `kinetic_moving_platforms` (`Gameplay`, before physics): smoothly moves every
/// [`MovingPlatform`] along its sinusoidal path and carries any grounded player standing on it.
pub fn moving_platforms(world: &mut World) {
    let secs = world.resource::<SimTime>().elapsed_secs() as f32;
    let platforms: Vec<(Entity, MovingPlatform)> = world
        .query::<&MovingPlatform>()
        .iter()
        .map(|(entity, plat)| (entity, plat.clone()))
        .collect();

    let players: Vec<(Entity, Vec3, bool)> = world
        .query_filtered::<(&Transform, &MoveState), With<InputControlled>>()
        .iter()
        .map(|(entity, (t, ms))| (entity, t.translation, ms.grounded))
        .collect();

    for (entity, mut plat) in platforms {
        let origin = Vec3::from_array(plat.origin);
        let travel = Vec3::from_array(plat.travel);
        let s = libm::sinf(secs * plat.speed + plat.phase);
        let new_pos = origin + travel * s;
        let prev_pos = if plat.initialized {
            Vec3::from_array(plat.last_pos)
        } else {
            new_pos
        };
        let delta = new_pos - prev_pos;

        if let Some(t) = world.get_mut::<Transform>(entity) {
            t.translation = new_pos;
        }
        plat.last_pos = new_pos.to_array();
        plat.initialized = true;
        if let Some(stored) = world.get_mut::<MovingPlatform>(entity) {
            *stored = plat.clone();
        }

        // Carry grounded players standing on top of this platform.
        if delta.length_squared() > 1e-10 {
            let half = Vec3::from_array(plat.half_extents);
            let top_y = prev_pos.y + half.y;
            for &(player, ppos, grounded) in &players {
                if !grounded {
                    continue;
                }
                let on_x = (ppos.x - prev_pos.x).abs() <= half.x + 0.35;
                let on_z = (ppos.z - prev_pos.z).abs() <= half.z + 0.35;
                let on_y = (ppos.y - top_y).abs() <= 0.32;
                if on_x
                    && on_z
                    && on_y
                    && let Some(pt) = world.get_mut::<Transform>(player)
                {
                    pt.translation += delta;
                }
            }
        }
    }
}

/// `kinetic_pads` (`Gameplay`, before physics): triggers [`BoostPad`]s and [`LaunchPad`]s.
pub fn pads(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let players: Vec<(Entity, Vec3)> = world
        .query_filtered::<&Transform, With<InputControlled>>()
        .iter()
        .map(|(entity, t)| (entity, t.translation))
        .collect();
    if players.is_empty() {
        return;
    }

    // Horizontal speed-boost strips.
    let boosts: Vec<(Entity, Vec3, BoostPad)> = world
        .query::<(&Transform, &BoostPad)>()
        .iter()
        .map(|(entity, (t, pad))| (entity, t.translation, pad.clone()))
        .collect();
    for (pad_entity, pad_pos, pad) in boosts {
        if now < pad.ready_at {
            continue;
        }
        for &(player, ppos) in &players {
            let dx = ppos.x - pad_pos.x;
            let dz = ppos.z - pad_pos.z;
            let dy = ppos.y - pad_pos.y;
            if dx * dx + dz * dz <= pad.radius * pad.radius && (-0.35..=1.25).contains(&dy) {
                let dir = Vec3::from_array(pad.direction)
                    .try_normalize()
                    .unwrap_or(Vec3::NEG_Z);
                let cur_y = world
                    .get::<MoveState>(player)
                    .map_or(0.0, |ms| ms.velocity.y);
                let vel = Vec3::new(
                    dir.x * pad.boost_speed,
                    cur_y.max(pad.upward),
                    dir.z * pad.boost_speed,
                );
                apply_velocity(world, player, vel);
                let cd = ticks_for_ms(pad.cooldown_ms, time.rate);
                if let Some(stored) = world.get_mut::<BoostPad>(pad_entity) {
                    stored.ready_at = after(now, cd);
                }
                world.send_event(BoostTriggered {
                    by: player,
                    pad: pad_entity,
                    tick: now,
                });
                break;
            }
        }
    }

    // Vertical / arcing jump pads.
    let launches: Vec<(Entity, Vec3, LaunchPad)> = world
        .query::<(&Transform, &LaunchPad)>()
        .iter()
        .map(|(entity, (t, pad))| (entity, t.translation, pad.clone()))
        .collect();
    for (pad_entity, pad_pos, pad) in launches {
        if now < pad.ready_at {
            continue;
        }
        for &(player, ppos) in &players {
            let dx = ppos.x - pad_pos.x;
            let dz = ppos.z - pad_pos.z;
            let dy = ppos.y - pad_pos.y;
            if dx * dx + dz * dz <= pad.radius * pad.radius && (-0.35..=1.25).contains(&dy) {
                let vel = Vec3::from_array(pad.boost_velocity);
                apply_velocity(world, player, vel);
                let cd = ticks_for_ms(pad.cooldown_ms, time.rate);
                if let Some(stored) = world.get_mut::<LaunchPad>(pad_entity) {
                    stored.ready_at = after(now, cd);
                }
                world.send_event(LaunchTriggered {
                    by: player,
                    pad: pad_entity,
                    velocity: pad.boost_velocity,
                    tick: now,
                });
                break;
            }
        }
    }
}

/// `kinetic_wall_run` (`Gameplay`, before physics): lets airborne players glide along vertical
/// [`RunnerWall`] panels at high speed and kick off with a diagonal wall-jump.
pub fn wall_run(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let current_input = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now);

    let runners: Vec<(Entity, Vec3, f32, MoveState, WallRunState)> = world
        .query_filtered::<(&Transform, &ViewAngles, &MoveState, &WallRunState), With<InputControlled>>()
        .iter()
        .map(|(entity, (t, view, ms, wr))| (entity, t.translation, view.yaw, *ms, *wr))
        .collect();

    for (player, pos, yaw_deg, mut ms, mut wr) in runners {
        if ms.grounded || now < wr.cooldown_until {
            if wr.side != 0 {
                wr.side = 0;
                wr.active_ticks = 0;
                if let Some(stored) = world.get_mut::<WallRunState>(player) {
                    *stored = wr;
                }
            }
            continue;
        }

        let yaw_rad = yaw_deg.to_radians();
        let forward = Vec3::new(-libm::sinf(yaw_rad), 0.0, -libm::cosf(yaw_rad));
        let right = Vec3::new(libm::cosf(yaw_rad), 0.0, -libm::sinf(yaw_rad));
        let origin = pos + Vec3::Y * 1.1;

        let found = probe_runner_wall(world, origin, right)
            .map(|normal| (1_i8, normal))
            .or_else(|| probe_runner_wall(world, origin, -right).map(|normal| (-1_i8, normal)));

        let Some((side, normal)) = found else {
            if wr.side != 0 {
                wr.side = 0;
                wr.active_ticks = 0;
                if let Some(stored) = world.get_mut::<WallRunState>(player) {
                    *stored = wr;
                }
            }
            continue;
        };

        let horiz_speed = Vec3::new(ms.velocity.x, 0.0, ms.velocity.z).length();
        let (want_forward, jump_pressed) = if current_input {
            let frame = world.resource::<InputFrame>();
            (
                frame.axis("MoveForward") > 0.1 || horiz_speed > 5.0,
                frame.is_pressed("Jump"),
            )
        } else {
            (horiz_speed > 5.0, false)
        };

        if !want_forward {
            wr.side = 0;
            wr.active_ticks = 0;
            if let Some(stored) = world.get_mut::<WallRunState>(player) {
                *stored = wr;
            }
            continue;
        }

        if jump_pressed {
            // Diagonal wall-jump kick away from wall and forward!
            let wall_tangent = Vec3::new(normal.z, 0.0, -normal.x);
            let along = if wall_tangent.dot(forward) >= 0.0 {
                wall_tangent
            } else {
                -wall_tangent
            };
            let kick_speed = horiz_speed.max(12.2);
            let vel = along * kick_speed + normal * 6.8 + Vec3::Y * 7.8;
            apply_velocity(world, player, vel);
            wr.side = 0;
            wr.active_ticks = 0;
            wr.cooldown_until = after(now, ticks_for_ms(220, time.rate));
            if let Some(stored) = world.get_mut::<WallRunState>(player) {
                *stored = wr;
            }
            world.send_event(WallJumped {
                by: player,
                side,
                tick: now,
            });
            continue;
        }

        // Glide smoothly along the wall with greatly reduced fall rate and high forward speed.
        let wall_tangent = Vec3::new(normal.z, 0.0, -normal.x);
        let along = if wall_tangent.dot(forward) >= 0.0 {
            wall_tangent
        } else {
            -wall_tangent
        };
        let glide_speed = horiz_speed.max(12.5);
        ms.velocity.x = along.x * glide_speed;
        ms.velocity.z = along.z * glide_speed;
        ms.velocity.y = ms.velocity.y.max(-0.55);
        if let Some(stored_ms) = world.get_mut::<MoveState>(player) {
            *stored_ms = ms;
        }
        wr.side = side;
        wr.normal = normal.to_array();
        wr.active_ticks = wr.active_ticks.saturating_add(1);
        if let Some(stored) = world.get_mut::<WallRunState>(player) {
            *stored = wr;
        }
    }
}

/// Casts a short horizontal ray to detect a [`RunnerWall`] entity within 1.15 m.
fn probe_runner_wall(world: &World, origin: Vec3, dir: Vec3) -> Option<Vec3> {
    let physics = world.get_resource::<PhysicsWorld>()?;
    let filter = QueryFilter::from(Layer::World);
    let hit = physics.raycast(Ray::new(origin, dir), 1.15, &filter)?;
    if hit.normal.y.abs() > 0.25 {
        return None;
    }
    // Check that the struck body belongs to an entity tagged with `RunnerWall`.
    let is_runner_wall = world
        .query::<&RunnerWall>()
        .entities()
        .into_iter()
        .any(|entity| ferro_physics::ecs::body_id(entity) == hit.id);
    if is_runner_wall {
        Some(Vec3::new(hit.normal.x, 0.0, hit.normal.z).normalize_or_zero())
    } else {
        None
    }
}

/// `kinetic_air_dash` (`Gameplay`, before physics): triggers a directional speed burst when
/// the player presses `AirDash.action` off cooldown.
pub fn air_dash(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let current = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now);
    if !current {
        return;
    }

    let dashers: Vec<(Entity, AirDash, f32)> = world
        .query_filtered::<(&AirDash, &ViewAngles), With<InputControlled>>()
        .iter()
        .map(|(entity, (ability, view))| (entity, ability.clone(), view.yaw))
        .collect();

    for (player, ability, yaw_deg) in dashers {
        if now < ability.ready_at {
            continue;
        }
        let (pressed, fwd_axis, right_axis) = {
            let frame = world.resource::<InputFrame>();
            (
                frame.is_pressed(&ability.action),
                frame.axis("MoveForward"),
                frame.axis("MoveRight"),
            )
        };
        if !pressed {
            continue;
        }

        let yaw_rad = yaw_deg.to_radians();
        let forward = Vec3::new(-libm::sinf(yaw_rad), 0.0, -libm::cosf(yaw_rad));
        let right = Vec3::new(libm::cosf(yaw_rad), 0.0, -libm::sinf(yaw_rad));
        let wish = forward * fwd_axis + right * right_axis;
        let dir = wish.try_normalize().unwrap_or(forward);

        let cur_y = world
            .get::<MoveState>(player)
            .map_or(0.0, |ms| ms.velocity.y);
        let vel = Vec3::new(
            dir.x * ability.speed,
            cur_y.max(ability.lift),
            dir.z * ability.speed,
        );
        apply_velocity(world, player, vel);

        let cd = ticks_for_ms(ability.cooldown_ms, time.rate);
        if let Some(stored) = world.get_mut::<AirDash>(player) {
            stored.ready_at = after(now, cd);
            stored.last_used = Some(now);
        }
        world.send_event(DashTriggered {
            by: player,
            direction: dir.to_array(),
            tick: now,
        });
    }
}

fn apply_velocity(world: &mut World, player: Entity, velocity: Vec3) {
    if let Some(ms) = world.get_mut::<MoveState>(player) {
        ms.velocity = velocity;
        ms.grounded = false;
    } else {
        let _ = world.insert(
            player,
            MoveState {
                velocity,
                grounded: false,
            },
        );
    }
}
