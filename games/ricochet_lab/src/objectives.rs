//! Test chamber lifecycle, energy core targets, weighted pressure plates, reset (`R`) and
//! solve/grade evaluation for Ricochet Lab.

use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, World};
use ferro_input::{InputControlled, InputFrame, ViewAngles};
use ferro_physics::{BodyVelocity, MoveState, PhysicsConfig};
use ferro_scene::{Attachment, PointLight};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{
    ChamberConfig, ChamberPhase, ChamberState, LabGrade, LabProp, LabTarget, OrbLauncher,
    PressurePlate, RicochetOrb,
};
use crate::physics_lab::{stow_orb, trigger_child_burst};
use crate::ticks::elapsed_secs;

/// Name of the [`lab_init`] system (`PreUpdate`).
pub const LAB_INIT: &str = "lab_init";
/// Name of the [`lab_flow`] system (`Gameplay`).
pub const LAB_FLOW: &str = "lab_flow";

/// Action that resets the entire physics chamber (`R`).
pub const RESTART_ACTION: &str = "Restart";

const COLOR_TARGET_IDLE: [f32; 3] = [1.0, 0.56, 0.12];
const COLOR_PLATE_IDLE: [f32; 3] = [1.0, 0.42, 0.10];
const COLOR_ACTIVATED: [f32; 3] = [0.10, 1.0, 0.48];

/// Emitted when an energy core [`LabTarget`] is activated by a bouncing orb or toppled prop.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetActivated {
    /// Target entity activated.
    #[event(entity)]
    pub target: Entity,
    /// `true` if activated by a [`RicochetOrb`], `false` if activated by a falling [`LabProp`].
    pub by_orb: bool,
    /// Bounce count of the orb that activated the target (`0` for prop activations).
    pub bounces: u32,
    /// Tick activated.
    pub tick: Tick,
}

/// Emitted when a dynamic [`LabProp`] lands on and latches a [`PressurePlate`].
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlatePressed {
    /// Pressure plate entity latched.
    #[event(entity)]
    pub plate: Entity,
    /// Prop entity that pressed the plate.
    pub prop: Entity,
    /// Tick latched.
    pub tick: Tick,
}

/// Emitted when the player resets the chamber (`R`).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChamberReset {
    /// Player entity who triggered reset.
    #[event(by)]
    pub by: Entity,
    /// Chamber entity reset.
    #[event(entity)]
    pub chamber: Entity,
    /// Tick reset.
    pub tick: Tick,
}

/// Emitted once every target and pressure plate in the chamber has been activated.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChamberSolved {
    /// Chamber entity solved.
    #[event(entity)]
    pub chamber: Entity,
    /// Total ricochet orbs launched.
    pub orbs_fired: u32,
    /// Total force impulses fired.
    pub impulses_fired: u32,
    /// Total ricochet bounces registered.
    pub total_bounces: u32,
    /// Elapsed solve time in seconds.
    pub elapsed_secs: f32,
    /// Grade awarded for shot efficiency.
    pub grade: LabGrade,
    /// Tick solved.
    pub tick: Tick,
}

