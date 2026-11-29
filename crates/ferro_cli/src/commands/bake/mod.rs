//! `ferro bake <scene> [--counts X,Y,Z | --spacing M] [--samples N] [--bounces B] [--seed S]
//! [--threads T] [--out FILE]`: bakes the light probes of a scene file into its `.probes` file
//! (design §9, ADR-0190, ADR-0191, ADR-0192).
//!
//! The scene is loaded like `ferro sim` loads it and the renderer's extract of its state right
//! after loading, without the entities that move, is the bake's input
//! (`ferro_app::render::bake_input`); the grid is the environment's `probe_volume`. The file is
//! the one the scene names in `environment.probes`, else `baked/<scene>.probes`; a name that is
//! on disk with another letter case is never written (ADR-0093).

mod report;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use clap::Args;
use ferro_app::BUILTIN_PREFIX;
use ferro_app::render::{BakeInput, ExtractIssue, bake_input};
use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic, SourceMap};
use ferro_render::bake::{self, BakeError, BakeProgress, BakeSettings, PROBE_FILE_EXTENSION};
use ferro_scene::{Environment, ProbeVolume};

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};
use crate::scenes;

use report::{BakeSummary, human_summary};

/// Field of a scene that names its light probes.
const PROBES_FIELD: &str = "environment.probes";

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
        .map_err(|error| settings_failure(&loaded.id, &error, args, &volume))?;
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
/// conventional `baked/<scene>.probes` (ADR-0191, ADR-0192). Inside the content folder, a path
/// whose file or folders are on disk with another letter case is refused ([`other_spelling`]).
fn target(
    out: Option<&Path>,
    reference: Option<&AssetPath>,
    scene: &AssetPath,
    root: &ContentRoot,
) -> Result<Target, Failure> {
    if let Some(out) = out {
        let content = content_path_of(root, out);
        if let Some(spelling) = content.as_ref().and_then(|path| other_spelling(root, path)) {
            return Err(Failure::usage(format!(
                "--out `{}`: {}: write the name as it is on disk (`{}`) or choose another one; \
                 `ferro bake` writes no file under another spelling of a name on disk",
                out.display(),
                spelling.error,
                spelling.on_disk
            )));
        }
        return Ok(Target {
            disk: out.to_path_buf(),
            content,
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
            let diagnostic = Diagnostic::error(message.clone())
                .expected(format!("a `.{PROBE_FILE_EXTENSION}` file"))
                .found(format!("`{reference}`"));
            return Err(Failure::validation(
                message,
                vec![at_reference(root, scene, diagnostic)],
            ));
        }
        None => bake::probe_path(scene),
    };
    if let Some(spelling) = other_spelling(root, &path) {
        return Err(respelled(
            root,
            scene,
            &path,
            reference.is_some(),
            &spelling,
        ));
    }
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

/// A name on disk that a probe file's path spells with another letter case.
#[derive(Debug, Clone, PartialEq)]
struct OtherSpelling {
    /// `ContentError::WrongCase` of the file, or of the first of its folders that differs.
    error: ContentError,
    /// The whole path with the letter case of the disk.
    on_disk: String,
}

/// The file `path`, or the first of its folders, when it is on disk with another letter case:
/// `ferro bake` must not write `path` then (ADR-0093). Windows would write over that file and
/// give it the new spelling, Linux would add a second file or folder; either way the disk, the
/// repository and the scenes that name the old spelling disagree on the other system. `None`
/// when every part of `path` that exists has exactly this spelling (the write creates the
/// missing folders).
fn other_spelling(root: &ContentRoot, path: &AssetPath) -> Option<OtherSpelling> {
    match root.resolve(path) {
        Err(error @ ContentError::WrongCase { .. }) => respelling(error, &[]),
        Err(ContentError::NotFound { .. }) => {
            // No such file: one of its folders may still be there with another spelling
            // (listing a folder is how `ContentRoot` checks the letter case of folders).
            let segments: Vec<&str> = path.path().split('/').collect();
            for depth in 1..segments.len() {
                let folder = AssetPath::parse(&segments[..depth].join("/")).ok()?;
                if let Err(error) = root.list(Some(&folder), Some(PROBE_FILE_EXTENSION)) {
                    // Another spelling, else missing from here on (the write creates it) or
                    // unreadable (the write reports it).
                    return respelling(error, &segments[depth..]);
                }
            }
            None
        }
        _ => None,
    }
}

/// `error` if it is a `ContentError::WrongCase`, with the name on disk of the part of the path it
/// is about followed by the `rest` of the path.
fn respelling(error: ContentError, rest: &[&str]) -> Option<OtherSpelling> {
    let ContentError::WrongCase { actual, .. } = &error else {
        return None;
    };
    let on_disk = std::iter::once(actual.as_str())
        .chain(rest.iter().copied())
        .collect::<Vec<_>>()
        .join("/");
    Some(OtherSpelling { error, on_disk })
}

/// The failure of the probe file `path` of `scene` (the one it names in `environment.probes`
/// when `named`, else the conventional one) when a part of it is on disk with another letter
/// case.
fn respelled(
    root: &ContentRoot,
    scene: &AssetPath,
    path: &AssetPath,
    named: bool,
    spelling: &OtherSpelling,
) -> Failure {
    let OtherSpelling { error, on_disk } = spelling;
    let (message, expected, found) = if named {
        (
            format!(
                "the environment of `{scene}` names the light probes `{path}`, but {error}: fix \
                 the letter case in `{PROBES_FIELD}` or name another file"
            ),
            format!("`{on_disk}`, the name on disk"),
            format!("`{path}`"),
        )
    } else {
        (
            format!(
                "the light probes of `{scene}` go to `{path}` by default, but {error}: rename \
                 what is on disk, or name another file in `{PROBES_FIELD}`"
            ),
            format!("a probe file in `{PROBES_FIELD}`, or `{on_disk}` renamed to `{path}`"),
            "nothing".to_owned(),
        )
    };
    let message =
        format!("{message}; `ferro bake` writes no file under another spelling of a name on disk");
    let diagnostic = Diagnostic::error(message.clone())
        .expected(expected)
        .found(found);
    Failure::validation(message, vec![at_reference(root, scene, diagnostic)])
}

/// `diagnostic` about the light probes `scene` names: its file, the field and, when the field is
/// written, the line and column of its value.
fn at_reference(root: &ContentRoot, scene: &AssetPath, diagnostic: Diagnostic) -> Diagnostic {
    let diagnostic = diagnostic.in_file(scene.path()).field(PROBES_FIELD);
    let position = root
        .read_to_string(scene)
        .ok()
        .and_then(|text| SourceMap::new(&text).find(PROBES_FIELD)?.value);
    match position {
        Some(at) => diagnostic.at(at.line, at.column),
        None => diagnostic,
    }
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

/// The failure of settings out of range, named after what set them: an option (`usage`), or the
/// probe volume of the scene `scene` (`validation`; its loader already checks it).
fn settings_failure(
    scene: &str,
    error: &BakeError,
    args: &BakeArgs,
    volume: &ProbeVolume,
) -> Failure {
    let field = error.field().unwrap_or_default();
    // The counts, and a second probe on a flat axis, come from --counts or --spacing when
    // given; corners that are not finite always come from the volume.
    let grid = field.starts_with("counts") || field.starts_with("max[");
    let option = match field {
        _ if grid && args.counts.is_some() => "--counts",
        _ if grid && args.spacing.is_some() => "--spacing",
        "samples_per_probe" => "--samples",
        "bounces" => "--bounces",
        "threads" => "--threads",
        _ => {
            let message = format!("the probe volume of `{scene}` cannot be baked: {error}");
            return Failure::validation(
                message.clone(),
                vec![
                    Diagnostic::error(message)
                        .in_file(scene)
                        .field("environment.probe_volume"),
                ],
            );
        }
    };
    let flat = flat_axis(field, volume).map_or_else(String::new, |axis| {
        format!(
            "; the scene's probe volume is flat along {axis} (`min` and `max` are equal there), \
             so it takes a single probe along {axis}"
        )
    });
    Failure::usage(format!("{option}: {error}{flat}"))
}

/// The axis (`x`, `y` or `z`) of a `max[i]` error when the volume has no size along it: more
/// than one probe cannot fit there.
fn flat_axis(field: &str, volume: &ProbeVolume) -> Option<&'static str> {
    let axis: usize = field
        .strip_prefix("max[")?
        .strip_suffix(']')?
        .parse()
        .ok()?;
    let name = ["x", "y", "z"].get(axis)?;
    (volume.min.get(axis)? == volume.max.get(axis)?).then_some(*name)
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
    use std::fs;

    use ferro_core::{AssetPath, ContentError, ContentRoot};
    use ferro_scene::ProbeVolume;

    use super::{
        OtherSpelling, Target, flat_axis, other_spelling, parse_counts, parse_spacing, target,
    };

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

    #[test]
    fn names_on_disk_with_another_letter_case_are_never_written() {
        let dir = tempfile::tempdir().expect("temp dir");
        let baked = dir.path().join("baked");
        fs::create_dir_all(baked.join("Maps")).expect("folders");
        fs::write(baked.join("flat.probes"), "probes").expect("a probe file");
        let root = ContentRoot::new(dir.path());
        let wrong_case = |path: &str, actual: &str| ContentError::WrongCase {
            path: path.to_owned(),
            actual: actual.to_owned(),
        };

        // The file itself, or a folder of a file that is not there yet.
        assert_eq!(
            other_spelling(&root, &asset("baked/Flat.probes")),
            Some(OtherSpelling {
                error: wrong_case("baked/Flat.probes", "baked/flat.probes"),
                on_disk: "baked/flat.probes".to_owned(),
            })
        );
        assert_eq!(
            other_spelling(&root, &asset("Baked/new.probes")),
            Some(OtherSpelling {
                error: wrong_case("Baked", "baked"),
                on_disk: "baked/new.probes".to_owned(),
            })
        );
        assert_eq!(
            other_spelling(&root, &asset("baked/maps/b/c.probes")).map(|s| s.on_disk),
            Some("baked/Maps/b/c.probes".to_owned())
        );
        // The same spelling, or folders that do not exist yet: written.
        for fine in [
            "baked/flat.probes",
            "baked/new.probes",
            "baked/Maps/b.probes",
            "other/deep/x.probes",
            "top.probes",
        ] {
            assert_eq!(other_spelling(&root, &asset(fine)), None, "{fine}");
        }

        // The scene's reference: a validation error at `environment.probes`, naming the disk.
        let scene = asset("scenes/case.ron");
        let named = target(None, Some(&asset("baked/Flat.probes")), &scene, &root)
            .expect_err("another spelling");
        assert_eq!(named.kind, "validation");
        let diagnostic = &named.diagnostics[0];
        assert_eq!(diagnostic.file.as_deref(), Some("scenes/case.ron"));
        assert_eq!(diagnostic.field.as_deref(), Some("environment.probes"));
        assert_eq!(
            diagnostic.expected.as_deref(),
            Some("`baked/flat.probes`, the name on disk")
        );
        assert!(
            named
                .message
                .contains("differs in letter case from `baked/flat.probes` on disk"),
            "{}",
            named.message
        );
        // The conventional file of a scene that names none.
        fs::write(baked.join("Yard.probes"), "probes").expect("a probe file");
        let conventional =
            target(None, None, &asset("scenes/yard.ron"), &root).expect_err("another spelling");
        assert_eq!(conventional.kind, "validation");
        assert!(
            conventional.message.starts_with(
                "the light probes of `scenes/yard.ron` go to `baked/yard.probes` by default"
            ),
            "{}",
            conventional.message
        );
        // --out inside the content folder: a usage error.
        let out = target(Some(&baked.join("FLAT.probes")), None, &scene, &root)
            .expect_err("another spelling");
        assert_eq!(out.kind, "usage");
        assert!(
            out.message.contains("(`baked/flat.probes`)"),
            "{}",
            out.message
        );
        // Nothing was renamed or added.
        let mut names: Vec<String> = fs::read_dir(&baked)
            .expect("listing")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(names, ["Maps", "Yard.probes", "flat.probes"]);
    }

    #[test]
    fn a_flat_axis_takes_one_probe() {
        let flat = ProbeVolume::new([-1.0, 0.5, -1.0], [1.0, 0.5, 1.0]);
        assert_eq!(flat_axis("max[1]", &flat), Some("y"));
        assert_eq!(flat_axis("max[0]", &flat), None, "x has a size");
        assert_eq!(flat_axis("counts[1]", &flat), None);
        assert_eq!(flat_axis("max[7]", &flat), None);
    }
}
