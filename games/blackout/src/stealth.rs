//! Dynamic `SpotLight` security sweeps, patrolling drones, Rapier raycast line-of-sight
//! stealth detection and 3D spatial sonar pings.

use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::{InputControlled, InputFrame};
use ferro_physics::{Layer, PhysicsWorld, QueryFilter, Ray};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{MissionPhase, MissionState, PatrolDrone, SecurityCamera};
use crate::emp::{set_child_point_light, set_child_spot_light};
use crate::ticks::{after, ticks_for_ms};

/// Name of the [`stealth_patrol`] system (`Gameplay`).
pub const STEALTH_PATROL: &str = "blackout_stealth_patrol";

const CROUCH_ACTION: &str = "Crouch";
const DRONE_PING_INTERVAL_MS: u32 = 2_100;

const COLOR_PATROL: [f32; 3] = [1.0, 0.90, 0.72];
const COLOR_SUSPECT: [f32; 3] = [1.0, 0.44, 0.06];
const COLOR_ALERT: [f32; 3] = [1.0, 0.08, 0.08];
const COLOR_LED_IDLE: [f32; 3] = [1.0, 0.65, 0.14];
const COLOR_LED_OFF: [f32; 3] = [0.15, 0.55, 1.0];

/// Emitted when a [`SecurityCamera`] or [`PatrolDrone`] reaches 100% suspicion and triggers alert!
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlertTriggered {
    /// Camera or drone that spotted the player.
    #[event(entity)]
    pub detector: Entity,
    /// Tick of alert.
    pub tick: Tick,
}

/// Emitted periodically by active [`PatrolDrone`]s to play a 3D spatialized sonar hum so the
/// player can track drones around corners by ear.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DronePing {
    /// Drone emitting the sonar hum.
    #[event(entity)]
    pub drone: Entity,
    /// Tick emitted.
    pub tick: Tick,
}

/// `blackout_stealth_patrol` (`Gameplay`, after `blackout_emp_and_flashlight`): sweeps security
/// camera spotlights, moves patrol drones along corridors, evaluates exact cone + Rapier LoS
/// stealth detection, and updates live `SpotLight` colors/intensities.
pub fn stealth_patrol(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let dt = time.dt();
    let secs = time.elapsed_secs() as f32;

    let extracted = world
        .query::<&MissionState>()
        .iter()
        .any(|(_, s)| s.phase == MissionPhase::Extracted);
    if extracted {
        return;
    }

    let player_info = world
        .query_filtered::<&Transform, With<InputControlled>>()
        .iter()
        .next()
        .map(|(e, t)| (e, t.translation));

    let crouching = world
        .get_resource::<InputFrame>()
        .is_some_and(|f| f.tick == now && f.is_held(CROUCH_ACTION));
    let flashlight_on = world
        .query::<&MissionState>()
        .iter()
        .next()
        .is_some_and(|(_, s)| s.flashlight_on);

    // Visibility multiplier: crouching hides better (0.76x range), flashlight exposes more (1.22x).
    let mut range_mult = 1.0_f32;
    if crouching {
        range_mult *= 0.76;
    }
    if flashlight_on {
        range_mult *= 1.22;
    }

    let mut any_in_light = false;
    let mut peak_suspicion = 0.0_f32;
    let mut new_alerts: Vec<Entity> = Vec::new();
    let mut drone_pings: Vec<Entity> = Vec::new();

    // 1. Update SecurityCameras (sinusoidal sweep + cone LoS detection).
    let cameras: Vec<(Entity, SecurityCamera, Vec3)> = world
        .query::<(&SecurityCamera, &Transform)>()
        .iter()
        .map(|(e, (c, t))| (e, c.clone(), t.translation))
        .collect();

    for (entity, mut cam, pos) in cameras {
        if now < cam.disabled_until {
            set_child_spot_light(world, entity, COLOR_LED_OFF, 0.0);
            set_child_point_light(world, entity, COLOR_LED_OFF, 3.0);
            continue;
        }

        let yaw_deg =
            cam.base_yaw_deg + libm::sinf(secs * cam.sweep_speed + cam.phase) * cam.sweep_deg;
        let rot = Quat::from_rotation_y(yaw_deg.to_radians())
            * Quat::from_rotation_x(cam.pitch_deg.to_radians());
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            tr.rotation = rot;
        }

        let forward = (rot * Vec3::NEG_Z).normalize_or_zero();
        let spotted = player_info.is_some_and(|(player_e, player_pos)| {
            is_player_spotted(
                world,
                pos,
                forward,
                cam.detect_range * range_mult,
                cam.detect_angle_deg,
                player_e,
                player_pos,
                crouching,
            )
        });

        let (spot_color, led_color, triggered) =
            step_detector(&mut cam.suspicion, &mut cam.alerted, spotted, dt);
        if spotted {
            any_in_light = true;
        }
        peak_suspicion = peak_suspicion.max(cam.suspicion);
        if triggered {
            new_alerts.push(entity);
        }

        if let Some(stored) = world.get_mut::<SecurityCamera>(entity) {
            *stored = cam.clone();
        }
        set_child_spot_light(world, entity, spot_color, cam.light_intensity);
        set_child_point_light(world, entity, led_color, 10.0);
    }

    // 2. Update PatrolDrones (corridor waypoint patrol + forward SpotLight + 3D sonar pings).
    let drones: Vec<(Entity, PatrolDrone)> = world
        .query::<&PatrolDrone>()
        .iter()
        .map(|(e, d)| (e, d.clone()))
        .collect();
    let ping_interval = ticks_for_ms(DRONE_PING_INTERVAL_MS, time.rate);

    for (entity, mut drone) in drones {
        if now < drone.disabled_until {
            set_child_spot_light(world, entity, COLOR_LED_OFF, 0.0);
            set_child_point_light(world, entity, COLOR_LED_OFF, 3.0);
            continue;
        }

        let a = Vec3::from_array(drone.point_a);
        let b = Vec3::from_array(drone.point_b);
        let seg = b - a;
        let len = seg.length().max(0.1);
        let cycle_secs = (2.0 * len / drone.speed.max(0.2)).max(0.5);
        let u_raw = (secs / cycle_secs + drone.phase).rem_euclid(1.0);
        // Smooth ping-pong with gentle pause at ends using cosine easing.
        let half_trip = if u_raw < 0.5 {
            u_raw * 2.0
        } else {
            (1.0 - u_raw) * 2.0
        };
        let eased = 0.5 - 0.5 * libm::cosf(half_trip * std::f32::consts::PI);
        let hover = libm::sinf(secs * 3.1 + drone.phase * 6.0) * 0.14;
        let pos = a.lerp(b, eased) + Vec3::Y * hover;

        // Face travel direction smoothly.
        let travel_dir = if u_raw < 0.5 { seg / len } else { -seg / len };
        let yaw = libm::atan2f(-travel_dir.x, -travel_dir.z);
        let rot = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(drone.pitch_deg.to_radians());
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            tr.translation = pos;
            tr.rotation = rot;
        }

        let forward = (rot * Vec3::NEG_Z).normalize_or_zero();
        let spotted = player_info.is_some_and(|(player_e, player_pos)| {
            is_player_spotted(
                world,
                pos,
                forward,
                drone.detect_range * range_mult,
                drone.detect_angle_deg,
                player_e,
                player_pos,
                crouching,
            )
        });

        let (spot_color, led_color, triggered) =
            step_detector(&mut drone.suspicion, &mut drone.alerted, spotted, dt);
        if spotted {
            any_in_light = true;
        }
        peak_suspicion = peak_suspicion.max(drone.suspicion);
        if triggered {
            new_alerts.push(entity);
        }

        if now >= drone.next_ping_tick {
            drone.next_ping_tick = after(now, ping_interval);
            drone_pings.push(entity);
        }

        if let Some(stored) = world.get_mut::<PatrolDrone>(entity) {
            *stored = drone.clone();
        }
        set_child_spot_light(world, entity, spot_color, drone.light_intensity);
        set_child_point_light(world, entity, led_color, 12.0);
    }

    // 3. Update MissionState stealth telemetry and dispatch events.
    let suspicion_pct = (peak_suspicion.clamp(0.0, 100.0) + 0.5) as u32;
    let alert_add = new_alerts.len() as u32;
    for (_, state) in &mut world.query::<&mut MissionState>() {
        state.in_light = any_in_light;
        state.suspicion_pct = suspicion_pct;
        state.alerts = state.alerts.saturating_add(alert_add);
    }
    for detector in new_alerts {
        world.send_event(AlertTriggered {
            detector,
            tick: now,
        });
    }
    for drone in drone_pings {
        world.send_event(DronePing { drone, tick: now });
    }
}

