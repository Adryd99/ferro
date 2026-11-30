//! The scenario runner (design §9, ADR-0072, ADR-0160, ADR-0162): builds a game's app from the
//! scene of a scenario with its seed and its input, runs ticks `0..run_ticks` headless, captures
//! what the expectations need and evaluates them.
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
//! - The event lines of every tick are the ones `HeadlessRun` writes to `events.jsonl`, sound
//!   lines included; the run errors are the issues of `run.json` (failed commands, a panic, a
//!   failed hash).
//! - Input (ADR-0162): a recording is replayed through the engine's replay source; a script is
//!   fed to the app one frame ahead, its `look_at` computed from the state at the end of the
//!   tick before (from the controlled entity's eye: its child with a `Camera`, else its child
//!   marked `Eye`, else its weapon's eye), and its session recorded ([`ScenarioRun::session`],
//!   [`SESSION_INPUT`]); the warnings
//!   of the checks before the run are in [`ScenarioRun::warnings`].
//! - A run that stops early fails the scenario; a `look_at` that cannot be applied stops it
//!   with `HeadlessRun::stop_with`, so its reason is the last error of `run.json` (ADR-0211).
//! - Screenshots (ADR-0200): [`run_with_shots`] captures the ticks of `shots` with the
//!   runtime's offscreen capture into `shots/` (PNG and JSON sidecar) and compares them with
//!   their golden references (`golden/scenario-<name>/`) when the caller gives a golden context;
//!   a failed capture or golden fails the scenario. The other entry points take none.
//! - With an output directory the files of the run are written there (`events.jsonl`,
//!   `hashes.jsonl` with the hash of every tick, `metrics.jsonl`, `run.json`, `snapshot.json`),
//!   plus `snapshot_<tick>.json` for every tick of `Scenario::snapshot_ticks`, the session of a
//!   script, the screenshots and [`REPORT_JSON`], the deterministic [`ScenarioResult`]. The
//!   game's files (its `GameHooks::output`, ADR-0176) are written there too, after a tick in
//!   which one of its sessions ended and when the run ends, as `<folder>/tick-<N>.<extension>`
//!   (`N` the ticks run, never overwriting; ADR-0194), and `run.json` lists them.

mod aim;
mod capture;
mod files;
mod input;
mod script;
mod shots;

use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::path::PathBuf;

use ferro_app::{
    App, EngineError, EngineOptions, Game, HeadlessRun, IssueKind, OutputError, OutputReason,
    RunIssue, RunOptions, RunReport, SceneAppError,
};
use ferro_core::{AssetPath, ContentRoot, Diagnostic, Hash64, Tick};
use ferro_ecs::World;
use ferro_input::InputRecording;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::golden::GoldenReport;
use crate::scenario::{
    RunRecord, Scenario, ScenarioInput, ScenarioOutcome, ScenarioReport, evaluate,
};

pub use files::{REPORT_JSON, SESSION_INPUT, snapshot_file};
pub use input::{check_input, check_scene_input};
pub use shots::{
    GoldenMode, SHOTS_DIR, SHOTS_NEED_A_FOLDER, SHOTS_NOT_REQUESTED, ShotCapture, Shots,
};

use input::Driver;
use shots::{Shooter, ShotFailure};

/// The folder of the scenarios in a content folder.
const SCENARIOS_DIR: &str = "scenarios";

/// The name of the scenario at the content path `file` (ADR-0160): its path under `scenarios/`
/// without `.ron` (`sub/peek`), otherwise the whole path without `.ron`. It names the
/// scenario's output folder in `ferro scenario` and its golden folder (ADR-0200).
pub fn scenario_name(file: &str) -> String {
    let under = file
        .strip_prefix(SCENARIOS_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(file);
    under.strip_suffix(".ron").unwrap_or(under).to_owned()
}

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
    /// For a script: the input of the ticks that ran, as a recording that replays them
    /// identically ([`SESSION_INPUT`] in the output directory); `None` otherwise, or if the
    /// game changed its bindings or look settings during the run (ADR-0052).
    pub session: Option<InputRecording>,
    /// Files written in the output directory, relative to it, sorted.
    pub files: Vec<String>,
    /// The warnings of the checks before the run, which did not stop it: of the format
    /// (`Scenario::validate`, such as an action held past the end) and of the input (a
    /// recording made with other bindings, ADR-0162).
    pub warnings: Vec<Diagnostic>,
    /// The golden checks of the screenshots, in tick order, with the paths of their output
    /// files (ADR-0070, ADR-0200); empty without a golden context.
    pub goldens: Vec<GoldenReport>,
}

