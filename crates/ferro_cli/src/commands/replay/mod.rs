//! `ferro replay <recording> --scene <scene> [--check <hashes.jsonl>]`: replays an input
//! recording headless in a scene file of the game for the recording's length, with the run
//! files of `ferro sim`, and checks that every state hash matches a previous run's (design §9,
//! ADR-0051, ADR-0122).

mod check;
mod reference;

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use clap::Args;
use ferro_app::{
    BUILTIN_PREFIX, EngineInput, EngineOptions, HeadlessRun, IssueKind, RunOptions, RunReport,
    TickHash,
};
use ferro_core::Hash64;
use serde::Serialize;

use self::check::{Check, CheckOutcome, Divergence};
use self::reference::Reference;
use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};
use crate::scenes;

/// Arguments of `ferro replay`.
#[derive(Debug, Args)]
pub struct ReplayArgs {
    /// The input recording (*.input.ron): a path in the content folder
    /// (`recordings/a.input.ron`) or on disk. It runs at its tick rate and look settings.
    pub recording: String,

    /// The scene file of the game the session was recorded in (`scenes/fps_course.ron`).
    #[arg(long)]
    pub scene: String,

    /// Compare the state hash after every tick with the hashes.jsonl of a previous run of the
    /// same recording, a path in the content folder or on disk: exit 2 at the first tick that
    /// differs.
    #[arg(long, value_name = "HASHES")]
    pub check: Option<String>,

    /// Output directory for run.json, events.jsonl, metrics.jsonl, hashes.jsonl and
    /// snapshot.json.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Also record the state hash every K ticks in hashes.jsonl (the last tick always is);
    /// `--hash-every 1` writes the reference a later `--check` compares with.
    #[arg(long, value_name = "K", value_parser = clap::value_parser!(u64).range(1..))]
    pub hash_every: Option<u64>,
}

/// `data` of the JSON envelope of `ferro replay` (also of a failed check).
#[derive(Debug, Serialize)]
struct ReplayOutput<'a> {
    scene: &'a str,
    recording: &'a str,
    seed: u64,
    tick_rate: u32,
    /// Ticks the recording lasts.
    recording_ticks: u64,
    /// Ticks run: all of them, or up to the first that differs from the reference.
    ticks: u64,
    /// Hash of the state where the replay ended.
    final_hash: Hash64,
    duration_ms: f64,
    entities: u64,
    events: u64,
    errors: usize,
    out_dir: String,
    files: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    check: Option<CheckOutcome>,
}

/// Replays the recording, checks it if asked and prints the summary.
pub fn run(args: &ReplayArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    if args.scene.starts_with(BUILTIN_PREFIX) {
        return Err(Failure::usage(format!(
            "a recording replays in a scene file of the game; `{}` is a scene written in code, \
             which has no input",
            args.scene
        )));
    }
    let replay = scenes::read_recording(&project, &args.recording)?;
    let recording = replay.file.clone();
    let recording_ticks = replay.recording.ticks;
    let mut check = match &args.check {
        Some(file) => {
            let reference = Reference::locate(&project, file)?;
            reference.fits(recording_ticks, &recording)?;
            Some(Check::new(reference))
        }
        None => None,
    };
    let engine = EngineOptions {
        input: EngineInput::Replay(replay),
        ..EngineOptions::default()
    };
    let mut loaded = scenes::load_with_engine(&project, &args.scene, args.seed, engine)?;
    let options = RunOptions {
        ticks: recording_ticks,
        hash_every: args.hash_every.and_then(NonZeroU64::new),
        out_dir: Some(args.out.clone()),
        command: command_line(),
        scene: loaded.id.clone(),
    };
    let io = |error: ferro_app::OutputError| Failure::io(error.to_string());
    let mut run = HeadlessRun::new(&mut loaded.app, &options).map_err(io)?;
    while let Some(tick) = run.step().map_err(io)? {
        if let Some(check) = check.as_mut()
            && !check.observe(tick, run.app().world())?
        {
            break;
        }
    }
    let mut report = run.finish().map_err(io)?;
    let check = check.map(Check::outcome);
    let divergence = check.as_ref().and_then(|check| check.divergence);
    let final_hash = match (&check, divergence) {
        (Some(check), Some(divergence)) => {
            record_divergence(&mut report, &args.out, &check.reference, divergence)?;
            divergence.found
        }
        _ => completed_hash(&report, &args.out)?,
    };
    let summary = ReplayOutput {
        scene: &report.scene,
        recording: &recording,
        seed: report.seed,
        tick_rate: report.tick_rate.hz(),
        recording_ticks,
        ticks: report.completed_ticks,
        final_hash,
        duration_ms: report.duration_ms,
        entities: report.entities,
        events: report.events,
        errors: report.command_errors(),
        out_dir: args.out.display().to_string(),
        files: &report.files,
        check,
    };
    let failure = divergence.map(|divergence| diverged(&summary, divergence, &args.out, global));
    if global.json {
        if let Some(mut failure) = failure {
            failure.data = Some(output::to_value(&summary)?);
            return Err(failure);
        }
        output::print_success("replay", &summary)?;
    } else {
        output::print_text(&human_summary(&summary))?;
        if let Some(failure) = failure {
            return Err(failure);
        }
    }
    Ok(Exit::Ok)
}

