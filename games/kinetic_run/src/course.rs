//! Speedrun course orchestration: start line trigger, intermediate checkpoint splits,
//! out-of-bounds fall recovery, instant quick-restart (`R`), speedometer and finish medals.

use ferro_core::math::Vec3;
use ferro_core::{SimTime, Tick, Transform};
use ferro_ecs::{Entity, Event, With, Without, World};
use ferro_input::{InputControlled, InputFrame, ViewAngles};
use ferro_physics::MoveState;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::components::{
    AirDash, Checkpoint, CourseConfig, CoursePhase, CourseState, CourseTarget, Medal, TargetGate,
    WallRunState,
};
use crate::targets::{reset_targets_and_gates, trigger_child_burst};
use crate::ticks::elapsed_ms;

/// Name of the [`course_init`] system (`PreUpdate`).
pub const COURSE_INIT: &str = "kinetic_course_init";

/// Name of the [`course_flow`] system (`Gameplay`).
pub const COURSE_FLOW: &str = "kinetic_course_flow";

/// Action name for instant quick-restart (`R`).
pub const RESTART_ACTION: &str = "Restart";

/// Emitted when the runner crosses the start line and the timer begins.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunStarted {
    /// Course entity.
    #[event(entity)]
    pub course: Entity,
    /// Tick started.
    pub tick: Tick,
}

/// Emitted when the runner crosses an intermediate checkpoint split.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckpointReached {
    /// Player entity.
    #[event(by)]
    pub by: Entity,
    /// Checkpoint entity.
    #[event(entity)]
    pub checkpoint: Entity,
    /// 1-based checkpoint index.
    pub index: u32,
    /// Net split time in milliseconds.
    pub split_ms: u32,
    /// Tick crossed.
    pub tick: Tick,
}

/// Emitted when the runner falls below `fall_y` and snaps back to their latest checkpoint.
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayerRespawned {
    /// Player entity recovered.
    #[event(by)]
    pub by: Entity,
    /// Checkpoint index recovered to.
    pub checkpoint: u32,
    /// Tick of recovery.
    pub tick: Tick,
}

/// Emitted when the runner triggers a quick-restart (`R`).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunRestarted {
    /// Player entity reset.
    #[event(by)]
    pub by: Entity,
    /// Tick reset.
    pub tick: Tick,
}

/// Emitted when the runner crosses the finish arch (opens `ui/results.ron`).
#[derive(Event, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunFinished {
    /// Course entity.
    #[event(entity)]
    pub course: Entity,
    /// Final net time in milliseconds.
    pub net_ms: u32,
    /// Raw time in milliseconds.
    pub raw_ms: u32,
    /// Bonus time shaved off in milliseconds.
    pub bonus_ms: u32,
    /// Earned medal.
    pub medal: Medal,
    /// Tick finished.
    pub tick: Tick,
}

/// `kinetic_course_init` (`PreUpdate`): initializes `CourseState`, `WallRunState`, target home
/// positions and gate closed positions once when a scene loads.
pub fn course_init(world: &mut World) {
    let now = world.resource::<SimTime>().tick;

    // Ensure every input-controlled player has WallRunState.
    let players_no_wr: Vec<Entity> = world
        .query_filtered::<&InputControlled, Without<WallRunState>>()
        .entities();
    for entity in players_no_wr {
        let _ = world.insert(entity, WallRunState::default());
    }

    // Record default home on CourseTargets whose home is zeroed.
    let targets: Vec<(Entity, Vec3)> = world
        .query::<(&CourseTarget, &Transform)>()
        .iter()
        .filter(|(_, (t, _))| t.home == [0.0, 0.0, 0.0])
        .map(|(entity, (_, tr))| (entity, tr.translation))
        .collect();
    for (entity, pos) in targets {
        if let Some(t) = world.get_mut::<CourseTarget>(entity) {
            t.home = pos.to_array();
        }
    }

    // Record default closed_pos on TargetGates whose closed_pos is zeroed.
    let gates: Vec<(Entity, Vec3)> = world
        .query::<(&TargetGate, &Transform)>()
        .iter()
        .filter(|(_, (g, _))| g.closed_pos == [0.0, 0.0, 0.0])
        .map(|(entity, (_, tr))| (entity, tr.translation))
        .collect();
    for (entity, pos) in gates {
        if let Some(g) = world.get_mut::<TargetGate>(entity) {
            g.closed_pos = pos.to_array();
        }
    }

    // Create CourseState for any CourseConfig without one.
    let total_targets = world.query::<&CourseTarget>().iter().count() as u32;
    let new_courses: Vec<(Entity, CourseConfig)> = world
        .query_filtered::<&CourseConfig, Without<CourseState>>()
        .iter()
        .map(|(entity, cfg)| (entity, cfg.clone()))
        .collect();
    for (entity, cfg) in new_courses {
        let _ = world.insert(
            entity,
            CourseState {
                phase: CoursePhase::Ready,
                start_tick: now,
                finish_tick: None,
                raw_ms: 0,
                bonus_ms: 0,
                net_ms: 0,
                targets_hit: 0,
                targets_total: total_targets,
                checkpoint_index: 0,
                checkpoint_pos: cfg.start_pos,
                checkpoint_yaw_deg: cfg.start_yaw_deg,
                falls: 0,
                restarts: 0,
                speed_mps: 0.0,
                peak_speed_mps: 0.0,
                medal: Medal::None,
                splits_ms: Vec::new(),
            },
        );
    }
}

