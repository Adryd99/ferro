//! The scenario runner (design §9, ADR-0072, ADR-0160): builds a game's app from the scene of a
//! scenario with its seed, runs ticks `0..run_ticks` headless, captures what the expectations
//! need and evaluates them.
//!
//! ```no_run
//! # fn game() -> ferro_app::Game { unimplemented!() }
//! let game = game();
//! let run = ferro_testkit::runner::run_file(&game, "scenarios/bot_peeks_wide.ron")?;
//! run.result.report.assert_passed();
//! # Ok::<(), ferro_testkit::runner::RunnerError>(())
//! ```
//!
//! - The state at tick T is the world after tick T's `Commands` phase: the runner steps a
//!   [`HeadlessRun`] one tick at a time and, after the step of a tick of
//!   `Scenario::snapshot_ticks`, converts the ECS snapshot into the `{tick, entities: {name:
//!   {Component: value}}}` shape of the evaluation.
//! - The event lines of every tick are the ones `HeadlessRun` writes to `events.jsonl`; the run
//!   errors are the issues of `run.json` (failed commands, a panic, a failed hash).
//! - A run that stops early fails the scenario; screenshots are reported as skipped until the
//!   runner has an offscreen capture; scenarios with input are refused until input is wired.
//! - With an output directory the files of the run are written there (`events.jsonl`,
//!   `hashes.jsonl` with the hash of every tick, `metrics.jsonl`, `run.json`, `snapshot.json`),
//!   plus `snapshot_<tick>.json` for every tick of `Scenario::snapshot_ticks` and
//!   [`REPORT_JSON`], the deterministic [`ScenarioResult`].

mod capture;
mod files;

use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::path::PathBuf;

use ferro_app::{App, Game, HeadlessRun, OutputError, RunOptions, RunReport, SceneAppError};
use ferro_core::{AssetPath, ContentRoot, Diagnostic, Hash64, Tick};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::scenario::{
    RunRecord, Scenario, ScenarioInput, ScenarioOutcome, ScenarioReport, evaluate,
};

pub use files::{REPORT_JSON, snapshot_file};

/// Why every screenshot is skipped for now (ADR-0160).
pub const SHOTS_UNAVAILABLE: &str =
    "the scenario runner has no offscreen capture yet (ADR-0160): the screenshot was not taken";

/// What a run is called and where it writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunnerOptions {
    /// The scenario file in reports and diagnostics (`scenarios/bot_peeks_wide.ron`).
    pub file: String,
    /// Directory for the run files and [`REPORT_JSON`]; `None` writes nothing.
    pub out_dir: Option<PathBuf>,
    /// The command line written in `run.json` (first element `ferro`).
    pub command: Vec<String>,
}

/// The deterministic result of a scenario run: the content of [`REPORT_JSON`], equal byte for
/// byte between two runs of the same build (no times, no absolute paths).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScenarioResult {
    /// The scenario file, as given in [`RunnerOptions::file`].
    pub file: String,
    /// The scene it ran.
    pub scene: AssetPath,
    /// Seed of the world RNG (the scenario's).
    pub seed: u64,
    /// Ticks requested: `0..run_ticks`.
    pub run_ticks: u64,
    /// Ticks that ran to the end.
    pub completed_ticks: u64,
    /// Hash of the state at the last tick; `None` if the run stopped early.
    pub final_hash: Option<Hash64>,
    /// Passed, failed or error.
    pub outcome: ScenarioOutcome,
    /// One entry per expectation, the early stop and the screenshots.
    pub report: ScenarioReport,
}

/// Everything a scenario run produced.
#[derive(Debug, Clone)]
pub struct ScenarioRun {
    /// The deterministic result ([`REPORT_JSON`]).
    pub result: ScenarioResult,
    /// What the expectations were checked against: snapshots, events, errors, screenshots.
    pub record: RunRecord,
    /// The run summary of `ferro_app` (`run.json`), with the hash of every tick in `hashes`.
    pub run: RunReport,
    /// Files written in the output directory, relative to it, sorted.
    pub files: Vec<String>,
}

