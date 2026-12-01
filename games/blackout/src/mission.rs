//! Mission lifecycle, terminal hacking (`E`), kinematic vault door opening, extraction zone
//! completion and full stealth mission reset (`R`).

use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::{InputControlled, InputFrame, ViewAngles};
use ferro_physics::{Hitboxes, MoveState};
use ferro_scene::{Highlight, SpotLight};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{
    EmpPistol, ExtractionZone, Flashlight, HackTerminal, MissionConfig, MissionPhase, MissionState,
    PatrolDrone, SecurityCamera, SecurityCore, StealthRating, VaultDoor,
};
use crate::emp::{set_child_point_light, set_core_crystal_visible, trigger_child_burst};
use crate::ticks::elapsed_secs;

/// Name of the [`mission_init`] system (`PreUpdate`).
pub const MISSION_INIT: &str = "blackout_mission_init";
/// Name of the [`mission_flow`] system (`Gameplay`).
pub const MISSION_FLOW: &str = "blackout_mission_flow";

/// Action that hacks nearby security terminals (`E`).
pub const INTERACT_ACTION: &str = "Interact";
/// Action that resets the entire infiltration mission (`R`).
pub const RESTART_ACTION: &str = "Restart";

const COLOR_OBJECTIVE_IDLE: [f32; 3] = [0.05, 0.80, 1.0];
const COLOR_OBJECTIVE_DONE: [f32; 3] = [0.08, 1.0, 0.48];

/// Emitted when the player hacks a [`HackTerminal`] with `E`.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalHacked {
    /// Player entity.
    #[event(by)]
    pub by: Entity,
    /// Terminal entity hacked.
    #[event(entity)]
    pub terminal: Entity,
    /// EMP charges added.
    pub emp_refill: u32,
    /// Tick hacked.
    pub tick: Tick,
}

/// Emitted when all terminals and security cores are cleared and the [`VaultDoor`] unlocks.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VaultUnlocked {
    /// Door entity unlocked.
    #[event(entity)]
    pub door: Entity,
    /// Tick unlocked.
    pub tick: Tick,
}

/// Emitted when the player reaches the [`ExtractionZone`] after unlocking the vault.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissionExtracted {
    /// Mission entity.
    #[event(entity)]
    pub mission: Entity,
    /// Total alerts triggered.
    pub alerts: u32,
    /// EMP disables performed.
    pub emp_disables: u32,
    /// Elapsed infiltration time in seconds.
    pub elapsed_secs: f32,
    /// Final stealth rating (`Ghost` / `Shadow` / `Detected`).
    pub rating: StealthRating,
    /// Tick extracted.
    pub tick: Tick,
}

/// Emitted when the player resets the stealth sector (`R`).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissionReset {
    /// Player entity.
    #[event(by)]
    pub by: Entity,
    /// Mission entity.
    #[event(entity)]
    pub mission: Entity,
    /// Tick reset.
    pub tick: Tick,
}

