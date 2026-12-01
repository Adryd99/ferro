//! JSON summary of a Kinetic Run speedrun attempt, saved to `sessions/`.

use ferro_ecs::{Entity, World};
use serde::{Deserialize, Serialize};

use crate::components::{CourseConfig, CourseState, Medal};
use crate::ticks::ms_to_secs;

/// Serializable speedrun summary saved to the output folder's `sessions/` directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeedrunSummary {
    /// Course title.
    pub course: String,
    /// Earned medal.
    pub medal: Medal,
    /// Net score time in seconds (`raw - bonus`).
    pub net_secs: f64,
    /// Unadjusted raw time in seconds.
    pub raw_secs: f64,
    /// Total bonus shaved off by targets in seconds.
    pub bonus_secs: f64,
    /// Targets destroyed.
    pub targets_hit: u32,
    /// Total targets on the course.
    pub targets_total: u32,
    /// Out-of-bounds falls recovered.
    pub falls: u32,
    /// Quick restarts before finishing.
    pub restarts: u32,
    /// Peak horizontal speed reached in m/s.
    pub peak_speed_mps: f32,
    /// Net split times at intermediate checkpoints in milliseconds.
    pub splits_ms: Vec<u32>,
}

impl SpeedrunSummary {
    /// Builds a summary from the `"course"` entity in `world`.
    pub fn of(world: &World, course: Entity) -> Option<Self> {
        let cfg = world.get::<CourseConfig>(course)?;
        let state = world.get::<CourseState>(course)?;
        Some(Self {
            course: cfg.title.clone(),
            medal: state.medal,
            net_secs: ms_to_secs(state.net_ms),
            raw_secs: ms_to_secs(state.raw_ms),
            bonus_secs: ms_to_secs(state.bonus_ms),
            targets_hit: state.targets_hit,
            targets_total: state.targets_total,
            falls: state.falls,
            restarts: state.restarts,
            peak_speed_mps: state.peak_speed_mps,
            splits_ms: state.splits_ms.clone(),
        })
    }

    /// Formats the summary as pretty JSON.
    ///
    /// # Errors
    ///
    /// If `serde_json` fails to serialize.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}
