//! Rendering the goldens of a plan (ADR-0201): every scene entry is built as `ferro render`
//! builds it, run headless without run files to its last tick and captured at its ticks; every
//! scenario runs with the runner, taking only the screenshots of the selected goldens from the
//! planned camera and comparing them in `GoldenMode::Always` (ADR-0200).

use std::collections::BTreeSet;
use std::error::Error as _;
use std::path::Path;

use ferro_app::render::{CameraChoice, Offscreen, ShotSpec};
use ferro_app::{EngineError, HeadlessRun, IssueKind, RunOptions};
use ferro_testkit::RgbaImage;
use ferro_testkit::golden::manifest::SceneCase;
use ferro_testkit::golden::{GoldenContext, GoldenError, GoldenId, GoldenReport, GoldenStatus};
use ferro_testkit::image_io::ImageIoError;
use ferro_testkit::runner::{self, GoldenMode, RunnerError, RunnerOptions, ShotCapture, Shots};
use ferro_testkit::scenario::Scenario;

use super::plan::{Plan, Planned, ScenarioCase, Source};
use crate::commands::scenario::scenario_dir;
use crate::commands::sim::command_line;
use crate::games::Project;
use crate::offscreen::shot_failure;
use crate::output::Failure;
use crate::scenes;

/// One golden and what its check reported.
#[derive(Debug, Clone)]
pub struct Rendered {
    /// The golden of the plan.
    pub planned: Planned,
    /// The outcome, with the paths of its output files.
    pub report: GoldenReport,
}

/// The goldens of `selected` when the gate does not let comparisons run: each one `skipped`
/// (or `failed` when blessing or required, ADR-0070), nothing rendered.
pub fn skip_all(selected: &[&Planned], context: &GoldenContext) -> Result<Vec<Rendered>, Failure> {
    selected
        .iter()
        .map(|planned| {
            let report = context.skipped(&planned.id).map_err(golden_failure)?;
            Ok(Rendered {
                planned: (*planned).clone(),
                report,
            })
        })
        .collect()
}

/// Renders and checks the goldens of `selected`, entry by entry, in the order of `selected`.
pub fn render_all(
    project: &Project,
    plan: &Plan,
    selected: &[&Planned],
    context: &GoldenContext,
    offscreen: &mut Offscreen,
    out: &Path,
) -> Result<Vec<Rendered>, Failure> {
    let mut rendered = Vec::new();
    for (index, case) in plan.manifest.scenes.iter().enumerate() {
        let goldens: Vec<&Planned> = selected
            .iter()
            .copied()
            .filter(|golden| matches!(golden.source, Source::Scene { case, .. } if case == index))
            .collect();
        if !goldens.is_empty() {
            rendered.extend(render_scene(project, case, &goldens, context, offscreen)?);
        }
    }
    for (index, case) in &plan.scenarios {
        let goldens: Vec<&Planned> = selected
            .iter()
            .copied()
            .filter(
                |golden| matches!(golden.source, Source::Scenario { case, .. } if case == *index),
            )
            .collect();
        if !goldens.is_empty() {
            rendered.extend(render_scenario(
                project, case, &goldens, context, offscreen, out,
            )?);
        }
    }
    let order = |golden: &Rendered| {
        selected
            .iter()
            .position(|planned| planned.id == golden.planned.id)
            .unwrap_or(usize::MAX)
    };
    rendered.sort_by_key(order);
    Ok(rendered)
}

/// The tick of a golden.
fn tick_of(planned: &Planned) -> u64 {
    match planned.source {
        Source::Scene { tick, .. } | Source::Scenario { tick, .. } => tick,
    }
}

