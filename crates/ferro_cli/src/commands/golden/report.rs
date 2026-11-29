//! What `ferro golden` prints (ADR-0201): one entry per golden with its status, numbers and
//! files, the references written by `--update`, the summary, and the failure that decides the
//! exit code (2 when a golden failed or is missing; skipped goldens are counted apart).

use std::path::{Path, PathBuf};

use ferro_core::{ContentRoot, Diagnostic};
use ferro_testkit::compare::ImageComparison;
use ferro_testkit::golden::gate::GateDecision;
use ferro_testkit::golden::{
    GOLDEN_DIR, GoldenContext, GoldenStatus, GoldenSummary, MANIFEST_FILE, OutputFile,
};
use serde::Serialize;

use super::count;
use super::plan::{Plan, Source};
use super::render::Rendered;
use crate::output::{self, Failure};

/// The adapter that rendered, in the output.
#[derive(Debug, Clone, Serialize)]
pub struct AdapterLine {
    /// Adapter name.
    pub name: String,
    /// Graphics API.
    pub backend: String,
    /// Driver name.
    pub driver: String,
    /// Driver version and details.
    pub driver_info: String,
}

impl AdapterLine {
    /// The line of `info`.
    pub fn of(info: &ferro_render::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            backend: info.backend.name().to_owned(),
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
        }
    }
}

/// One golden in the output.
#[derive(Debug, Clone, Serialize)]
pub struct GoldenLine {
    /// `scene/camera@tick`.
    pub id: String,
    /// The golden folder.
    pub scene: String,
    /// The camera part of the name (`cam_overview-ao` for a view).
    pub camera: String,
    /// The tick of the state shown.
    pub tick: u64,
    /// What rendered it: the scene file or the scenario file.
    pub source: String,
    /// The view of a scene entry (`lit`, `ao`, ...); scenario screenshots are `lit`.
    pub view: String,
    /// The outcome.
    pub status: GoldenStatus,
    /// What happened and what to do next.
    pub message: String,
    /// The numbers, when the images were compared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison: Option<ImageComparison>,
    /// The reference, as a content path.
    pub reference: String,
    /// The render under test, when one was written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<PathBuf>,
    /// The diff image, on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<PathBuf>,
    /// Reference, render and diff side by side, on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare: Option<PathBuf>,
    /// The JSON report, when the images were compared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<PathBuf>,
}

/// `data` of the JSON envelope of `ferro golden` (also of its failures).
#[derive(Debug, Clone, Serialize)]
pub struct GoldenOutput {
    /// The content folder.
    pub content: String,
    /// The manifest, `null` when there is none.
    pub manifest: Option<String>,
    /// The adapter that rendered, `null` without one.
    pub adapter: Option<AdapterLine>,
    /// The decision of the environment gate (ADR-0070).
    pub gate: GateDecision,
    /// Where renders, diffs and reports go.
    pub output_root: String,
    /// Every golden checked, in manifest order.
    pub goldens: Vec<GoldenLine>,
    /// The references written by `--update`, as content paths.
    pub blessed: Vec<String>,
    /// Counts by status.
    pub summary: GoldenSummary,
    /// The warnings of the checks of the manifest.
    pub diagnostics: Vec<Diagnostic>,
}

impl GoldenOutput {
    /// The output of the checks `rendered` of `plan`.
    pub fn new(
        root: &ContentRoot,
        plan: &Plan,
        context: &GoldenContext,
        adapter: Option<AdapterLine>,
        rendered: Vec<Rendered>,
        diagnostics: &[Diagnostic],
    ) -> Self {
        let output_root = &context.settings().output_root;
        let reports: Vec<_> = rendered
            .iter()
            .map(|golden| golden.report.clone())
            .collect();
        let goldens: Vec<GoldenLine> = rendered
            .into_iter()
            .map(|golden| line(plan, output_root, golden))
            .collect();
        let blessed = goldens
            .iter()
            .filter(|golden| golden.status == GoldenStatus::Blessed)
            .map(|golden| golden.reference.clone())
            .collect();
        Self {
            content: root.path().display().to_string(),
            manifest: plan.has_manifest.then(|| MANIFEST_FILE.to_owned()),
            adapter,
            gate: context.gate().clone(),
            output_root: output_root.display().to_string(),
            goldens,
            blessed,
            summary: GoldenSummary::of(&reports),
            diagnostics: diagnostics.to_vec(),
        }
    }

