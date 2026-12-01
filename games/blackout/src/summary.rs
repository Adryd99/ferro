//! JSON stealth mission summary exported to `sessions/` when extraction completes.

use ferro_core::{SimTime, TickRate};
use ferro_ecs::{Entity, World};
use serde::{Deserialize, Serialize};

use crate::components::{MissionConfig, MissionPhase, MissionState, StealthRating};
use crate::ticks::elapsed_secs;

/// Serializable stealth infiltration summary written to disk via `GameHooks::output`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MissionSummary {
    /// Sector title.
    pub title: String,
    /// Whether the player extracted.
    pub extracted: bool,
    /// Stealth rating (`Ghost` / `Shadow` / `Detected`).
    pub rating: StealthRating,
    /// Completed objectives.
    pub objectives_done: u32,
    /// Total objectives.
    pub objectives_total: u32,
    /// Terminals hacked.
    pub terminals_hacked: u32,
    /// Exposed security cores shattered.
    pub cores_destroyed: u32,
    /// Cameras & patrol drones temporarily EMP-disabled.
    pub emp_disables: u32,
    /// Alerts triggered.
    pub alerts: u32,
    /// Elapsed mission time in seconds.
    pub elapsed_secs: f32,
}

impl MissionSummary {
    /// Reads the summary for `mission` from `world`.
    pub fn of(world: &World, mission: Entity) -> Option<Self> {
        let cfg = world.get::<MissionConfig>(mission)?;
        let state = world.get::<MissionState>(mission)?;
        let (now, rate) = world
            .get_resource::<SimTime>()
            .map_or((state.started_tick, TickRate::DEFAULT), |t| {
                (t.tick, t.rate)
            });
        let end = state.finished_tick.unwrap_or(now);

        Some(Self {
            title: cfg.title.clone(),
            extracted: state.phase == MissionPhase::Extracted,
            rating: state.rating,
            objectives_done: state.objectives_done,
            objectives_total: state.objectives_total,
            terminals_hacked: state.terminals_hacked,
            cores_destroyed: state.cores_destroyed,
            emp_disables: state.emp_disables,
            alerts: state.alerts,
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