/// `lab_init` (`PreUpdate`): captures authored home transforms on [`LabProp`]s and
/// [`LabTarget`]s, stows pooled [`RicochetOrb`]s underground, and initializes [`ChamberState`].
pub fn lab_init(world: &mut World) {
    let now = world.resource::<SimTime>().tick;

    // 1. Capture authored home pose for every LabProp before physics moves anything.
    let uninit_props: Vec<(Entity, Vec3, Quat)> = world
        .query::<(&LabProp, &Transform)>()
        .iter()
        .filter(|(_, (p, _))| !p.initialized)
        .map(|(e, (_, t))| (e, t.translation, t.rotation))
        .collect();
    for (entity, pos, rot) in uninit_props {
        if let Some(prop) = world.get_mut::<LabProp>(entity) {
            prop.home_pos = pos.to_array();
            prop.home_rot = rot.to_array();
            prop.initialized = true;
        }
    }

    // 2. Capture authored home position for every LabTarget.
    let uninit_targets: Vec<(Entity, Vec3)> = world
        .query::<(&LabTarget, &Transform)>()
        .iter()
        .filter(|(_, (target, _))| target.home == [0.0; 3])
        .map(|(e, (_, t))| (e, t.translation))
        .collect();
    for (entity, pos) in uninit_targets {
        if let Some(target) = world.get_mut::<LabTarget>(entity) {
            target.home = pos.to_array();
        }
    }

    // 3. Initialize ChamberState once on the ChamberConfig entity, stowing pooled orbs cleanly.
    let need_state: Vec<Entity> = world
        .query::<&ChamberConfig>()
        .entities()
        .into_iter()
        .filter(|&e| !world.contains::<ChamberState>(e))
        .collect();
    if need_state.is_empty() {
        return;
    }

    let pooled_orbs: Vec<(Entity, u32)> = world
        .query::<&RicochetOrb>()
        .iter()
        .filter(|(_, o)| !o.active)
        .map(|(e, o)| (e, o.slot))
        .collect();
    for (orb, slot) in pooled_orbs {
        stow_orb(world, orb, slot);
    }

    let targets_total = world.query::<&LabTarget>().entities().len() as u32;
    let plates_total = world.query::<&PressurePlate>().entities().len() as u32;
    let objectives_total = targets_total.saturating_add(plates_total);

    for chamber in need_state {
        let _ = world.insert(
            chamber,
            ChamberState {
                phase: ChamberPhase::Active,
                orbs_fired: 0,
                impulses_fired: 0,
                total_bounces: 0,
                max_orb_bounces: 0,
                objectives_done: 0,
                objectives_total,
                low_gravity: false,
                resets: 0,
                started_tick: now,
                finished_tick: None,
                next_orb_slot: 0,
                grade: LabGrade::None,
            },
        );
    }
}