/// Why a scenario could not run.
#[derive(Debug, Error)]
pub enum RunnerError {
    /// The scenario breaks a rule of its format (parse or `Scenario::validate`).
    #[error("the scenario `{file}` is invalid: {}", first_message(.diagnostics))]
    Invalid {
        /// The scenario file.
        file: String,
        /// Every problem, errors first.
        diagnostics: Vec<Diagnostic>,
    },
    /// The scene of the scenario has problems.
    #[error("the scene `{scene}` cannot be loaded: {}", first_message(.diagnostics))]
    Scene {
        /// The scene.
        scene: String,
        /// Every problem of the scene and of what it references.
        diagnostics: Vec<Diagnostic>,
    },
    /// The app of the scene cannot be built (the game's setup, spawning the scene).
    #[error("the app of the scene `{scene}` cannot be built: {message}")]
    Build {
        /// The scene.
        scene: String,
        /// The setup errors.
        message: String,
    },
    /// The app given to [`run_app`] is not the fresh app of this scenario.
    #[error("{0}")]
    App(String),
    /// The scenario has input the runner cannot apply yet (ADR-0160).
    #[error("{0}")]
    Input(String),
    /// A run file of `ferro_app` cannot be written.
    #[error(transparent)]
    Output(#[from] OutputError),
    /// A file of the runner cannot be written.
    #[error("cannot write `{}`: {source}", path.display())]
    Write {
        /// The file or folder.
        path: PathBuf,
        /// The I/O error.
        source: std::io::Error,
    },
    /// The state or the events of a tick that ran cannot be captured.
    #[error("cannot capture tick {tick}: {message}")]
    Capture {
        /// The tick.
        tick: u64,
        /// What failed.
        message: String,
    },
}

impl RunnerError {
    /// The problems as diagnostics (one with the message for the kinds without a file).
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::Invalid { diagnostics, .. } | Self::Scene { diagnostics, .. } => {
                diagnostics.clone()
            }
            other => vec![Diagnostic::error(other.to_string())],
        }
    }
}

/// The first error message of `diagnostics`.
fn first_message(diagnostics: &[Diagnostic]) -> String {
    let first = diagnostics
        .iter()
        .find(|d| d.is_error())
        .or_else(|| diagnostics.first())
        .map_or_else(|| "no details".to_owned(), ToString::to_string);
    match diagnostics.iter().filter(|d| d.is_error()).count() {
        0 | 1 => first,
        count => format!("{first} (and {} more)", count - 1),
    }
}

/// Reads the scenario `file` (a content path such as `scenarios/bot_peeks_wide.ron`) from the
/// game's content folder and runs it without writing files: what a game's own `cargo test`
/// calls.
pub fn run_file(game: &Game, file: &str) -> Result<ScenarioRun, RunnerError> {
    let root = game.content_root();
    let invalid = |diagnostic: Diagnostic| RunnerError::Invalid {
        file: file.to_owned(),
        diagnostics: vec![diagnostic],
    };
    let path = AssetPath::parse(file).map_err(|error| {
        invalid(Diagnostic::error(format!(
            "`{file}` is not a content path: {error}"
        )))
    })?;
    let text = root
        .read_to_string(&path)
        .map_err(|error| invalid(error.to_diagnostic()))?;
    let scenario = Scenario::parse(&text, file).map_err(invalid)?;
    let options = RunnerOptions {
        file: file.to_owned(),
        ..RunnerOptions::default()
    };
    run(game, &root, &scenario, &options)
}

/// Runs `scenario` on `game` with the content folder `root`: the app is built from the scene
/// with the scenario's seed (`Game::scene_app`), then [`run_app`] runs it.
pub fn run(
    game: &Game,
    root: &ContentRoot,
    scenario: &Scenario,
    options: &RunnerOptions,
) -> Result<ScenarioRun, RunnerError> {
    check(scenario, options)?;
    let scene = scenario.scene.to_string();
    let built = game
        .scene_app(root, &scenario.scene, Some(scenario.seed))
        .map_err(|error| match error {
            SceneAppError::Load(load) => RunnerError::Scene {
                scene: scene.clone(),
                diagnostics: load.diagnostics,
            },
            other => RunnerError::Build {
                scene: scene.clone(),
                message: other
                    .diagnostics()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            },
        })?;
    let mut app = built.app;
    execute(&mut app, scenario, options)
}

