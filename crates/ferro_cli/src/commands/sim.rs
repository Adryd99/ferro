//! `ferro sim <scene> --ticks N`: runs a scene headless at full speed and writes the run
//! files (design §9, ADR-0013, ADR-0014) and the game's files, such as the trainer's session
//! history (`<out>/<folder>/tick-<N>.<extension>`, ADR-0176, ADR-0194); with `--from` it
//! continues from a snapshot, with `--set` it changes fields first (ADR-0099), with `--input`
//! it replays a recording (ADR-0140).

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use clap::Args;
use ferro_app::{
    App, BUILTIN_PREFIX, EngineInput, EngineOptions, HeadlessRun, OutputReason, RunOptions,
    RunReport,
};
use ferro_core::Hash64;
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};
use crate::scenes;
use crate::set::{self, Assignment};

/// Arguments of `ferro sim`.
#[derive(Debug, Args)]
pub struct SimArgs {
    /// Scene to run: a scene file in the content folder (`scenes/range_a.ron`) or
    /// `builtin:<name>`, a scene written in code.
    pub scene: String,

    /// Number of ticks to run (after the snapshot's tick with --from); with --input the
    /// default is the rest of the recording.
    #[arg(long, required_unless_present = "input")]
    pub ticks: Option<u64>,

    /// Replay this input recording (*.input.ron): a path in the content folder
    /// (`recordings/a.input.ron`) or on disk. The scene runs at its tick rate.
    #[arg(long, value_name = "RECORDING")]
    pub input: Option<String>,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long, conflicts_with = "from")]
    pub seed: Option<u64>,

    /// Continue from this snapshot (`ferro inspect --out`, or snapshot.json of a run) of the
    /// same scene: the state at tick N continues with tick N + 1. With --input, a snapshot of
    /// the same replay: its look settings must turn the view like the recording's.
    #[arg(long, value_name = "SNAPSHOT")]
    pub from: Option<PathBuf>,

    /// Change a field before running: `[entity:]Component.field=value` or
    /// `Resource.field=value` (value as JSON; a bare word is a string). Repeatable.
    #[arg(long = "set", value_name = "[ENTITY:]PATH=VALUE")]
    pub set: Vec<Assignment>,

    /// Output directory for run.json, events.jsonl, metrics.jsonl, hashes.jsonl,
    /// snapshot.json and the game's files (`sessions/tick-<N>.json` for the trainer).
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,

    /// Also record the state hash every K ticks in hashes.jsonl (the last tick always is).
    #[arg(long, value_name = "K", value_parser = clap::value_parser!(u64).range(1..))]
    pub hash_every: Option<u64>,
}

/// `data` of the JSON envelope of `ferro sim`.
#[derive(Debug, Serialize)]
struct SimOutput<'a> {
    scene: &'a str,
    seed: u64,
    tick_rate: u32,
    first_tick: u64,
    ticks: u64,
    final_hash: Hash64,
    duration_ms: f64,
    entities: u64,
    events: u64,
    errors: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<String>,
    out_dir: String,
    files: &'a [String],
}

