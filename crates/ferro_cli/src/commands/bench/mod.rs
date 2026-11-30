//! `ferro bench <scene>`: runs a scene headless with one offscreen frame after every tick and
//! reports CPU time per tick and system, GPU time per pass and the frame counters, optionally
//! against a baseline of the same adapter (design §6, §9, §10; ADR-0203).

mod text;

use std::fs;
use std::path::{Path, PathBuf};

use clap::Args;
use ferro_app::render::{CameraChoice, ShotSpec, View};
use ferro_core::Diagnostic;
use ferro_testkit::bench::{
    self, BaselineComparison, BenchError, BenchOptions, BenchReport, BenchSetup, BuildInfo,
    DEFAULT_NOISE_FLOOR_MS, DEFAULT_TOLERANCE, Incompatible, TimeStatus, Tolerance,
};
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::commands::sim::command_line;
use crate::games::Project;
use crate::offscreen::{self, on_disk, shot_failure};
use crate::output::{self, Exit, Failure, VersionInfo};
use crate::scenes;
use crate::set::Assignment;

/// Arguments of `ferro bench`.
#[derive(Debug, Args)]
pub struct BenchArgs {
    /// Scene to measure: a scene file in the content folder (`scenes/fps_course.ron`) or
    /// `builtin:<name>`.
    pub scene: String,

    /// Frames to measure, one tick each.
    #[arg(long, value_name = "N", default_value_t = 300,
          value_parser = clap::value_parser!(u64).range(1..))]
    pub frames: u64,

    /// Frames (and their ticks) run first and left out of the statistics: pipelines, uploads,
    /// caches and the GPU clock settle.
    #[arg(long, value_name = "N", default_value_t = 30)]
    pub warmup: u64,

    /// Frame width in pixels (default: 2560 x 1440, the resolution of the design's target).
    #[arg(long, value_name = "W", default_value_t = 2560,
          value_parser = clap::value_parser!(u32).range(1..=16384))]
    pub width: u32,

    /// Frame height in pixels.
    #[arg(long, value_name = "H", default_value_t = 1440,
          value_parser = clap::value_parser!(u32).range(1..=16384))]
    pub height: u32,

    /// Camera entity to render from (default: the scene's primary camera, else the first).
    #[arg(long, value_name = "NAME")]
    pub camera: Option<String>,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Replay this input recording (*.input.ron) while measuring: a path in the content folder
    /// (`recordings/a.input.ron`) or on disk.
    #[arg(long, value_name = "RECORDING")]
    pub input: Option<String>,

    /// Change a field before running: `[entity:]Component.field=value` or
    /// `Resource.field=value`. Repeatable.
    #[arg(long = "set", value_name = "[ENTITY:]PATH=VALUE")]
    pub set: Vec<Assignment>,

    /// Output directory for the run files, bench.json and the image of the last frame.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,

    /// Compare with a baseline: FILE on disk or, without a value, the baseline of the scene on
    /// this adapter in the content folder (bench/<scene>.<adapter>.json). A regression exits
    /// with 2.
    #[arg(long, value_name = "FILE")]
    pub baseline: Option<Option<PathBuf>>,

    /// Save the result as a baseline: FILE on disk or, without a value, the baseline of the
    /// scene on this adapter in the content folder.
    #[arg(long, value_name = "FILE")]
    pub save_baseline: Option<Option<PathBuf>>,

    /// How much slower the minimum of a time series (tick, system, pass, frame) may get than in
    /// the baseline before it is a regression (0.25 = 25 %).
    #[arg(long, value_name = "R", default_value_t = DEFAULT_TOLERANCE)]
    pub tolerance: f64,

    /// Changes of a minimum smaller than this many milliseconds are noise.
    #[arg(long, value_name = "MS", default_value_t = DEFAULT_NOISE_FLOOR_MS)]
    pub noise_floor_ms: f64,
}

/// A baseline read from a file.
struct Baseline {
    /// The file, as shown in messages.
    file: PathBuf,
    /// Its report.
    report: BenchReport,
}

/// The comparison with a baseline in the JSON output.
#[derive(Debug, Serialize)]
struct BaselineLine<'a> {
    /// The baseline file.
    file: String,
    /// The comparison.
    comparison: &'a BaselineComparison,
}

