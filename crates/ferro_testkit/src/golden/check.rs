//! Running one golden check: compare, bless or skip, write the outputs, report.

use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::gate::GateDecision;
use super::layout::{GoldenId, OutputFile};
use super::{AdapterIdentity, GoldenError, GoldenSettings};
use crate::compare::{CompareError, ImageComparison, ImageTolerance, compare_images};
use crate::image_io::{ImageIoError, create_parent, load_rgba, save_png};
use crate::sheet::{SheetCell, SheetOptions, contact_sheet};

/// Outcome of one golden check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GoldenStatus {
    /// The render matches the reference within the tolerance.
    Passed,
    /// The render differs from the reference (or could not be compared or blessed).
    Failed,
    /// There is no reference yet.
    Missing,
    /// A new reference was written (bless mode).
    Blessed,
    /// Not the canonical environment: nothing was compared.
    Skipped,
}

impl GoldenStatus {
    /// True for outcomes that must fail a test (`failed`, `missing`).
    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failed | Self::Missing)
    }

    /// Lowercase name, as serialized.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Missing => "missing",
            Self::Blessed => "blessed",
            Self::Skipped => "skipped",
        }
    }
}

impl fmt::Display for GoldenStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What happened to one golden, written to `<camera>_<tick>.json` and returned to the caller.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct GoldenReport {
    /// Which golden.
    pub id: GoldenId,
    /// Outcome.
    pub status: GoldenStatus,
    /// What happened and what to do next.
    pub message: String,
    /// Environment decision the check ran under.
    pub gate: GateDecision,
    /// Reference image path.
    pub reference: PathBuf,
    /// The render under test, when one was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<PathBuf>,
    /// The diff image, on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<PathBuf>,
    /// Reference, render and diff side by side, on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare: Option<PathBuf>,
    /// Comparison numbers, when the images were compared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison: Option<ImageComparison>,
}

impl GoldenReport {
    fn new(id: &GoldenId, gate: &GateDecision, reference: PathBuf) -> Self {
        Self {
            id: id.clone(),
            status: GoldenStatus::Skipped,
            message: String::new(),
            gate: gate.clone(),
            reference,
            actual: None,
            diff: None,
            compare: None,
            comparison: None,
        }
    }

    fn with(mut self, status: GoldenStatus, message: String) -> Self {
        self.status = status;
        self.message = message;
        self
    }

    /// Asserts the outcome inside a `#[test]`: returns for `passed`, writes `blessed` and
    /// `skipped` outcomes to the process stderr (bypassing libtest's capture, so a skipped
    /// golden is visible and never mistaken for a pass), and panics otherwise.
    ///
    /// # Panics
    ///
    /// When the status is `failed` or `missing`.
    pub fn assert_ok(&self) {
        match self.status {
            GoldenStatus::Passed => {}
            GoldenStatus::Blessed | GoldenStatus::Skipped => {
                let line = format!(
                    "golden {} {}: {}\n",
                    self.status.as_str().to_uppercase(),
                    self.id,
                    self.message
                );
                // Best effort: a closed stderr must not turn a skip into a failure.
                let _ = std::io::stderr().write_all(line.as_bytes());
            }
            GoldenStatus::Failed | GoldenStatus::Missing => {
                panic!("golden {} {}: {}", self.status, self.id, self.message)
            }
        }
    }
}

/// Counts of golden outcomes; skipped goldens are counted apart, never as passed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GoldenSummary {
    /// Matching renders.
    pub passed: usize,
    /// Differing renders or refused blesses.
    pub failed: usize,
    /// Goldens without a reference.
    pub missing: usize,
    /// References written.
    pub blessed: usize,
    /// Goldens not compared on this machine.
    pub skipped: usize,
}

impl GoldenSummary {
    /// Counts the outcomes of `reports`.
    pub fn of(reports: &[GoldenReport]) -> Self {
        let mut summary = Self::default();
        for report in reports {
            let count = match report.status {
                GoldenStatus::Passed => &mut summary.passed,
                GoldenStatus::Failed => &mut summary.failed,
                GoldenStatus::Missing => &mut summary.missing,
                GoldenStatus::Blessed => &mut summary.blessed,
                GoldenStatus::Skipped => &mut summary.skipped,
            };
            *count += 1;
        }
        summary
    }

    /// True if any golden failed or is missing.
    pub fn has_failures(&self) -> bool {
        self.failed > 0 || self.missing > 0
    }
}