/// Writes in the run folder why a replay that differs from `reference` stopped, which
/// `HeadlessRun` records only as "finished after N of M ticks": the hash of the tick that
/// differs ends `hashes.jsonl` (unless `--hash-every` wrote it already), and the last error of
/// `run.json` gets that tick and a message with both hashes. At the last tick of the recording
/// the run completed and `run.json` says so: its final hash is the one that differs.
fn record_divergence(
    report: &mut RunReport,
    out: &Path,
    reference: &str,
    divergence: Divergence,
) -> Result<(), Failure> {
    if report.hashes.last().map(|line| line.tick) != Some(divergence.tick) {
        let line = TickHash {
            tick: divergence.tick,
            hash: divergence.found,
        };
        append_line(&out.join(ferro_app::output::HASHES_JSONL), &line)?;
        report.hashes.push(line);
    }
    if report.completed {
        return Ok(());
    }
    let (ran, ticks) = (report.completed_ticks, report.ticks);
    let Some(issue) = report
        .errors
        .last_mut()
        .filter(|issue| issue.kind == IssueKind::Unfinished)
    else {
        return Ok(());
    };
    issue.tick = Some(divergence.tick);
    issue.message = format!(
        "the replay differs from `{reference}` at tick {}: expected hash {}, found {}; it \
         stopped there, after {ran} of {ticks} ticks",
        divergence.tick.0, divergence.expected, divergence.found
    );
    let file = out.join(ferro_app::output::RUN_JSON);
    let mut text = output::pretty(&*report)?;
    text.push('\n');
    std::fs::write(&file, text)
        .map_err(|error| Failure::io(format!("cannot write `{}`: {error}", file.display())))
}

/// Appends `line` as one JSON line to the file `path`.
fn append_line(path: &Path, line: &TickHash) -> Result<(), Failure> {
    use std::io::Write as _;
    let cannot = |error: &dyn std::fmt::Display| {
        Failure::io(format!("cannot write `{}`: {error}", path.display()))
    };
    let text = serde_json::to_string(line).map_err(|error| cannot(&error))?;
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .and_then(|mut file| writeln!(file, "{text}"))
        .map_err(|error| cannot(&error))
}

/// The `test_failed` failure of a replay that differs from its reference at `divergence`,
/// with the commands that show why.
fn diverged(
    summary: &ReplayOutput<'_>,
    divergence: Divergence,
    out: &Path,
    global: &GlobalArgs,
) -> Failure {
    let tick = divergence.tick.0;
    let reference = summary
        .check
        .as_ref()
        .map_or("the reference", |check| check.reference.as_str());
    let identical = summary.check.as_ref().map_or(0, |check| check.identical);
    let snapshot = slashes(&out.join(ferro_app::output::SNAPSHOT_JSON));
    Failure::test_failed(
        format!(
            "the replay of `{recording}` differs from `{reference}` at tick {tick}: expected \
             hash {expected}, found {found} ({identical} earlier hashes identical). The state at \
             tick {tick} is in {snapshot}; on the machine that wrote `{reference}`, `{sim}` \
             writes the same state to <dir>/snapshot.json, and `ferro diff <dir>/snapshot.json \
             {snapshot}` lists the fields that differ",
            recording = summary.recording,
            expected = divergence.expected,
            found = divergence.found,
            sim = sim_command(summary, global, tick + 1),
        ),
        None,
    )
}

