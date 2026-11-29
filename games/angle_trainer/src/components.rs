//! The trainer's basic components (design §12): health, the bots' brain and peek motion, the
//! player's starts. Weapons, angles, difficulties and sessions have their own modules.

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
    /// Full health with `max` hit points.
    pub fn new(max: u32) -> Self {
        Self { max, current: None }
    }

    /// Hit points left.
    pub fn points(&self) -> u32 {
        self.current.unwrap_or(self.max)
    }

    /// Whether any hit points are left.
    pub fn is_alive(&self) -> bool {
        self.points() > 0
    }

    /// Takes `amount` hit points, never going below 0, and returns the points left.
    pub fn take(&mut self, amount: u32) -> u32 {
        let left = self.points().saturating_sub(amount);
        self.current = Some(left);
        left
    }

    /// Back to full health.
    pub fn restore(&mut self) {
        self.current = None;
    }
}

/// How a bot comes out from behind a corner (design §12, ADR-0171).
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
    /// Every kind, in the order of the difficulty's weights.
    pub const ALL: [Self; 4] = [Self::Wide, Self::Jiggle, Self::Shoulder, Self::Hold];

    /// The free peek of a bot that no session drives (ADR-0171): how far out it goes
    /// (meters) and how fast it moves (meters per second).
    pub fn reach(self) -> (f32, f32) {
        match self {
            Self::Wide => (1.5, 4.0),
            Self::Jiggle => (0.4, 5.0),
            Self::Shoulder => (0.7, 4.5),
            Self::Hold => (0.0, 0.0),
        }
    }
}

/// A bot's behaviour: `"BotBrain": (reaction_ms: 250, peek: Jiggle)`. Outside a session it
/// paces the free peek; in a session the round writes the reaction and the peek it drew
/// (ADR-0171).
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BotBrain {
    /// Reaction time in milliseconds: in a round, how long the bot must see the player before
    /// it fires; in the free peek, the pause behind cover between two peeks, before a random
    /// extra of up to as much again.
    pub reaction_ms: u32,
    /// How the bot peeks.
    pub peek: Peek,
}

/// Where the player starts, or holds an angle from: `"SpawnPoint": ()`. Its transform gives
/// the position and the facing (yaw).
#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SpawnPoint;

/// Where a peeking bot is in its motion (simulated state: part of snapshots and hashes). The
/// free peek adds it the first tick it sees a bot; a round writes it when it places its bot.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeekMotion {
    /// Where the bot stands behind cover.
    pub anchor: [f32; 3],
    /// Distance out of cover in meters: along the bot's right in the free peek, along the
    /// angle's direction in a round.
    pub offset: f32,
    /// What the bot is doing.
    pub phase: PeekPhase,
    /// Ticks left: behind cover before the next peek (`Waiting`), or out before going back
    /// (`Holding`).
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
    /// Out at the peek's distance, counting down `wait_ticks` (a hold never comes back).
    Holding,
    /// Moving back behind cover.
    Back,
}

#[cfg(test)]
mod tests {
    use super::Health;

    #[test]
    fn health_starts_full_and_never_goes_below_zero() {
        let mut health = Health::new(150);
        assert_eq!((health.points(), health.is_alive()), (150, true));
        assert_eq!(health.take(40), 110);
        assert_eq!(health.current, Some(110));
        assert_eq!(health.take(160), 0);
        assert!(!health.is_alive());
        health.restore();
        assert_eq!((health.current, health.points()), (None, 150));
        assert!(!Health::new(0).is_alive());
    }
}
