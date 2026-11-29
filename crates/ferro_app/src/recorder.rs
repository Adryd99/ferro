//! The recording of a run (ADR-0013, ADR-0014): events, metrics and state hashes of every tick,
//! then `run.json` and `snapshot.json`. [`RunRecorder`] owns no app: the caller passes it to
//! every step, so the headless runner ([`crate::HeadlessRun`]) and the window session
//! (ADR-0112, which replaces its app when the world is rebuilt) record ticks the same way.

use std::any::Any;
use std::num::NonZeroU64;
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use ferro_core::{SimTime, Tick};

use crate::app::{App, TickProfile};
use crate::engine::event_lines;
use crate::headless::{IssueKind, RunIssue, RunOptions, RunReport, SystemSummary};
use crate::output::{
    self, EventLine, FrameLine, MetricsLine, OutputError, RunFiles, TickHash, nanos,
};
use crate::schedule::SystemInfo;

/// Command errors logged as warnings before switching to a summary (all go to `run.json`).
const MAX_WARNINGS: usize = 20;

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

/// Records the ticks of an app into the run files and the [`RunReport`] (ADR-0014), one
/// [`RunRecorder::step`] at a time, without holding the app between steps.
///
/// By default it records a run of `RunOptions::ticks` ticks with `Extract` off, exactly like
/// `ferro sim`. [`RunRecorder::until_finished`] records a run of unknown length (the window:
/// the final state is hashed when it finishes) and [`RunRecorder::rendering`] keeps the app's
/// own `Extract` setting during the ticks.
pub struct RunRecorder {
    /// Ticks requested; `None` until [`RunRecorder::finish`].
    ticks: Option<u64>,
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
    /// Keep the app's `Extract` setting during the ticks instead of turning it off.
    rendering: bool,
    /// The last tick recorded (ticks are numbered by the world clock, not per run).
    last_tick: Option<Tick>,
}