/// `blackout_mission_init` (`PreUpdate`): initializes [`MissionState`], captures [`VaultDoor`]
/// closed positions and [`SecurityCore`] home coordinates.
pub fn mission_init(world: &mut World) {
    let now = world.resource::<SimTime>().tick;

    let uninit_doors: Vec<(Entity, Vec3)> = world
        .query::<(&VaultDoor, &Transform)>()
        .iter()
        .filter(|(_, (d, _))| !d.initialized)
        .map(|(e, (_, t))| (e, t.translation))
        .collect();
    for (entity, pos) in uninit_doors {
        if let Some(door) = world.get_mut::<VaultDoor>(entity) {
            door.closed_pos = pos.to_array();
            door.initialized = true;
        }
    }

    let uninit_cores: Vec<(Entity, Vec3)> = world
        .query::<(&SecurityCore, &Transform)>()
        .iter()
        .filter(|(_, (c, _))| c.home == [0.0; 3])
        .map(|(e, (_, t))| (e, t.translation))
        .collect();
    for (entity, pos) in uninit_cores {
        if let Some(core) = world.get_mut::<SecurityCore>(entity) {
            core.home = pos.to_array();
        }
    }

    let need_state: Vec<Entity> = world
        .query::<&MissionConfig>()
        .entities()
        .into_iter()
        .filter(|&e| !world.contains::<MissionState>(e))
        .collect();
    if need_state.is_empty() {
        return;
    }

    let terminals = world.query::<&HackTerminal>().entities().len() as u32;
    let cores = world.query::<&SecurityCore>().entities().len() as u32;
    let objectives_total = terminals.saturating_add(cores);

    for mission in need_state {
        let _ = world.insert(
            mission,
            MissionState {
                phase: MissionPhase::Infiltrating,
                objectives_done: 0,
                objectives_total,
                terminals_hacked: 0,
                cores_destroyed: 0,
                emp_disables: 0,
                alerts: 0,
                suspicion_pct: 0,
                in_light: false,
                near_terminal: false,
                flashlight_on: false,
                door_open: false,
                resets: 0,
                started_tick: now,
                finished_tick: None,
                rating: StealthRating::None,
            },
        );
    }
}

