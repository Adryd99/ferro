//! The JSON summary of a session (ADR-0173), the history the design asks for (§12): built from
//! the simulated state and written outside the simulation by whoever runs the game, who also
//! chooses the file's name.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_core::{SimTime, Tick};
use ferro_ecs::{Entity, World};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::components::Peek;
use crate::difficulty::Difficulty;
use crate::session::{RoundOutcome, SessionPhase, SessionState};
use crate::stats::{RoundStats, SessionStats, StatsSummary};

/// The summary of a session: what it played and what the statistics measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSummary {
    /// The name of the session's entity.
    pub session: String,
    /// Ticks per second of the simulation.
    pub tick_rate: u32,
    /// Where the session is.
    pub phase: SessionPhase,
    /// Its first tick.
    pub started: Tick,
    /// Its last tick, once it is over.
    pub ended: Option<Tick>,
    /// The bot's parameters: the preset after the session's free values.
    pub difficulty: Option<Difficulty>,
    /// The rounds played, in order.
    pub rounds: Vec<RoundSummary>,
    /// Rounds that ended with the bot's death.
    pub kills: u32,
    /// Rounds that ended with the player's death.
    pub deaths: u32,
    /// Rounds that ended with a timeout.
    pub timeouts: u32,
    /// The statistics of the rounds.
    pub stats: StatsSummary,
    /// Why the session could not run, if it could not.
    pub problems: Vec<String>,
}

/// One round of a [`SessionSummary`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundSummary {
    /// The round's number.
    pub round: u32,
    /// The name of the angle peeked.
    pub angle: String,
    /// The peek of the round.
    pub peek: Peek,
    /// How it ended.
    pub outcome: RoundOutcome,
    /// Its first tick.
    pub started: Tick,
    /// Its last tick.
    pub ended: Tick,
    /// What the statistics measured in it.
    pub stats: RoundStats,
}

/// Why a summary could not be written.
#[derive(Debug, Error)]
pub enum SummaryError {
    /// The file or its folder could not be written.
    #[error("cannot write the session summary `{}`: {source}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// The I/O error.
        source: std::io::Error,
    },
    /// The summary could not be turned into JSON.
    #[error("cannot write the session summary as JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl SessionSummary {
    /// The summary of the session of `session` (an entity with a `SessionState`), as the world
    /// holds it now; `None` if it has no state.
    pub fn of(world: &World, session: Entity) -> Option<Self> {
        let state = world.get::<SessionState>(session)?.clone();
        let name = |entity: Entity| {
            world
                .name_of(entity)
                .map_or_else(|| entity.to_string(), str::to_owned)
        };
        let rounds = state
            .results
            .iter()
            .map(|result| RoundSummary {
                round: result.round,
                angle: name(result.angle),
                peek: result.peek,
                outcome: result.outcome,
                started: result.started,
                ended: result.ended,
                stats: result.stats.clone(),
            })
            .collect();
        Some(Self {
            session: name(session),
            tick_rate: world.resource::<SimTime>().rate.hz(),
            phase: state.phase,
            started: state.started,
            ended: state.ended,
            difficulty: state
                .difficulty
                .and_then(|entity| world.get::<Difficulty>(entity).map(|d| d.clone())),
            rounds,
            kills: state.kills,
            deaths: state.deaths,
            timeouts: state.timeouts,
            stats: world
                .get::<SessionStats>(session)
                .map(|stats| stats.summary.clone())
                .unwrap_or_default(),
            problems: state.problems.clone(),
        })
    }

    /// The summary of the first session of `world` in entity order.
    pub fn first(world: &World) -> Option<Self> {
        let session = *world.query::<&SessionState>().entities().first()?;
        Self::of(world, session)
    }

    /// The summary as indented JSON, with LF line ends and a final newline.
    pub fn to_json(&self) -> Result<String, SummaryError> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// Writes the summary to `path` (its folder is created if needed); the caller chooses the
    /// name, for example with the date and time of the session.
    pub fn write(&self, path: &Path) -> Result<(), SummaryError> {
        let text = self.to_json()?;
        let write_error = |source| SummaryError::Write {
            path: path.to_owned(),
            source,
        };
        if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(folder).map_err(write_error)?;
        }
        fs::write(path, text).map_err(write_error)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, Tick, TickRate};
    use ferro_ecs::{Name, World};

    use super::SessionSummary;
    use crate::components::Peek;
    use crate::session::tests_support::live_state;
    use crate::session::{RoundOutcome, RoundResult, SessionPhase, SessionState};
    use crate::stats::{RoundStats, SessionStats, StatsSummary};

    #[test]
    fn a_summary_names_its_entities_and_writes_json() {
        let mut world = World::new();
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        let angle = world.spawn(Name::new("angle_box")).expect("angle");
        let bot = world.spawn(Name::new("bot_1")).expect("bot");
        let player = world.spawn(Name::new("player")).expect("player");
        let mut state = SessionState {
            phase: SessionPhase::Finished,
            ended: Some(Tick(700)),
            kills: 1,
            ..live_state(bot, player)
        };
        state.results.push(RoundResult {
            round: 1,
            angle,
            peek: Peek::Jiggle,
            outcome: RoundOutcome::Kill,
            started: Tick(192),
            ended: Tick(400),
            stats: RoundStats {
                reaction_ms: Some(156.25),
                ..RoundStats::default()
            },
        });
        let stats = SessionStats {
            summary: StatsSummary {
                rounds: 1,
                reaction_ms: Some(156.25),
                ..StatsSummary::default()
            },
            ..SessionStats::default()
        };
        world
            .spawn((Name::new("session"), state, stats))
            .expect("session");
        let summary = SessionSummary::first(&world).expect("a session");
        assert_eq!(
            (summary.session.as_str(), summary.tick_rate),
            ("session", 128)
        );
        assert_eq!(summary.rounds[0].angle, "angle_box");
        assert_eq!(summary.stats.reaction_ms, Some(156.25));
        let json = summary.to_json().expect("json");
        assert!(json.ends_with("}\n") && !json.contains('\r'));
        let back: SessionSummary = serde_json::from_str(&json).expect("it reads back");
        assert_eq!(back, summary);
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("history").join("session_1.json");
        summary.write(&file).expect("written");
        assert_eq!(std::fs::read_to_string(&file).expect("the file"), json);
        let blocked = dir
            .path()
            .join("history")
            .join("session_1.json")
            .join("x.json");
        let error = summary.write(&blocked).expect_err("a file is not a folder");
        assert!(error.to_string().contains("x.json"), "{error}");
        assert!(SessionSummary::of(&world, bot).is_none(), "not a session");
    }
}
