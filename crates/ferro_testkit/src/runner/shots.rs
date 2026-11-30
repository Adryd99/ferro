//! Screenshots of a scenario run (ADR-0200): the ticks of `shots` captured with the runtime's
//! offscreen capture (the path of `ferro render --shot`), written as PNG with the JSON sidecar of
//! ADR-0111 under `shots/`, and compared with their golden reference when the caller asks.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ferro_app::render::{CameraChoice, Offscreen, ShotSidecar, ShotSpec, View, shot_stem};
use ferro_core::Tick;
use ferro_ecs::World;
use image::RgbaImage;

use super::RunnerError;
use crate::compare::ImageTolerance;
use crate::golden::{
    GOLDEN_DIR, GoldenContext, GoldenId, GoldenReport, GoldenStatus, scenario_scene,
};
use crate::scenario::{Scenario, ShotGolden};

/// Why the screenshots of a run without a capture are skipped: [`super::run`],
/// [`super::run_file`] and [`super::run_app`] never open a GPU.
pub const SHOTS_NOT_REQUESTED: &str = "this run takes no screenshots: `ferro scenario` takes \
                                       them (`runner::run_with_shots`, ADR-0200)";

/// Why the screenshots of a run without an output folder are skipped.
pub const SHOTS_NEED_A_FOLDER: &str =
    "screenshots are written as files and this run has no output folder";

/// Folder of the screenshots inside a scenario's output folder.
pub const SHOTS_DIR: &str = "shots";

/// When the runner compares a screenshot with its golden reference (ADR-0200).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GoldenMode {
    /// Only when the reference exists (`ferro scenario`): not every screenshot is a golden.
    #[default]
    IfReference,
    /// Always (`ferro golden`): a missing reference is `missing`, and blessing writes it.
    Always,
}

/// A capture for the screenshots of a run: the renderer and, optionally, the golden context
/// their references are checked in.
#[derive(Debug)]
pub struct ShotCapture<'a> {
    /// The offscreen renderer of the game's content folder.
    pub offscreen: &'a mut Offscreen,
    /// The golden context (gate, settings, content folder), `None` to only take the images.
    pub golden: Option<&'a GoldenContext>,
    /// When a screenshot is compared.
    pub mode: GoldenMode,
}

/// How a run takes the screenshots of `shots`.
#[derive(Debug)]
pub enum Shots<'a> {
    /// Not taken: each one is reported as skipped with this reason (no adapter, not asked).
    Skip(String),
    /// Taken with this capture.
    Capture(ShotCapture<'a>),
}

impl Shots<'_> {
    /// Screenshots skipped because nobody asked for them ([`SHOTS_NOT_REQUESTED`]).
    pub fn not_requested() -> Self {
        Self::Skip(SHOTS_NOT_REQUESTED.to_owned())
    }
}

/// One screenshot taken: its files (relative to the scenario's folder) and its golden.
pub(crate) struct Taken {
    /// The PNG, `shots/<stem>.png`.
    pub(crate) png: String,
    /// The sidecar, `shots/<stem>.json`.
    pub(crate) json: String,
    /// The comparison with the reference, if one was made.
    pub(crate) golden: Option<(ShotGolden, GoldenReport)>,
}

/// What a run needs to take its screenshots.
pub(crate) struct Shooter<'s, 'a> {
    capture: &'s mut ShotCapture<'a>,
    dir: PathBuf,
    spec: ShotSpec,
    scene: String,
    folder: String,
    warned: BTreeSet<String>,
}

impl<'s, 'a> Shooter<'s, 'a> {
    /// The shooter of `scenario` (called `name`, ADR-0160) writing into `dir`, or why its
    /// screenshots are skipped; `None` when it has none.
    pub(crate) fn new(
        shots: &'s mut Shots<'a>,
        scenario: &Scenario,
        name: &str,
        dir: Option<&Path>,
        world: &World,
    ) -> Option<Result<Self, String>> {
        if scenario.shots.is_empty() {
            return None;
        }
        let capture = match shots {
            Shots::Skip(reason) => return Some(Err(reason.clone())),
            Shots::Capture(capture) => capture,
        };
        let Some(dir) = dir else {
            return Some(Err(SHOTS_NEED_A_FOLDER.to_owned()));
        };
        // The extract may still hold the resources of an earlier scenario's world; the effects
        // of this one and their pipelines are ready before the first screenshot (ADR-0193).
        capture.offscreen.extract_mut().world_rebuilt(world);
        capture.offscreen.preload(world);
        let (width, height) = scenario.shot_size();
        Some(Ok(Self {
            capture,
            dir: dir.join(SHOTS_DIR),
            spec: ShotSpec {
                camera: CameraChoice::from_name(scenario.shot_camera.as_deref()),
                view: View::LIT,
                width,
                height,
            },
            scene: scenario.scene.to_string(),
            folder: scenario_scene(name),
            warned: BTreeSet::new(),
        }))
    }

