//! What `ferro render`, `ferro shot` and `ferro sheet` share (ADR-0111): opening the GPU, running
//! the scene like `ferro sim` while capturing at chosen ticks, writing PNGs with their JSON
//! sidecars under `<out>/shots/`, and turning render errors into the CLI's failures.

use std::collections::BTreeSet;
use std::fs;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use ferro_app::render::{ExtractError, Offscreen, Shot, ShotError, ShotSidecar};
use ferro_app::{HeadlessRun, RunOptions, RunReport};
use ferro_core::{Diagnostic, Hash64, Tick};
use ferro_ecs::World;
use ferro_render::{AdapterRequest, RenderError};
use serde::Serialize;

use crate::commands::sim::{command_line, completed_hash};
use crate::games::Project;
use crate::output::Failure;
use crate::scenes::Loaded;

/// Folder of the images inside the output directory.
pub const SHOTS_DIR: &str = "shots";

/// Opens the GPU chosen by the environment (ADR-0023) for the project's content folder:
/// `gpu_unavailable` (exit 3) without a usable adapter.
pub fn open(project: &Project) -> Result<Offscreen, Failure> {
    let root = project.content()?.clone();
    let offscreen = Offscreen::new(&AdapterRequest::from_env(), root).map_err(|error| {
        if error.is_no_adapter() {
            Failure::gpu_unavailable(error.to_string())
        } else {
            Failure::internal(format!("cannot open the GPU: {error}"))
        }
    })?;
    let adapter = offscreen.adapter();
    tracing::info!(
        adapter = %adapter.name,
        backend = ?adapter.backend,
        "rendering offscreen"
    );
    Ok(offscreen)
}

/// The failure of a shot: a camera problem is `not_found` (or `validation` for an invalid
/// camera), content problems are `validation` with their diagnostics, a wrong size is `usage`,
/// anything else from the GPU is `internal`.
pub fn shot_failure(error: ShotError) -> Failure {
    match error {
        ShotError::Camera(ExtractError::InvalidCamera {
            camera,
            field,
            expected,
            found,
        }) => {
            let message = format!("the camera `{camera}` cannot render: its `{field}` is invalid");
            let diagnostic = Diagnostic::error(message.clone())
                .field(format!("{camera}:{field}"))
                .expected(expected)
                .found(found);
            Failure::validation(message, vec![diagnostic])
        }
        ShotError::Camera(error) => Failure::not_found(error.to_string()),
        ShotError::Content(issues) => {
            let count = issues.len();
            let plural = if count == 1 { "" } else { "s" };
            Failure::validation(
                format!(
                    "the scene cannot be rendered: {count} problem{plural}; first: {}",
                    issues.first().map_or_else(String::new, ToString::to_string)
                ),
                issues
                    .iter()
                    .flat_map(ferro_app::render::ExtractIssue::to_diagnostics)
                    .collect(),
            )
        }
        ShotError::Render(error @ RenderError::InvalidSize { .. }) => {
            Failure::usage(error.to_string())
        }
        ShotError::Render(error) => Failure::internal(format!("rendering failed: {error}")),
        ShotError::Ui(error) => Failure::internal(error.to_string()),
    }
}

/// When to capture: right after loading (`None`) and after the listed ticks.
pub type ShotTicks = BTreeSet<Option<u64>>;

/// Runs `loaded` like `ferro sim` for `ticks` ticks (ADR-0014: the same files in `out`), calling
/// `capture` with the world at every moment of `at`: the state right after loading for `None`,
/// the state at tick T (after it) for `Some(T)`. `capture` returns the files it wrote,
/// relative to `out`, which `run.json` lists. A failed capture ends the run (its files are
/// still written) and is returned.
pub fn simulate(
    loaded: &mut Loaded,
    out: &Path,
    ticks: u64,
    hash_every: Option<u64>,
    at: &ShotTicks,
    mut capture: impl FnMut(&World, Option<Tick>) -> Result<Vec<String>, Failure>,
) -> Result<RunReport, Failure> {
    let options = RunOptions {
        ticks,
        hash_every: hash_every.and_then(NonZeroU64::new),
        out_dir: Some(out.to_path_buf()),
        command: command_line(),
        scene: loaded.id.clone(),
    };
    let io = |error: ferro_app::OutputError| Failure::io(error.to_string());
    let mut run = HeadlessRun::new(&mut loaded.app, &options).map_err(io)?;
    let mut failure = None;
    if at.contains(&None) {
        match capture(run.app().world(), None) {
            Ok(files) => files.into_iter().for_each(|file| run.add_file(file)),
            Err(error) => failure = Some(error),
        }
    }
    while failure.is_none() {
        let Some(tick) = run.step().map_err(io)? else {
            break;
        };
        if at.contains(&Some(tick.0)) {
            match capture(run.app().world(), Some(tick)) {
                Ok(files) => files.into_iter().for_each(|file| run.add_file(file)),
                Err(error) => failure = Some(error),
            }
        }
    }
    let report = run.finish().map_err(io)?;
    if let Some(failure) = failure {
        return Err(failure);
    }
    completed_hash(&report, out)?;
    Ok(report)
}

/// The state hash of `world`.
pub fn state_hash(world: &World) -> Result<Hash64, Failure> {
    world
        .state_hash()
        .map_err(|error| Failure::internal(format!("cannot hash the state: {error}")))
}