/// `lab_flow` (`Gameplay`, after `lab_orb_and_zones`): handles full physics chamber resets (`R`),
/// animates energy core targets, detects orb/prop activations and pressure plate latches, and
/// transitions the chamber to [`ChamberPhase::Solved`].
pub fn lab_flow(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let secs = time.elapsed_secs() as f32;

    let Some(chamber) = world.query::<&ChamberState>().entities().into_iter().next() else {
        return;
    };
    let Some(cfg) = world.get::<ChamberConfig>(chamber).map(|c| c.clone()) else {
        return;
    };

    // 1. Quick full-chamber physics reset (`R`).
    let restart_pressed = world
        .get_resource::<InputFrame>()
        .is_some_and(|f| f.tick == now && f.is_pressed(RESTART_ACTION));
    if restart_pressed {
        reset_chamber(world, chamber, &cfg, now);
        return;
    }

    let Some(state) = world.get::<ChamberState>(chamber).map(|s| s.clone()) else {
        return;
    };
    if state.phase == ChamberPhase::Solved {
        return;
    }

    // 2. Animate targets (gentle hover + rotation).
    let targets: Vec<(Entity, LabTarget)> = world
        .query::<&LabTarget>()
        .iter()
        .map(|(e, t)| (e, t.clone()))
        .collect();
    for (idx, (entity, target)) in targets.iter().enumerate() {
        let phase = secs * 2.4 + idx as f32 * 1.1;
        let bob = libm::sinf(phase) * if target.activated { 0.04 } else { 0.14 };
        let spin = secs * if target.activated { 0.6 } else { 1.8 };
        if let Some(tr) = world.get_mut::<Transform>(*entity) {
            tr.translation = Vec3::new(target.home[0], target.home[1] + bob, target.home[2]);
            tr.rotation = Quat::from_rotation_y(spin);
        }
    }

    // 3. Snapshot active orbs and dynamic props for deterministic objective detection.
    let active_orbs: Vec<(Vec3, u32)> = world
        .query::<(&RicochetOrb, &Transform)>()
        .iter()
        .filter(|(_, (o, _))| o.active)
        .map(|(_, (o, t))| (t.translation, o.bounces))
        .collect();

    let props: Vec<(Entity, Vec3, Vec3, f32)> = world
        .query::<(&LabProp, &Transform)>()
        .iter()
        .map(|(e, (p, t))| {
            let speed = world
                .get::<BodyVelocity>(e)
                .map_or(0.0, |v| v.linear.length());
            (e, t.translation, Vec3::from_array(p.home_pos), speed)
        })
        .collect();

    // 4. Evaluate unactivated Energy Core LabTargets.
    for (entity, target) in &targets {
        if target.activated {
            continue;
        }
        let target_pos = Vec3::from_array(target.home);
        let mut hit: Option<(bool, u32)> = None;

        for &(orb_pos, bounces) in &active_orbs {
            if bounces >= target.require_bounces && (orb_pos - target_pos).length() <= target.radius
            {
                hit = Some((true, bounces));
                break;
            }
        }
        if hit.is_none() && target.require_bounces == 0 {
            let prop_radius = target.radius + 0.42;
            for &(_, prop_pos, prop_home, speed) in &props {
                let moved = (prop_pos - prop_home).length();
                if (prop_pos - target_pos).length() <= prop_radius && (moved > 0.25 || speed > 1.0)
                {
                    hit = Some((false, 0));
                    break;
                }
            }
        }

        if let Some((by_orb, bounces)) = hit {
            if let Some(stored) = world.get_mut::<LabTarget>(*entity) {
                stored.activated = true;
            }
            set_child_light_style(
                world,
                *entity,
                COLOR_ACTIVATED,
                target.light_intensity * 1.5,
            );
            trigger_child_burst(world, *entity, secs, now.0 as u32);
            world.send_event(TargetActivated {
                target: *entity,
                by_orb,
                bounces,
                tick: now,
            });
        }
    }

    // 5. Evaluate unactivated PressurePlates.
    let plates: Vec<(Entity, PressurePlate, Vec3)> = world
        .query::<(&PressurePlate, &Transform)>()
        .iter()
        .filter(|(_, (p, _))| !p.activated)
        .map(|(e, (p, t))| (e, p.clone(), t.translation))
        .collect();
    for (plate_entity, plate, plate_pos) in plates {
        let half = Vec3::from_array(plate.half_extents);
        let pressed_by = props.iter().find_map(|&(prop_entity, prop_pos, _, _)| {
            if (prop_pos.x - plate_pos.x).abs() <= half.x
                && (prop_pos.y - plate_pos.y).abs() <= half.y
                && (prop_pos.z - plate_pos.z).abs() <= half.z
            {
                Some(prop_entity)
            } else {
                None
            }
        });
        if let Some(prop) = pressed_by {
            if let Some(stored) = world.get_mut::<PressurePlate>(plate_entity) {
                stored.activated = true;
            }
            set_child_light_style(
                world,
                plate_entity,
                COLOR_ACTIVATED,
                plate.light_intensity * 1.6,
            );
            trigger_child_burst(world, plate_entity, secs, (now.0 as u32).wrapping_add(17));
            world.send_event(PlatePressed {
                plate: plate_entity,
                prop,
                tick: now,
            });
        }
    }

    // 6. Recompute completion and check for ChamberSolved.
    let targets_done = world
        .query::<&LabTarget>()
        .iter()
        .filter(|(_, t)| t.activated)
        .count() as u32;
    let plates_done = world
        .query::<&PressurePlate>()
        .iter()
        .filter(|(_, p)| p.activated)
        .count() as u32;
    let objectives_done = targets_done.saturating_add(plates_done);

    let mut solved_event: Option<ChamberSolved> = None;
    if let Some(st) = world.get_mut::<ChamberState>(chamber) {
        st.objectives_done = objectives_done;
        if st.objectives_total > 0 && objectives_done >= st.objectives_total {
            let total_actions = st.orbs_fired.saturating_add(st.impulses_fired);
            let grade = cfg.grade_for(total_actions);
            st.phase = ChamberPhase::Solved;
            st.finished_tick = Some(now);
            st.grade = grade;
            solved_event = Some(ChamberSolved {
                chamber,
                orbs_fired: st.orbs_fired,
                impulses_fired: st.impulses_fired,
                total_bounces: st.total_bounces,
                elapsed_secs: elapsed_secs(st.started_tick, now, time.rate),
                grade,
                tick: now,
            });
        }
    }
    if let Some(ev) = solved_event {
        world.send_event(ev);
    }
}