impl fmt::Display for GoldenSummary {
    /// `3 passed, 1 failed, 0 missing, 0 blessed, 2 skipped`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} passed, {} failed, {} missing, {} blessed, {} skipped",
            self.passed, self.failed, self.missing, self.blessed, self.skipped
        )
    }
}

/// Everything a golden check needs: where references live, the settings and the gate.
#[derive(Debug, Clone, PartialEq)]
pub struct GoldenContext {
    content_root: PathBuf,
    settings: GoldenSettings,
    gate: GateDecision,
}

impl GoldenContext {
    /// A context for the game content in `content_root`, gated on `adapter`.
    pub fn new(
        content_root: impl Into<PathBuf>,
        settings: GoldenSettings,
        adapter: &AdapterIdentity,
    ) -> Self {
        let gate = settings.gate(adapter);
        Self::with_gate(content_root, settings, gate)
    }

    /// A context with an explicit gate decision.
    pub fn with_gate(
        content_root: impl Into<PathBuf>,
        settings: GoldenSettings,
        gate: GateDecision,
    ) -> Self {
        Self {
            content_root: content_root.into(),
            settings,
            gate,
        }
    }

    /// The game's content folder.
    pub fn content_root(&self) -> &Path {
        &self.content_root
    }

    /// The settings in use.
    pub fn settings(&self) -> &GoldenSettings {
        &self.settings
    }

    /// The environment decision.
    pub fn gate(&self) -> &GateDecision {
        &self.gate
    }

    /// True when rendering is worth it: the gate lets comparisons run.
    pub fn should_render(&self) -> bool {
        self.gate.runs()
    }

    /// The report of a golden that is not compared on this machine: `skipped`, or `failed`
    /// in bless mode (only the canonical environment blesses) or with
    /// `FERRO_GOLDEN_REQUIRE=1`. The outputs of `id` left by an earlier run are removed, so
    /// none of them is mistaken for this run's; nothing is written.
    pub fn skipped(&self, id: &GoldenId) -> Result<GoldenReport, GoldenError> {
        for file in OutputFile::ALL {
            remove_if_present(&id.output_path(&self.settings.output_root, file))?;
        }
        let report = GoldenReport::new(id, &self.gate, id.reference_path(&self.content_root));
        let mismatches = self.gate.mismatches().join("; ");
        let report = if self.settings.bless {
            report.with(GoldenStatus::Failed, refuse_bless(&mismatches))
        } else if self.settings.require {
            report.with(
                GoldenStatus::Failed,
                format!(
                    "goldens are required ({}=1) but this is not the canonical environment: \
                     {mismatches}",
                    super::REQUIRE_VAR
                ),
            )
        } else {
            report.with(
                GoldenStatus::Skipped,
                format!(
                    "not the canonical golden environment ({mismatches}); set {}=1 to compare \
                     anyway",
                    super::FORCE_VAR
                ),
            )
        };
        Ok(report)
    }

    /// Checks `actual` against the reference of `id` (or blesses it), writes the outputs and
    /// the JSON report under the output root, and returns the report. Without a running gate
    /// it returns [`Self::skipped`].
    pub fn check(
        &self,
        id: &GoldenId,
        actual: &RgbaImage,
        tolerance: &ImageTolerance,
    ) -> Result<GoldenReport, GoldenError> {
        if !self.gate.runs() {
            return self.skipped(id);
        }
        tolerance.validate()?;
        let out = &self.settings.output_root;
        // Failure outputs of an earlier run would be mistaken for this one's.
        for stale in [OutputFile::Diff, OutputFile::Expected, OutputFile::Compare] {
            remove_if_present(&id.output_path(out, stale))?;
        }
        let actual_path = id.output_path(out, OutputFile::Actual);
        save_png(&actual_path, actual)?;
        let mut report = GoldenReport::new(id, &self.gate, id.reference_path(&self.content_root));
        report.actual = Some(actual_path);
        let mut report = if self.settings.bless {
            self.bless(report, actual)?
        } else {
            self.compare(report, actual, tolerance)?
        };
        if let GateDecision::Forced { mismatches } = &self.gate {
            report.message = format!(
                "{} [{}=1 on a non-canonical environment: {}]",
                report.message,
                super::FORCE_VAR,
                mismatches.join("; ")
            );
        }
        write_report(&id.output_path(out, OutputFile::Report), &report)?;
        Ok(report)
    }