/// The `ferro sim` command line that replays the first `ticks` ticks of this replay: the same
/// game and content folder (when they were given), scene, recording and seed.
fn sim_command(summary: &ReplayOutput<'_>, global: &GlobalArgs, ticks: u64) -> String {
    let mut words = vec!["ferro".to_owned()];
    if let Some(game) = &global.game {
        words.extend(["--game".to_owned(), shell_word(game)]);
    }
    if let Some(content) = &global.content {
        words.extend(["--content".to_owned(), shell_word(&slashes(content))]);
    }
    words.extend([
        "sim".to_owned(),
        shell_word(summary.scene),
        "--input".to_owned(),
        shell_word(summary.recording),
        "--seed".to_owned(),
        summary.seed.to_string(),
        "--ticks".to_owned(),
        ticks.to_string(),
        "--out".to_owned(),
        "<dir>".to_owned(),
    ]);
    words.join(" ")
}

/// `word` as one argument of a command line: as it is, or in double quotes when it has
/// characters a shell would split or interpret.
fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:@+=,~%".contains(c));
    if plain {
        word.to_owned()
    } else {
        format!("\"{}\"", word.replace('"', "\\\""))
    }
}

/// `path` with `/` between its parts on every platform, as the messages of the CLI write paths.
fn slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// The final hash of a completed replay, or the internal failure that stopped it.
fn completed_hash(report: &RunReport, out: &Path) -> Result<Hash64, Failure> {
    if let Some(failure) = report.failure() {
        let tick = failure
            .tick
            .map_or_else(String::new, |tick| format!(" at tick {}", tick.0));
        let system = failure
            .system
            .as_deref()
            .map_or_else(String::new, |system| format!(" in system `{system}`"));
        return Err(Failure::internal(format!(
            "the replay stopped{tick}{system}: {}; details in {}",
            failure.message,
            out.join(ferro_app::output::RUN_JSON).display()
        )));
    }
    report
        .final_hash
        .ok_or_else(|| Failure::internal("the replay completed without a final hash"))
}