/// `data` of the JSON envelope.
#[derive(Debug, Serialize)]
struct BenchOutput<'a> {
    /// The content of `bench.json`.
    report: &'a BenchReport,
    /// The output directory.
    out_dir: String,
    /// The files written, relative to the output directory.
    files: &'a [String],
    /// Warnings of the extract and of the adapter.
    warnings: &'a [String],
    /// The comparison with `--baseline`, if asked.
    baseline: Option<BaselineLine<'a>>,
    /// The baseline written by `--save-baseline`, if asked.
    saved_baseline: Option<String>,
}

/// Measures the scene, compares and saves the baseline as asked, prints the result.
pub fn run(args: &BenchArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let tolerance = Tolerance {
        relative: args.tolerance,
        noise_floor_ms: args.noise_floor_ms,
    };
    tolerance.validate().map_err(Failure::usage)?;
    let project = Project::select(global)?;
    let mut loaded = scenes::load_with_input(
        &project,
        &args.scene,
        args.seed,
        &args.set,
        args.input.as_deref(),
    )?;
    let mut offscreen = offscreen::open(&project)?;
    let key = bench::adapter_key(offscreen.adapter());
    let content_file = |scene: &str| {
        project
            .content()
            .map(|root| on_disk(root.path(), &bench::baseline_path(scene, &key)))
    };
    let build = BuildInfo::current(
        VersionInfo::current()
            .features
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    let set: Vec<String> = args.set.iter().map(ToString::to_string).collect();
    let baseline = match &args.baseline {
        None => None,
        Some(file) => {
            let default = file.is_none();
            let file = match file {
                Some(file) => file.clone(),
                None => content_file(&loaded.id)?,
            };
            let baseline = read_baseline(&file, default, &loaded.id, &key)?;
            let planned = BenchSetup {
                scene: loaded.id.clone(),
                camera: args.camera.clone().unwrap_or_default(),
                view: View::LIT.name().to_owned(),
                width: args.width,
                height: args.height,
                frames: args.frames,
                warmup: args.warmup,
                seed: loaded.app.seed(),
                tick_rate: loaded.app.tick_rate().hz(),
                input: args.input.clone(),
                set: set.clone(),
            };
            bench::check_before(
                &baseline.report,
                &planned,
                &key,
                &build.profile,
                args.camera.is_some(),
            )
            .map_err(|error| incompatible(&baseline.file, &error))?;
            Some(baseline)
        }
    };
    if let Some(None) = &args.save_baseline {
        check_replaceable(&content_file(&loaded.id)?, &build.profile)?;
    }
    let options = BenchOptions {
        frames: args.frames,
        warmup: args.warmup,
        spec: ShotSpec {
            camera: CameraChoice::from_name(args.camera.as_deref()),
            view: View::LIT,
            width: args.width,
            height: args.height,
        },
        out_dir: args.out.clone(),
        command: command_line(),
        scene: loaded.id.clone(),
        input: args.input.clone(),
        set,
        build,
    };
    tracing::info!(
        scene = %loaded.id,
        frames = args.frames,
        warmup = args.warmup,
        width = args.width,
        height = args.height,
        adapter = %key,
        "measuring"
    );
    let measured =
        bench::run(&mut loaded.app, &mut offscreen, &options).map_err(|e| failure(e, &args.out))?;
    for warning in &measured.warnings {
        tracing::warn!("{warning}");
    }
    let comparison = baseline
        .map(|baseline| {
            bench::compare(&baseline.report, &measured.report, tolerance)
                .map(|comparison| (baseline.file.clone(), comparison))
                .map_err(|error| incompatible(&baseline.file, &error))
        })
        .transpose()?;
    let saved = match &args.save_baseline {
        None => None,
        Some(file) => {
            let file = match file {
                Some(file) => file.clone(),
                None => content_file(&loaded.id)?,
            };
            save_baseline(&file, &measured.report)?;
            tracing::info!(file = %file.display(), "baseline saved");
            Some(file)
        }
    };
    let output = BenchOutput {
        report: &measured.report,
        out_dir: args.out.display().to_string(),
        files: &measured.run.files,
        warnings: &measured.warnings,
        baseline: comparison.as_ref().map(|(file, comparison)| BaselineLine {
            file: file.display().to_string(),
            comparison,
        }),
        saved_baseline: saved.as_ref().map(|file| file.display().to_string()),
    };
    let regression = comparison
        .as_ref()
        .filter(|(_, comparison)| !comparison.passed())
        .map(|(file, comparison)| regression_failure(file, comparison));
    if global.json {
        if let Some(message) = regression {
            return Err(Failure::test_failed(
                message,
                Some(output::to_value(&output)?),
            ));
        }
        output::print_success("bench", &output)?;
    } else {
        output::print_text(&text::summary(&output))?;
        if let Some(message) = regression {
            return Err(Failure::test_failed(message, None));
        }
    }
    Ok(Exit::Ok)
}

/// Reads the baseline `file` (the default one of `scene` on the adapter `key` if `default`).
fn read_baseline(file: &Path, default: bool, scene: &str, key: &str) -> Result<Baseline, Failure> {
    let label = file.display().to_string();
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Failure::not_found(if default {
                format!(
                    "`{scene}` has no baseline on the adapter `{key}`: `{label}` does not exist; \
                     measure one with --save-baseline"
                )
            } else {
                format!("the baseline `{label}` does not exist")
            }));
        }
        Err(error) => {
            return Err(Failure::io(format!(
                "cannot read the baseline `{label}`: {error}"
            )));
        }
    };
    let report = BenchReport::from_json(&text, &label).map_err(|diagnostic| {
        Failure::validation(
            format!("the baseline `{label}` is not a bench report"),
            vec![diagnostic],
        )
    })?;
    Ok(Baseline {
        file: file.to_path_buf(),
        report,
    })
}

