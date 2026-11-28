//! The checks of a scenario file (ADR-0072, ADR-0099): the format and its rules, with positions
//! in the file, then what only the game's content can tell: the recording exists, the scene
//! loads and every entity the expectations name is in it.

use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice, SourceMap, suggest};
use ferro_ecs::Registry;
use ferro_scene::SceneData;
use ferro_testkit::scenario::{Expectation, Scenario, ScenarioInput};

/// Every problem of the scenario file `path` with text `text`.
pub fn check(
    root: &ContentRoot,
    registry: &Registry,
    path: &AssetPath,
    text: &str,
) -> Vec<Diagnostic> {
    check_text(root, registry, path.path(), text)
}

/// Every problem of the scenario named `file` in diagnostics (a content path, or a file
/// outside the content folder, as `ferro scenario` accepts) with text `text`; its scene and
/// recording are files of `root`.
pub fn check_text(
    root: &ContentRoot,
    registry: &Registry,
    file: &str,
    text: &str,
) -> Vec<Diagnostic> {
    let scenario = match Scenario::parse(text, file) {
        Ok(scenario) => scenario,
        Err(diagnostic) => return vec![diagnostic],
    };
    let document = RonSlice::document(file, text);
    let mut diagnostics: Vec<Diagnostic> = scenario
        .validate(file)
        .into_iter()
        .map(|diagnostic| placed(&document, diagnostic))
        .collect();
    if let ScenarioInput::Recording(recording) = &scenario.input
        && let Err(error) = root.resolve(recording)
    {
        diagnostics.push(reference(&document, "input.Recording", &error));
    }
    match root.resolve(&scenario.scene) {
        Err(error) => diagnostics.push(reference(&document, "scene", &error)),
        Ok(_) => match ferro_scene::load_scene(root, registry, &scenario.scene) {
            Ok(scene) => diagnostics.extend(entities(&document, &scenario, &scene)),
            Err(error) => {
                let first = error
                    .diagnostics
                    .iter()
                    .find(|d| d.is_error())
                    .map(ToString::to_string)
                    .unwrap_or_default();
                let count = error.error_count();
                let plural = if count == 1 { "" } else { "s" };
                let diagnostic = Diagnostic::error(format!(
                    "the scene `{}` of the scenario does not load ({count} error{plural}; \
                     `ferro validate {}` lists them)",
                    scenario.scene, scenario.scene
                ))
                .expected("a scene that loads")
                .found(first);
                diagnostics.push(at_value(&document, diagnostic, "scene"));
            }
        },
    }
    diagnostics
}

/// `diagnostic` (from `Scenario::validate`, which knows fields but not positions) at the
/// value of its field in the file.
fn placed(document: &RonSlice<'_>, mut diagnostic: Diagnostic) -> Diagnostic {
    if diagnostic.line.is_some() {
        return diagnostic;
    }
    match diagnostic.field.take() {
        Some(field) => at_value(document, diagnostic, &field),
        None => diagnostic.in_file(document.file()),
    }
}

/// `diagnostic` about the scenario `file` with text `text`, at the value written at `field`
/// (`expect[2].check`), or at the nearest written field.
pub fn at_field(file: &str, text: &str, diagnostic: Diagnostic, field: &str) -> Diagnostic {
    at_value(&RonSlice::document(file, text), diagnostic, field)
}

/// `diagnostic` at the value written at `field` (where the mistake is), or at the nearest
/// written field.
fn at_value(document: &RonSlice<'_>, diagnostic: Diagnostic, field: &str) -> Diagnostic {
    let value = SourceMap::new(document.document_text())
        .find(field)
        .and_then(|location| location.value);
    match value {
        Some(pos) => diagnostic
            .in_file(document.file())
            .at(pos.line, pos.column)
            .field(field),
        None => document.place(diagnostic, field),
    }
}

/// A missing file named at `field` of the scenario, with the "did you mean" of the content
/// folder.
fn reference(document: &RonSlice<'_>, field: &str, error: &ferro_core::ContentError) -> Diagnostic {
    let mut diagnostic = error.to_diagnostic();
    diagnostic.file = None;
    at_value(document, diagnostic, field)
}

/// An error for every entity named by an expectation that the scene does not have.
fn entities(document: &RonSlice<'_>, scenario: &Scenario, scene: &SceneData) -> Vec<Diagnostic> {
    let names: Vec<&str> = scene.entities.iter().map(|e| e.name.as_str()).collect();
    let mut diagnostics = Vec::new();
    for (index, expectation) in scenario.expect.iter().enumerate() {
        let named: Vec<(&str, &str)> = match expectation {
            Expectation::At { entity, .. } => vec![("entity", entity.as_str())],
            Expectation::Event { by, entity, .. } => entity
                .iter()
                .map(|name| ("entity", name.as_str()))
                .chain(by.iter().map(|name| ("by", name.as_str())))
                .collect(),
            Expectation::NoErrors => Vec::new(),
        };
        for (field, name) in named {
            if names.contains(&name) {
                continue;
            }
            let hint = suggest(name, names.iter().copied())
                .map(|close| format!("; did you mean `{close}`?"))
                .unwrap_or_default();
            let diagnostic = Diagnostic::error(format!(
                "no entity `{name}` in the scene `{}`{hint}",
                scenario.scene
            ))
            .expected(format!("an entity of the scene: {}", names.join(", ")))
            .found(format!("`{name}`"));
            diagnostics.push(at_value(
                document,
                diagnostic,
                &format!("expect[{index}].{field}"),
            ));
        }
    }
    diagnostics
}