#[allow(clippy::too_many_arguments)]
fn is_player_spotted(
    world: &World,
    origin: Vec3,
    forward: Vec3,
    max_range: f32,
    cone_half_deg: f32,
    player: Entity,
    player_pos: Vec3,
    crouching: bool,
) -> bool {
    let target_y = if crouching { 0.62 } else { 1.05 };
    let target = player_pos + Vec3::Y * target_y;
    let to_player = target - origin;
    let dist = to_player.length();
    if dist < 0.25 || dist > max_range {
        return false;
    }
    let dir = to_player / dist;
    let cos_limit = libm::cosf(cone_half_deg.to_radians());
    if forward.dot(dir) < cos_limit {
        return false;
    }

    // Check unobstructed line of sight against Layer::World cover geometry.
    let Some(physics) = world.get_resource::<PhysicsWorld>() else {
        return true;
    };
    let filter = QueryFilter::from(Layer::World).excluding_entity(player);
    physics
        .raycast(Ray::new(origin, dir), dist - 0.2, &filter)
        .is_none()
}

fn step_detector(
    suspicion: &mut f32,
    alerted: &mut bool,
    spotted: bool,
    dt: f32,
) -> ([f32; 3], [f32; 3], bool) {
    let mut triggered = false;
    if spotted {
        *suspicion = (*suspicion + 88.0 * dt).min(100.0);
        if *suspicion >= 100.0 && !*alerted {
            *alerted = true;
            triggered = true;
        }
    } else {
        *suspicion = (*suspicion - 34.0 * dt).max(0.0);
        if *suspicion < 25.0 {
            *alerted = false;
        }
    }

    let (spot_color, led_color) = if *alerted || *suspicion >= 85.0 {
        (COLOR_ALERT, COLOR_ALERT)
    } else if *suspicion >= 20.0 {
        (COLOR_SUSPECT, COLOR_SUSPECT)
    } else {
        (COLOR_PATROL, COLOR_LED_IDLE)
    };
    (spot_color, led_color, triggered)
}
