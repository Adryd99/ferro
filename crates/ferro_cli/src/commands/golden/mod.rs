//! `ferro golden [--update] [--filter TEXT] [--out DIR]`: renders every golden of the game's
//! manifest headless and compares it with its reference (design §9, ADR-0070, ADR-0201).
//!
//! The manifest (`golden/golden.ron`) and the references are checked first (`plan`, also run by
//! `ferro validate`); then the GPU of the environment renders the scene entries and runs the
//! scenarios whose screenshots are goldens (`render`). Every image goes through the test kit's
//! `GoldenContext`: the gate of the canonical environment, the outputs in
//! `target/golden-output/` and the statuses; `--update` blesses (canonical environment only).

pub mod plan;
mod render;
mod report;

use std::path::PathBuf;

use clap::Args;
use ferro_app::render::Offscreen;
use ferro_core::Diagnostic;
use ferro_render::AdapterRequest;
use ferro_testkit::golden::gate::GateDecision;
use ferro_testkit::golden::{AdapterIdentity, GoldenContext, GoldenSettings};

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};

use plan::Planned;
use report::{AdapterLine, GoldenOutput};

/// Arguments of `ferro golden`.
#[derive(Debug, Args)]
pub struct GoldenArgs {
    /// Write the renders as the new references (only in the canonical environment, ADR-0008):
    /// open the written images before committing them.
    #[arg(long)]
    pub update: bool,

    /// Only the goldens whose name (`scene/camera@tick`) contains TEXT.
    #[arg(long, value_name = "TEXT")]
    pub filter: Option<String>,

    /// Output directory of the scenario runs (`<DIR>/scenarios/<name>/`, as `ferro scenario`).
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,
}

/// Checks the manifest, renders and compares every golden, prints the report.
pub fn run(args: &GoldenArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let root = project.content()?.clone();
    let registry = project.game.registry();
    let (plan, diagnostics) = plan::read(&root, &registry);
    let errors = diagnostics.iter().filter(|d| d.is_error()).count();
    let Some(plan) = plan.filter(|_| errors == 0) else {
        return Err(Failure::validation(
            format!(
                "the goldens cannot run: {} in the manifest, its scenes and scenarios or the \
                 references; nothing was rendered",
                count(errors.max(1), "error")
            ),
            diagnostics,
        ));
    };
    for warning in &diagnostics {
        tracing::warn!("{warning}");
    }
    let selected = select(&plan.goldens, args.filter.as_deref())?;
    let mut settings =
        GoldenSettings::from_env().map_err(|error| Failure::usage(error.to_string()))?;
    settings.bless |= args.update;
    let (context, mut offscreen) = if selected.is_empty() {
        // Nothing to render: no GPU to open.
        let gate = GateDecision::Skip {
            mismatches: vec!["there are no goldens to render".to_owned()],
        };
        (GoldenContext::with_gate(root.path(), settings, gate), None)
    } else {
        open(&root, settings)?
    };
    let reports = match (context.should_render(), offscreen.as_mut()) {
        (true, Some(offscreen)) => {
            render::render_all(&project, &plan, &selected, &context, offscreen, &args.out)?
        }
        _ => render::skip_all(&selected, &context)?,
    };
    let output = GoldenOutput::new(
        &root,
        &plan,
        &context,
        offscreen
            .as_ref()
            .map(|offscreen| AdapterLine::of(offscreen.adapter())),
        reports,
        &diagnostics,
    );
    let failure = output.failure()?;
    if global.json {
        if let Some(failure) = failure {
            return Err(failure);
        }
        output::print_success("golden", &output)?;
    } else {
        output::print_text(&output.text())?;
        if let Some(failure) = failure {
            return Err(failure);
        }
    }
    Ok(Exit::Ok)
}

/// The goldens whose name contains `filter` (all without it); none is a `usage` error that
/// lists the names.
fn select<'a>(goldens: &'a [Planned], filter: Option<&str>) -> Result<Vec<&'a Planned>, Failure> {
    let Some(filter) = filter else {
        return Ok(goldens.iter().collect());
    };
    let selected: Vec<&Planned> = goldens
        .iter()
        .filter(|golden| golden.id.to_string().contains(filter))
        .collect();
    if selected.is_empty() {
        let names: Vec<String> = goldens.iter().map(|g| g.id.to_string()).collect();
        let listed = if names.is_empty() {
            "there are none".to_owned()
        } else {
            format!("the goldens are: {}", names.join(", "))
        };
        return Err(Failure::usage(format!(
            "no golden matches --filter `{filter}`; {listed}"
        )));
    }
    Ok(selected)
}

/// The golden context of `root` on the GPU of the environment, with the renderer; without a
/// usable adapter the gate skips (or fails, when blessing or required) with the reason. A GPU
/// that exists but cannot be opened is an `internal` failure (exit 3, ADR-0201), never a skip.
fn open(
    root: &ferro_core::ContentRoot,
    settings: GoldenSettings,
) -> Result<(GoldenContext, Option<Offscreen>), Failure> {
    match Offscreen::new(&AdapterRequest::from_env(), root.clone()) {
        Ok(offscreen) => {
            let adapter = AdapterIdentity::of(offscreen.adapter());
            tracing::info!(adapter = %adapter.name, backend = %adapter.backend, "golden renders");
            Ok((
                GoldenContext::new(root.path(), settings, &adapter),
                Some(offscreen),
            ))
        }
        Err(error) if error.is_no_adapter() => {
            let gate = GateDecision::Skip {
                mismatches: vec![format!("no usable GPU adapter: {error}")],
            };
            tracing::warn!("no usable GPU adapter: {error}");
            Ok((GoldenContext::with_gate(root.path(), settings, gate), None))
        }
        Err(error) => Err(Failure::internal(format!("cannot open the GPU: {error}"))),
    }
}

/// `1 golden`, `2 goldens`.
pub(crate) fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// The diagnostics of `golden/golden.ron` for `ferro validate` (ADR-0201): the manifest with
/// the game's content, plus the references nothing produces.
pub fn validate_manifest(
    root: &ferro_core::ContentRoot,
    registry: &ferro_ecs::Registry,
) -> Vec<Diagnostic> {
    plan::read(root, registry).1
}

#[cfg(test)]
mod tests {
    use ferro_app::render::View;
    use ferro_testkit::golden::GoldenId;

    use super::plan::{Planned, Source};
    use super::{count, select};

    fn planned(name: &str) -> Planned {
        Planned {
            id: GoldenId::new("style_reference", name, 0).expect("an id"),
            source: Source::Scene {
                case: 0,
                camera: name.to_owned(),
                view: View::LIT,
                tick: 0,
            },
        }
    }

    #[test]
    fn the_filter_keeps_matching_names_and_rejects_no_match() {
        let goldens = [planned("cam_overview"), planned("cam_corner")];
        assert_eq!(select(&goldens, None).map(|s| s.len()).ok(), Some(2));
        let corner = select(&goldens, Some("corner")).expect("a match");
        assert_eq!(corner.len(), 1);
        assert_eq!(corner[0].id.to_string(), "style_reference/cam_corner@0");
        let none = select(&goldens, Some("nothing")).expect_err("no match");
        assert_eq!(none.kind, "usage");
        assert!(
            none.message
                .contains("the goldens are: style_reference/cam_overview@0"),
            "{}",
            none.message
        );
        assert_eq!(count(1, "golden"), "1 golden");
        assert_eq!(count(3, "golden"), "3 goldens");
    }
}
