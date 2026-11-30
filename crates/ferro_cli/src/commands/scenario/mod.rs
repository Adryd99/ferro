//! `ferro scenario <file> | --all [--out DIR]`: runs gameplay scenarios headless and reports
//! every expectation (design §9, ADR-0072, ADR-0160, ADR-0162). Every selected file is checked
//! as `ferro validate` checks scenarios before anything runs (its input included); then each
//! runs with `ferro_testkit::runner`, writing its files to `<out>/scenarios/<name>/` (with
//! `session.input.ron`, the recorded input of a script). When a scenario has `shots` the GPU is
//! opened once: the screenshots go to `shots/` and are compared with their golden references
//! that exist (ADR-0200); without an adapter they are skipped with the reason.

mod report;
mod select;
mod text;

use std::path::{Path, PathBuf};

use clap::Args;
use ferro_app::EngineError;
use ferro_app::render::Offscreen;
use ferro_core::{ContentRoot, Diagnostic};
use ferro_render::AdapterRequest;
use ferro_testkit::golden::{AdapterIdentity, GoldenContext, GoldenSettings};
use ferro_testkit::runner::{self, GoldenMode, RunnerError, RunnerOptions, ShotCapture, Shots};
use ferro_testkit::scenario::Scenario;
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::commands::validate::scenario::check_text;
use crate::games::Project;
use crate::output::{self, Exit, Failure};

use report::{Entry, Summary};
use select::{Selected, Selection};

/// Arguments of `ferro scenario`.
#[derive(Debug, Args)]
pub struct ScenarioArgs {
    /// Scenario to run: a content path (`scenarios/bot_peeks_wide.ron`) or a file on disk.
    #[arg(
        value_name = "FILE",
        required_unless_present = "all",
        conflicts_with = "all"
    )]
    pub file: Option<String>,

    /// Run every scenario under `scenarios/` of the content folder, in path order.
    #[arg(long)]
    pub all: bool,

    /// Output directory: each scenario writes its run files and report.json to
    /// <DIR>/scenarios/<name>/.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,
}

/// `data` of the JSON envelope of `ferro scenario` (also of its failures).
#[derive(Debug, Serialize)]
struct ScenarioOutput<'a> {
    content: String,
    scenarios: &'a [Entry],
    summary: Summary,
    diagnostics: &'a [Diagnostic],
}

/// Checks the selected scenarios, runs them and prints the report.
pub fn run(args: &ScenarioArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let root = project.content()?.clone();
    let selection = match &args.file {
        Some(file) => select::one(&project, file)?,
        None => select::all(&project)?,
    };
    let warnings = check(&project, &selection)?;
    let mut parsed = Vec::new();
    for selected in &selection.scenarios {
        let scenario = Scenario::parse(&selected.text, &selected.file).map_err(|diagnostic| {
            Failure::validation(
                format!("the scenario `{}` does not parse", selected.file),
                vec![diagnostic],
            )
        })?;
        parsed.push((selected, scenario));
    }
    // One renderer for every scenario with screenshots (ADR-0200); none without them.
    let mut capture = if parsed
        .iter()
        .any(|(_, scenario)| !scenario.shots.is_empty())
    {
        Some(Capture::open(&root)?)
    } else {
        None
    };
    let command = command_line();
    let mut entries = Vec::new();
    for (selected, scenario) in &parsed {
        let out_dir = scenario_dir(&args.out, &selected.name);
        let options = RunnerOptions {
            file: selected.file.clone(),
            out_dir: Some(out_dir.clone()),
            command: command.clone(),
        };
        tracing::info!(scenario = %selected.file, "running scenario");
        let mut shots = match capture.as_mut() {
            Some(capture) => capture.shots(),
            None => Shots::not_requested(),
        };
        let ran = runner::run_with_shots(&project.game, &root, scenario, &options, &mut shots);
        let entry = match ran {
            Ok(run) => Entry::ran(
                selected,
                out_dir.display().to_string(),
                run.files,
                run.result,
            ),
            Err(error) => not_run(selected, error)?,
        };
        entries.push(entry);
    }
    let data = ScenarioOutput {
        content: root.path().display().to_string(),
        scenarios: &entries,
        summary: Summary::of(&entries),
        diagnostics: &warnings,
    };
    let failure = report::verdict(&entries, &data)?;
    if global.json {
        if let Some(failure) = failure {
            return Err(failure);
        }
        output::print_success("scenario", &data)?;
    } else {
        let shown: Vec<String> = warnings.iter().map(ToString::to_string).collect();
        output::print_text(&text::render(&shown, &entries, &data.summary))?;
        if let Some(failure) = failure {
            return Err(failure);
        }
    }
    Ok(Exit::Ok)
}

