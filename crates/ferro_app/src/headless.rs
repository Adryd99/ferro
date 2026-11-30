//! The headless runner (design §4, §9; ADR-0013, ADR-0014): exactly N ticks at full speed,
//! without `Extract`, with the event log, per-tick metrics, state hashes, `run.json` and the
//! final state in `snapshot.json` (ADR-0099).
//!
//! [`run_headless`] runs all the ticks at once; [`HeadlessRun`] runs them one step at a time
//! for callers that act between ticks (a scenario runner feeding input and taking snapshots),
//! with the same files and report. Both record through [`RunRecorder`].

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use ferro_core::{Hash64, Tick, TickRate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::hooks::{GameOutputError, OutputReason, write_game_files};
pub use crate::issue::{IssueKind, RunIssue};
use crate::output::{OutputError, TickHash};
use crate::phase::Phase;
use crate::recorder::RunRecorder;

/// What [`run_headless`] runs and records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOptions {
    /// Number of ticks to run.
    pub ticks: u64,
    /// Record the state hash after every tick `N` with `(N + 1) % K == 0`; the hash after
    /// the last tick is always recorded.
    pub hash_every: Option<NonZeroU64>,
    /// Directory for the run files (ADR-0014); `None` writes nothing.
    pub out_dir: Option<PathBuf>,
    /// The command line, for `run.json` (first element `ferro`).
    pub command: Vec<String>,
    /// The scene, for `run.json` (`builtin:arena`).
    pub scene: String,
}

/// Real time of one system over the run (metrics only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SystemSummary {
    /// Phase of the system.
    pub phase: Phase,
    /// Name of the system.
    pub name: String,
    /// Total time in nanoseconds.
    pub total_ns: u64,
    /// Mean time per tick in nanoseconds.
    pub mean_ns: u64,
    /// Longest tick in nanoseconds.
    pub max_ns: u64,
}

/// Summary of a run: the content of `run.json` (ADR-0014).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunReport {
    /// The command line (first element `ferro`).
    pub command: Vec<String>,
    /// The scene.
    pub scene: String,
    /// Seed of the world RNG.
    pub seed: u64,
    /// Fixed tick rate.
    pub tick_rate: TickRate,
    /// Ticks requested.
    pub ticks: u64,
    /// Ticks that ran to the end.
    pub completed_ticks: u64,
    /// Whether every requested tick ran and the final state was hashed.
    pub completed: bool,
    /// Real time of the ticks (hashes and logs included), in milliseconds.
    pub duration_ms: f64,
    /// Hash of the state after the last tick (of the initial state for 0 ticks); `None` if
    /// the run stopped.
    pub final_hash: Option<Hash64>,
    /// Live entities at the end.
    pub entities: u64,
    /// Logged events (lines of `events.jsonl`).
    pub events: u64,
    /// Every error, in order; when the run stopped, the last one says why.
    pub errors: Vec<RunIssue>,
    /// Real time per system.
    pub systems: Vec<SystemSummary>,
    /// Files written, relative to the output directory.
    pub files: Vec<String>,
    /// The recorded state hashes (in `hashes.jsonl`, not in `run.json`).
    #[serde(skip)]
    pub hashes: Vec<TickHash>,
}

impl RunReport {
    /// Why the run stopped early, if it did.
    pub fn failure(&self) -> Option<&RunIssue> {
        if self.completed {
            None
        } else {
            self.errors.last()
        }
    }

    /// Number of failed commands.
    pub fn command_errors(&self) -> usize {
        self.errors
            .iter()
            .filter(|issue| issue.kind == IssueKind::Command)
            .count()
    }
}