/// The short text summary printed without `--json`.
fn human_summary(summary: &ReplayOutput<'_>) -> String {
    let rate = if summary.duration_ms > 0.0 {
        format!(
            " ({:.0} ticks/s)",
            summary.ticks as f64 * 1000.0 / summary.duration_ms
        )
    } else {
        String::new()
    };
    let ticks = if summary.ticks == summary.recording_ticks {
        format!("{} ticks", summary.ticks)
    } else {
        format!("{} of {} ticks", summary.ticks, summary.recording_ticks)
    };
    let check = match &summary.check {
        None => String::new(),
        Some(check) => match check.divergence {
            Some(divergence) => format!(
                "\ncheck: tick {} differs from {} after {} identical hashes",
                divergence.tick.0, check.reference, check.identical
            ),
            None => format!(
                "\ncheck: {} hashes identical to {}{}",
                check.identical,
                check.reference,
                match (check.first_tick, check.last_tick) {
                    (Some(first), Some(last)) => format!(" (ticks {} to {})", first.0, last.0),
                    _ => String::new(),
                }
            ),
        },
    };
    format!(
        "{}: replayed {}, {ticks} at {} Hz, seed {}, in {:.1} ms{rate}\n\
         final hash {}\n\
         {} entities, {} events, {} errors{check}\n\
         output in {} ({})",
        summary.scene,
        summary.recording,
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
fn command_line() -> Vec<String> {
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
    use std::path::{Path, PathBuf};

    use ferro_core::{Hash64, Tick};

    use super::{CheckOutcome, Divergence, ReplayOutput, diverged, human_summary, shell_word};
    use crate::cli::{GlobalArgs, LogLevel};
    use crate::output::Exit;

    fn output(files: &[String], check: Option<CheckOutcome>, ticks: u64) -> ReplayOutput<'_> {
        ReplayOutput {
            scene: "scenes/course.ron",
            recording: "recordings/a.input.ron",
            seed: 7,
            tick_rate: 128,
            recording_ticks: 100,
            ticks,
            final_hash: Hash64(0xab),
            duration_ms: 50.0,
            entities: 3,
            events: 9,
            errors: 0,
            out_dir: "out".to_owned(),
            files,
            check,
        }
    }

    fn outcome(divergence: Option<Divergence>) -> CheckOutcome {
        CheckOutcome {
            reference: "ref/hashes.jsonl".to_owned(),
            hashes: 100,
            identical: 41,
            first_tick: Some(Tick(0)),
            last_tick: Some(Tick(40)),
            divergence,
        }
    }

    fn global(game: Option<&str>, content: Option<&str>) -> GlobalArgs {
        GlobalArgs {
            json: false,
            log_level: LogLevel::Info,
            game: game.map(str::to_owned),
            content: content.map(PathBuf::from),
        }
    }

    const DIVERGENCE: Divergence = Divergence {
        tick: Tick(41),
        expected: Hash64(1),
        found: Hash64(2),
    };

    #[test]
    fn human_summaries_say_what_ran_and_what_the_check_found() {
        let files = vec!["run.json".to_owned()];
        assert_eq!(
            human_summary(&output(&files, None, 100)),
            "scenes/course.ron: replayed recordings/a.input.ron, 100 ticks at 128 Hz, seed 7, \
             in 50.0 ms (2000 ticks/s)\n\
             final hash 00000000000000ab\n\
             3 entities, 9 events, 0 errors\n\
             output in out (run.json)"
        );
        let checked = output(&files, Some(outcome(None)), 100);
        assert!(
            human_summary(&checked)
                .contains("\ncheck: 41 hashes identical to ref/hashes.jsonl (ticks 0 to 40)\n"),
            "{}",
            human_summary(&checked)
        );
        let stopped = output(&files, Some(outcome(Some(DIVERGENCE))), 42);
        let text = human_summary(&stopped);
        assert!(text.contains("42 of 100 ticks"), "{text}");
        assert!(
            text.contains("\ncheck: tick 41 differs from ref/hashes.jsonl after 41 identical"),
            "{text}"
        );
    }

    #[test]
    fn a_divergence_names_the_tick_the_hashes_and_the_commands_that_show_why() {
        let files = vec!["run.json".to_owned()];
        let stopped = output(&files, Some(outcome(Some(DIVERGENCE))), 42);
        let failure = diverged(
            &stopped,
            DIVERGENCE,
            &Path::new("runs").join("b"),
            &global(None, None),
        );
        assert_eq!(
            (failure.exit, failure.kind),
            (Exit::TestFailed, "test_failed")
        );
        assert_eq!(
            failure.message,
            "the replay of `recordings/a.input.ron` differs from `ref/hashes.jsonl` at tick 41: \
             expected hash 0000000000000001, found 0000000000000002 (41 earlier hashes \
             identical). The state at tick 41 is in runs/b/snapshot.json; on the machine that \
             wrote `ref/hashes.jsonl`, `ferro sim scenes/course.ron --input \
             recordings/a.input.ron --seed 7 --ticks 42 --out <dir>` writes the same state to \
             <dir>/snapshot.json, and `ferro diff <dir>/snapshot.json runs/b/snapshot.json` \
             lists the fields that differ"
        );
    }

    #[test]
    fn the_suggested_command_runs_the_same_game_content_and_seed() {
        let files = vec!["run.json".to_owned()];
        let mut stopped = output(&files, Some(outcome(Some(DIVERGENCE))), 42);
        stopped.seed = 99;
        stopped.recording = "C:/My Sessions/a.input.ron";
        let failure = diverged(
            &stopped,
            DIVERGENCE,
            Path::new("out"),
            &global(Some("angle_trainer"), Some(r"D:\content")),
        );
        assert!(
            failure.message.contains(
                "`ferro --game angle_trainer --content D:/content sim scenes/course.ron --input \
                 \"C:/My Sessions/a.input.ron\" --seed 99 --ticks 42 --out <dir>`"
            ),
            "{}",
            failure.message
        );
    }

    #[test]
    fn shell_words_are_quoted_when_a_shell_would_split_them() {
        assert_eq!(shell_word("scenes/fps_course.ron"), "scenes/fps_course.ron");
        assert_eq!(shell_word("D:/a-b/c_d.input.ron"), "D:/a-b/c_d.input.ron");
        assert_eq!(shell_word("my run/a.ron"), "\"my run/a.ron\"");
        assert_eq!(shell_word("a\"b"), "\"a\\\"b\"");
        assert_eq!(shell_word(""), "\"\"");
    }
}