/// `kinetic_course_flow` (`Gameplay`, after `kinetic_targets_and_gates`): updates speedometer,
/// quick-restart (`R`), start/checkpoint/finish volumes and out-of-bounds fall recovery.
pub fn course_flow(world: &mut World) {
    let time = *world.resource::<SimTime>();
    let now = time.tick;
    let secs = time.elapsed_secs() as f32;

    let Some(player) = world
        .query_filtered::<&InputControlled, With<InputControlled>>()
        .entities()
        .into_iter()
        .next()
    else {
        return;
    };

    let courses: Vec<(Entity, CourseConfig, CourseState)> = world
        .query::<(&CourseConfig, &CourseState)>()
        .iter()
        .map(|(entity, (cfg, state))| (entity, cfg.clone(), state.clone()))
        .collect();

    let restart_pressed = world
        .get_resource::<InputFrame>()
        .is_some_and(|frame| frame.tick == now && frame.is_pressed(RESTART_ACTION));

    for (course_entity, cfg, mut state) in courses {
        if state.phase == CoursePhase::Finished {
            continue;
        }

        // Quick-restart (`R`) instantly resets the entire attempt cleanly.
        if restart_pressed {
            state.phase = CoursePhase::Ready;
            state.start_tick = now;
            state.finish_tick = None;
            state.raw_ms = 0;
            state.bonus_ms = 0;
            state.net_ms = 0;
            state.targets_hit = 0;
            state.checkpoint_index = 0;
            state.checkpoint_pos = cfg.start_pos;
            state.checkpoint_yaw_deg = cfg.start_yaw_deg;
            state.falls = 0;
            state.restarts = state.restarts.saturating_add(1);
            state.peak_speed_mps = 0.0;
            state.medal = Medal::None;
            state.splits_ms.clear();

            for (_, cp) in &mut world.query::<&mut Checkpoint>() {
                cp.reached = false;
            }
            reset_targets_and_gates(world);
            teleport_player(world, player, cfg.start_pos, cfg.start_yaw_deg, now);
            if let Some(stored) = world.get_mut::<CourseState>(course_entity) {
                *stored = state;
            }
            world.send_event(RunRestarted {
                by: player,
                tick: now,
            });
            continue;
        }

        // Update live horizontal speedometer.
        let horiz_speed = world.get::<MoveState>(player).map_or(0.0, |ms| {
            Vec3::new(ms.velocity.x, 0.0, ms.velocity.z).length()
        });
        state.speed_mps = horiz_speed;
        if state.phase == CoursePhase::Running && horiz_speed > state.peak_speed_mps {
            state.peak_speed_mps = horiz_speed;
        }

        // Update running timer.
        if state.phase == CoursePhase::Running {
            state.raw_ms = elapsed_ms(state.start_tick, now, time.rate);
            state.net_ms = state.raw_ms.saturating_sub(state.bonus_ms);
        }

        let player_pos = world
            .get::<Transform>(player)
            .map_or(Vec3::ZERO, |t| t.translation);

        // Out-of-bounds fall recovery to latest checkpoint.
        if player_pos.y < cfg.fall_y {
            state.falls = state.falls.saturating_add(1);
            let respawn_pos = state.checkpoint_pos;
            let respawn_yaw = state.checkpoint_yaw_deg;
            let cp_index = state.checkpoint_index;
            teleport_player(world, player, respawn_pos, respawn_yaw, now);
            if let Some(stored) = world.get_mut::<CourseState>(course_entity) {
                *stored = state;
            }
            world.send_event(PlayerRespawned {
                by: player,
                checkpoint: cp_index,
                tick: now,
            });
            continue;
        }

        // Check start, intermediate checkpoints and finish arch trigger volumes.
        let checkpoints: Vec<(Entity, Vec3, Checkpoint)> = world
            .query::<(&Transform, &Checkpoint)>()
            .iter()
            .map(|(entity, (t, cp))| (entity, t.translation, cp.clone()))
            .collect();

        for (cp_entity, cp_pos, cp) in checkpoints {
            if cp.reached {
                continue;
            }
            let half = Vec3::from_array(cp.half_extents);
            let inside = (player_pos.x - cp_pos.x).abs() <= half.x
                && (player_pos.y + 0.9 - cp_pos.y).abs() <= half.y
                && (player_pos.z - cp_pos.z).abs() <= half.z;
            if !inside {
                continue;
            }

            if cp.is_start && state.phase == CoursePhase::Ready {
                state.phase = CoursePhase::Running;
                state.start_tick = now;
                state.raw_ms = 0;
                state.net_ms = 0;
                if let Some(stored_cp) = world.get_mut::<Checkpoint>(cp_entity) {
                    stored_cp.reached = true;
                }
                world.send_event(RunStarted {
                    course: course_entity,
                    tick: now,
                });
            } else if cp.is_finish && state.phase == CoursePhase::Running {
                state.phase = CoursePhase::Finished;
                state.finish_tick = Some(now);
                state.raw_ms = elapsed_ms(state.start_tick, now, time.rate);
                state.net_ms = state.raw_ms.saturating_sub(state.bonus_ms);
                state.medal = cfg.medal_for(state.net_ms);
                if let Some(stored_cp) = world.get_mut::<Checkpoint>(cp_entity) {
                    stored_cp.reached = true;
                }
                // Fire celebratory finish arch GPU confetti/sparks!
                trigger_child_burst(world, cp_entity, secs, now.0 as u32);
                let ev = RunFinished {
                    course: course_entity,
                    net_ms: state.net_ms,
                    raw_ms: state.raw_ms,
                    bonus_ms: state.bonus_ms,
                    medal: state.medal,
                    tick: now,
                };
                if let Some(stored) = world.get_mut::<CourseState>(course_entity) {
                    *stored = state.clone();
                }
                world.send_event(ev);
                break;
            } else if !cp.is_start && !cp.is_finish && state.phase == CoursePhase::Running {
                if let Some(stored_cp) = world.get_mut::<Checkpoint>(cp_entity) {
                    stored_cp.reached = true;
                }
                if cp.index > state.checkpoint_index {
                    state.checkpoint_index = cp.index;
                    state.checkpoint_pos = [cp_pos.x, cp_pos.y + 0.1, cp_pos.z];
                    state.checkpoint_yaw_deg = cp.spawn_yaw_deg;
                }
                state.splits_ms.push(state.net_ms);
                world.send_event(CheckpointReached {
                    by: player,
                    checkpoint: cp_entity,
                    index: cp.index,
                    split_ms: state.net_ms,
                    tick: now,
                });
            }
        }

        if let Some(stored) = world.get_mut::<CourseState>(course_entity) {
            *stored = state;
        }
    }
}

fn teleport_player(world: &mut World, player: Entity, pos: [f32; 3], yaw_deg: f32, now: Tick) {
    if let Some(tr) = world.get_mut::<Transform>(player) {
        tr.translation = Vec3::from_array(pos);
    }
    if let Some(view) = world.get_mut::<ViewAngles>(player) {
        view.yaw = yaw_deg;
        view.pitch = 0.0;
    }
    if let Some(ms) = world.get_mut::<MoveState>(player) {
        *ms = MoveState::default();
    }
    if let Some(wr) = world.get_mut::<WallRunState>(player) {
        *wr = WallRunState::default();
    }
    if let Some(dash) = world.get_mut::<AirDash>(player) {
        dash.ready_at = now;
    }
}