/// Runs `options.ticks` ticks of `app` at full speed (with `Extract` off during the ticks),
/// recording events, metrics and state hashes, and writes the run files if `options.out_dir`
/// is set: [`HeadlessRun`] stepped to the end.
///
/// A panicking system or a serialization failure stops the run: the report then has
/// `completed: false` and the cause as its last error (`run.json` is still written). Only
/// I/O errors on the output files are returned as `Err`.
pub fn run_headless(app: &mut App, options: &RunOptions) -> Result<RunReport, OutputError> {
    let mut run = HeadlessRun::new(app, options)?;
    while run.step()?.is_some() {}
    run.finish()
}

/// A headless run in progress: [`run_headless`] one tick at a time, for callers that act
/// between ticks (feed the input of the next tick, take a snapshot of the last one) through
/// [`HeadlessRun::app_mut`].
///
/// Each [`HeadlessRun::step`] runs one tick with `Extract` off (the app's own setting is
/// restored right after) and records its events, metrics and hash exactly like
/// `run_headless`; [`HeadlessRun::finish`] writes `run.json` and returns the report. Time spent
/// by the caller between steps is not part of `duration_ms`.
pub struct HeadlessRun<'a> {
    app: &'a mut App,
    recorder: RunRecorder,
    /// Where the run files go, and the game's files (ADR-0194).
    out_dir: Option<PathBuf>,
}

impl<'a> HeadlessRun<'a> {
    /// Starts a run of `options.ticks` ticks of `app`, creating the output files if
    /// `options.out_dir` is set.
    pub fn new(app: &'a mut App, options: &RunOptions) -> Result<Self, OutputError> {
        let recorder = RunRecorder::new(app, options)?;
        Ok(Self {
            app,
            recorder,
            out_dir: options.out_dir.clone(),
        })
    }

    /// Whether one of the game's sessions ended in the tick just run (the game's
    /// `GameHooks::session_ended`, ADR-0176); false for a game without the hook.
    pub fn game_session_ended(&self) -> bool {
        self.app.hooks().session_ended(self.app.world())
    }

    /// Asks the game for its files (`GameHooks::output` with `reason`, ADR-0176) and writes
    /// them in the run's output folder as `<folder>/tick-<N>.<extension>`, `N` the ticks run so
    /// far, never overwriting a file (`-2`, `-3`, ... after the stamp, as
    /// `hooks::write_game_files` does for the window session); `run.json` lists them
    /// (ADR-0194). Nothing without an output folder, a hook or files. Returns the files
    /// written, relative to the output folder with `/` between their parts.
    ///
    /// # Errors
    ///
    /// The game's reason when it cannot give its files, or why they cannot be written (a
    /// folder or an extension that cannot be used, the first file that cannot be written).
    pub fn write_game_files(
        &mut self,
        reason: OutputReason,
    ) -> Result<Vec<String>, GameOutputError> {
        let Some(out) = self.out_dir.clone() else {
            return Ok(Vec::new());
        };
        let files = self
            .app
            .hooks()
            .output(self.app.world(), reason)
            .map_err(GameOutputError::Game)?;
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let stamp = format!("tick-{}", self.app.current_tick().0);
        let written = write_game_files(&out, &stamp, &files)?;
        let listed: Vec<String> = written.iter().map(|path| relative_to(&out, path)).collect();
        for file in &listed {
            tracing::info!(%file, "the game wrote a file");
            self.recorder.add_file(file.clone());
        }
        Ok(listed)
    }

    /// The app, between ticks.
    pub fn app(&self) -> &App {
        self.app
    }

    /// Records a file the caller wrote in the output directory during the run, relative to it
    /// (a screenshot of `ferro render`: `shots/cam_overview_12.png`): `run.json` lists it after
    /// the run files.
    pub fn add_file(&mut self, relative: impl Into<String>) {
        self.recorder.add_file(relative);
    }

    /// The app, mutably, between ticks (e.g. to set the input of the next tick).
    pub fn app_mut(&mut self) -> &mut App {
        self.app
    }

    /// Whether the run is over: every requested tick ran, or an issue stopped it.
    pub fn is_done(&self) -> bool {
        self.recorder.is_done()
    }