/// Builds the app of `case`, runs it to its last tick and captures every golden of `goldens`
/// after its tick.
fn render_scene(
    project: &Project,
    case: &SceneCase,
    goldens: &[&Planned],
    context: &GoldenContext,
    offscreen: &mut Offscreen,
) -> Result<Vec<Rendered>, Failure> {
    let input = case.input.as_ref().map(ToString::to_string);
    let mut loaded =
        scenes::load_with_input(project, case.scene.path(), case.seed, &[], input.as_deref())?;
    let last = goldens
        .iter()
        .map(|golden| tick_of(golden))
        .max()
        .unwrap_or(0);
    let options = RunOptions {
        ticks: last.saturating_add(1),
        hash_every: None,
        out_dir: None,
        command: command_line(),
        scene: loaded.id.clone(),
    };
    let io = |error: ferro_app::OutputError| Failure::io(error.to_string());
    let mut run = HeadlessRun::new(&mut loaded.app, &options).map_err(io)?;
    offscreen.extract_mut().world_rebuilt(run.app().world());
    // Effects and their pipelines before the first image (ADR-0193).
    offscreen.preload(run.app().world());
    let (width, height) = case.size();
    let tolerance = case.tolerance();
    let mut rendered = Vec::new();
    let mut failure = None;
    'run: while let Some(tick) = run.step().map_err(io)? {
        for planned in goldens.iter().filter(|golden| tick_of(golden) == tick.0) {
            let Source::Scene { camera, view, .. } = &planned.source else {
                continue;
            };
            let spec = ShotSpec {
                camera: CameraChoice::from_name(Some(camera)),
                view: *view,
                width,
                height,
            };
            let shot = match offscreen.capture(run.app().world(), &spec) {
                Ok(shot) => shot,
                Err(error) => {
                    failure = Some(shot_failure(error));
                    break 'run;
                }
            };
            let image = rgba(&shot.capture.image)?;
            let report = context
                .check(&planned.id, &image, &tolerance)
                .map_err(golden_failure)?;
            tracing::info!(golden = %planned.id, status = %report.status, "checked");
            rendered.push(Rendered {
                planned: (*planned).clone(),
                report,
            });
        }
        if tick.0 >= last {
            break;
        }
    }
    let report = run.finish().map_err(io)?;
    if let Some(failure) = failure {
        return Err(failure);
    }
    if let Some(problem) = report.failure() {
        let at = problem
            .tick
            .map_or_else(String::new, |tick| format!(" at tick {}", tick.0));
        return Err(Failure::internal(format!(
            "the simulation of `{}` stopped{at}: {}",
            case.scene, problem.message
        )));
    }
    Ok(rendered)
}

/// The scenario `ferro golden` runs for the goldens `goldens` of `case`: only their screenshots,
/// so that `--filter` renders, writes and blesses nothing else (ADR-0201), taken from the
/// camera their names were planned with. Screenshots never change the simulation (ADR-0200).
fn golden_scenario(case: &ScenarioCase, goldens: &[&Planned]) -> Scenario {
    let ticks: BTreeSet<u64> = goldens.iter().map(|golden| tick_of(golden)).collect();
    let mut scenario = case.scenario.clone();
    scenario.shots.retain(|tick| ticks.contains(tick));
    scenario.shot_camera = Some(case.camera.clone());
    scenario
}

/// Runs the scenario of `case` with the screenshots of `goldens` compared as goldens, and
/// returns the check of each one: a screenshot that was not taken (its capture failed, or the
/// input stopped the run first) is a failed golden with the reason; a simulation that stops is
/// `internal`, as for a scene entry.
fn render_scenario(
    project: &Project,
    case: &ScenarioCase,
    goldens: &[&Planned],
    context: &GoldenContext,
    offscreen: &mut Offscreen,
    out: &Path,
) -> Result<Vec<Rendered>, Failure> {
    let root = project.content()?;
    let options = RunnerOptions {
        file: case.file.to_string(),
        out_dir: Some(scenario_dir(out, &case.name)),
        command: command_line(),
    };
    let mut shots = Shots::Capture(ShotCapture {
        offscreen,
        golden: Some(context),
        mode: GoldenMode::Always,
    });
    let scenario = golden_scenario(case, goldens);
    tracing::info!(scenario = %case.file, shots = ?scenario.shots, "running the scenario of its goldens");
    let run = runner::run_with_shots(&project.game, root, &scenario, &options, &mut shots)
        .map_err(|error| runner_failure(&case.file.to_string(), error))?;
    if let Some(problem) = run
        .run
        .failure()
        .filter(|issue| issue.kind != IssueKind::Unfinished)
    {
        let at = problem
            .tick
            .map_or_else(String::new, |tick| format!(" at tick {}", tick.0));
        return Err(Failure::internal(format!(
            "the simulation of the scenario `{}` stopped{at}: {}",
            case.file, problem.message
        )));
    }
    let stop = run.result.report.stopped.as_ref();
    let mut rendered = Vec::new();
    for planned in goldens {
        let report = match run.goldens.iter().find(|report| report.id == planned.id) {
            Some(report) => report.clone(),
            None => {
                let tick = tick_of(planned);
                let shot = run
                    .result
                    .report
                    .shots
                    .iter()
                    .find(|shot| shot.tick == tick);
                let mut reason = shot
                    .and_then(|shot| shot.reason.clone())
                    .unwrap_or_else(|| {
                        "the screenshot was taken but not compared with its reference".to_owned()
                    });
                if let Some(stop) = stop {
                    reason.push_str(&format!("; {}", stop.message));
                }
                not_taken(context, &planned.id, &reason)
            }
        };
        rendered.push(Rendered {
            planned: (*planned).clone(),
            report,
        });
    }
    Ok(rendered)
}

