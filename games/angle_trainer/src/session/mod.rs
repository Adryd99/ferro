//! Sessions and rounds (ADR-0172): a session file's plan, the state of the session on its
//! entity, and the events of rounds and sessions, with the statistics of ADR-0173.
//!
//! [`session`] (phase `PreUpdate`) starts sessions and announces the rounds in their first
//! tick; [`round_end`] (the last trainer system of `Gameplay`) ends rounds on a kill, a death
//! or a timeout, keeps their statistics and ends the session; [`round_start`] (phase
//! `Physics`, after the engine's physics) places the next round, the bot and the player, at the
//! end of the tick before its first, or ends a session whose time is up.

mod end;
mod start;

use ferro_core::Tick;
use ferro_ecs::{Component, Entity, Event};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use end::{ROUND_END, round_end};
pub(crate) use start::difficulty_of;
pub use start::{ROUND_START, SESSION, round_start, session};

use crate::components::Peek;
use crate::problem::Problem;
use crate::settings::FovSetting;
use crate::stats::{RoundStats, StatsSummary};

/// A session's plan, the component of a session file (`sessions/standard.ron`), whose child
/// `difficulty` gives the bot's parameters (ADR-0172).
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionPlan {
    /// The bot the session drives, by name.
    #[serde(default = "default_bot")]
    pub bot: String,
    /// The player, by name.
    #[serde(default = "default_player")]
    pub player: String,
    /// How long the session lasts.
    pub length: SessionLength,
    /// The angles in play, by name; empty: every entity with an `Angle`, in entity order.
    #[serde(default)]
    pub angles: Vec<String>,
    /// The order of the angles.
    #[serde(default)]
    pub order: AngleOrder,
    /// Pause before every round, the first included, in milliseconds; at least one tick, as a
    /// round is placed at the end of the tick before its first (ADR-0172).
    pub round_delay_ms: u32,
    /// A round without a kill or a death ends after this long, in milliseconds.
    pub round_timeout_ms: u32,
    /// The field of view the statistics give the player, at 16:9: when the bot's head is in
    /// the view (ADR-0173). Not the player's settings, which are not simulated state.
    #[serde(default)]
    pub fov: FovSetting,
}

fn default_bot() -> String {
    "bot_1".to_owned()
}

fn default_player() -> String {
    "player".to_owned()
}

/// How long a session lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SessionLength {
    /// This many rounds.
    Rounds(u32),
    /// This many seconds; a round in progress at the end ends as a timeout.
    Seconds(u32),
}

/// The order of the angles of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum AngleOrder {
    /// As written, over and over.
    #[default]
    Fixed,
    /// Every angle once per pass, in an order drawn from the world's seed, drawn again every
    /// pass.
    Shuffled,
}

impl SessionPlan {
    /// The values a session cannot run with: no round, no time, no timeout.
    pub fn problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        match self.length {
            SessionLength::Rounds(0) => problems.push(Problem::new(
                "SessionPlan.length",
                "at least 1 round",
                "Rounds(0)",
            )),
            SessionLength::Seconds(0) => problems.push(Problem::new(
                "SessionPlan.length",
                "at least 1 second",
                "Seconds(0)",
            )),
            _ => {}
        }
        if self.round_timeout_ms == 0 {
            problems.push(Problem::new(
                "SessionPlan.round_timeout_ms",
                "at least 1 ms",
                0,
            ));
        }
        problems
    }
}