    /// Runs the next tick and records it; `Some(tick)` if it completed and was recorded,
    /// `None` if the run is over (now or before: the report says why). Only I/O errors on
    /// the output files are returned as `Err`.
    pub fn step(&mut self) -> Result<Option<Tick>, OutputError> {
        self.recorder.step(self.app)
    }

    /// Ticks completed so far.
    pub fn completed_ticks(&self) -> u64 {
        self.recorder.completed_ticks()
    }

    /// Ends the run before its next tick with the caller's reason (ADR-0211): a replay whose
    /// state differs from its reference, a scenario whose input cannot be applied. `issue`
    /// becomes the last error of `run.json` (no `unfinished` issue is added), the report is not
    /// completed, and the state after the last tick that ran is hashed and ends `hashes.jsonl`
    /// (unless that tick was hashed already), so the run files say where and why the run
    /// stopped. Returns `false`, recording nothing, if the run is already over: every tick
    /// ran, or an issue stopped it.
    ///
    /// # Errors
    ///
    /// If `hashes.jsonl` cannot be written.
    pub fn stop_with(&mut self, issue: RunIssue) -> Result<bool, OutputError> {
        self.recorder.stop_with(self.app, issue)
    }

    /// Ends the run: computes the summary, writes `snapshot.json` (the state now) and
    /// `run.json` if there is an output directory, and returns the report. Finishing before
    /// every tick ran records an `unfinished` issue.
    pub fn finish(self) -> Result<RunReport, OutputError> {
        self.recorder.finish(self.app)
    }
}

impl std::fmt::Debug for HeadlessRun<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessRun")
            .field("recorder", &self.recorder)
            .field("out_dir", &self.out_dir)
            .finish_non_exhaustive()
    }
}