/// `blackout_mission_flow` (`Gameplay`, after `blackout_stealth_patrol`): handles terminal
/// hacking (`E`), vault door unlocking & sliding, extraction zone detection and quick reset (`R`).
pub fn mission_flow(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let dt = time.dt();
    let secs = time.elapsed_secs() as f32;

    let Some(mission) = world.query::<&MissionState>().entities().into_iter().next() else {
        return;
    };
    let Some(cfg) = world.get::<MissionConfig>(mission).map(|c| c.clone()) else {
        return;
    };

    // 1. Quick restart (`R`) for retrying a Ghost run.
    let restart_pressed = world
        .get_resource::<InputFrame>()
        .is_some_and(|f| f.tick == now && f.is_pressed(RESTART_ACTION));
    if restart_pressed {
        reset_mission(world, mission, &cfg, now);
        return;
    }

    let Some(state) = world.get::<MissionState>(mission).map(|s| s.clone()) else {
        return;
    };
    if state.phase == MissionPhase::Extracted {
        return;
    }

    let player_info = world
        .query_filtered::<&Transform, With<InputControlled>>()
        .iter()
        .next()
        .map(|(e, t)| (e, t.translation));

    // 2. Check proximity to unhacked HackTerminals and handle `Interact` (`E`).
    let interact_pressed = world
        .get_resource::<InputFrame>()
        .is_some_and(|f| f.tick == now && f.is_pressed(INTERACT_ACTION));

    let mut near_terminal = false;
    if let Some((player_entity, player_pos)) = player_info {
        let terminals: Vec<(Entity, HackTerminal, Vec3)> = world
            .query::<(&HackTerminal, &Transform)>()
            .iter()
            .filter(|(_, (t, _))| !t.hacked)
            .map(|(e, (t, tr))| (e, t.clone(), tr.translation))
            .collect();

        let closest = terminals.into_iter().find(|(_, t, pos)| {
            let delta = *pos - player_pos;
            Vec3::new(delta.x, 0.0, delta.z).length() <= t.interact_radius && delta.y.abs() <= 2.2
        });

        if let Some((term_entity, term, _)) = closest {
            near_terminal = true;
            if interact_pressed {
                if let Some(stored) = world.get_mut::<HackTerminal>(term_entity) {
                    stored.hacked = true;
                }
                set_child_point_light(
                    world,
                    term_entity,
                    COLOR_OBJECTIVE_DONE,
                    term.light_intensity * 1.4,
                );
                trigger_child_burst(world, term_entity, secs, now.0 as u32);
                if let Some(pistol) = world.get_mut::<EmpPistol>(player_entity) {
                    pistol.charges = pistol
                        .charges
                        .saturating_add(term.emp_refill)
                        .min(pistol.max_charges);
                }
                for (_, st) in &mut world.query::<&mut MissionState>() {
                    st.terminals_hacked = st.terminals_hacked.saturating_add(1);
                }
                world.send_event(TerminalHacked {
                    by: player_entity,
                    terminal: term_entity,
                    emp_refill: term.emp_refill,
                    tick: now,
                });
            }
        }
    }

    // 3. Recompute objective completion and unlock VaultDoors when all cleared.
    let terminals_done = world
        .query::<&HackTerminal>()
        .iter()
        .filter(|(_, t)| t.hacked)
        .count() as u32;
    let cores_done = world
        .query::<&SecurityCore>()
        .iter()
        .filter(|(_, c)| c.destroyed)
        .count() as u32;
    let objectives_done = terminals_done.saturating_add(cores_done);
    let all_cleared = state.objectives_total > 0 && objectives_done >= state.objectives_total;

    let mut unlocked_doors: Vec<Entity> = Vec::new();
    let doors: Vec<(Entity, VaultDoor)> = world
        .query::<&VaultDoor>()
        .iter()
        .map(|(e, d)| (e, d.clone()))
        .collect();
    for (door_entity, mut door) in doors {
        if all_cleared && !door.open {
            door.open = true;
            unlocked_doors.push(door_entity);
        }
        if door.open && door.progress < 1.0 {
            door.progress = (door.progress + door.slide_speed * dt).min(1.0);
            let closed = Vec3::from_array(door.closed_pos);
            let offset = Vec3::from_array(door.open_offset);
            if let Some(tr) = world.get_mut::<Transform>(door_entity) {
                tr.translation = closed + offset * door.progress;
            }
        }
        if let Some(stored) = world.get_mut::<VaultDoor>(door_entity) {
            *stored = door;
        }
    }
    for door in &unlocked_doors {
        set_child_point_light(world, *door, COLOR_OBJECTIVE_DONE, 20.0);
        world.send_event(VaultUnlocked {
            door: *door,
            tick: now,
        });
    }

    // 4. Check ExtractionZone once vault is unlocked.
    let mut extracted_now = false;
    if all_cleared && let Some((_, player_pos)) = player_info {
        let zones: Vec<(Vec3, ExtractionZone)> = world
            .query::<(&Transform, &ExtractionZone)>()
            .iter()
            .map(|(_, (t, z))| (t.translation, *z))
            .collect();
        for (zpos, zone) in zones {
            let half = Vec3::from_array(zone.half_extents);
            if (player_pos.x - zpos.x).abs() <= half.x
                && (player_pos.y - zpos.y).abs() <= half.y
                && (player_pos.z - zpos.z).abs() <= half.z
            {
                extracted_now = true;
                break;
            }
        }
    }

    // 5. Commit MissionState and emit MissionExtracted if done.
    let mut extracted_event: Option<MissionExtracted> = None;
    if let Some(st) = world.get_mut::<MissionState>(mission) {
        st.near_terminal = near_terminal;
        st.objectives_done = objectives_done;
        st.door_open = all_cleared;
        if extracted_now {
            let rating = MissionConfig::rating_for(st.alerts);
            st.phase = MissionPhase::Extracted;
            st.finished_tick = Some(now);
            st.rating = rating;
            extracted_event = Some(MissionExtracted {
                mission,
                alerts: st.alerts,
                emp_disables: st.emp_disables,
                elapsed_secs: elapsed_secs(st.started_tick, now, time.rate),
                rating,
                tick: now,
            });
        }
    }
    if let Some(ev) = extracted_event {
        world.send_event(ev);
    }
}