    fn bless(&self, report: GoldenReport, actual: &RgbaImage) -> Result<GoldenReport, GoldenError> {
        if !self.gate.is_canonical() {
            let mismatches = self.gate.mismatches().join("; ");
            return Ok(report.with(GoldenStatus::Failed, refuse_bless(&mismatches)));
        }
        let reference = report.reference.clone();
        // An unreadable reference is simply replaced: blessing means "this render is right".
        // A Git LFS pointer is not: without the LFS objects every reference would be
        // rewritten, changed or not.
        let unchanged = match reference.is_file().then(|| load_rgba(&reference)) {
            Some(Ok(image)) => image == *actual,
            Some(Err(err @ ImageIoError::LfsPointer { .. })) => return Err(err.into()),
            Some(Err(_)) | None => false,
        };
        if unchanged {
            let message = format!("reference `{}` is unchanged", reference.display());
            return Ok(report.with(GoldenStatus::Passed, message));
        }
        save_png(&reference, actual)?;
        let message = format!(
            "wrote reference `{}`: open it and check that the change is intended before \
             committing",
            reference.display()
        );
        Ok(report.with(GoldenStatus::Blessed, message))
    }

    fn compare(
        &self,
        mut report: GoldenReport,
        actual: &RgbaImage,
        tolerance: &ImageTolerance,
    ) -> Result<GoldenReport, GoldenError> {
        let id = report.id.clone();
        let out = &self.settings.output_root;
        let reference = report.reference.clone();
        let render = report.actual.clone().unwrap_or_default();
        if !reference.is_file() {
            let message = format!(
                "no reference `{}`: open the render `{}` and, if it is right, bless it with {}=1 \
                 in the canonical environment",
                reference.display(),
                render.display(),
                super::BLESS_VAR
            );
            return Ok(report.with(GoldenStatus::Missing, message));
        }
        let expected = load_rgba(&reference)?;
        let comparison = match compare_images(&expected, actual, tolerance) {
            Ok(comparison) => comparison,
            Err(err @ CompareError::SizeMismatch { .. }) => {
                save_png(&id.output_path(out, OutputFile::Expected), &expected)?;
                let message = format!("{err} (reference `{}`)", reference.display());
                return Ok(report.with(GoldenStatus::Failed, message));
            }
            Err(err) => return Err(err.into()),
        };
        let result = comparison.result.clone();
        report.comparison = Some(result.clone());
        if result.passed {
            let message = format!(
                "matches `{}` ({} of {} pixels above ΔE {}, max ΔE {:.2})",
                reference.display(),
                result.differing_pixels,
                u64::from(result.width) * u64::from(result.height),
                tolerance.max_delta_e,
                result.max_delta_e
            );
            return Ok(report.with(GoldenStatus::Passed, message));
        }
        let diff_path = id.output_path(out, OutputFile::Diff);
        save_png(&diff_path, &comparison.diff)?;
        save_png(&id.output_path(out, OutputFile::Expected), &expected)?;
        let compare_path = id.output_path(out, OutputFile::Compare);
        let cells = [
            SheetCell::new("expected", &expected),
            SheetCell::new("actual", actual),
            SheetCell::new("diff", &comparison.diff),
        ];
        let options = SheetOptions {
            columns: Some(3),
            title: Some(id.to_string()),
            ..SheetOptions::default()
        };
        // The side-by-side image is a convenience: a sheet too large to build is not an error.
        if let Ok(sheet) = contact_sheet(&cells, &options) {
            save_png(&compare_path, &sheet)?;
            report.compare = Some(compare_path);
        }
        let message = format!(
            "{} pixels ({:.4} %) differ by more than ΔE {} (max ΔE {:.2}), at most {:.4} % \
             allowed; see `{}`",
            result.differing_pixels,
            result.differing_ratio * 100.0,
            tolerance.max_delta_e,
            result.max_delta_e,
            tolerance.max_differing_ratio * 100.0,
            diff_path.display()
        );
        report.diff = Some(diff_path);
        Ok(report.with(GoldenStatus::Failed, message))
    }
}

/// Why a golden is not blessed outside the canonical environment.
fn refuse_bless(mismatches: &str) -> String {
    format!(
        "refusing to bless outside the canonical environment ({mismatches}); bless on Linux + \
         lavapipe (ADR-0008)"
    )
}

fn write_report(path: &Path, report: &GoldenReport) -> Result<(), GoldenError> {
    let to_error = |source: std::io::Error| GoldenError::Report {
        path: path.to_path_buf(),
        source,
    };
    create_parent(path)?;
    let mut json = serde_json::to_string_pretty(report).map_err(|e| to_error(e.into()))?;
    json.push('\n');
    std::fs::write(path, json).map_err(to_error)
}

fn remove_if_present(path: &Path) -> Result<(), GoldenError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(GoldenError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}
