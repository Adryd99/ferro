//! Gameplay scenarios (design §9, ADR-0072): the `scenarios/*.ron` format and the evaluation
//! of their expectations against what a run produced.
//!
//! The runner that drives the game is [`crate::runner`] (ADR-0160); it:
//! 1. parses and [`Scenario::validate`]s the file;
//! 2. simulates ticks `0..run_ticks`, applying [`ScriptStep`]s in the `Input` phase of their
//!    tick (or replaying the recording);
//! 3. at the end of every tick in [`Scenario::snapshot_ticks`] dumps the named entities, and
//!    at the end of every tick in [`Scenario::shot_ticks`] takes a screenshot;
//! 4. collects game events and logged errors into a [`RunRecord`] and calls [`evaluate`].

mod check_error;
mod evaluate;
mod format;
mod names;
mod record;

pub use evaluate::{
    ErrorSource, ExpectationReport, Outcome, OutcomeCounts, ScenarioOutcome, ScenarioReport,
    ShotReport, ShotStatus, evaluate,
};
pub use format::{
    DEFAULT_SHOT_SIZE, Expectation, Scenario, ScenarioInput, ScriptStep, max_shot_side,
};
pub use names::{ActionName, EntityPath, NameError};
pub use record::{EventRecord, RunError, RunRecord, ShotGolden, Snapshot, events_from_jsonl};