/// Runs `scenario` on `app`, which must be the app of its scene right after loading (tick 0)
/// built with the scenario's seed; for apps built in code (engine tests).
pub fn run_app(
    app: &mut App,
    scenario: &Scenario,
    options: &RunnerOptions,
) -> Result<ScenarioRun, RunnerError> {
    check(scenario, options)?;
    if app.current_tick() != Tick(0) {
        return Err(RunnerError::App(format!(
            "the app has already run {} ticks: a scenario starts from the state right after \
             loading its scene (tick 0)",
            app.current_tick().0
        )));
    }
    if app.seed() != scenario.seed {
        return Err(RunnerError::App(format!(
            "the app was built with seed {} but the scenario has seed {}: build it with the \
             scenario's seed",
            app.seed(),
            scenario.seed
        )));
    }
    execute(app, scenario, options)
}

/// What every run checks first: the rules of the format, and input the runner can apply.
fn check(scenario: &Scenario, options: &RunnerOptions) -> Result<(), RunnerError> {
    let mut diagnostics: Vec<Diagnostic> = scenario.validate(&options.file);
    if diagnostics.iter().any(Diagnostic::is_error) {
        diagnostics.sort_by_key(|d| !d.is_error());
        return Err(RunnerError::Invalid {
            file: options.file.clone(),
            diagnostics,
        });
    }
    match &scenario.input {
        ScenarioInput::Script(steps) if steps.is_empty() => Ok(()),
        ScenarioInput::Script(steps) => Err(RunnerError::Input(format!(
            "the scenario `{}` has a script of {} step(s): the scenario runner cannot apply \
             scripted input yet (ADR-0160), so nothing was run",
            options.file,
            steps.len()
        ))),
        ScenarioInput::Recording(recording) => Err(RunnerError::Input(format!(
            "the scenario `{}` replays `{recording}`: the scenario runner cannot replay input \
             recordings yet (ADR-0160), so nothing was run",
            options.file
        ))),
    }
}

/// Steps the run, captures what the expectations need, evaluates and writes the files.
fn execute(
    app: &mut App,
    scenario: &Scenario,
    options: &RunnerOptions,
) -> Result<ScenarioRun, RunnerError> {
    if let Some(dir) = &options.out_dir {
        files::prepare(dir)?;
    }
    let snapshot_ticks: BTreeSet<u64> = scenario.snapshot_ticks();
    let mut record = RunRecord {
        skipped_shots: scenario
            .shot_ticks()
            .into_iter()
            .map(|tick| (tick, SHOTS_UNAVAILABLE.to_owned()))
            .collect(),
        ..RunRecord::default()
    };
    let mut written = Vec::new();
    let run_options = RunOptions {
        ticks: scenario.run_ticks,
        hash_every: NonZeroU64::new(1),
        out_dir: options.out_dir.clone(),
        command: options.command.clone(),
        scene: scenario.scene.to_string(),
    };
    tracing::debug!(scenario = %options.file, scene = %scenario.scene, "scenario started");
    let mut headless = HeadlessRun::new(app, &run_options)?;
    while let Some(tick) = headless.step()? {
        let world = headless.app().world();
        let capture_error = |message: String| RunnerError::Capture {
            tick: tick.0,
            message,
        };
        record
            .events
            .extend(capture::tick_events(world, tick).map_err(capture_error)?);
        if snapshot_ticks.contains(&tick.0) {
            let snapshot = world
                .snapshot()
                .map_err(|error| capture_error(error.to_string()))?;
            record
                .snapshots
                .push(capture::named_entities(tick.0, &snapshot));
            if let Some(dir) = &options.out_dir {
                written.push(files::write_snapshot(dir, tick.0, &snapshot)?);
            }
        }
    }
    let run = headless.finish()?;
    record.errors = run.errors.iter().map(capture::run_error).collect();
    if let Some(failure) = run.failure() {
        record.stopped_at = Some(failure.tick.map_or(run.completed_ticks, |tick| tick.0));
    }
    let report = evaluate(scenario, &record);
    let result = ScenarioResult {
        file: options.file.clone(),
        scene: scenario.scene.clone(),
        seed: scenario.seed,
        run_ticks: scenario.run_ticks,
        completed_ticks: run.completed_ticks,
        final_hash: run.final_hash,
        outcome: report.outcome(),
        report,
    };
    if let Some(dir) = &options.out_dir {
        written.push(files::write_json(dir, REPORT_JSON, &result)?);
    }
    let mut files: Vec<String> = run.files.iter().cloned().chain(written).collect();
    files.sort();
    tracing::debug!(
        scenario = %options.file,
        outcome = result.outcome.label(),
        "scenario finished"
    );
    Ok(ScenarioRun {
        result,
        record,
        run,
        files,
    })
}