/// Refuses, before measuring, to replace the default baseline `file` with a report of another
/// build profile (ADR-0203): `cargo ferro bench --save-baseline` runs a debug build, and the
/// baselines of the content folder are release ones that every release `--baseline` reads. A
/// missing or unreadable file is replaced.
fn check_replaceable(file: &Path, profile: &str) -> Result<(), Failure> {
    let Ok(text) = fs::read_to_string(file) else {
        return Ok(());
    };
    let Ok(existing) = BenchReport::from_json(&text, &file.display().to_string()) else {
        return Ok(());
    };
    let theirs = existing.build.profile.as_str();
    if theirs == profile {
        return Ok(());
    }
    let how = if theirs == "release" {
        " (`cargo run --release -p ferro_cli -- bench ...`)"
    } else {
        ""
    };
    Err(Failure::usage(format!(
        "the baseline `{}` was measured with a {theirs} build and this is a {profile} build: \
         --save-baseline without FILE does not replace it, because a baseline compares only \
         with the same build profile; measure with a {theirs} build{how}, or write the report \
         elsewhere with --save-baseline FILE",
        file.display()
    )))
}

/// Writes `report` as the baseline `file`, creating its folder.
fn save_baseline(file: &Path, report: &BenchReport) -> Result<(), Failure> {
    let io = |error: std::io::Error| {
        Failure::io(format!(
            "cannot write the baseline `{}`: {error}",
            file.display()
        ))
    };
    let json = report
        .to_json()
        .map_err(|error| Failure::internal(format!("cannot serialize the report: {error}")))?;
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(io)?;
    }
    fs::write(file, json).map_err(io)
}

/// The `validation` failure of a baseline that measured something else: one diagnostic per
/// difference, in the baseline file.
fn incompatible(file: &Path, error: &Incompatible) -> Failure {
    let label = file.display().to_string();
    Failure::validation(
        format!("the baseline `{label}` cannot be compared with this bench: {error}"),
        error
            .differences
            .iter()
            .map(|difference| Diagnostic::error(difference.clone()).in_file(&label))
            .collect(),
    )
}

