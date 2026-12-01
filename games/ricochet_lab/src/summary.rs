//! JSON test chamber completion summary exported to `sessions/` when a chamber finishes.

use ferro_core::{SimTime, TickRate};
use ferro_ecs::{Entity, World};
use serde::{Deserialize, Serialize};

use crate::components::{ChamberConfig, ChamberPhase, ChamberState, LabGrade};
use crate::ticks::elapsed_secs;

/// Serializable chamber summary written to disk via `GameHooks::output`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabSummary {
    /// Chamber title.
    pub title: String,
    /// Whether all objectives were solved.
    pub solved: bool,
    /// Rating achieved.
    pub grade: LabGrade,
    /// Objectives completed.
    pub objectives_done: u32,
    /// Total objectives in the chamber.
    pub objectives_total: u32,
    /// Ricochet orbs fired.
    pub orbs_fired: u32,
    /// Radial force impulses fired.
    pub impulses_fired: u32,
    /// Total ricochet bounces registered.
    pub total_bounces: u32,
    /// Peak bounces achieved by a single orb.
    pub max_orb_bounces: u32,
    /// Resets used during the session.
    pub resets: u32,
    /// Elapsed solve time in seconds.
    pub elapsed_secs: f32,
}

impl LabSummary {
    /// Reads the summary for `chamber` from `world`, or `None` if missing state/config.
    pub fn of(world: &World, chamber: Entity) -> Option<Self> {
        let cfg = world.get::<ChamberConfig>(chamber)?;
        let state = world.get::<ChamberState>(chamber)?;
        let (now, rate) = world
            .get_resource::<SimTime>()
            .map_or((state.started_tick, TickRate::DEFAULT), |t| {
                (t.tick, t.rate)
            });
        let end = state.finished_tick.unwrap_or(now);

        Some(Self {
            title: cfg.title.clone(),
            solved: state.phase == ChamberPhase::Solved,
            grade: state.grade,
            objectives_done: state.objectives_done,
            objectives_total: state.objectives_total,
            orbs_fired: state.orbs_fired,
            impulses_fired: state.impulses_fired,
            total_bounces: state.total_bounces,
            max_orb_bounces: state.max_orb_bounces,
            resets: state.resets,
            elapsed_secs: elapsed_secs(state.started_tick, end, rate),
        })
    }

    /// Serializes this summary as pretty-printed JSON.
    ///
    /// # Errors
    ///
    /// If `serde_json` serialization fails.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}