/// Where a session is (simulated state, on the session's entity, so a scenario reads it with
/// `At(entity: "session", check: "SessionState.round == 2")`).
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionState {
    /// What the session is doing.
    pub phase: SessionPhase,
    /// The number of the round in progress or of the last one (0 before the first).
    pub round: u32,
    /// The bot it drives.
    #[serde(default)]
    pub bot: Option<Entity>,
    /// The player.
    #[serde(default)]
    pub player: Option<Entity>,
    /// The entity with the session's `Difficulty`.
    #[serde(default)]
    pub difficulty: Option<Entity>,
    /// The angles in play, in the plan's order.
    #[serde(default)]
    pub angles: Vec<Entity>,
    /// The pass in progress: indices into `angles`.
    #[serde(default)]
    pub order: Vec<u32>,
    /// The position in `order` of the next round's angle.
    #[serde(default)]
    pub next: u32,
    /// The angle of the round in progress or of the last one.
    #[serde(default)]
    pub angle: Option<Entity>,
    /// The tick the session started.
    pub started: Tick,
    /// The last tick of a session that is over.
    #[serde(default)]
    pub ended: Option<Tick>,
    /// The first tick after the time of a session that lasts some seconds.
    #[serde(default)]
    pub ends_at: Option<Tick>,
    /// The first tick of the round in progress or of the last one.
    pub round_started: Tick,
    /// The first tick after the timeout of the round in progress.
    pub round_ends_at: Tick,
    /// The first tick of the next round, while `Waiting`: the round is placed at the end of the
    /// tick before.
    pub next_round_at: Tick,
    /// Rounds that ended with the bot's death.
    pub kills: u32,
    /// Rounds that ended with the player's death.
    pub deaths: u32,
    /// Rounds that ended with a timeout.
    pub timeouts: u32,
    /// The rounds played.
    #[serde(default)]
    pub results: Vec<RoundResult>,
    /// Why the session could not run.
    #[serde(default)]
    pub problems: Vec<String>,
}

/// What a session is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum SessionPhase {
    /// Between rounds (and before the first): waiting for `next_round_at`.
    Waiting,
    /// A round is in progress: from the end of the tick before its first tick, when the bot and
    /// the player are placed, to the end of its last tick.
    Live,
    /// Over.
    Finished,
}

/// One round played.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoundResult {
    /// The round's number.
    pub round: u32,
    /// The angle peeked.
    pub angle: Entity,
    /// The peek drawn.
    pub peek: Peek,
    /// How it ended.
    pub outcome: RoundOutcome,
    /// Its first tick.
    pub started: Tick,
    /// Its last tick.
    pub ended: Tick,
    /// What the statistics measured in it (ADR-0173).
    #[serde(default)]
    pub stats: RoundStats,
}

/// How a round ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum RoundOutcome {
    /// The player killed the bot.
    Kill,
    /// The bot killed the player.
    Death,
    /// Neither, in time.
    Timeout,
}

/// A round started: the bot is behind `angle`, the player at its start. Sent in the round's
/// first tick; the session placed them at the end of the tick before.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoundStarted {
    /// The angle peeked.
    #[event(entity)]
    pub angle: Entity,
    /// The bot.
    pub bot: Entity,
    /// The round's number.
    pub round: u32,
    /// The peek drawn.
    pub peek: Peek,
    /// The reaction time drawn, in milliseconds.
    pub reaction_ms: u32,
    /// The round's first tick.
    pub tick: Tick,
}

/// A round ended, with its statistics.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoundEnded {
    /// The angle peeked.
    #[event(entity)]
    pub angle: Entity,
    /// The round's number.
    pub round: u32,
    /// How it ended.
    pub outcome: RoundOutcome,
    /// The peek of the round.
    pub peek: Peek,
    /// Its first tick.
    pub started: Tick,
    /// Its last tick.
    pub ended: Tick,
    /// How many ticks it lasted.
    pub ticks: u64,
    /// What the statistics measured in it (ADR-0173).
    pub stats: RoundStats,
}

/// A session ended, with its summary.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionEnded {
    /// The session's entity.
    #[event(entity)]
    pub session: Entity,
    /// Rounds played.
    pub rounds: u32,
    /// Rounds that ended with the bot's death.
    pub kills: u32,
    /// Rounds that ended with the player's death.
    pub deaths: u32,
    /// Rounds that ended with a timeout.
    pub timeouts: u32,
    /// How many ticks the session lasted.
    pub ticks: u64,
    /// The statistics of its rounds (ADR-0173).
    pub stats: StatsSummary,
}

/// Helpers of the other modules' tests.
#[cfg(test)]
pub(crate) mod tests_support {
    use ferro_core::Tick;
    use ferro_ecs::Entity;

    use super::{SessionPhase, SessionState};

    /// The state of a session whose round against `bot` and `player` started at tick 0.
    pub(crate) fn live_state(bot: Entity, player: Entity) -> SessionState {
        SessionState {
            phase: SessionPhase::Live,
            round: 1,
            bot: Some(bot),
            player: Some(player),
            ..super::start::refused(Tick(0), Vec::new())
        }
    }
}

#[cfg(test)]
mod tests;