    /// The failure when a golden failed or is missing (`test_failed`, exit 2), with this output
    /// as its `data`; `None` otherwise.
    pub fn failure(&self) -> Result<Option<Failure>, Failure> {
        if !self.summary.has_failures() {
            return Ok(None);
        }
        let first = self
            .goldens
            .iter()
            .find(|golden| golden.status.is_failure())
            .map(|golden| format!("{} {}: {}", golden.status, golden.id, golden.message))
            .unwrap_or_default();
        let bad = self.summary.failed + self.summary.missing;
        let failure = Failure::test_failed(
            format!(
                "{} of {} did not pass; the first: {first}",
                count(bad, "golden"),
                self.goldens.len()
            ),
            Some(output::to_value(self)?),
        );
        Ok(Some(failure))
    }

    /// The human output: the adapter and the gate, one line per golden with what to open, the
    /// references written, the summary.
    pub fn text(&self) -> String {
        let mut lines = Vec::new();
        let adapter = self.adapter.as_ref().map_or_else(
            || "no GPU adapter".to_owned(),
            |adapter| format!("rendered on {} ({})", adapter.name, adapter.backend),
        );
        let gate = match &self.gate {
            GateDecision::Run => "canonical golden environment".to_owned(),
            GateDecision::Forced { mismatches } => format!(
                "not the canonical environment, compared anyway (FERRO_GOLDEN_FORCE=1): {}",
                mismatches.join("; ")
            ),
            GateDecision::Skip { mismatches } => {
                format!("goldens not compared here: {}", mismatches.join("; "))
            }
        };
        lines.push(format!("{adapter}: {gate}"));
        for golden in &self.goldens {
            let numbers = golden.comparison.as_ref().map_or_else(String::new, |c| {
                format!(
                    " ({} of {} pixels above ΔE {}: {:.4} %, max ΔE {:.2})",
                    c.differing_pixels,
                    u64::from(c.width) * u64::from(c.height),
                    c.tolerance.max_delta_e,
                    c.differing_ratio * 100.0,
                    c.max_delta_e
                )
            });
            lines.push(format!(
                "{:<8} {}{numbers}",
                golden.status.as_str().to_uppercase(),
                golden.id
            ));
            // A skip says what the gate line already says.
            if !matches!(golden.status, GoldenStatus::Passed | GoldenStatus::Skipped) {
                lines.push(format!("         {}", golden.message));
            }
            for (label, file) in [("diff", &golden.diff), ("compare", &golden.compare)] {
                if let Some(file) = file {
                    lines.push(format!("         {label}: {}", file.display()));
                }
            }
        }
        if self.goldens.is_empty() {
            lines.push("no goldens to check".to_owned());
        }
        if !self.blessed.is_empty() {
            lines.push(format!(
                "wrote {}: open them and check the change is intended before committing",
                count(self.blessed.len(), "reference")
            ));
            lines.extend(self.blessed.iter().map(|file| format!("  {file}")));
        }
        lines.push(format!(
            "{}: {}",
            count(self.goldens.len(), "golden"),
            self.summary
        ));
        lines.join("\n")
    }
}

/// The line of one golden: its source in the plan and the files of its check.
fn line(plan: &Plan, output_root: &Path, golden: Rendered) -> GoldenLine {
    let id = &golden.report.id;
    let (source, view) = match &golden.planned.source {
        Source::Scene { case, view, .. } => (
            plan.manifest
                .scenes
                .get(*case)
                .map(|case| case.scene.to_string())
                .unwrap_or_default(),
            view.name().to_owned(),
        ),
        Source::Scenario { case, .. } => (
            plan.manifest
                .scenarios
                .get(*case)
                .map(ToString::to_string)
                .unwrap_or_default(),
            "lit".to_owned(),
        ),
    };
    let report_file = id.output_path(output_root, OutputFile::Report);
    let compared = golden.report.actual.is_some();
    GoldenLine {
        id: id.to_string(),
        scene: id.scene().to_owned(),
        camera: id.camera().to_owned(),
        tick: id.tick(),
        source,
        view,
        status: golden.report.status,
        message: golden.report.message.clone(),
        comparison: golden.report.comparison.clone(),
        reference: format!("{GOLDEN_DIR}/{}/{}.png", id.scene(), id.file_stem()),
        actual: golden.report.actual.clone(),
        diff: golden.report.diff.clone(),
        compare: golden.report.compare.clone(),
        report: (compared && report_file.is_file()).then_some(report_file),
    }
}
