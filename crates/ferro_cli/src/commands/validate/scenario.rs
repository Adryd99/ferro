//! The checks of a scenario file (ADR-0072, ADR-0099, ADR-0162): the format and its rules, with
//! positions in the file, then what only the game's content can tell: the input fits the game's
//! bindings (the actions of a script, the recording to replay), the scene loads, every entity
//! the expectations name is in it, and a script has an entity to control and targets to look
//! at.

use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice, SourceMap, suggest};
use ferro_ecs::Registry;
use ferro_scene::SceneData;
use ferro_testkit::runner::{check_input, check_scene_input};
use ferro_testkit::scenario::{Expectation, Scenario};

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
        .chain(check_input(&scenario, root, file))
        .map(|diagnostic| placed(&document, diagnostic))
        .collect();
    match root.resolve(&scenario.scene) {
        Err(error) => diagnostics.push(reference(&document, "scene", &error)),
        Ok(_) => match ferro_scene::load_scene(root, registry, &scenario.scene) {
            Ok(scene) => {
                diagnostics.extend(entities(&document, &scenario, &scene));
                diagnostics.extend(shot_camera(&document, &scenario, &scene));
                diagnostics.extend(
                    check_scene_input(&scenario, &scene, file)
                        .into_iter()
                        .map(|diagnostic| placed(&document, diagnostic)),
                );
            }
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

/// `diagnostic` (from `Scenario::validate` or the runner's checks of the input, which know
/// fields but not positions) at the value of its field in the file; a diagnostic that has a
/// position, or that is about another file (the recording, the bindings), stays as it is.
fn placed(document: &RonSlice<'_>, mut diagnostic: Diagnostic) -> Diagnostic {
    let elsewhere = diagnostic
        .file
        .as_deref()
        .is_some_and(|file| file != document.file());
    if diagnostic.line.is_some() || elsewhere {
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

/// An error when `shot_camera` (ADR-0200) is not an entity of the scene with a `Camera`.
fn shot_camera(
    document: &RonSlice<'_>,
    scenario: &Scenario,
    scene: &SceneData,
) -> Option<Diagnostic> {
    let name = scenario.shot_camera.as_deref()?;
    let cameras: Vec<&str> = scene
        .entities
        .iter()
        .filter(|entity| entity.components.contains_key("Camera"))
        .map(|entity| entity.name.as_str())
        .collect();
    if cameras.contains(&name) {
        return None;
    }
    let hint = suggest(name, cameras.iter().copied())
        .map(|close| format!("; did you mean `{close}`?"))
        .unwrap_or_default();
    let listed = if cameras.is_empty() {
        "the scene has none".to_owned()
    } else {
        cameras.join(", ")
    };
    let diagnostic = Diagnostic::error(format!(
        "no camera `{name}` in the scene `{}`{hint}",
        scenario.scene
    ))
    .expected(format!("a camera entity of the scene: {listed}"))
    .found(format!("`{name}`"));
    Some(at_value(document, diagnostic, "shot_camera"))
}
