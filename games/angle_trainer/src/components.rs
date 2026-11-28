//! The trainer's components (design §12): only what the example content needs in M2; M9 grows
//! them with the real bot behaviour, shooting and statistics.

use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Hit points: `"Health": (max: 150)`. `current` stays `None` until the first hit (full
/// health), so an override of `max` alone gives a bot at full health with the new maximum.
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Health {
    /// Maximum hit points.
    pub max: u32,
    /// Hit points left; `None` means full health.
    #[serde(default)]
    pub current: Option<u32>,
}

impl Health {
    /// Hit points left.
    pub fn points(&self) -> u32 {
        self.current.unwrap_or(self.max)
    }
}

/// How a bot comes out from behind a corner (design §12).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum Peek {
    /// Swings far out into the open.
    Wide,
    /// Short, fast steps out and back.
    Jiggle,
    /// Shows a shoulder only.
    Shoulder,
    /// Holds the angle without moving.
    Hold,
}

impl Peek {
    /// How far out the bot goes (meters) and how fast it moves (meters per second).
    pub fn reach(self) -> (f32, f32) {
        match self {
            Self::Wide => (1.5, 4.0),
            Self::Jiggle => (0.4, 5.0),
            Self::Shoulder => (0.7, 4.5),
            Self::Hold => (0.0, 0.0),
        }
    }
}

/// A bot's behaviour: `"BotBrain": (reaction_ms: 250, peek: Jiggle)`.
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BotBrain {
    /// Pause behind cover between two peeks, before a random extra of up to as much again,
    /// in milliseconds.
    pub reaction_ms: u32,
    /// How the bot peeks.
    pub peek: Peek,
}

/// Where the player starts: `"SpawnPoint": ()`.
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SpawnPoint;

/// Where a peeking bot is in its motion; added by `bot_peek` the first tick it sees a
/// [`BotBrain`] (simulated state: part of snapshots and hashes).
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeekMotion {
    /// Where the bot stands behind cover.
    pub anchor: [f32; 3],
    /// Distance out of cover along the bot's right, in meters.
    pub offset: f32,
    /// What the bot is doing.
    pub phase: PeekPhase,
    /// Ticks left behind cover before the next peek.
    pub wait_ticks: u32,
}

/// The phases of a peek.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum PeekPhase {
    /// Behind cover, counting down `wait_ticks`.
    Waiting,
    /// Moving out of cover.
    Out,
    /// Moving back behind cover.
    Back,
}