    /// Captures `world`, the state at `tick`, writes the PNG and its sidecar and compares the
    /// image with its reference; `Err` with the reason when the capture fails.
    pub(crate) fn take(&mut self, world: &World, tick: Tick) -> Result<Taken, ShotFailure> {
        let shot = self
            .capture
            .offscreen
            .capture(world, &self.spec)
            .map_err(|error| ShotFailure::Shot(format!("the screenshot failed: {error}")))?;
        for warning in &shot.warnings {
            let text = warning.to_string();
            if self.warned.insert(text.clone()) {
                tracing::warn!(tick = tick.0, "{text}");
            }
        }
        let state_hash = world.state_hash().map_err(|error| {
            ShotFailure::Shot(format!(
                "the state of the screenshot cannot be hashed: {error}"
            ))
        })?;
        let sidecar = ShotSidecar::new(&self.scene, Some(tick), state_hash, &shot);
        let stem = shot_stem(&shot.camera, Some(tick), View::LIT);
        let png = format!("{SHOTS_DIR}/{stem}.png");
        let json = format!("{SHOTS_DIR}/{stem}.json");
        let write_error = |path: &Path, message: String| {
            ShotFailure::Write(RunnerError::Write {
                path: path.to_path_buf(),
                source: std::io::Error::other(message),
            })
        };
        std::fs::create_dir_all(&self.dir)
            .map_err(|error| write_error(&self.dir, error.to_string()))?;
        let png_path = self.dir.join(format!("{stem}.png"));
        shot.capture
            .image
            .write_png(&png_path)
            .map_err(|error| write_error(&png_path, error.to_string()))?;
        let json_path = self.dir.join(format!("{stem}.json"));
        let text = sidecar
            .to_json()
            .map_err(|error| write_error(&json_path, error.to_string()))?;
        std::fs::write(&json_path, text)
            .map_err(|error| write_error(&json_path, error.to_string()))?;
        tracing::debug!(tick = tick.0, camera = %shot.camera, file = %png, "screenshot taken");
        let golden = match self.capture.golden {
            Some(context) => {
                let image = &shot.capture.image;
                let rgba =
                    RgbaImage::from_raw(image.width(), image.height(), image.pixels().to_vec())
                        .ok_or_else(|| {
                            ShotFailure::Shot(
                                "the capture is not an RGBA8 image of its size".to_owned(),
                            )
                        })?;
                self.compare(context, &shot.camera, tick, &rgba)
            }
            None => None,
        };
        Ok(Taken { png, json, golden })
    }

    /// The golden of the screenshot from `camera` at `tick`, as the mode asks: `None` when its
    /// name cannot name a golden file, or when the reference does not exist and the mode is
    /// [`GoldenMode::IfReference`]. A check that cannot be carried out (a reference that is a
    /// Git LFS pointer, an output that cannot be written) is a failed golden with the reason.
    fn compare(
        &self,
        context: &GoldenContext,
        camera: &str,
        tick: Tick,
        image: &RgbaImage,
    ) -> Option<(ShotGolden, GoldenReport)> {
        let id = GoldenId::for_shot(&self.folder, camera, None, tick.0).ok()?;
        let exists = id.reference_path(context.content_root()).is_file();
        if self.capture.mode == GoldenMode::IfReference && !exists {
            return None;
        }
        let report = context
            .check(&id, image, &ImageTolerance::default())
            .unwrap_or_else(|error| GoldenReport {
                id: id.clone(),
                status: GoldenStatus::Failed,
                message: format!("the golden cannot be checked: {}", describe(&error)),
                gate: context.gate().clone(),
                reference: id.reference_path(context.content_root()),
                actual: None,
                diff: None,
                compare: None,
                comparison: None,
            });
        let golden = shot_golden(&report, &id, context);
        Some((golden, report))
    }
}

/// `error` with the chain of its sources.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    text
}

/// Why a screenshot was not taken.
pub(crate) enum ShotFailure {
    /// The capture failed: the screenshot is `failed` (ADR-0200).
    Shot(String),
    /// A file could not be written: the run cannot go on.
    Write(RunnerError),
}

/// What the scenario report shows of `report`: the status, the reference as a content path and
/// the message without absolute paths (`report.json` is the same on every machine that gives
/// the same images).
fn shot_golden(report: &GoldenReport, id: &GoldenId, context: &GoldenContext) -> ShotGolden {
    let reference = format!("{GOLDEN_DIR}/{}/{}.png", id.scene(), id.file_stem());
    let output_root = context.settings().output_root.display().to_string();
    let message = report
        .message
        .replace(&report.reference.display().to_string(), &reference)
        .replace(&output_root, "target/golden-output")
        .replace('\\', "/");
    ShotGolden {
        status: report.status,
        reference,
        message,
        comparison: report.comparison.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::golden::gate::GateDecision;
    use crate::golden::{GoldenContext, GoldenId, GoldenReport, GoldenSettings, GoldenStatus};

    use super::shot_golden;

    #[test]
    fn the_report_of_a_shot_golden_has_no_absolute_paths() {
        let root = std::env::temp_dir().join("ferro-content");
        let output = std::env::temp_dir()
            .join("ferro-target")
            .join("golden-output");
        let context =
            GoldenContext::with_gate(&root, GoldenSettings::new(&output), GateDecision::Run);
        let id = GoldenId::for_shot("scenario-headshot", "player/eye", None, 16).expect("id");
        let reference = id.reference_path(&root);
        let diff = output
            .join("scenario-headshot")
            .join("player-eye_16.diff.png");
        let report = GoldenReport {
            id: id.clone(),
            status: GoldenStatus::Failed,
            message: format!(
                "no match with `{}`; see `{}`",
                reference.display(),
                diff.display()
            ),
            gate: GateDecision::Run,
            reference,
            actual: Some(PathBuf::from("a.png")),
            diff: None,
            compare: None,
            comparison: None,
        };
        let golden = shot_golden(&report, &id, &context);
        assert_eq!(
            golden.reference,
            "golden/scenario-headshot/player-eye_16.png"
        );
        assert_eq!(
            golden.message,
            "no match with `golden/scenario-headshot/player-eye_16.png`; see \
             `target/golden-output/scenario-headshot/player-eye_16.diff.png`"
        );
        assert_eq!(golden.status, GoldenStatus::Failed);
    }
}