/// `path` relative to `out`, with `/` between its parts (as `run.json` lists files).
fn relative_to(out: &Path, path: &Path) -> String {
    path.strip_prefix(out)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use ferro_core::{SimTime, Tick};
    use ferro_ecs::{Component, Name};
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    use super::{HeadlessRun, IssueKind, RunIssue, RunOptions, run_headless};
    use crate::app::App;
    use crate::phase::Phase;

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
    struct Count(u64);

    fn counting_app() -> App {
        let mut builder = App::builder();
        builder
            .register::<Count>()
            .add_startup("spawn", |world| {
                world.spawn((Name::new("counter"), Count(0)))?;
                Ok(())
            })
            .add_system(Phase::Gameplay, "count", |world| {
                for (_, count) in &mut world.query::<&mut Count>() {
                    count.0 += 1;
                }
            });
        builder.build().expect("build")
    }

    fn options(ticks: u64, hash_every: Option<u64>) -> RunOptions {
        RunOptions {
            ticks,
            hash_every: hash_every.and_then(NonZeroU64::new),
            ..RunOptions::default()
        }
    }

    #[test]
    fn runs_exactly_n_ticks_and_hashes_the_final_state() {
        let mut app = counting_app();
        let report = run_headless(&mut app, &options(10, None)).expect("run");
        assert!(report.completed);
        assert_eq!(report.completed_ticks, 10);
        assert_eq!(app.current_tick(), Tick(10));
        let counter = app.world().find_by_name("counter").expect("entity");
        assert_eq!(app.world().get::<Count>(counter).map(|c| c.0), Some(10));
        // The final hash is the hash of the world as it is after the run.
        assert_eq!(
            report.final_hash,
            Some(app.world().state_hash().expect("hash"))
        );
        assert_eq!(
            report.hashes.len(),
            1,
            "only the last tick without hash_every"
        );
        assert_eq!(report.hashes[0].tick, Tick(9));
        assert_eq!(report.entities, 1);
        assert!(report.errors.is_empty());
        let names: Vec<&str> = report.systems.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["count", "apply_commands"]);
        assert!(report.files.is_empty(), "no output directory");
    }

    #[test]
    fn hash_every_k_records_every_kth_tick_and_the_last() {
        let mut app = counting_app();
        let report = run_headless(&mut app, &options(10, Some(4))).expect("run");
        let ticks: Vec<u64> = report.hashes.iter().map(|h| h.tick.0).collect();
        assert_eq!(ticks, [3, 7, 9]);
        let mut every = counting_app();
        let all = run_headless(&mut every, &options(10, Some(1))).expect("run");
        assert_eq!(all.hashes.len(), 10);
        assert_eq!(all.hashes[3], report.hashes[0], "same state, same hash");
        assert_eq!(all.final_hash, report.final_hash);
    }

    #[test]
    fn zero_ticks_hash_the_initial_state() {
        let mut app = counting_app();
        let report = run_headless(&mut app, &options(0, Some(1))).expect("run");
        assert!(report.completed);
        assert!(report.hashes.is_empty());
        assert_eq!(
            report.final_hash,
            Some(app.world().state_hash().expect("hash"))
        );
    }

    #[test]
    fn a_panic_stops_the_run_with_tick_system_and_message() {
        let mut builder = App::builder();
        builder.add_system(Phase::PostUpdate, "fragile", |world| {
            if world.resource::<SimTime>().tick.0 == 3 {
                panic!("fragile broke");
            }
        });
        let mut app = builder.build().expect("build");
        let report = run_headless(&mut app, &options(10, None)).expect("run");
        assert!(!report.completed);
        assert_eq!(report.completed_ticks, 3);
        assert_eq!(report.final_hash, None);
        let failure = report.failure().expect("failure");
        assert_eq!(failure.kind, IssueKind::Panic);
        assert_eq!(failure.tick, Some(Tick(3)));
        assert_eq!(failure.system.as_deref(), Some("fragile"));
        assert_eq!(failure.message, "fragile broke");
    }

    #[test]
    fn a_stepped_run_lets_the_caller_act_between_ticks() {
        let mut app = counting_app();
        let mut run = HeadlessRun::new(&mut app, &options(5, Some(1))).expect("run");
        let mut seen = Vec::new();
        while !run.is_done() {
            let world = run.app_mut().world_mut();
            let counter = world.find_by_name("counter").expect("entity");
            seen.push(world.get::<Count>(counter).map(|c| c.0));
            if seen.len() == 3 {
                // Input for the next tick: skip one count.
                world.get_mut::<Count>(counter).expect("count").0 += 1;
            }
            assert!(run.step().expect("step").is_some());
        }
        assert_eq!(run.step().expect("no more ticks"), None);
        let report = run.finish().expect("finish");
        assert_eq!(seen, [Some(0), Some(1), Some(2), Some(4), Some(5)]);
        assert!(report.completed);
        assert_eq!(report.hashes.len(), 5);
        assert_eq!(
            report.final_hash,
            Some(app.world().state_hash().expect("hash"))
        );
    }

    #[test]
    fn finishing_early_is_reported() {
        let mut app = counting_app();
        let mut run = HeadlessRun::new(&mut app, &options(10, None)).expect("run");
        run.step().expect("step");
        let report = run.finish().expect("finish");
        assert!(!report.completed);
        assert_eq!(report.final_hash, None);
        let failure = report.failure().expect("why");
        assert_eq!(failure.kind, IssueKind::Unfinished);
        assert_eq!(failure.message, "the run was finished after 1 of 10 ticks");
    }

    #[test]
    fn a_caller_stops_the_run_with_its_reason_and_the_last_state_hashed() {
        let dir = tempfile::tempdir().expect("folder");
        let mut app = counting_app();
        let options = RunOptions {
            out_dir: Some(dir.path().to_path_buf()),
            ..options(10, Some(4))
        };
        let mut run = HeadlessRun::new(&mut app, &options).expect("run");
        for _ in 0..6 {
            run.step().expect("step");
        }
        assert_eq!(run.completed_ticks(), 6);
        let reason = RunIssue {
            tick: Some(Tick(5)),
            kind: IssueKind::Unfinished,
            system: None,
            message: "the state differs at tick 5".to_owned(),
        };
        assert!(run.stop_with(reason.clone()).expect("stop"));
        assert!(run.is_done());
        assert_eq!(run.step().expect("over"), None);
        assert!(
            !run.stop_with(reason.clone()).expect("already over"),
            "a stopped run keeps its reason"
        );
        let report = run.finish().expect("finish");
        assert!(!report.completed);
        assert_eq!(report.final_hash, None);
        assert_eq!(report.errors, [reason], "no `unfinished` issue is added");
        // Tick 3 was due (`hash_every` 4); tick 5, where the run stopped, ends the file.
        let ticks: Vec<u64> = report.hashes.iter().map(|line| line.tick.0).collect();
        assert_eq!(ticks, [3, 5]);
        assert_eq!(
            report.hashes[1].hash,
            app.world().state_hash().expect("hash")
        );
        let written = std::fs::read_to_string(dir.path().join("hashes.jsonl")).expect("file");
        assert_eq!(written.lines().count(), 2);
        let run_json = std::fs::read_to_string(dir.path().join("run.json")).expect("file");
        assert!(
            run_json.contains("the state differs at tick 5"),
            "{run_json}"
        );
    }

    #[test]
    fn stopping_a_run_whose_ticks_all_ran_changes_nothing() {
        let mut app = counting_app();
        let mut run = HeadlessRun::new(&mut app, &options(2, None)).expect("run");
        while run.step().expect("step").is_some() {}
        let issue = RunIssue {
            tick: Some(Tick(1)),
            kind: IssueKind::Unfinished,
            system: None,
            message: "too late".to_owned(),
        };
        assert!(!run.stop_with(issue).expect("over"));
        let report = run.finish().expect("finish");
        assert!(report.completed, "{:?}", report.failure());
        assert!(report.errors.is_empty());
        assert_eq!(report.hashes.len(), 1, "the last tick, hashed once");
    }

    #[test]
    fn a_run_stopped_before_its_first_tick_has_no_hash() {
        let mut app = counting_app();
        let mut run = HeadlessRun::new(&mut app, &options(3, Some(1))).expect("run");
        let issue = RunIssue {
            tick: Some(Tick(0)),
            kind: IssueKind::Unfinished,
            system: None,
            message: "the input of tick 0 cannot be applied".to_owned(),
        };
        assert!(run.stop_with(issue).expect("stop"));
        let report = run.finish().expect("finish");
        assert_eq!(report.completed_ticks, 0);
        assert!(report.hashes.is_empty());
        assert_eq!(
            report.failure().map(|issue| issue.message.as_str()),
            Some("the input of tick 0 cannot be applied")
        );
    }

    #[test]
    fn the_extract_setting_of_the_app_is_kept() {
        let mut builder = App::builder();
        builder.add_system(Phase::Extract, "draw", |_| panic!("Extract runs headless"));
        let mut app = builder.build().expect("build");
        app.set_extract(true);
        let report = run_headless(&mut app, &options(3, None)).expect("run");
        assert!(report.completed, "{:?}", report.failure());
        assert!(app.extract(), "restored after the run");
    }

    #[test]
    fn command_errors_are_recorded_and_the_run_completes() {
        let mut builder = App::builder();
        builder.add_system(Phase::Gameplay, "bad", |world| {
            world.commands().despawn(ferro_ecs::Entity::from_raw(42, 0));
        });
        let mut app = builder.build().expect("build");
        let report = run_headless(&mut app, &options(3, None)).expect("run");
        assert!(report.completed);
        assert_eq!(report.command_errors(), 3);
        assert_eq!(report.errors[1].tick, Some(Tick(1)));
        assert!(report.errors[1].message.contains("despawn 42v0"));
        assert!(report.failure().is_none());
    }
}
