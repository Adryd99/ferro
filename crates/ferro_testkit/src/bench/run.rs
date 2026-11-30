//! Running a bench (ADR-0203): the app runs headless with its run files, every tick is followed
//! by one offscreen frame, and the ticks and frames after the warmup are summarized into
//! `bench.json`, next to the image of the last frame.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ferro_app::output::METRICS_JSONL;
use ferro_app::render::{Offscreen, Shot, ShotError, ShotSidecar, ShotSpec, shot_stem};
use ferro_app::{App, HeadlessRun, MetricsEntry, MetricsLine, OutputError, RunOptions, RunReport};
use ferro_core::Tick;
use ferro_ecs::World;
use thiserror::Error;

use super::report::{BENCH_JSON, BenchAdapter, BenchReport, BenchSetup, BuildInfo, FrameSample};

/// Folder of the image of the last frame inside the output folder (as `ferro render`).
pub const SHOTS_DIR: &str = "shots";

/// The warning of a bench on an adapter without timestamp queries.
pub const NO_TIMESTAMPS: &str =
    "the adapter has no timestamp queries: the GPU times of the passes are null";

/// What a bench runs and where it writes.
#[derive(Debug, Clone, PartialEq)]
pub struct BenchOptions {
    /// Frames measured, one tick each; at least 1.
    pub frames: u64,
    /// Frames (and ticks) run first and left out of the statistics.
    pub warmup: u64,
    /// Camera, view and size of every frame.
    pub spec: ShotSpec,
    /// The run files, `bench.json` and `shots/` go here.
    pub out_dir: PathBuf,
    /// The command line, for `run.json` (first element `ferro`).
    pub command: Vec<String>,
    /// The scene, for `run.json` and the report (`scenes/fps_course.ron`).
    pub scene: String,
    /// The input recording the app replays, for the report.
    pub input: Option<String>,
    /// The `--set` assignments made on the app, for the report.
    pub set: Vec<String>,
    /// The build that measures.
    pub build: BuildInfo,
}

/// A finished bench.
#[derive(Debug, Clone, PartialEq)]
pub struct BenchRun {
    /// The content of `bench.json`.
    pub report: BenchReport,
    /// The run (`run.json`), with the files written.
    pub run: RunReport,
    /// Warnings of the extract and of the adapter, each once.
    pub warnings: Vec<String>,
}

/// Why a bench did not complete.
#[derive(Debug, Error)]
pub enum BenchError {
    /// Nothing to measure.
    #[error("a bench measures at least one frame")]
    NoFrames,
    /// More frames than ticks can count.
    #[error("{warmup} warmup frames and {frames} measured frames are too many")]
    TooManyFrames {
        /// Warmup frames asked.
        warmup: u64,
        /// Measured frames asked.
        frames: u64,
    },
    /// A run file cannot be written.
    #[error(transparent)]
    Output(#[from] OutputError),
    /// A frame could not be rendered (camera, content or GPU).
    #[error("the frame after tick {tick} cannot be rendered: {source}")]
    Shot {
        /// The tick before the frame.
        tick: u64,
        /// What went wrong.
        #[source]
        source: ShotError,
    },
    /// A system panicked or the state could not be hashed: the run stopped.
    #[error(
        "the simulation stopped{}{}: {message}",
        .tick.map(|t| format!(" at tick {t}")).unwrap_or_default(),
        .system.as_ref().map(|s| format!(" in system `{s}`")).unwrap_or_default()
    )]
    Stopped {
        /// The tick it stopped at.
        tick: Option<u64>,
        /// The system involved, when known.
        system: Option<String>,
        /// What happened.
        message: String,
    },
    /// `metrics.jsonl` cannot be read back.
    #[error("cannot read the tick times in `{}`: {message}", path.display())]
    Metrics {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// The image of the last frame or `bench.json` cannot be written.
    #[error("cannot write `{}`: {message}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// No tick or frame was measured (a bug: every measured frame follows a tick).
    #[error("the bench measured no tick and no frame")]
    NoSamples,
}

