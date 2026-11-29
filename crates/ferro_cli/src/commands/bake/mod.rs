//! `ferro bake <scene> [--counts X,Y,Z | --spacing M] [--samples N] [--bounces B] [--seed S]
//! [--threads T] [--out FILE]`: bakes the light probes of a scene file into its `.probes` file
//! (design §9, ADR-0190, ADR-0191, ADR-0192).
//!
//! The scene is loaded like `ferro sim` loads it and the renderer's extract of its state right
//! after loading, without the entities that move, is the bake's input
//! (`ferro_app::render::bake_input`); the grid is the environment's `probe_volume`. The file is
//! the one the scene names in `environment.probes`, else `baked/<scene>.probes`.

mod report;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use clap::Args;
use ferro_app::BUILTIN_PREFIX;
use ferro_app::render::{BakeInput, ExtractIssue, bake_input};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_render::bake::{self, BakeError, BakeProgress, BakeSettings, PROBE_FILE_EXTENSION};
use ferro_scene::Environment;

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};
use crate::scenes;

use report::{BakeSummary, human_summary};

/// Arguments of `ferro bake`.
#[derive(Debug, Args)]
pub struct BakeArgs {
    /// Scene to bake: a scene file in the content folder (`scenes/fps_course.ron`) whose
    /// environment has a `probe_volume`.
    pub scene: String,

    /// Probes along x, y and z instead of those the volume's spacing gives (a trial: the scene
    /// keeps its own grid, and `ferro validate` reports the difference).
    #[arg(long, value_name = "X,Y,Z", value_parser = parse_counts, conflicts_with = "spacing")]
    pub counts: Option<[u32; 3]>,

    /// Largest distance between neighbouring probes in meters, instead of the volume's
    /// `spacing` (a trial, like --counts).
    #[arg(long, value_name = "M", value_parser = parse_spacing)]
    pub spacing: Option<f32>,

    /// Directions traced from every probe.
    #[arg(long, value_name = "N", default_value_t = 1024,
          value_parser = clap::value_parser!(u32).range(1..=i64::from(bake::MAX_SAMPLES)))]
    pub samples: u32,

    /// Diffuse reflections along every path (0: only the sky and the emitters the probes see).
    #[arg(long, value_name = "B", default_value_t = 3,
          value_parser = clap::value_parser!(u32).range(0..=i64::from(bake::MAX_BOUNCES)))]
    pub bounces: u32,

    /// Seed of the bake's random numbers (not the scene's: nothing is simulated).
    #[arg(long, value_name = "S", default_value_t = 0)]
    pub seed: u64,

    /// Worker threads, 0 for every core; the result does not depend on it.
    #[arg(long, value_name = "T", default_value_t = 0,
          value_parser = clap::value_parser!(u32).range(0..=i64::from(bake::MAX_THREADS)))]
    pub threads: u32,

    /// Probe file to write, a path of the file system (default: the file the scene names in
    /// `environment.probes`, else `baked/<scene>.probes` in the content folder).
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
}

/// `--counts 40,5,40`: three counts of at least one probe.
fn parse_counts(text: &str) -> Result<[u32; 3], String> {
    let values: Vec<&str> = text.split(',').map(str::trim).collect();
    let [x, y, z] = values.as_slice() else {
        return Err(format!(
            "expected three counts X,Y,Z (e.g. 40,5,40), found `{text}`"
        ));
    };
    let count = |value: &str| match value.parse::<u32>() {
        Ok(count) if count >= 1 => Ok(count),
        _ => Err(format!(
            "expected counts of at least 1 probe, found `{value}` in `{text}`"
        )),
    };
    Ok([count(x)?, count(y)?, count(z)?])
}

/// `--spacing 0.5`: a finite distance > 0.
fn parse_spacing(text: &str) -> Result<f32, String> {
    match text.parse::<f32>() {
        Ok(spacing) if spacing.is_finite() && spacing > 0.0 => Ok(spacing),
        _ => Err(format!(
            "expected a finite distance in meters > 0, found `{text}`"
        )),
    }
}