/// Resets terminals, cores, cameras, drones, vault door, player pose and EMP charges (`R`).
pub fn reset_mission(world: &mut World, mission: Entity, cfg: &MissionConfig, now: Tick) {
    // Reset terminals.
    let terms: Vec<(Entity, f32)> = world
        .query::<&HackTerminal>()
        .iter()
        .map(|(e, t)| (e, t.light_intensity))
        .collect();
    for (entity, intensity) in terms {
        if let Some(t) = world.get_mut::<HackTerminal>(entity) {
            t.hacked = false;
        }
        set_child_point_light(world, entity, COLOR_OBJECTIVE_IDLE, intensity);
    }

    // Reset cores.
    let cores: Vec<(Entity, f32, Option<Hitboxes>, Option<Highlight>)> = world
        .query::<&SecurityCore>()
        .iter()
        .map(|(e, c)| {
            (
                e,
                c.light_intensity,
                c.saved_hitboxes.clone(),
                c.saved_highlight,
            )
        })
        .collect();
    for (entity, intensity, hitboxes, highlight) in cores {
        if let Some(c) = world.get_mut::<SecurityCore>(entity) {
            c.destroyed = false;
        }
        if let Some(hb) = hitboxes {
            let _ = world.insert(entity, hb);
        }
        if let Some(hl) = highlight {
            let _ = world.insert(entity, hl);
        }
        set_core_crystal_visible(world, entity, true);
        set_child_point_light(world, entity, [1.0, 0.36, 0.10], intensity);
    }

    // Reset cameras and drones.
    for (_, cam) in &mut world.query::<&mut SecurityCamera>() {
        cam.suspicion = 0.0;
        cam.alerted = false;
        cam.disabled_until = Tick(0);
    }
    for (_, drone) in &mut world.query::<&mut PatrolDrone>() {
        drone.suspicion = 0.0;
        drone.alerted = false;
        drone.disabled_until = Tick(0);
    }

    // Close vault doors.
    let doors: Vec<(Entity, [f32; 3])> = world
        .query::<&VaultDoor>()
        .iter()
        .map(|(e, d)| (e, d.closed_pos))
        .collect();
    for (entity, closed) in doors {
        if let Some(d) = world.get_mut::<VaultDoor>(entity) {
            d.open = false;
            d.progress = 0.0;
        }
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            tr.translation = Vec3::from_array(closed);
        }
        set_child_point_light(world, entity, [1.0, 0.14, 0.14], 16.0);
    }

    // Turn off flashlight.
    let flashlights: Vec<Entity> = world.query::<&Flashlight>().entities();
    for fl in flashlights {
        if let Some(f) = world.get_mut::<Flashlight>(fl) {
            f.on = false;
        }
        if let Some(spot) = world.get_mut::<SpotLight>(fl) {
            spot.intensity = 0.0;
        }
    }

    // Reset player pose, velocity and EMP charges.
    let players: Vec<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities();
    let mut by = mission;
    for player in players {
        by = player;
        if let Some(tr) = world.get_mut::<Transform>(player) {
            tr.translation = Vec3::from_array(cfg.start_pos);
        }
        if let Some(view) = world.get_mut::<ViewAngles>(player) {
            view.yaw = cfg.start_yaw_deg;
            view.pitch = 0.0;
        }
        let _ = world.insert(player, MoveState::default());
        if let Some(pistol) = world.get_mut::<EmpPistol>(player) {
            pistol.charges = 6_u32.min(pistol.max_charges);
            pistol.next_fire = Tick(0);
        }
    }

    if let Some(st) = world.get_mut::<MissionState>(mission) {
        st.phase = MissionPhase::Infiltrating;
        st.objectives_done = 0;
        st.terminals_hacked = 0;
        st.cores_destroyed = 0;
        st.emp_disables = 0;
        st.alerts = 0;
        st.suspicion_pct = 0;
        st.in_light = false;
        st.near_terminal = false;
        st.flashlight_on = false;
        st.door_open = false;
        st.resets = st.resets.saturating_add(1);
        st.started_tick = now;
        st.finished_tick = None;
        st.rating = StealthRating::None;
    }

    world.send_event(MissionReset {
        by,
        mission,
        tick: now,
    });
}
