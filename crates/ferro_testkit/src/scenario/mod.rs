//! Gameplay scenarios (design §9, ADR-0072): the `scenarios/*.ron` format and the evaluation
//! of their expectations against what a run produced.
//!
//! The runner that drives the game comes with `ferro_app`; it must:
//! 1. parse and [`Scenario::validate`] the file;
//! 2. simulate ticks `0..run_ticks`, applying [`ScriptStep`]s in the `Input` phase of their
//!    tick (or replaying the recording);
//! 3. at the end of every tick in [`Scenario::snapshot_ticks`] dump the named entities, and
//!    at the end of every tick in [`Scenario::shot_ticks`] take a screenshot;
//! 4. collect game events and logged errors into a [`RunRecord`] and call [`evaluate`].

mod check_error;
mod evaluate;
mod format;
mod names;
mod record;

pub use evaluate::{
    ErrorSource, ExpectationReport, Outcome, OutcomeCounts, ScenarioReport, evaluate,
};
pub use format::{Expectation, Scenario, ScenarioInput, ScriptStep};
pub use names::{ActionName, EntityPath, NameError};
pub use record::{EventRecord, RunError, RunRecord, Snapshot, events_from_jsonl};