/// Restores every dynamic prop, pooled orb, target, pressure plate, gravity and player pose.
pub fn reset_chamber(world: &mut World, chamber: Entity, cfg: &ChamberConfig, now: Tick) {
    // Restore every LabProp to its exact tick-0 pose with zero velocity.
    let props: Vec<(Entity, [f32; 3], [f32; 4])> = world
        .query::<&LabProp>()
        .iter()
        .map(|(e, p)| (e, p.home_pos, p.home_rot))
        .collect();
    for (entity, home_pos, home_rot) in props {
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            tr.translation = Vec3::from_array(home_pos);
            tr.rotation = Quat::from_array(home_rot);
        }
        let _ = world.insert(entity, BodyVelocity::default());
    }

    // Stow every RicochetOrb.
    let orbs: Vec<(Entity, u32)> = world
        .query::<&RicochetOrb>()
        .iter()
        .map(|(e, o)| (e, o.slot))
        .collect();
    for (orb, slot) in orbs {
        stow_orb(world, orb, slot);
    }

    // Reset all LabTargets.
    let targets: Vec<(Entity, [f32; 3], f32)> = world
        .query::<&LabTarget>()
        .iter()
        .map(|(e, t)| (e, t.home, t.light_intensity))
        .collect();
    for (entity, home, intensity) in targets {
        if let Some(t) = world.get_mut::<LabTarget>(entity) {
            t.activated = false;
        }
        if let Some(tr) = world.get_mut::<Transform>(entity) {
            tr.translation = Vec3::from_array(home);
            tr.rotation = Quat::IDENTITY;
        }
        set_child_light_style(world, entity, COLOR_TARGET_IDLE, intensity);
    }

    // Reset all PressurePlates.
    let plates: Vec<(Entity, f32)> = world
        .query::<&PressurePlate>()
        .iter()
        .map(|(e, p)| (e, p.light_intensity))
        .collect();
    for (entity, intensity) in plates {
        if let Some(p) = world.get_mut::<PressurePlate>(entity) {
            p.activated = false;
        }
        set_child_light_style(world, entity, COLOR_PLATE_IDLE, intensity);
    }

    // Reset chamber gravity to Earth standard.
    if let Some(mut pcfg) = world.get_resource_mut::<PhysicsConfig>() {
        pcfg.gravity = Vec3::new(0.0, -9.81, 0.0);
    }

    // Reset player position, look angles, velocity and launcher cooldowns.
    let players: Vec<Entity> = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities();
    let mut reset_by = chamber;
    for player in players {
        reset_by = player;
        if let Some(tr) = world.get_mut::<Transform>(player) {
            tr.translation = Vec3::from_array(cfg.start_pos);
        }
        if let Some(view) = world.get_mut::<ViewAngles>(player) {
            view.yaw = cfg.start_yaw_deg;
            view.pitch = 0.0;
        }
        let _ = world.insert(player, MoveState::default());
        if let Some(l) = world.get_mut::<OrbLauncher>(player) {
            l.orb_ready_at = Tick(0);
            l.impulse_ready_at = Tick(0);
        }
    }

    if let Some(st) = world.get_mut::<ChamberState>(chamber) {
        st.phase = ChamberPhase::Active;
        st.orbs_fired = 0;
        st.impulses_fired = 0;
        st.total_bounces = 0;
        st.max_orb_bounces = 0;
        st.objectives_done = 0;
        st.low_gravity = false;
        st.resets = st.resets.saturating_add(1);
        st.started_tick = now;
        st.finished_tick = None;
        st.next_orb_slot = 0;
        st.grade = LabGrade::None;
    }

    world.send_event(ChamberReset {
        by: reset_by,
        chamber,
        tick: now,
    });
}

fn set_child_light_style(world: &mut World, parent: Entity, color: [f32; 3], intensity: f32) {
    if let Some(light) = world.get_mut::<PointLight>(parent) {
        light.color = color;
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
            light.color = color;
            light.intensity = intensity;
        }
    }
}