/// Why a scenario could not run.
#[derive(Debug, Error)]
pub enum RunnerError {
    /// The scenario breaks a rule of its format (parse or `Scenario::validate`), or its input
    /// does not fit the game's content or its scene (ADR-0162).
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
    /// The engine's subsystems cannot be set up for the scenario from the game's content: its
    /// sounds, its bindings, the recording to replay, or the input source (ADR-0140).
    #[error("the scenario `{file}` cannot be set up: {error}")]
    Engine {
        /// The scenario file.
        file: String,
        /// What the engine reported.
        error: EngineError,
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
            Self::Engine { error, .. } => error.diagnostics(),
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

/// [`RunnerError::Invalid`] for `file` with `diagnostics`, errors first.
fn invalid(file: &str, mut diagnostics: Vec<Diagnostic>) -> RunnerError {
    diagnostics.sort_by_key(|d| !d.is_error());
    RunnerError::Invalid {
        file: file.to_owned(),
        diagnostics,
    }
}

/// Reads the scenario `file` (a content path such as `scenarios/bot_peeks_wide.ron`) from the
/// game's content folder and runs it without writing files: what a game's own `cargo test`
/// calls.
pub fn run_file(game: &Game, file: &str) -> Result<ScenarioRun, RunnerError> {
    let root = game.content_root();
    let invalid = |diagnostic: Diagnostic| invalid(file, vec![diagnostic]);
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
/// with the scenario's seed and input (`Game::scene_app_with`), then run as [`run_app`] does.
/// Screenshots are skipped ([`SHOTS_NOT_REQUESTED`]): [`run_with_shots`] takes them.
pub fn run(
    game: &Game,
    root: &ContentRoot,
    scenario: &Scenario,
    options: &RunnerOptions,
) -> Result<ScenarioRun, RunnerError> {
    run_with_shots(game, root, scenario, options, &mut Shots::not_requested())
}

/// [`run`] taking the screenshots of `shots` as `capture` says (ADR-0200): with
/// [`Shots::Capture`] and an output folder they are written to `shots/` and, with a golden
/// context, compared with their references.
pub fn run_with_shots(
    game: &Game,
    root: &ContentRoot,
    scenario: &Scenario,
    options: &RunnerOptions,
    capture: &mut Shots<'_>,
) -> Result<ScenarioRun, RunnerError> {
    let mut warnings = check(scenario, options)?;
    let file = &options.file;
    let (prepared, input_warnings) =
        input::prepare(scenario, root, file).map_err(|problems| invalid(file, problems))?;
    warnings.extend(input_warnings);
    let scene = scenario.scene.to_string();
    let engine = EngineOptions {
        input: prepared.engine,
        ..EngineOptions::default()
    };
    let built = game
        .scene_app_with(root, &scenario.scene, Some(scenario.seed), engine)
        .map_err(|error| match error {
            SceneAppError::Load(load) => RunnerError::Scene {
                scene: scene.clone(),
                diagnostics: load.diagnostics,
            },
            SceneAppError::Engine(error) => RunnerError::Engine {
                file: file.clone(),
                error,
            },
            other @ SceneAppError::Build(_) => RunnerError::Build {
                scene: scene.clone(),
                message: other
                    .diagnostics()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            },
        })?;
    let problems = check_scene_input(scenario, &built.scene, file);
    if problems.iter().any(Diagnostic::is_error) {
        return Err(invalid(file, problems));
    }
    warnings.extend(problems);
    let mut app = built.app;
    let mut run = execute(
        &mut app,
        scenario,
        options,
        prepared.driver.as_ref(),
        capture,
    )?;
    run.warnings = warnings;
    Ok(run)
}

/// Runs `scenario` on `app`, which must be the app of its scene right after loading (tick 0)
/// built with the scenario's seed; for apps built in code (engine tests). The app has no input
/// of the scenario, so a scenario with input is refused: [`run`] builds the app with it.
pub fn run_app(
    app: &mut App,
    scenario: &Scenario,
    options: &RunnerOptions,
) -> Result<ScenarioRun, RunnerError> {
    let warnings = check(scenario, options)?;
    if let Some(input) = describe_input(&scenario.input) {
        return Err(RunnerError::App(format!(
            "the scenario `{}` has {input}, but an app given to `run_app` has no input of the \
             scenario: `runner::run` builds the app with it (ADR-0162)",
            options.file
        )));
    }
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
    let mut run = execute(app, scenario, options, None, &mut Shots::not_requested())?;
    run.warnings = warnings;
    Ok(run)
}

/// `a script of 3 step(s)`, `the recording `recordings/a.input.ron``; `None` without input.
fn describe_input(input: &ScenarioInput) -> Option<String> {
    match input {
        ScenarioInput::Script(steps) if steps.is_empty() => None,
        ScenarioInput::Script(steps) => Some(format!("a script of {} step(s)", steps.len())),
        ScenarioInput::Recording(path) => Some(format!("the recording `{path}`")),
    }
}

/// What every run checks first: the rules of the format. Returns the warnings.
fn check(scenario: &Scenario, options: &RunnerOptions) -> Result<Vec<Diagnostic>, RunnerError> {
    let diagnostics: Vec<Diagnostic> = scenario.validate(&options.file);
    if diagnostics.iter().any(Diagnostic::is_error) {
        return Err(invalid(&options.file, diagnostics));
    }
    Ok(diagnostics)
}

/// Steps the run (feeding a script's frames between ticks), captures what the expectations
/// need and the screenshots, evaluates and writes the files.
fn execute(
    app: &mut App,
    scenario: &Scenario,
    options: &RunnerOptions,
    driver: Option<&Driver>,
    capture: &mut Shots<'_>,
) -> Result<ScenarioRun, RunnerError> {
    if let Some(dir) = &options.out_dir {
        files::prepare(dir)?;
    }
    if driver.is_some() {
        // Before tick 0: a recording covers the session from its start (ADR-0051).
        ferro_input::start_recording(app.world_mut()).map_err(|error| RunnerError::Build {
            scene: scenario.scene.to_string(),
            message: format!("the input of the script cannot be recorded: {error}"),
        })?;
    }
    let snapshot_ticks: BTreeSet<u64> = scenario.snapshot_ticks();
    let shot_ticks: BTreeSet<u64> = scenario.shot_ticks();
    let mut record = RunRecord::default();
    let name = scenario_name(&options.file);
    let shooter = Shooter::new(
        capture,
        scenario,
        &name,
        options.out_dir.as_deref(),
        app.world(),
    );
    let mut shooter = match shooter {
        Some(Ok(shooter)) => Some(shooter),
        Some(Err(reason)) => {
            record.skipped_shots = shot_ticks
                .iter()
                .map(|&tick| (tick, reason.clone()))
                .collect();
            None
        }
        None => None,
    };
    let mut goldens = Vec::new();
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
    let mut input_stop = None;
    while !headless.is_done() {
        if let Some(driver) = driver {
            let next = headless.app().current_tick().0;
            if let Err(stop) = driver.feed(headless.app().world(), next) {
                // The run files say why it stopped (ADR-0211): the input's reason is the last
                // error of `run.json`, and the last tick that ran ends `hashes.jsonl`.
                headless.stop_with(RunIssue {
                    tick: stop.tick.map(Tick),
                    kind: IssueKind::Unfinished,
                    system: None,
                    message: stop.message.clone(),
                })?;
                input_stop = Some(stop);
                break;
            }
        }
        let Some(tick) = headless.step()? else {
            break;
        };
        if headless.game_session_ended() {
            write_game_files(&mut headless, OutputReason::SessionEnded, &options.file);
        }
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
        if let Some(shooter) = shooter.as_mut().filter(|_| shot_ticks.contains(&tick.0)) {
            match shooter.take(headless.app().world(), tick) {
                Ok(taken) => {
                    record.shots.insert(tick.0, PathBuf::from(&taken.png));
                    headless.add_file(taken.png);
                    headless.add_file(taken.json);
                    if let Some((golden, report)) = taken.golden {
                        record.shot_goldens.insert(tick.0, golden);
                        goldens.push(report);
                    }
                }
                Err(ShotFailure::Shot(reason)) => {
                    tracing::error!(scenario = %options.file, tick = tick.0, "{reason}");
                    record.failed_shots.insert(tick.0, reason);
                }
                Err(ShotFailure::Write(error)) => return Err(error),
            }
        }
    }
    if shooter.is_some() {
        for &tick in &shot_ticks {
            if !record.shots.contains_key(&tick) && !record.failed_shots.contains_key(&tick) {
                record
                    .skipped_shots
                    .insert(tick, format!("the run stopped before tick {tick}"));
            }
        }
    }
    // What the game still has open when the world ends (ADR-0176, ADR-0194).
    write_game_files(&mut headless, OutputReason::RunEnded, &options.file);
    let run = headless.finish()?;
    // The input's reason, when it stopped the run, is the last of the run's errors.
    record.errors = run.errors.iter().map(capture::run_error).collect();
    if let Some(stop) = input_stop {
        record.stopped_at = stop.tick;
    } else if let Some(failure) = run.failure() {
        record.stopped_at = Some(failure.tick.map_or(run.completed_ticks, |tick| tick.0));
    }
    let session = driver.and_then(|_| finish_session(app.world_mut()));
    if let (Some(dir), Some(session)) = (&options.out_dir, &session) {
        written.push(files::write_session(dir, session)?);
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
        session,
        files,
        warnings: Vec::new(),
        goldens,
    })
}

/// Writes the game's files of `reason` in the run's output folder (`HeadlessRun::write_game_files`:
/// `<folder>/tick-<N>.<extension>`, listed in `run.json`; nothing without an output folder,
/// ADR-0194). A game that cannot give or write them is logged: the scenario goes on, its
/// expectations do not read those files.
fn write_game_files(run: &mut HeadlessRun<'_>, reason: OutputReason, scenario: &str) {
    if let Err(error) = run.write_game_files(reason) {
        tracing::error!(scenario, "the game's files are not written: {error}");
    }
}

/// Ends the recording of a script's session: the recording, or `None` with a warning if the
/// game changed its bindings or look settings during the run (the recorder stops there,
/// ADR-0052).
fn finish_session(world: &mut World) -> Option<InputRecording> {
    match ferro_input::finish_recording(world) {
        Ok(session) => Some(session),
        Err(error) => {
            tracing::warn!("the input session of the script is not saved: {error}");
            None
        }
    }
}
