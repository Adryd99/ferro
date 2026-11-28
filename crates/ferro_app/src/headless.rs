//! The headless runner (design §4, §9; ADR-0013, ADR-0014): exactly N ticks at full speed,
//! without `Extract`, with the event log, per-tick metrics, state hashes, `run.json` and the
//! final state in `snapshot.json` (ADR-0099).
//!
//! [`run_headless`] runs all the ticks at once; [`HeadlessRun`] runs them one step at a time
//! for callers that act between ticks (a scenario runner feeding input and taking snapshots),
//! with the same files and report.

use std::any::Any;
use std::num::NonZeroU64;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ferro_core::{Hash64, SimTime, Tick, TickRate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::app::{App, TickProfile};
use crate::engine::event_lines;
use crate::output::{self, MetricsLine, OutputError, RunFiles, TickHash, nanos};
use crate::phase::Phase;
use crate::schedule::SystemInfo;

/// Command errors logged as warnings before switching to a summary (all go to `run.json`).
const MAX_WARNINGS: usize = 20;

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

/// What went wrong during a run (`errors` in `run.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    /// A command could not be applied; the run continues.
    Command,
    /// A system panicked; the run stops.
    Panic,
    /// The events of a tick could not be serialized; the run stops.
    EventLog,
    /// The state could not be hashed; the run stops.
    Hash,
    /// The caller finished a [`HeadlessRun`] before every requested tick ran.
    Unfinished,
}

/// One error of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunIssue {
    /// Tick it happened in (none for the hash of the initial state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<Tick>,
    /// What kind of error.
    pub kind: IssueKind,
    /// The system involved, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// What happened.
    pub message: String,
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

/// Accumulated time per schedule entry.
struct Timings {
    total: Vec<Duration>,
    max: Vec<Duration>,
    runs: Vec<u64>,
}

impl Timings {
    fn new(len: usize) -> Self {
        Self {
            total: vec![Duration::ZERO; len],
            max: vec![Duration::ZERO; len],
            runs: vec![0; len],
        }
    }

    fn add(&mut self, profile: &TickProfile) {
        for (index, time) in profile.systems.iter().enumerate() {
            if let Some(time) = *time {
                self.total[index] += time;
                self.max[index] = self.max[index].max(time);
                self.runs[index] += 1;
            }
        }
    }

    fn summary(&self, systems: &[SystemInfo]) -> Vec<SystemSummary> {
        systems
            .iter()
            .enumerate()
            .filter(|(index, _)| self.runs[*index] > 0)
            .map(|(index, info)| SystemSummary {
                phase: info.phase,
                name: info.name.clone(),
                total_ns: nanos(self.total[index]),
                mean_ns: nanos(self.total[index]) / self.runs[index],
                max_ns: nanos(self.max[index]),
            })
            .collect()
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
    ticks: u64,
    hash_every: Option<NonZeroU64>,
    files: Option<RunFiles>,
    systems: Vec<SystemInfo>,
    timings: Timings,
    profile: TickProfile,
    report: RunReport,
    /// Real time spent inside steps.
    busy: Duration,
    /// Set when an issue stopped the run.
    stopped: bool,
    command_errors: usize,
    /// Files the caller wrote in the output directory (screenshots), listed after the run files.
    extra_files: Vec<String>,
}

impl<'a> HeadlessRun<'a> {
    /// Starts a run of `options.ticks` ticks of `app`, creating the output files if
    /// `options.out_dir` is set.
    pub fn new(app: &'a mut App, options: &RunOptions) -> Result<Self, OutputError> {
        let files = options
            .out_dir
            .as_deref()
            .map(RunFiles::create)
            .transpose()?;
        let systems = app.systems();
        let report = RunReport {
            command: options.command.clone(),
            scene: options.scene.clone(),
            seed: app.seed(),
            tick_rate: app.tick_rate(),
            ticks: options.ticks,
            completed_ticks: 0,
            completed: false,
            duration_ms: 0.0,
            final_hash: None,
            entities: 0,
            events: 0,
            errors: Vec::new(),
            systems: Vec::new(),
            files: Vec::new(),
            hashes: Vec::new(),
        };
        tracing::info!(
            scene = %options.scene,
            seed = app.seed(),
            ticks = options.ticks,
            "simulation started"
        );
        Ok(Self {
            timings: Timings::new(systems.len()),
            app,
            ticks: options.ticks,
            hash_every: options.hash_every,
            files,
            systems,
            profile: TickProfile::default(),
            report,
            busy: Duration::ZERO,
            stopped: false,
            command_errors: 0,
            extra_files: Vec::new(),
        })
    }