/// Runs `options.warmup + options.frames` ticks of `app` (fresh from its scene) with its run
/// files in `options.out_dir`, rendering one frame with `offscreen` after every tick, and writes
/// `bench.json` and the image of the last frame (`shots/<camera>_<tick>.png` with its sidecar).
/// A frame that cannot be rendered ends the run, whose files are still written. The
/// `bench.json` of an earlier run is removed first, so a bench that does not complete leaves
/// no report that looks like its own (the images of `shots/` stay: `out/` is also the folder of
/// `ferro render`, and `run.json` lists the files of this run).
pub fn run(
    app: &mut App,
    offscreen: &mut Offscreen,
    options: &BenchOptions,
) -> Result<BenchRun, BenchError> {
    if options.frames == 0 {
        return Err(BenchError::NoFrames);
    }
    let total = options
        .warmup
        .checked_add(options.frames)
        .ok_or(BenchError::TooManyFrames {
            warmup: options.warmup,
            frames: options.frames,
        })?;
    remove_stale_report(&options.out_dir.join(BENCH_JSON))?;
    let run_options = RunOptions {
        ticks: total,
        hash_every: None,
        out_dir: Some(options.out_dir.clone()),
        command: options.command.clone(),
        scene: options.scene.clone(),
    };
    let mut run = HeadlessRun::new(app, &run_options)?;
    // The extract may hold the resources of an earlier world of the same renderer; the world's
    // effects and their pipelines are ready before the first frame (ADR-0193), so no frame,
    // warmup or measured, pays for them.
    offscreen.extract_mut().world_rebuilt(run.app().world());
    offscreen.preload(run.app().world());
    let mut frames = Measured::default();
    let mut failure = None;
    let mut index = 0_u64;
    while let Some(tick) = run.step()? {
        let shot = match offscreen.capture(run.app().world(), &options.spec) {
            Ok(shot) => shot,
            Err(source) => {
                failure = Some(BenchError::Shot {
                    tick: tick.0,
                    source,
                });
                break;
            }
        };
        frames.add(tick, &shot, index >= options.warmup);
        index += 1;
        if index == total {
            match write_last_frame(
                &options.out_dir,
                &options.scene,
                tick,
                run.app().world(),
                &shot,
            ) {
                Ok(files) => files.into_iter().for_each(|file| run.add_file(file)),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
    }
    // `bench.json` is written after `run.json`, from it; it is listed only when every frame
    // was measured (a run that stops early has no report).
    if failure.is_none() && index == total {
        run.add_file(BENCH_JSON);
    }
    let report = run.finish()?;
    if let Some(failure) = failure {
        return Err(failure);
    }
    if let Some(problem) = report.failure() {
        return Err(BenchError::Stopped {
            tick: problem.tick.map(|tick| tick.0),
            system: problem.system.clone(),
            message: problem.message.clone(),
        });
    }
    let measured: BTreeSet<u64> = frames.samples.iter().map(|frame| frame.tick.0).collect();
    let ticks = read_ticks(&options.out_dir.join(METRICS_JSONL), &measured)?;
    let setup = BenchSetup {
        scene: options.scene.clone(),
        camera: frames.camera.clone().unwrap_or_default(),
        view: options.spec.view.name().to_owned(),
        width: options.spec.width,
        height: options.spec.height,
        frames: options.frames,
        warmup: options.warmup,
        seed: report.seed,
        tick_rate: report.tick_rate.hz(),
        input: options.input.clone(),
        set: options.set.clone(),
    };
    let mut warnings = frames.warnings;
    if !frames.timestamps {
        warnings.push(NO_TIMESTAMPS.to_owned());
    }
    let adapter = BenchAdapter::of(offscreen.adapter(), frames.timestamps);
    let bench = BenchReport::summarize(
        setup,
        options.build.clone(),
        adapter,
        &report.systems,
        &ticks,
        &frames.samples,
    )
    .ok_or(BenchError::NoSamples)?;
    let path = options.out_dir.join(BENCH_JSON);
    let json = bench.to_json().map_err(|error| BenchError::Write {
        path: path.clone(),
        message: error.to_string(),
    })?;
    write(&path, json.as_bytes())?;
    Ok(BenchRun {
        report: bench,
        run: report,
        warnings,
    })
}

/// What the frames of a run gave.
#[derive(Debug, Default)]
struct Measured {
    /// The measured frames.
    samples: Vec<FrameSample>,
    /// The camera of the first frame.
    camera: Option<String>,
    /// Whether the frames had GPU timestamps.
    timestamps: bool,
    /// The extract's warnings, each once.
    warnings: Vec<String>,
}

impl Measured {
    /// Records the frame `shot` rendered after `tick`; its numbers are kept if `measured`.
    fn add(&mut self, tick: Tick, shot: &Shot, measured: bool) {
        for warning in &shot.warnings {
            let text = warning.to_string();
            if !self.warnings.contains(&text) {
                self.warnings.push(text);
            }
        }
        self.camera.get_or_insert_with(|| shot.camera.clone());
        let info = &shot.capture.info;
        self.timestamps = info.gpu_features.timestamp_queries;
        if measured {
            self.samples.push(FrameSample {
                tick,
                extract_ms: shot.extract_ms,
                capture_ms: shot.capture_ms,
                metrics: info.metrics.clone(),
            });
        }
    }
}

/// Writes the last frame, the state at `tick` of `world`, as `shots/<camera>_<tick>.png` with
/// its sidecar (ADR-0111); returns both paths relative to `out`.
fn write_last_frame(
    out: &Path,
    scene: &str,
    tick: Tick,
    world: &World,
    shot: &Shot,
) -> Result<Vec<String>, BenchError> {
    let stem = shot_stem(&shot.camera, Some(tick), shot.view);
    let png = out.join(SHOTS_DIR).join(format!("{stem}.png"));
    let json = out.join(SHOTS_DIR).join(format!("{stem}.json"));
    let failed = |path: &Path, message: String| BenchError::Write {
        path: path.to_path_buf(),
        message,
    };
    let state_hash = world
        .state_hash()
        .map_err(|error| failed(&json, format!("the state cannot be hashed: {error}")))?;
    shot.capture
        .image
        .write_png(&png)
        .map_err(|error| failed(&png, error.to_string()))?;
    let sidecar = ShotSidecar::new(scene, Some(tick), state_hash, shot)
        .to_json()
        .map_err(|error| failed(&json, error.to_string()))?;
    write(&json, sidecar.as_bytes())?;
    Ok(vec![
        format!("{SHOTS_DIR}/{stem}.png"),
        format!("{SHOTS_DIR}/{stem}.json"),
    ])
}

/// The lines of `metrics.jsonl` (at `path`) of the ticks in `measured`.
fn read_ticks(path: &Path, measured: &BTreeSet<u64>) -> Result<Vec<MetricsLine>, BenchError> {
    let failed = |message: String| BenchError::Metrics {
        path: path.to_path_buf(),
        message,
    };
    let text = fs::read_to_string(path).map_err(|error| failed(error.to_string()))?;
    let mut ticks = Vec::with_capacity(measured.len());
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<MetricsEntry>(line) {
            Ok(MetricsEntry::Tick(line)) if measured.contains(&line.tick.0) => ticks.push(line),
            Ok(_) => {}
            Err(error) => return Err(failed(format!("line {}: {error}", index + 1))),
        }
    }
    Ok(ticks)
}

/// Removes the report `path` of an earlier run, if there is one.
fn remove_stale_report(path: &Path) -> Result<(), BenchError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(BenchError::Write {
            path: path.to_path_buf(),
            message: format!("cannot remove the report of an earlier run: {error}"),
        }),
        _ => Ok(()),
    }
}