/// Writes `shot` as `<out>/shots/<stem>.png` with its sidecar `<stem>.json`; returns both paths
/// relative to `out` (with `/`).
pub fn write_shot(
    out: &Path,
    stem: &str,
    shot: &Shot,
    sidecar: &ShotSidecar,
) -> Result<[String; 2], Failure> {
    let png = format!("{SHOTS_DIR}/{stem}.png");
    let json = format!("{SHOTS_DIR}/{stem}.json");
    shot.capture
        .image
        .write_png(on_disk(out, &png))
        .map_err(|error| Failure::io(error.to_string()))?;
    let text = sidecar
        .to_json()
        .map_err(|error| Failure::internal(format!("cannot serialize the sidecar: {error}")))?;
    write_text(&on_disk(out, &json), &text)?;
    Ok([png, json])
}

/// The file at `relative` (with `/` separators) inside `out`, with the platform's separators.
pub fn on_disk(out: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(out.to_path_buf(), |path, segment| path.join(segment))
}

/// Writes `text` to `path`, creating its folder.
pub fn write_text(path: &Path, text: &str) -> Result<(), Failure> {
    let io =
        |error: std::io::Error| Failure::io(format!("cannot write `{}`: {error}", path.display()));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io)?;
    }
    fs::write(path, text).map_err(io)
}

/// Logs each warning of a shot once per command.
#[derive(Debug, Default)]
pub struct Warnings {
    seen: BTreeSet<String>,
}

impl Warnings {
    /// Logs the warnings of `shot` not logged yet.
    pub fn log(&mut self, shot: &Shot) {
        for warning in &shot.warnings {
            let text = warning.to_string();
            if self.seen.insert(text.clone()) {
                tracing::warn!("{text}");
            }
        }
    }
}

/// The adapter of a render, in the JSON output.
#[derive(Debug, Serialize)]
pub struct AdapterLine {
    /// Adapter name.
    pub name: String,
    /// Graphics API.
    pub backend: ferro_render::GpuBackend,
}

impl AdapterLine {
    /// The adapter of `offscreen`.
    pub fn of(offscreen: &Offscreen) -> Self {
        let info = offscreen.adapter();
        Self {
            name: info.name.clone(),
            backend: info.backend,
        }
    }
}

/// One image in the JSON output.
#[derive(Debug, Serialize)]
pub struct ShotLine {
    /// The tick whose state is shown; `null` right after loading.
    pub tick: Option<u64>,
    /// The camera entity.
    pub camera: String,
    /// The view.
    pub view: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The state hash of the moment shown.
    pub state_hash: Hash64,
    /// The PNG, relative to the output directory.
    pub png: String,
    /// Its sidecar, relative to the output directory.
    pub json: String,
}

/// The JSON output of a render command.
#[derive(Debug, Serialize)]
pub struct RenderOutput<'a, S: Serialize> {
    /// The scene.
    pub scene: &'a str,
    /// Seed of the world RNG.
    pub seed: u64,
    /// Fixed tick rate.
    pub tick_rate: u32,
    /// Ticks that ran.
    pub ticks: u64,
    /// Hash of the state after the last tick.
    pub final_hash: Option<Hash64>,
    /// Real time of the ticks (captures not included), in milliseconds.
    pub duration_ms: f64,
    /// The output directory.
    pub out_dir: String,
    /// The files of the run, relative to the output directory (images included).
    pub files: &'a [String],
    /// The adapter that rendered.
    pub adapter: AdapterLine,
    /// The images.
    pub shots: S,
}

#[cfg(test)]
mod tests {
    use ferro_app::render::{ExtractError, ExtractIssue, ShotError};
    use ferro_render::RenderError;

    use super::shot_failure;
    use crate::output::Exit;

    #[test]
    fn shot_errors_map_to_the_cli_contract() {
        let missing = shot_failure(ShotError::Camera(ExtractError::NoCamera));
        assert_eq!((missing.exit, missing.kind), (Exit::UserError, "not_found"));
        let invalid = shot_failure(ShotError::Camera(ExtractError::InvalidCamera {
            camera: "cam".to_owned(),
            field: "Camera.fov_y_degrees".to_owned(),
            expected: "degrees".to_owned(),
            found: "200".to_owned(),
        }));
        assert_eq!(invalid.kind, "validation");
        assert_eq!(
            invalid.diagnostics[0].field.as_deref(),
            Some("cam:Camera.fov_y_degrees")
        );
        let content = shot_failure(ShotError::Content(vec![ExtractIssue::entity_error(
            "bot_1/head",
            "MeshRenderer.material",
            "cannot load the material `materials/x.ron`",
        )]));
        assert_eq!(content.kind, "validation");
        assert!(
            content
                .message
                .starts_with("the scene cannot be rendered: 1 problem; first: "),
            "{}",
            content.message
        );
        assert_eq!(
            content.diagnostics[0].field.as_deref(),
            Some("bot_1/head:MeshRenderer.material")
        );
        let size = shot_failure(ShotError::Render(RenderError::InvalidSize {
            width: 0,
            height: 10,
            max: 8192,
        }));
        assert_eq!(size.kind, "usage");
        let lost = shot_failure(ShotError::Render(RenderError::SurfaceLost));
        assert_eq!((lost.exit, lost.kind), (Exit::Internal, "internal"));
    }
}