impl RunRecorder {
    /// Starts recording a run of `options.ticks` ticks of `app`, creating the output files if
    /// `options.out_dir` is set.
    pub fn new(app: &App, options: &RunOptions) -> Result<Self, OutputError> {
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
            ticks: Some(options.ticks),
            hash_every: options.hash_every,
            files,
            timings: Timings::new(systems.len()),
            systems,
            profile: TickProfile::default(),
            report,
            busy: Duration::ZERO,
            stopped: false,
            command_errors: 0,
            extra_files: Vec::new(),
            rendering: false,
            last_tick: None,
        })
    }

    /// The same recorder for a run of unknown length: it goes on until
    /// [`RunRecorder::finish`], which hashes the final state (as the hash of the last tick)
    /// and reports the ticks that ran as the ticks requested.
    pub fn until_finished(mut self) -> Self {
        self.ticks = None;
        self
    }

    /// The same recorder keeping the app's `Extract` setting during the ticks (the window
    /// session renders, ADR-0013); `Extract` systems never change the simulated state, so the
    /// files are the same.
    pub fn rendering(mut self) -> Self {
        self.rendering = true;
        self
    }

    /// Records a file the caller wrote in the output directory during the run, relative to it
    /// (a screenshot of `ferro render`: `shots/cam_overview_12.png`): `run.json` lists it after
    /// the run files.
    pub fn add_file(&mut self, relative: impl Into<String>) {
        self.extra_files.push(relative.into());
    }

    /// Ticks recorded so far.
    pub fn completed_ticks(&self) -> u64 {
        self.report.completed_ticks
    }

    /// Whether the run is over: every requested tick ran, or an issue stopped it.
    pub fn is_done(&self) -> bool {
        self.stopped || self.ticks == Some(self.report.completed_ticks)
    }

    /// The issue that stopped the run, if one did.
    pub fn failure(&self) -> Option<&RunIssue> {
        if self.stopped {
            self.report.errors.last()
        } else {
            None
        }
    }

    /// Runs the next tick of `app` and records it; `Some(tick)` if it completed and was
    /// recorded, `None` if the run is over (now or before: the report says why). Only I/O
    /// errors on the output files are returned as `Err`.
    pub fn step(&mut self, app: &mut App) -> Result<Option<Tick>, OutputError> {
        if self.is_done() {
            return Ok(None);
        }
        let started = Instant::now();
        let outcome = self.record_tick(app);
        self.busy += started.elapsed();
        outcome
    }

    fn record_tick(&mut self, app: &mut App) -> Result<Option<Tick>, OutputError> {
        let next = app.world().get_resource::<SimTime>().map(|time| time.tick);
        let extract = app.extract();
        if !self.rendering {
            app.set_extract(false);
        }
        let outcome =
            panic::catch_unwind(AssertUnwindSafe(|| app.tick_profiled(&mut self.profile)));
        app.set_extract(extract);
        let tick_report = match outcome {
            Ok(tick_report) => tick_report,
            Err(payload) => {
                let system = app.interrupted_system().map(|info| info.name.clone());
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
        self.last_tick = Some(tick);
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
        let lines = match event_lines(app.world(), tick) {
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

        let last = self.ticks == Some(self.report.completed_ticks);
        let due = self
            .hash_every
            .is_some_and(|every| (tick.0 + 1).is_multiple_of(every.get()));
        let mut hash_ns = None;
        if last || due {
            let hash_started = Instant::now();
            if let Err(issue) = self.hash(app, tick)? {
                return Ok(self.stop(issue));
            }
            hash_ns = Some(nanos(hash_started.elapsed()));
        }

        self.timings.add(&self.profile);
        if let Some(files) = self.files.as_mut() {
            let entities = app.world().entity_count() as u64;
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

    /// Records the hash of the state of `app` as the hash after `tick`; the inner error is the
    /// issue that stops the run.
    fn hash(&mut self, app: &App, tick: Tick) -> Result<Result<(), RunIssue>, OutputError> {
        match app.world().state_hash() {
            Ok(hash) => {
                let line = TickHash { tick, hash };
                self.report.hashes.push(line);
                if let Some(files) = self.files.as_mut() {
                    files.hash(&line)?;
                }
                Ok(Ok(()))
            }
            Err(error) => Ok(Err(issue(tick, IssueKind::Hash, &error))),
        }
    }

    /// Appends the line of a presented frame to `metrics.jsonl` (ADR-0112), after the lines of
    /// the ticks of that frame.
    pub fn frame(&mut self, line: &FrameLine) -> Result<(), OutputError> {
        match self.files.as_mut() {
            Some(files) => files.frame(line),
            None => Ok(()),
        }
    }

    /// Records the issue that stops the run.
    fn stop(&mut self, issue: RunIssue) -> Option<Tick> {
        self.report.errors.push(issue);
        self.stopped = true;
        None
    }

    /// Ends the run of `app` before its next tick with the caller's reason (ADR-0211): `issue`
    /// becomes the last error of `run.json`, [`RunRecorder::finish`] records no `unfinished`
    /// issue and the report is not completed. The state after the last tick that ran is hashed
    /// and ends `hashes.jsonl`, unless that tick was hashed already, so the run files describe
    /// where the run stopped. Returns `false`, recording nothing, if the run is already over
    /// (every requested tick ran, or an issue stopped it).
    ///
    /// # Errors
    ///
    /// If `hashes.jsonl` cannot be written.
    pub fn stop_with(&mut self, app: &App, issue: RunIssue) -> Result<bool, OutputError> {
        if self.is_done() {
            return Ok(false);
        }
        if let Some(last) = self.last_tick
            && self.report.hashes.last().map(|line| line.tick) != Some(last)
            && let Err(problem) = self.hash(app, last)?
        {
            // The reason of the caller stays the last error; only the hash line is missing.
            tracing::warn!(
                "the state where the run stopped cannot be hashed: {}",
                problem.message
            );
        }
        self.stop(issue);
        Ok(true)
    }

    /// Writes `line` to `events.jsonl` between two ticks, as a tool's line (a live edit,
    /// ADR-0210): it is counted in `run.json` like the event lines of the ticks.
    ///
    /// # Errors
    ///
    /// If `events.jsonl` cannot be written.
    pub fn log_line(&mut self, line: &EventLine) -> Result<(), OutputError> {
        self.report.events += 1;
        match self.files.as_mut() {
            Some(files) => files.event(line),
            None => Ok(()),
        }
    }

    /// Ends the run with `app` as its final state: computes the summary, writes
    /// `snapshot.json` (the state now) and `run.json` if there is an output directory, and
    /// returns the report. Finishing a run of fixed length before every tick ran records an
    /// `unfinished` issue; a run of unknown length hashes its final state if its last tick was
    /// not hashed yet.
    pub fn finish(mut self, app: &App) -> Result<RunReport, OutputError> {
        let completed = self.report.completed_ticks;
        let requested = self.ticks.unwrap_or(completed);
        self.report.ticks = requested;
        if !self.stopped && completed < requested {
            self.report.errors.push(RunIssue {
                tick: None,
                kind: IssueKind::Unfinished,
                system: None,
                message: format!("the run was finished after {completed} of {requested} ticks"),
            });
            self.stopped = true;
        }
        if !self.stopped
            && let Some(last) = self.last_tick
            && self.report.hashes.last().map(|line| line.tick) != Some(last)
            && let Err(issue) = self.hash(app, last)?
        {
            self.report.errors.push(issue);
            self.stopped = true;
        }
        let mut report = self.report;
        report.duration_ms = (self.busy.as_secs_f64() * 1e6).round() / 1e3;
        if !self.stopped {
            if completed == 0 {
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
        if self.command_errors > MAX_WARNINGS {
            tracing::warn!(
                "{} more command errors; all of them are in run.json",
                self.command_errors - MAX_WARNINGS
            );
        }
        report.entities = app.world().entity_count() as u64;
        report.systems = self.timings.summary(&self.systems);
        if let Some(files) = self.files {
            // The state at the end (where it stopped, for a stopped run), for `ferro diff` and
            // `ferro sim --from` (ADR-0099).
            let snapshot = match app.world().snapshot() {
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

impl std::fmt::Debug for RunRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunRecorder")
            .field("scene", &self.report.scene)
            .field("ticks", &self.ticks)
            .field("completed_ticks", &self.report.completed_ticks)
            .field("stopped", &self.stopped)
            .field("rendering", &self.rendering)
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
    use ferro_core::{SimTime, Tick};

    use super::RunRecorder;
    use crate::app::App;
    use crate::headless::{RunOptions, run_headless};
    use crate::phase::Phase;

    fn app() -> App {
        let mut builder = App::builder();
        builder.add_system(Phase::Gameplay, "tick_tock", |world| {
            let _ = world.resource::<SimTime>().tick;
        });
        builder.build().expect("build")
    }

    #[test]
    fn a_run_of_unknown_length_hashes_its_final_state_once() {
        let mut app = app();
        let options = RunOptions {
            ticks: 0,
            ..RunOptions::default()
        };
        let mut recorder = RunRecorder::new(&app, &options)
            .expect("no files")
            .until_finished();
        for _ in 0..5 {
            assert!(recorder.step(&mut app).expect("step").is_some());
        }
        assert!(!recorder.is_done(), "it goes on until finished");
        let report = recorder.finish(&app).expect("finish");
        assert!(report.completed, "{:?}", report.failure());
        assert_eq!((report.ticks, report.completed_ticks), (5, 5));
        assert_eq!(report.hashes.len(), 1);
        assert_eq!(report.hashes[0].tick, Tick(4));
        assert_eq!(
            report.final_hash,
            Some(app.world().state_hash().expect("hash"))
        );

        // The same five ticks run headless give the same final hash.
        let mut headless = self::app();
        let fixed = run_headless(
            &mut headless,
            &RunOptions {
                ticks: 5,
                ..RunOptions::default()
            },
        )
        .expect("run");
        assert_eq!(fixed.final_hash, report.final_hash);
        assert_eq!(fixed.hashes, report.hashes);
    }

    #[test]
    fn the_final_hash_is_the_last_tick_of_the_world_clock() {
        let mut app = app();
        let options = RunOptions {
            ticks: 3,
            ..RunOptions::default()
        };
        run_headless(&mut app, &options).expect("run");
        let mut recorder = RunRecorder::new(&app, &RunOptions::default())
            .expect("no files")
            .until_finished();
        recorder.step(&mut app).expect("step");
        recorder.step(&mut app).expect("step");
        let report = recorder.finish(&app).expect("finish");
        let ticks: Vec<Tick> = report.hashes.iter().map(|line| line.tick).collect();
        assert_eq!(ticks, [Tick(4)], "ticks 3 and 4 ran in this run");
    }

    #[test]
    fn a_rendering_recorder_runs_the_extract_phase() {
        let mut builder = App::builder();
        builder.add_system(Phase::Extract, "draw", |_| panic!("Extract ran"));
        let mut app = builder.build().expect("build");
        app.set_extract(true);
        let mut recorder = RunRecorder::new(&app, &RunOptions::default())
            .expect("no files")
            .until_finished()
            .rendering();
        assert_eq!(recorder.step(&mut app).expect("step"), None, "it panicked");
        let failure = recorder.failure().expect("stopped");
        assert_eq!(failure.system.as_deref(), Some("draw"));
        assert_eq!(failure.message, "Extract ran");
    }

    #[test]
    fn an_unknown_length_run_without_ticks_hashes_the_initial_state() {
        let app = app();
        let recorder = RunRecorder::new(&app, &RunOptions::default())
            .expect("no files")
            .until_finished();
        let report = recorder.finish(&app).expect("finish");
        assert!(report.completed);
        assert!(report.hashes.is_empty());
        assert_eq!(report.ticks, 0);
        assert_eq!(
            report.final_hash,
            Some(app.world().state_hash().expect("hash"))
        );
    }
}