/// Where the probes go: the file on disk and, inside the content folder, its content path.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    disk: PathBuf,
    content: Option<AssetPath>,
}

impl Target {
    /// The file as the output names it: its content path, else its path on disk.
    fn name(&self) -> String {
        self.content
            .as_ref()
            .map_or_else(|| self.disk.display().to_string(), ToString::to_string)
    }
}

/// Bakes the probes of the scene and writes them.
pub fn run(args: &BakeArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    if args.scene.starts_with(BUILTIN_PREFIX) {
        return Err(Failure::usage(format!(
            "`{}` is a scene written in code: `ferro bake` bakes scene files of the game, whose \
             environment names a `probe_volume`",
            args.scene
        )));
    }
    let project = Project::select(global)?;
    let root = project.content()?;
    let started = Instant::now();
    let loaded = scenes::load(&project, &args.scene, None)?;
    let scene = project.content_path(&args.scene)?;
    let world = loaded.app.world();
    let input = bake_input(world, root);
    let extract_ms = millis(started);
    if !input.is_complete() {
        return Err(incomplete(&loaded.id, &input));
    }
    for warning in &input.issues {
        tracing::warn!("{warning}");
    }
    let volume = input.volume.ok_or_else(|| no_volume(&loaded.id, &input))?;
    let counts = args
        .counts
        .unwrap_or_else(|| volume.counts(args.spacing.unwrap_or(volume.spacing)));
    let settings = BakeSettings {
        samples_per_probe: args.samples,
        bounces: args.bounces,
        seed: args.seed,
        threads: args.threads,
        ..BakeSettings::new(volume.min, volume.max, counts)
    };
    settings
        .validate()
        .map_err(|error| settings_failure(&error, args))?;
    let reference = world
        .get_resource::<Environment>()
        .and_then(|environment| environment.probes.clone());
    let target = target(args.out.as_deref(), reference.as_ref(), &scene, root)?;
    tracing::info!(
        scene = %loaded.id,
        probes = counts.iter().map(|&c| u64::from(c)).product::<u64>(),
        file = %target.name(),
        "baking the light probes"
    );

    let step = AtomicUsize::new(0);
    let progress = |progress: BakeProgress| {
        let tenth = progress.done * 10 / progress.total.max(1);
        if step.fetch_max(tenth, Ordering::Relaxed) < tenth {
            tracing::info!(done = progress.done, total = progress.total, "baked");
        }
    };
    let baked = bake::bake_with_progress(&input.scene, &settings, &progress)
        .map_err(|error| bake_failure(&loaded.id, &error))?;
    let file = baked.probe_file(&input.scene, &settings);
    let write_started = Instant::now();
    file.write(&target.disk).map_err(|diagnostic| {
        Failure::io(format!(
            "cannot write the probes of `{}` to `{}`: {}",
            loaded.id,
            target.disk.display(),
            diagnostic.message
        ))
    })?;
    let write_ms = millis(write_started);
    let bytes = std::fs::metadata(&target.disk).map_or(0, |metadata| metadata.len());
    let referenced = target.content.is_some() && target.content == reference;
    if !referenced {
        tracing::warn!(
            "{}",
            reference_hint(&loaded.id, &target, reference.as_ref())
        );
    }
    let trial = counts != volume.counts(volume.spacing);
    if trial {
        tracing::warn!(
            "the grid ({} x {} x {}) is not the one of the scene's probe volume; `ferro \
             validate` reports the file until `ferro bake {}` bakes it again without --counts \
             or --spacing",
            counts[0],
            counts[1],
            counts[2],
            loaded.id
        );
    }
    let summary = BakeSummary::new(
        &loaded.id,
        (&target.name(), &target.disk, bytes, referenced),
        (&volume, &settings),
        &input,
        &baked,
        &file,
        (extract_ms, write_ms),
    );
    if global.json {
        output::print_success("bake", &summary)?;
    } else {
        output::print_text(&human_summary(&summary))?;
    }
    Ok(Exit::Ok)
}