/// Runs the scene and prints the summary.
pub fn run(args: &SimArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let replay = match &args.input {
        Some(_) if args.scene.starts_with(BUILTIN_PREFIX) => {
            return Err(Failure::usage(format!(
                "--input replays a recording in a scene file of the game; `{}` is a scene \
                 written in code, which has no input",
                args.scene
            )));
        }
        Some(file) => Some(scenes::read_recording(&project, file)?),
        None => None,
    };
    let recording = replay
        .as_ref()
        .map(|replay| (replay.file.clone(), replay.recording.ticks));
    let engine = EngineOptions {
        input: replay.map_or(EngineInput::None, EngineInput::Replay),
        ..EngineOptions::default()
    };
    let mut loaded = scenes::load_with_engine(&project, &args.scene, args.seed, engine)?;
    if let Some(file) = &args.from {
        // `App::restore` refuses a snapshot without look settings, or whose look settings do
        // not fit the replay (ADR-0140): a `validation` failure naming the snapshot's field.
        scenes::restore(&mut loaded.app, file)?;
    }
    set::apply(loaded.app.world_mut(), &args.set)?;
    let first_tick = loaded.app.current_tick().0;
    // Without --ticks, the run ends where the recording ends.
    let ticks = match (args.ticks, &recording) {
        (Some(ticks), _) => ticks,
        (None, Some((_, length))) => length.saturating_sub(first_tick),
        (None, None) => return Err(Failure::usage("--ticks is required without --input")),
    };
    let options = RunOptions {
        ticks,
        hash_every: args.hash_every.and_then(NonZeroU64::new),
        out_dir: Some(args.out.clone()),
        command: command_line(),
        scene: loaded.id.clone(),
    };
    let report = run_with_game_files(&mut loaded.app, &options)?;
    let final_hash = completed_hash(&report, &args.out)?;

    let summary = SimOutput {
        scene: &report.scene,
        seed: report.seed,
        tick_rate: report.tick_rate.hz(),
        first_tick,
        ticks: report.completed_ticks,
        final_hash,
        duration_ms: report.duration_ms,
        entities: report.entities,
        events: report.events,
        errors: report.errors.len(),
        from: args.from.as_ref().map(|file| file.display().to_string()),
        input: recording.map(|(file, _)| file),
        out_dir: args.out.display().to_string(),
        files: &report.files,
    };
    if global.json {
        output::print_success("sim", &summary)?;
    } else {
        output::print_text(&human_summary(&summary))?;
    }
    Ok(Exit::Ok)
}

/// Runs `app` like `run_headless` and writes the game's files in the output folder as a played
/// session would (ADR-0176, ADR-0194): after every tick in which one of the game's sessions
/// ended, and what is still open when the run ends, listed in `run.json`. A game whose files
/// cannot be written is logged; the run goes on.
fn run_with_game_files(app: &mut App, options: &RunOptions) -> Result<RunReport, Failure> {
    let io = |error: ferro_app::OutputError| Failure::io(error.to_string());
    let mut run = HeadlessRun::new(app, options).map_err(io)?;
    while run.step().map_err(io)?.is_some() {
        if run.game_session_ended() {
            write_game_files(&mut run, OutputReason::SessionEnded);
        }
    }
    write_game_files(&mut run, OutputReason::RunEnded);
    run.finish().map_err(io)
}

/// The game's files of `reason`, logged when they cannot be written.
fn write_game_files(run: &mut HeadlessRun<'_>, reason: OutputReason) {
    if let Err(error) = run.write_game_files(reason) {
        tracing::error!("the game's files are not written: {error}");
    }
}

/// The final hash of a completed run, or the internal failure that stopped it.
pub(crate) fn completed_hash(report: &RunReport, out: &Path) -> Result<Hash64, Failure> {
    if let Some(failure) = report.failure() {
        let tick = failure
            .tick
            .map_or_else(String::new, |tick| format!(" at tick {}", tick.0));
        let system = failure
            .system
            .as_deref()
            .map_or_else(String::new, |system| format!(" in system `{system}`"));
        return Err(Failure::internal(format!(
            "the simulation stopped{tick}{system}: {}; details in {}",
            failure.message,
            out.join(ferro_app::output::RUN_JSON).display()
        )));
    }
    report
        .final_hash
        .ok_or_else(|| Failure::internal("the run completed without a final hash"))
}

/// The short text summary printed without `--json`.
fn human_summary(summary: &SimOutput<'_>) -> String {
    let rate = if summary.duration_ms > 0.0 {
        format!(
            " ({:.0} ticks/s)",
            summary.ticks as f64 * 1000.0 / summary.duration_ms
        )
    } else {
        String::new()
    };
    let from = match &summary.from {
        Some(file) => format!(" from tick {} ({file})", summary.first_tick),
        None => String::new(),
    };
    let input = match &summary.input {
        Some(file) => format!(" with input {file}"),
        None => String::new(),
    };
    format!(
        "{}: {} ticks{from}{input} at {} Hz, seed {}, in {:.1} ms{rate}\n\
         final hash {}\n\
         {} entities, {} events, {} errors\n\
         output in {} ({})",
        summary.scene,
        summary.ticks,
        summary.tick_rate,
        summary.seed,
        summary.duration_ms,
        summary.final_hash,
        summary.entities,
        summary.events,
        summary.errors,
        summary.out_dir,
        summary.files.join(", ")
    )
}

