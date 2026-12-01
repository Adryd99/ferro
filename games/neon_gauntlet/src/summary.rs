//! JSON summary of a Neon Gauntlet run, written to `sessions/` when a run finishes.

use ferro_core::SimTime;
use ferro_ecs::{Entity, World};
use serde::{Deserialize, Serialize};

use crate::arena::{ArenaConfig, ArenaMode, ArenaPhase, ArenaState, DifficultyPreset};
use crate::ticks::elapsed_secs;

/// Serializable run summary saved in the output folder's `sessions/` directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunSummary {
    /// Mode played.
    pub mode: ArenaMode,
    /// Difficulty preset played.
    pub difficulty: DifficultyPreset,
    /// Whether the player cleared every wave.
    pub victory: bool,
    /// Wave reached.
    pub wave_reached: u32,
    /// Final score.
    pub score: u32,
    /// Total enemies destroyed.
    pub kills: u32,
    /// Critical weak-point kills.
    pub crits: u32,
    /// Enemies destroyed by explosive barrels.
    pub barrel_kills: u32,
    /// Highest combo multiplier reached.
    pub max_combo: u32,
    /// Shots fired by the player.
    pub shots_fired: u32,
    /// Shots that struck a hitbox.
    pub shots_hit: u32,
    /// Shot accuracy percentage (`0..=100`).
    pub accuracy_pct: f32,
    /// Critical kill percentage (`0..=100`).
    pub crit_rate_pct: f32,
    /// Run duration in seconds.
    pub duration_secs: f32,
}

impl RunSummary {
    /// Builds a summary from the `"arena"` entity's state in `world`.
    pub fn of(world: &World, arena: Entity) -> Option<Self> {
        let cfg = world.get::<ArenaConfig>(arena)?;
        let state = world.get::<ArenaState>(arena)?;
        let time = *world.resource::<SimTime>();
        let end_tick = state.finished_tick.unwrap_or(time.tick);
        let duration_secs = elapsed_secs(state.started_tick, end_tick, time.rate);
        let accuracy_pct = if state.shots_fired > 0 {
            (state.shots_hit as f32 / state.shots_fired as f32) * 100.0
        } else {
            0.0
        };
        let crit_rate_pct = if state.kills > 0 {
            (state.crits as f32 / state.kills as f32) * 100.0
        } else {
            0.0
        };
        Some(Self {
            mode: cfg.mode,
            difficulty: cfg.difficulty,
            victory: state.phase == ArenaPhase::Victory,
            wave_reached: state.wave,
            score: state.score,
            kills: state.kills,
            crits: state.crits,
            barrel_kills: state.barrel_kills,
            max_combo: state.max_combo,
            shots_fired: state.shots_fired,
            shots_hit: state.shots_hit,
            accuracy_pct,
            crit_rate_pct,
            duration_secs,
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