/// The file to write: `--out`, else the scene's reference (a `.probes` file), else the
/// conventional `baked/<scene>.probes` (ADR-0191, ADR-0192).
fn target(
    out: Option<&Path>,
    reference: Option<&AssetPath>,
    scene: &AssetPath,
    root: &ContentRoot,
) -> Result<Target, Failure> {
    if let Some(out) = out {
        return Ok(Target {
            disk: out.to_path_buf(),
            content: content_path_of(root, out),
        });
    }
    let path = match reference {
        Some(reference) if reference.extension().as_deref() == Some(PROBE_FILE_EXTENSION) => {
            reference.without_label()
        }
        Some(reference) => {
            let message = format!(
                "the environment of `{scene}` names `{reference}` as its light probes: a \
                 `.{PROBE_FILE_EXTENSION}` file is expected, `ferro bake` does not overwrite \
                 other files"
            );
            return Err(Failure::validation(
                message.clone(),
                vec![
                    Diagnostic::error(message)
                        .in_file(scene.path())
                        .field("environment.probes")
                        .expected(format!("a `.{PROBE_FILE_EXTENSION}` file"))
                        .found(format!("`{reference}`")),
                ],
            ));
        }
        None => bake::probe_path(scene),
    };
    let disk = path
        .path()
        .split('/')
        .fold(root.path().to_path_buf(), |folder, segment| {
            folder.join(segment)
        });
    Ok(Target {
        disk,
        content: Some(path),
    })
}

/// The content path of `file`, a path of the file system, if it lies inside the content folder.
fn content_path_of(root: &ContentRoot, file: &Path) -> Option<AssetPath> {
    let folder = std::path::absolute(root.path()).ok()?;
    let file = std::path::absolute(file).ok()?;
    ContentRoot::new(folder).asset_path_of(&file)
}

/// What to do so that the scene uses the probes just written.
fn reference_hint(scene: &str, target: &Target, reference: Option<&AssetPath>) -> String {
    let current = reference.map_or_else(
        || "names no light probes".to_owned(),
        |reference| format!("uses `{reference}`"),
    );
    match &target.content {
        Some(path) => format!(
            "the scene `{scene}` {current}: add `probes: \"{path}\"` to its environment to use \
             the probes just baked"
        ),
        None => format!(
            "the probes were written outside the content folder (`{}`), and the scene `{scene}` \
             {current}",
            target.disk.display()
        ),
    }
}

/// The failure of a scene whose extract has errors: every problem, with its diagnostics.
fn incomplete(scene: &str, input: &BakeInput) -> Failure {
    let errors: Vec<&ExtractIssue> = input.errors().collect();
    let count = errors.len();
    let plural = if count == 1 { "" } else { "s" };
    Failure::validation(
        format!(
            "the scene `{scene}` cannot be baked: {count} problem{plural}; first: {}",
            errors.first().map_or_else(String::new, ToString::to_string)
        ),
        errors
            .iter()
            .flat_map(|issue| issue.to_diagnostics())
            .collect(),
    )
}

/// The failure of a scene without a probe volume, with a line to start from: the box of its
/// static geometry.
fn no_volume(scene: &str, input: &BakeInput) -> Failure {
    let suggestion = match input.scene.bounds() {
        Some((min, max)) => format!(
            "its static geometry spans {} to {}: start from `probe_volume: ProbeVolume(min: \
             {}, max: {}, spacing: 1.0)` and keep the probes off the surfaces (the lowest layer \
             just under the floor, ADR-0190)",
            vector(min),
            vector(max),
            vector(min),
            vector(max)
        ),
        None => "it has no static geometry either".to_owned(),
    };
    let message = format!("the scene `{scene}` has no probe volume to bake ({suggestion})");
    Failure::validation(
        message.clone(),
        vec![
            Diagnostic::error(message)
                .in_file(scene)
                .field("environment.probe_volume")
                .expected("a `ProbeVolume(min, max, spacing)` in the environment")
                .found("nothing"),
        ],
    )
}