/// The command line for `run.json`, starting with `ferro` whatever the binary path.
pub(crate) fn command_line() -> Vec<String> {
    std::iter::once("ferro".to_owned())
        .chain(
            std::env::args_os()
                .skip(1)
                .map(|arg| arg.to_string_lossy().into_owned()),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ferro_app::{IssueKind, RunIssue, RunReport};
    use ferro_core::{Hash64, Tick, TickRate};

    use super::{SimOutput, completed_hash, human_summary};
    use crate::output::Exit;

    fn report(completed: bool, errors: Vec<RunIssue>) -> RunReport {
        RunReport {
            command: vec!["ferro".to_owned()],
            scene: "builtin:test".to_owned(),
            seed: 1,
            tick_rate: TickRate::DEFAULT,
            ticks: 10,
            completed_ticks: if completed { 10 } else { 4 },
            completed,
            duration_ms: 2.0,
            final_hash: completed.then_some(Hash64(7)),
            entities: 0,
            events: 0,
            errors,
            systems: Vec::new(),
            files: Vec::new(),
            hashes: Vec::new(),
        }
    }

    #[test]
    fn a_stopped_run_is_an_internal_error_naming_tick_system_and_run_json() {
        let panic = RunIssue {
            tick: Some(Tick(4)),
            kind: IssueKind::Panic,
            system: Some("fire".to_owned()),
            message: "boom".to_owned(),
        };
        let failure =
            completed_hash(&report(false, vec![panic]), Path::new("out")).expect_err("stopped");
        assert_eq!(failure.exit, Exit::Internal);
        assert!(
            failure.message.starts_with(
                "the simulation stopped at tick 4 in system `fire`: boom; details in out"
            ),
            "{}",
            failure.message
        );
        assert!(failure.message.ends_with("run.json"));
    }

    #[test]
    fn command_errors_do_not_fail_the_run() {
        let command = RunIssue {
            tick: Some(Tick(1)),
            kind: IssueKind::Command,
            system: None,
            message: "command #0 failed".to_owned(),
        };
        let hash = completed_hash(&report(true, vec![command]), Path::new("out"));
        assert_eq!(hash.ok(), Some(Hash64(7)));
    }

    #[test]
    fn human_summary_is_short() {
        let files = vec!["run.json".to_owned()];
        let mut summary = SimOutput {
            scene: "builtin:arena",
            seed: 42,
            tick_rate: 128,
            first_tick: 0,
            ticks: 100,
            final_hash: Hash64(0xab),
            duration_ms: 50.0,
            entities: 3,
            events: 9,
            errors: 0,
            from: None,
            input: None,
            out_dir: "out".to_owned(),
            files: &files,
        };
        assert_eq!(
            human_summary(&summary),
            "builtin:arena: 100 ticks at 128 Hz, seed 42, in 50.0 ms (2000 ticks/s)\n\
             final hash 00000000000000ab\n\
             3 entities, 9 events, 0 errors\n\
             output in out (run.json)"
        );
        summary.first_tick = 500;
        summary.from = Some("mid.json".to_owned());
        assert!(
            human_summary(&summary)
                .starts_with("builtin:arena: 100 ticks from tick 500 (mid.json) at 128 Hz"),
            "{}",
            human_summary(&summary)
        );
        summary.input = Some("recordings/walk.input.ron".to_owned());
        assert!(
            human_summary(&summary).starts_with(
                "builtin:arena: 100 ticks from tick 500 (mid.json) with input \
                 recordings/walk.input.ron at 128 Hz"
            ),
            "{}",
            human_summary(&summary)
        );
    }
}