    /// The app, between ticks.
    pub fn app(&self) -> &App {
        self.app
    }

    /// Records a file the caller wrote in the output directory during the run, relative to it
    /// (a screenshot of `ferro render`: `shots/cam_overview_12.png`): `run.json` lists it after
    /// the run files.
    pub fn add_file(&mut self, relative: impl Into<String>) {
        self.extra_files.push(relative.into());
    }

    /// The app, mutably, between ticks (e.g. to set the input of the next tick).
    pub fn app_mut(&mut self) -> &mut App {
        self.app
    }

    /// Whether the run is over: every requested tick ran, or an issue stopped it.
    pub fn is_done(&self) -> bool {
        self.stopped || self.report.completed_ticks == self.ticks
    }

    /// Runs the next tick and records it; `Some(tick)` if it completed and was recorded,
    /// `None` if the run is over (now or before: the report says why). Only I/O errors on
    /// the output files are returned as `Err`.
    pub fn step(&mut self) -> Result<Option<Tick>, OutputError> {
        if self.is_done() {
            return Ok(None);
        }
        let started = Instant::now();
        let outcome = self.record_tick();
        self.busy += started.elapsed();
        outcome
    }

    fn record_tick(&mut self) -> Result<Option<Tick>, OutputError> {
        let next = self
            .app
            .world()
            .get_resource::<SimTime>()
            .map(|time| time.tick);
        let extract = self.app.extract();
        self.app.set_extract(false);
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            self.app.tick_profiled(&mut self.profile)
        }));
        self.app.set_extract(extract);
        let tick_report = match outcome {
            Ok(tick_report) => tick_report,
            Err(payload) => {
                let system = self.app.interrupted_system().map(|info| info.name.clone());
                return Ok(self.stop(RunIssue {
                    tick: next,
                    kind: IssueKind::Panic,
                    system,
                    message: panic_message(payload.as_ref()),
                }));
            }
        };
        // The tick as the systems saw it (`SimTime.tick` during the tick).
        let tick = tick_report.tick;
        self.report.completed_ticks += 1;
        for error in tick_report.commands.errors {
            self.command_errors += 1;
            if self.command_errors <= MAX_WARNINGS {
                tracing::warn!(tick = tick.0, "{error}");
            }
            self.report.errors.push(RunIssue {
                tick: Some(tick),
                kind: IssueKind::Command,
                system: None,
                message: error.to_string(),
            });
        }

        // The world's events and the sound lines of the tick (ADR-0063, ADR-0140).
        let lines = match event_lines(self.app.world(), tick) {
            Ok(lines) => lines,
            Err(error) => return Ok(self.stop(issue(tick, IssueKind::EventLog, &error))),
        };
        let events = lines.len() as u64;
        self.report.events += events;
        if let Some(files) = self.files.as_mut() {
            for line in &lines {
                files.event(line)?;
            }
        }

        let last = self.report.completed_ticks == self.ticks;
        let due = self
            .hash_every
            .is_some_and(|every| (tick.0 + 1).is_multiple_of(every.get()));
        let mut hash_ns = None;
        if last || due {
            let hash_started = Instant::now();
            match self.app.world().state_hash() {
                Ok(hash) => {
                    let line = TickHash { tick, hash };
                    self.report.hashes.push(line);
                    if let Some(files) = self.files.as_mut() {
                        files.hash(&line)?;
                    }
                }
                Err(error) => return Ok(self.stop(issue(tick, IssueKind::Hash, &error))),
            }
            hash_ns = Some(nanos(hash_started.elapsed()));
        }

        self.timings.add(&self.profile);
        if let Some(files) = self.files.as_mut() {
            let entities = self.app.world().entity_count() as u64;
            files.metrics(&MetricsLine::new(
                tick,
                &self.profile,
                &self.systems,
                hash_ns,
                entities,
                events,
            ))?;
        }
        Ok(Some(tick))
    }

    /// Records the issue that stops the run.
    fn stop(&mut self, issue: RunIssue) -> Option<Tick> {
        self.report.errors.push(issue);
        self.stopped = true;
        None
    }

    /// Ends the run: computes the summary, writes `snapshot.json` (the state now) and
    /// `run.json` if there is an output directory, and returns the report. Finishing before
    /// every tick ran records an `unfinished` issue.
    pub fn finish(mut self) -> Result<RunReport, OutputError> {
        let mut report = self.report;
        report.duration_ms = (self.busy.as_secs_f64() * 1e6).round() / 1e3;
        if !self.stopped && report.completed_ticks < self.ticks {
            report.errors.push(RunIssue {
                tick: None,
                kind: IssueKind::Unfinished,
                system: None,
                message: format!(
                    "the run was finished after {} of {} ticks",
                    report.completed_ticks, self.ticks
                ),
            });
            self.stopped = true;
        }
        if !self.stopped {
            if self.ticks == 0 {
                match self.app.world().state_hash() {
                    Ok(hash) => report.final_hash = Some(hash),
                    Err(error) => report.errors.push(RunIssue {
                        tick: None,
                        kind: IssueKind::Hash,
                        system: None,
                        message: error.to_string(),
                    }),
                }
            } else {
                report.final_hash = report.hashes.last().map(|line| line.hash);
            }
            report.completed = report.final_hash.is_some();
        }
        if self.command_errors > MAX_WARNINGS {
            tracing::warn!(
                "{} more command errors; all of them are in run.json",
                self.command_errors - MAX_WARNINGS
            );
        }
        report.entities = self.app.world().entity_count() as u64;
        report.systems = self.timings.summary(&self.systems);
        if let Some(files) = self.files {
            // The state at the end (where it stopped, for a stopped run), for `ferro diff` and
            // `ferro sim --from` (ADR-0099).
            let snapshot = match self.app.world().snapshot() {
                Ok(snapshot) => Some(snapshot.to_pretty_json()),
                Err(error) => {
                    tracing::error!("cannot write {}: {error}", output::SNAPSHOT_JSON);
                    None
                }
            };
            report.files = RunFiles::NAMES
                .iter()
                .filter(|name| snapshot.is_some() || **name != output::SNAPSHOT_JSON)
                .map(|name| (*name).to_owned())
                .chain(self.extra_files)
                .collect();
            files.finish(&report, snapshot.as_deref())?;
        }
        match report.failure() {
            None => tracing::info!(
                final_hash = %report.final_hash.map(|h| h.to_string()).unwrap_or_default(),
                duration_ms = report.duration_ms,
                "simulation finished"
            ),
            Some(failure) => tracing::error!(
                tick = failure.tick.map(|t| t.0),
                system = failure.system.as_deref(),
                "simulation stopped: {}",
                failure.message
            ),
        }
        Ok(report)
    }
}

impl std::fmt::Debug for HeadlessRun<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessRun")
            .field("scene", &self.report.scene)
            .field("ticks", &self.ticks)
            .field("completed_ticks", &self.report.completed_ticks)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

/// An issue that stops the run at `tick`.
fn issue(tick: Tick, kind: IssueKind, error: &dyn std::fmt::Display) -> RunIssue {
    RunIssue {
        tick: Some(tick),
        kind,
        system: None,
        message: error.to_string(),
    }
}

/// The message of a panic payload (`panic!` gives a `&str` or a `String`).
fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "the system panicked with a non-text payload".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use ferro_core::{SimTime, Tick};
    use ferro_ecs::{Component, Name};
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    use super::{HeadlessRun, IssueKind, RunOptions, run_headless};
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