/// `(1, -0.25, 3.5)`.
fn vector(v: [f32; 3]) -> String {
    format!("({}, {}, {})", v[0], v[1], v[2])
}

/// The failure of settings out of range, named after the option that set them.
fn settings_failure(error: &BakeError, args: &BakeArgs) -> Failure {
    let source = match error.field() {
        Some(field) if field.starts_with("counts") => {
            if args.counts.is_some() {
                "--counts"
            } else if args.spacing.is_some() {
                "--spacing"
            } else {
                "the scene's probe volume"
            }
        }
        Some("samples_per_probe") => "--samples",
        Some("bounces") => "--bounces",
        Some("threads") => "--threads",
        _ => "the scene's probe volume",
    };
    Failure::usage(format!("{source}: {error}"))
}

/// The failure of a bake that did not run.
fn bake_failure(scene: &str, error: &BakeError) -> Failure {
    let message = format!("the scene `{scene}` cannot be baked: {error}");
    let field = match error {
        BakeError::AllProbesInside { .. } => "environment.probe_volume".to_owned(),
        other => other.field().unwrap_or_default().to_owned(),
    };
    Failure::validation(
        message.clone(),
        vec![Diagnostic::error(message).in_file(scene).field(field)],
    )
}

/// Milliseconds since `start`, rounded to the microsecond.
fn millis(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 1e6).round() / 1e3
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, ContentRoot};

    use super::{Target, parse_counts, parse_spacing, target};

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("path")
    }

    #[test]
    fn counts_and_spacings_are_checked_on_the_command_line() {
        assert_eq!(parse_counts("40,5,40"), Ok([40, 5, 40]));
        assert_eq!(parse_counts(" 3, 2 ,1"), Ok([3, 2, 1]));
        assert!(parse_counts("3,2").is_err());
        assert!(
            parse_counts("3,0,2")
                .expect_err("zero")
                .contains("at least 1")
        );
        assert!(parse_counts("a,b,c").is_err());
        assert_eq!(parse_spacing("0.5"), Ok(0.5));
        for bad in ["0", "-1", "inf", "NaN", "x"] {
            assert!(parse_spacing(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_file_is_the_scene_s_reference_or_the_conventional_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let scene = asset("scenes/maps/b.ron");
        let conventional = target(None, None, &scene, &root).expect("a target");
        assert_eq!(conventional.content, Some(asset("baked/maps/b.probes")));
        assert_eq!(
            conventional.disk,
            dir.path().join("baked").join("maps").join("b.probes")
        );
        let named =
            target(None, Some(&asset("baked/shared.probes")), &scene, &root).expect("a target");
        assert_eq!(named.name(), "baked/shared.probes");
        let wrong = target(None, Some(&asset("textures/a.png")), &scene, &root)
            .expect_err("not a probe file");
        assert_eq!(wrong.kind, "validation");
        assert_eq!(
            wrong.diagnostics[0].field.as_deref(),
            Some("environment.probes")
        );
        // --out inside the content folder has a content path; outside, only a disk path.
        let inside = dir.path().join("baked").join("trial.probes");
        let out = target(Some(&inside), None, &scene, &root).expect("a target");
        assert_eq!(out.content, Some(asset("baked/trial.probes")));
        let elsewhere = tempfile::tempdir().expect("temp dir");
        let outside = elsewhere.path().join("trial.probes");
        let out = target(Some(&outside), None, &scene, &root).expect("a target");
        assert_eq!(
            out,
            Target {
                disk: outside.clone(),
                content: None
            }
        );
        assert_eq!(out.name(), outside.display().to_string());
    }
}