/// The message of a bench that regressed against `file`.
fn regression_failure(file: &Path, comparison: &BaselineComparison) -> String {
    let series: Vec<String> = comparison
        .with_status(TimeStatus::Regressed)
        .map(|change| match change.change {
            Some(relative) => format!("{} ({})", change.series, percent(relative)),
            None => change.series.clone(),
        })
        .collect();
    format!(
        "{} series slower than the baseline `{}` beyond the tolerance: {}",
        comparison.regressed,
        file.display(),
        series.join(", ")
    )
}

/// A relative change as a signed percentage (`+44.6 %`).
pub(crate) fn percent(change: f64) -> String {
    format!("{:+.1} %", change * 100.0)
}

/// The failure of a bench that did not complete.
fn failure(error: BenchError, out: &Path) -> Failure {
    match error {
        BenchError::NoFrames | BenchError::TooManyFrames { .. } => {
            Failure::usage(error.to_string())
        }
        BenchError::Shot { source, .. } => shot_failure(source),
        BenchError::Output(_) | BenchError::Write { .. } => Failure::io(error.to_string()),
        BenchError::Stopped { .. } => Failure::internal(format!(
            "{error}; details in {}",
            out.join(ferro_app::output::RUN_JSON).display()
        )),
        BenchError::Metrics { .. } | BenchError::NoSamples => Failure::internal(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use ferro_testkit::bench::{
        BaselineComparison, Incompatible, TimeChange, TimeStatus, Tolerance,
    };

    use super::{check_replaceable, incompatible, percent, regression_failure};
    use crate::output::Exit;

    #[test]
    fn a_default_baseline_is_replaced_only_by_the_same_build_profile() {
        // The trainer's baselines are release reports (ADR-0203).
        let folder =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/angle_trainer/content/bench");
        let release = std::fs::read_dir(&folder)
            .expect("the trainer's baselines")
            .map(|entry| entry.expect("an entry").path())
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .expect("a baseline");
        assert!(check_replaceable(&release, "release").is_ok());
        let refused = check_replaceable(&release, "debug").expect_err("another profile");
        assert_eq!((refused.exit, refused.kind), (Exit::UserError, "usage"));
        assert!(
            refused
                .message
                .contains("was measured with a release build and this is a debug build"),
            "{}",
            refused.message
        );
        assert!(
            refused.message.contains("cargo run --release"),
            "{}",
            refused.message
        );
        let dir = tempfile::tempdir().expect("a folder");
        assert!(check_replaceable(&dir.path().join("none.json"), "debug").is_ok());
        let broken = dir.path().join("broken.json");
        std::fs::write(&broken, "not a report").expect("write");
        assert!(
            check_replaceable(&broken, "debug").is_ok(),
            "a broken file is replaced"
        );
    }

    #[test]
    fn regressions_and_incompatible_baselines_map_to_the_cli_contract() {
        let comparison = BaselineComparison {
            tolerance: Tolerance::default(),
            regressed: 2,
            improved: 0,
            times: vec![
                TimeChange {
                    series: "gpu.pass.opaque".to_owned(),
                    baseline_ms: Some(0.4),
                    current_ms: Some(0.6),
                    change: Some(0.5),
                    status: TimeStatus::Regressed,
                },
                TimeChange {
                    series: "cpu.tick".to_owned(),
                    baseline_ms: Some(0.0),
                    current_ms: Some(0.2),
                    change: None,
                    status: TimeStatus::Regressed,
                },
            ],
            counters: Vec::new(),
            warnings: Vec::new(),
        };
        let file = PathBuf::from("bench/fps_course.x.json");
        assert_eq!(
            regression_failure(&file, &comparison),
            "2 series slower than the baseline `bench/fps_course.x.json` beyond the tolerance: \
             gpu.pass.opaque (+50.0 %), cpu.tick"
        );
        let failure = incompatible(
            Path::new("base.json"),
            &Incompatible {
                differences: vec!["size: 2560x1440 in the baseline, 960x540 now".to_owned()],
            },
        );
        assert_eq!(
            (failure.exit, failure.kind),
            (Exit::UserError, "validation")
        );
        assert_eq!(failure.diagnostics.len(), 1);
        assert_eq!(failure.diagnostics[0].file.as_deref(), Some("base.json"));
        assert_eq!(percent(-0.268), "-26.8 %");
    }
}