/// The failed golden of a screenshot that was not taken.
fn not_taken(context: &GoldenContext, id: &GoldenId, reason: &str) -> GoldenReport {
    GoldenReport {
        id: id.clone(),
        status: GoldenStatus::Failed,
        message: format!("the screenshot was not taken: {reason}"),
        gate: context.gate().clone(),
        reference: id.reference_path(context.content_root()),
        actual: None,
        diff: None,
        compare: None,
        comparison: None,
    }
}

/// The image of a capture for the comparison.
fn rgba(image: &ferro_render::Image) -> Result<RgbaImage, Failure> {
    RgbaImage::from_raw(image.width(), image.height(), image.pixels().to_vec())
        .ok_or_else(|| Failure::internal("a capture is not an RGBA8 image of its size"))
}

/// The failure of a golden check that could not be carried out: a reference that is a Git LFS
/// pointer or a bad tolerance is a problem of the content (`validation`), the rest is `io`.
fn golden_failure(error: GoldenError) -> Failure {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    match error {
        GoldenError::Image(ImageIoError::LfsPointer { path }) => Failure::validation(
            message.clone(),
            vec![
                ferro_core::Diagnostic::error(message)
                    .in_file(path.display().to_string())
                    .expected("a PNG image (fetch it with `git lfs pull`)")
                    .found("a Git LFS pointer"),
            ],
        ),
        GoldenError::Tolerance(_) => Failure::validation(message, Vec::new()),
        _ => Failure::io(message),
    }
}

/// The failure of a scenario that cannot run: its content (`validation`), its output folder
/// (`io`) or the runner (`internal`), as `ferro scenario` maps them.
fn runner_failure(file: &str, error: RunnerError) -> Failure {
    match error {
        RunnerError::Scene { .. }
        | RunnerError::Invalid { .. }
        | RunnerError::Engine {
            error: EngineError::Sounds(_) | EngineError::Bindings(_) | EngineError::Recording(_),
            ..
        } => Failure::validation(
            format!("the scenario `{file}` cannot run: {error}"),
            error.diagnostics(),
        ),
        RunnerError::Output(_) | RunnerError::Write { .. } => Failure::io(error.to_string()),
        other => Failure::internal(format!("the scenario `{file}` cannot run: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ferro_core::AssetPath;
    use ferro_testkit::golden::{GoldenError, GoldenId};
    use ferro_testkit::image_io::ImageIoError;
    use ferro_testkit::scenario::Scenario;

    use super::{golden_failure, golden_scenario};
    use crate::commands::golden::plan::{Planned, ScenarioCase, Source};
    use crate::output::Exit;

    #[test]
    fn a_scenario_takes_only_the_selected_screenshots_from_the_planned_camera() {
        let file = "scenarios/peek.ron";
        let text = "Scenario(scene: \"scenes/a.ron\", seed: 1, run_ticks: 8, shots: [1, 3, 5])";
        let case = ScenarioCase {
            file: AssetPath::parse(file).expect("a path"),
            name: "peek".to_owned(),
            scenario: Scenario::parse(text, file).expect("a scenario"),
            camera: "cam".to_owned(),
        };
        let golden = |tick: u64| Planned {
            id: GoldenId::for_shot("scenario-peek", "cam", None, tick).expect("an id"),
            source: Source::Scenario { case: 0, tick },
        };
        let (first, last) = (golden(1), golden(5));
        let run = golden_scenario(&case, &[&first, &last]);
        assert_eq!(run.shots, [1, 5], "the filtered screenshot is not taken");
        assert_eq!(run.shot_camera.as_deref(), Some("cam"));
        assert_eq!(
            (&run.scene, run.seed, run.run_ticks),
            (&case.scenario.scene, 1, 8),
            "the rest of the scenario is unchanged"
        );
        assert!(run.validate(file).is_empty(), "{:?}", run.validate(file));
    }

    #[test]
    fn golden_errors_map_to_the_cli_contract() {
        let pointer = golden_failure(GoldenError::Image(ImageIoError::LfsPointer {
            path: PathBuf::from("golden/a/cam_0.png"),
        }));
        assert_eq!(
            (pointer.exit, pointer.kind),
            (Exit::UserError, "validation")
        );
        assert!(
            pointer.message.contains("git lfs pull"),
            "{}",
            pointer.message
        );
        let io = golden_failure(GoldenError::Io {
            path: PathBuf::from("target/golden-output"),
            source: std::io::Error::other("disk full"),
        });
        assert_eq!(io.kind, "io");
        assert!(io.message.ends_with(": disk full"), "{}", io.message);
    }
}
