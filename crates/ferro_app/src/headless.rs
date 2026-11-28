//! The headless runner (design §4, §9; ADR-0013, ADR-0014): exactly N ticks at full speed,
//! without `Extract`, with the event log, per-tick metrics, state hashes and `run.json`.

use std::any::Any;
use std::num::NonZeroU64;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ferro_core::{Hash64, Tick, TickRate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::app::{App, TickProfile};
use crate::output::{EventLine, MetricsLine, OutputError, RunFiles, TickHash, nanos};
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

/// Runs `options.ticks` ticks of `app` at full speed (turning `Extract` off), recording events,
/// metrics and state hashes, and writes the run files if `options.out_dir` is set.
///
/// A panicking system or a serialization failure stops the run: the report then has
/// `completed: false` and the cause as its last error (`run.json` is still written). Only
/// I/O errors on the output files are returned as `Err`.
pub fn run_headless(app: &mut App, options: &RunOptions) -> Result<RunReport, OutputError> {
    let mut files = options
        .out_dir
        .as_deref()
        .map(RunFiles::create)
        .transpose()?;
    app.set_extract(false);
    let systems = app.systems();
    let mut timings = Timings::new(systems.len());
    let mut profile = TickProfile::default();
    let mut report = RunReport {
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
    let first = app.current_tick().0;
    let started = Instant::now();
    let mut stopped = false;
    let mut command_errors = 0;
    for offset in 0..options.ticks {
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| app.tick_profiled(&mut profile)));
        let tick_report = match outcome {
            Ok(tick_report) => tick_report,
            Err(payload) => {
                let system = app.interrupted_system().map(|info| info.name.clone());
                report.errors.push(RunIssue {
                    tick: Some(Tick(first + offset)),
                    kind: IssueKind::Panic,
                    system,
                    message: panic_message(payload.as_ref()),
                });
                stopped = true;
                break;
            }
        };
        // The tick as the systems saw it (`SimTime.tick` during the tick).
        let tick = tick_report.tick;
        report.completed_ticks += 1;
        for error in tick_report.commands.errors {
            command_errors += 1;
            if command_errors <= MAX_WARNINGS {
                tracing::warn!(tick = tick.0, "{error}");
            }
            report.errors.push(RunIssue {
                tick: Some(tick),
                kind: IssueKind::Command,
                system: None,
                message: error.to_string(),
            });
        }

        let records = match app.world().event_records() {
            Ok(records) => records,
            Err(error) => {
                report.errors.push(issue(tick, IssueKind::EventLog, &error));
                stopped = true;
                break;
            }
        };
        let events = records.len() as u64;
        report.events += events;
        if let Some(files) = files.as_mut() {
            for record in records {
                files.event(&EventLine::new(tick, record))?;
            }
        }

        let last = offset + 1 == options.ticks;
        let due = options
            .hash_every
            .is_some_and(|every| (tick.0 + 1).is_multiple_of(every.get()));
        let mut hash_ns = None;
        if last || due {
            let hash_started = Instant::now();
            match app.world().state_hash() {
                Ok(hash) => {
                    let line = TickHash { tick, hash };
                    report.hashes.push(line);
                    if let Some(files) = files.as_mut() {
                        files.hash(&line)?;
                    }
                }
                Err(error) => {
                    report.errors.push(issue(tick, IssueKind::Hash, &error));
                    stopped = true;
                    break;
                }
            }
            hash_ns = Some(nanos(hash_started.elapsed()));
        }

        timings.add(&profile);
        if let Some(files) = files.as_mut() {
            let entities = app.world().entity_count() as u64;
            files.metrics(&MetricsLine::new(
                tick, &profile, &systems, hash_ns, entities, events,
            ))?;
        }
    }
    report.duration_ms = (started.elapsed().as_secs_f64() * 1e6).round() / 1e3;

    if !stopped {
        if options.ticks == 0 {
            match app.world().state_hash() {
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
    if command_errors > MAX_WARNINGS {
        tracing::warn!(
            "{} more command errors; all of them are in run.json",
            command_errors - MAX_WARNINGS
        );
    }
    report.entities = app.world().entity_count() as u64;
    report.systems = timings.summary(&systems);
    if let Some(files) = files {
        report.files = RunFiles::NAMES
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        files.finish(&report)?;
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

    use super::{IssueKind, RunOptions, run_headless};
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