/// The checks of `ferro validate` on every selected scenario; any error fails the command
/// (`validation`, exit 1) before anything runs. A scenario is invalid when its checks find an
/// error, also one in a file it uses (the game's bindings, its recording); an error of a file
/// several scenarios use is listed once. Returns the warnings.
fn check(project: &Project, selection: &Selection) -> Result<Vec<Diagnostic>, Failure> {
    let root = project.content()?;
    let registry = project.game.registry();
    let mut diagnostics = selection.warnings.clone();
    let mut invalid = 0;
    for selected in &selection.scenarios {
        let found = check_text(root, &registry, &selected.file, &selected.text);
        if found.iter().any(Diagnostic::is_error) {
            invalid += 1;
        }
        diagnostics.extend(found);
    }
    diagnostics.sort_by(|a, b| {
        (&a.file, a.line, a.column, a.severity).cmp(&(&b.file, b.line, b.column, b.severity))
    });
    diagnostics.dedup();
    let errors = diagnostics.iter().filter(|d| d.is_error()).count();
    if errors > 0 {
        return Err(Failure::validation(
            format!(
                "{} invalid ({}); nothing was run",
                report::count(invalid, "scenario"),
                report::count(errors, "error")
            ),
            diagnostics,
        ));
    }
    Ok(diagnostics)
}

/// The entry of a scenario the runner refused or could not finish, or the failure that stops
/// the command (a problem of the content or of the output folder).
fn not_run(selected: &Selected, error: RunnerError) -> Result<Entry, Failure> {
    match error {
        RunnerError::Scene { .. } => Err(Failure::validation(
            format!("the scenario `{}` cannot run: {error}", selected.file),
            error.diagnostics(),
        )),
        // Their messages name the scenario.
        RunnerError::Invalid { .. }
        | RunnerError::Engine {
            error: EngineError::Sounds(_) | EngineError::Bindings(_) | EngineError::Recording(_),
            ..
        } => Err(Failure::validation(error.to_string(), error.diagnostics())),
        RunnerError::Output(_) | RunnerError::Write { .. } => Err(Failure::io(error.to_string())),
        RunnerError::Engine {
            error: EngineError::Input(_),
            ..
        }
        | RunnerError::Build { .. }
        | RunnerError::App(_)
        | RunnerError::Capture { .. } => Ok(Entry::not_run(selected, error.to_string())),
    }
}

/// How `ferro scenario` takes screenshots (ADR-0200): a renderer on the adapter of the
/// environment with the golden context of the game's content, or why there is none.
enum Capture {
    /// A usable adapter.
    Ready {
        /// The renderer.
        offscreen: Box<Offscreen>,
        /// Gate and settings of the golden comparisons (`FERRO_GOLDEN_*`, ADR-0070).
        golden: GoldenContext,
    },
    /// No usable adapter: every screenshot is skipped with this reason.
    Unavailable(String),
}

impl Capture {
    /// Opens the GPU chosen by the environment (ADR-0023) for `root`; without a usable adapter
    /// the screenshots are skipped with the reason instead of failing the scenarios, while a
    /// GPU that exists but cannot be opened is an `internal` failure (exit 3).
    fn open(root: &ContentRoot) -> Result<Self, Failure> {
        let settings =
            GoldenSettings::from_env().map_err(|error| Failure::usage(format!("{error}")))?;
        match Offscreen::new(&AdapterRequest::from_env(), root.clone()) {
            Ok(offscreen) => {
                let adapter = AdapterIdentity::of(offscreen.adapter());
                tracing::info!(adapter = %adapter.name, "screenshots rendered offscreen");
                let golden = GoldenContext::new(root.path(), settings, &adapter);
                Ok(Self::Ready {
                    offscreen: Box::new(offscreen),
                    golden,
                })
            }
            Err(error) if error.is_no_adapter() => {
                let reason = format!("no usable GPU adapter for the screenshot: {error}");
                tracing::warn!("{reason}");
                Ok(Self::Unavailable(reason))
            }
            Err(error) => Err(Failure::internal(format!(
                "cannot open the GPU for the screenshots: {error}"
            ))),
        }
    }

    /// The screenshots of the next scenario: captured and compared with existing references,
    /// or skipped.
    fn shots(&mut self) -> Shots<'_> {
        match self {
            Self::Ready { offscreen, golden } => Shots::Capture(ShotCapture {
                offscreen: offscreen.as_mut(),
                golden: Some(golden),
                mode: GoldenMode::IfReference,
            }),
            Self::Unavailable(reason) => Shots::Skip(reason.clone()),
        }
    }
}

/// `<out>/scenarios/<name>` (a name may have `/`-separated folders).
pub(crate) fn scenario_dir(out: &Path, name: &str) -> PathBuf {
    name.split('/')
        .fold(out.join("scenarios"), |dir, part| dir.join(part))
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
    use std::path::Path;

    use super::scenario_dir;

    #[test]
    fn every_scenario_has_its_folder_under_scenarios() {
        assert_eq!(
            scenario_dir(Path::new("out"), "sub/peek"),
            Path::new("out").join("scenarios").join("sub").join("peek")
        );
    }
}