/// Writes `bytes` to `path`, creating its folder.
fn write(path: &Path, bytes: &[u8]) -> Result<(), BenchError> {
    let failed = |error: std::io::Error| BenchError::Write {
        path: path.to_path_buf(),
        message: error.to_string(),
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    fs::write(path, bytes).map_err(failed)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{BenchError, read_ticks, remove_stale_report};

    #[test]
    fn the_report_of_an_earlier_run_is_removed() {
        let dir = tempfile::tempdir().expect("a folder");
        let report = dir.path().join("bench.json");
        std::fs::write(&report, "{}").expect("write");
        remove_stale_report(&report).expect("removed");
        assert!(!report.exists());
        remove_stale_report(&report).expect("nothing to remove is fine");
        let folder = dir.path().join("bench.json.d");
        std::fs::create_dir_all(&folder).expect("a folder");
        assert!(
            matches!(remove_stale_report(&folder), Err(BenchError::Write { .. })),
            "a folder in the way is an error"
        );
    }

    #[test]
    fn the_measured_ticks_are_read_back_from_the_metrics_file() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("metrics.jsonl");
        let line = |tick: u64| {
            format!(
                "{{\"tick\":{tick},\"tick_ns\":{},\"entities\":1,\"events\":0,\"systems\":\
                 {{\"physics_step\":{}}}}}",
                1000 + tick,
                500 + tick
            )
        };
        let text = format!("{}\n{}\n\n{}\n", line(0), line(1), line(2));
        std::fs::write(&path, text).expect("write");
        let ticks = read_ticks(&path, &BTreeSet::from([1, 2])).expect("lines");
        let read: Vec<(u64, u64)> = ticks.iter().map(|t| (t.tick.0, t.tick_ns)).collect();
        assert_eq!(read, [(1, 1001), (2, 1002)], "the warmup tick is left out");
        std::fs::write(&path, "{\"tick\": \"x\"}\n").expect("write");
        let error = read_ticks(&path, &BTreeSet::from([0])).expect_err("bad line");
        assert!(
            matches!(&error, BenchError::Metrics { message, .. } if message.starts_with("line 1: ")),
            "{error}"
        );
        let missing = read_ticks(&dir.path().join("none.jsonl"), &BTreeSet::new());
        assert!(matches!(missing, Err(BenchError::Metrics { .. })));
    }
}
