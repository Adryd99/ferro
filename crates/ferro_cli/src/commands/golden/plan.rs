//! What `ferro golden` will check (ADR-0201): the manifest `golden/golden.ron` read and checked
//! with the game's content (scenes load, cameras are entities with `Camera`, recordings exist,
//! scenarios pass the checks of `ferro validate` and have screenshots), every golden it
//! produces, and the references on disk that nothing produces. `ferro validate` runs the same
//! checks on the manifest.

use std::collections::{BTreeMap, BTreeSet};

use ferro_app::render::View;
use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice, suggest};
use ferro_ecs::Registry;
use ferro_scene::SceneData;
use ferro_testkit::golden::{
    GOLDEN_DIR, GoldenId, GoldenManifest, MANIFEST_FILE, discover_references, scenario_scene,
};
use ferro_testkit::runner::scenario_name;
use ferro_testkit::scenario::Scenario;

use crate::commands::validate::scenario::check_text;

/// Where a golden comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// `scenes[case]` of the manifest: a capture from `camera` showing `view` at `tick`.
    Scene {
        /// Index in `scenes`.
        case: usize,
        /// The camera entity.
        camera: String,
        /// What the image shows.
        view: View,
        /// The tick whose state is shown.
        tick: u64,
    },
    /// `scenarios[case]` of the manifest: its screenshot at `tick`.
    Scenario {
        /// Index in `scenarios`.
        case: usize,
        /// The tick of the screenshot.
        tick: u64,
    },
}

/// One golden of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// Its name.
    pub id: GoldenId,
    /// What renders it.
    pub source: Source,
}

/// A scenario of the manifest, read and checked.
#[derive(Debug, Clone)]
pub struct ScenarioCase {
    /// The scenario file.
    pub file: AssetPath,
    /// Its name (ADR-0160): its output folder under `<out>/scenarios/`.
    pub name: String,
    /// The scenario.
    pub scenario: Scenario,
    /// The camera of its screenshots, which names its goldens: `shot_camera`, or the scene's
    /// default camera when the plan was made (the run takes the screenshots from it).
    pub camera: String,
}

/// The manifest with every golden it produces, in manifest order.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// The manifest (empty when there is no `golden/golden.ron`).
    pub manifest: GoldenManifest,
    /// Whether `golden/golden.ron` exists.
    pub has_manifest: bool,
    /// The scenarios of the manifest that could be read (by index in `scenarios`).
    pub scenarios: BTreeMap<usize, ScenarioCase>,
    /// Every golden, scene cases first.
    pub goldens: Vec<Planned>,
}

/// Reads and checks the manifest of `root` with the game's `registry`, and the references
/// under `golden/`: the plan, or `None` when the manifest cannot be read, with every problem
/// (errors and warnings, placed in their files).
pub fn read(root: &ContentRoot, registry: &Registry) -> (Option<Plan>, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let path = manifest_path();
    let (manifest, has_manifest, text) = if root.exists(&path) {
        match root.read_to_string(&path) {
            Ok(text) => match GoldenManifest::parse(&text, MANIFEST_FILE) {
                Ok(manifest) => (manifest, true, text),
                Err(diagnostic) => return (None, vec![diagnostic]),
            },
            Err(error) => return (None, vec![error.to_diagnostic()]),
        }
    } else {
        (GoldenManifest::default(), false, String::new())
    };
    diagnostics.extend(manifest.check(&text, MANIFEST_FILE));
    let document = RonSlice::document(MANIFEST_FILE, &text);
    let mut plan = Plan {
        manifest,
        has_manifest,
        ..Plan::default()
    };
    let mut scenes = SceneCache::default();
    for (index, case) in plan.manifest.scenes.iter().enumerate() {
        let at = |field: &str| format!("scenes[{index}].{field}");
        let Some(scene) = scenes.load(root, registry, &case.scene) else {
            let error = scenes.problem(&case.scene);
            diagnostics.push(document.place(error, &at("scene")));
            continue;
        };
        let cameras = camera_names(scene);
        for (i, camera) in case.cameras.iter().enumerate() {
            if !cameras.contains(&camera.as_str()) {
                let hint = suggest(camera, cameras.iter().copied())
                    .map(|name| format!(" (did you mean `{name}`?)"))
                    .unwrap_or_default();
                let diagnostic = Diagnostic::error(format!(
                    "the scene `{}` has no camera `{camera}`{hint}",
                    case.scene
                ))
                .expected(format!("a camera entity: {}", list(&cameras)))
                .found(format!("\"{camera}\""));
                diagnostics.push(document.place(diagnostic, &at(&format!("cameras[{i}]"))));
            }
        }
        if let Some(input) = &case.input
            && let Some(problem) = recording_problem(root, input)
        {
            diagnostics.push(document.place(problem, &at("input")));
        }
    }
    for (index, golden) in plan.manifest.scene_goldens() {
        plan.goldens.push(Planned {
            id: golden.id,
            source: Source::Scene {
                case: index,
                camera: golden.camera,
                view: golden.view,
                tick: golden.tick,
            },
        });
    }
    for (index, file) in plan.manifest.scenarios.iter().enumerate() {
        let field = format!("scenarios[{index}]");
        match scenario_case(root, registry, &mut scenes, file) {
            Ok(case) => {
                let folder = scenario_scene(&case.name);
                let camera = &case.camera;
                for tick in case.scenario.shot_ticks() {
                    match GoldenId::for_shot(&folder, camera, None, tick) {
                        Ok(id) => plan.goldens.push(Planned {
                            id,
                            source: Source::Scenario { case: index, tick },
                        }),
                        Err(error) => diagnostics.push(document.place(
                            Diagnostic::error(format!(
                                "the screenshots of `{file}` cannot name a golden: {error}"
                            ))
                            .expected("a scenario path and a camera name of letters, digits, `_`, `-` and `/`")
                            .found(format!("folder `{folder}`, camera `{camera}`")),
                            &field,
                        )),
                    }
                }
                plan.scenarios.insert(index, case);
            }
            Err(unusable) => {
                diagnostics.push(document.place(unusable.problem, &field));
                diagnostics.extend(unusable.errors);
            }
        }
    }
    diagnostics.extend(produced_twice(&plan));
    diagnostics.extend(orphans(root, &plan));
    (Some(plan), diagnostics)
}

/// The manifest's content path.
fn manifest_path() -> AssetPath {
    AssetPath::parse(MANIFEST_FILE).expect("`golden/golden.ron` is a valid content path")
}

/// Scenes loaded once per file, with the problem of those that do not load.
#[derive(Default)]
struct SceneCache {
    loaded: BTreeMap<AssetPath, Result<SceneData, Diagnostic>>,
}

impl SceneCache {
    /// The scene `path`, loaded on first use; `None` when it does not load.
    fn load(
        &mut self,
        root: &ContentRoot,
        registry: &Registry,
        path: &AssetPath,
    ) -> Option<&SceneData> {
        self.loaded
            .entry(path.clone())
            .or_insert_with(|| load_scene(root, registry, path))
            .as_ref()
            .ok()
    }

    /// Why `path` did not load (after [`SceneCache::load`] returned `None`).
    fn problem(&self, path: &AssetPath) -> Diagnostic {
        match self.loaded.get(path) {
            Some(Err(problem)) => problem.clone(),
            _ => Diagnostic::error(format!("the scene `{path}` does not load")),
        }
    }
}

/// The scene `path`, or why it cannot be used: a missing file (with the "did you mean" of the
/// content folder) or a scene with problems.
fn load_scene(
    root: &ContentRoot,
    registry: &Registry,
    path: &AssetPath,
) -> Result<SceneData, Diagnostic> {
    if let Err(error) = root.resolve(path) {
        let mut diagnostic = error.to_diagnostic();
        diagnostic.file = None;
        return Err(diagnostic.expected("a scene file of the content folder"));
    }
    ferro_scene::load_scene(root, registry, path).map_err(|error| {
        let count = error.error_count();
        let first = error
            .diagnostics
            .iter()
            .find(|d| d.is_error())
            .map(ToString::to_string)
            .unwrap_or_default();
        Diagnostic::error(format!(
            "the scene `{path}` does not load ({count} error{}; `ferro validate {path}` lists \
             them)",
            if count == 1 { "" } else { "s" }
        ))
        .expected("a scene that loads")
        .found(first)
    })
}

/// The camera entities of `scene`, in entity order.
fn camera_names(scene: &SceneData) -> Vec<&str> {
    scene
        .entities
        .iter()
        .filter(|entity| entity.components.contains_key("Camera"))
        .map(|entity| entity.name.as_str())
        .collect()
}

/// The camera a scenario's screenshots are taken from when it names none (ADR-0110): the first
/// camera marked `primary`, else the first camera.
fn default_camera(scene: &SceneData) -> Option<&str> {
    let cameras = || {
        scene
            .entities
            .iter()
            .filter_map(|entity| Some((entity.name.as_str(), entity.components.get("Camera")?)))
    };
    cameras()
        .find(|(_, camera)| camera["primary"] == serde_json::Value::Bool(true))
        .or_else(|| cameras().next())
        .map(|(name, _)| name)
}

/// `a, b, c`, or `none` for an empty list.
fn list(names: &[&str]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// What is wrong with the recording `input`, if anything: missing, unreadable or not a
/// recording.
fn recording_problem(root: &ContentRoot, input: &AssetPath) -> Option<Diagnostic> {
    let text = match root.read_to_string(input) {
        Ok(text) => text,
        Err(error) => {
            let mut diagnostic = error.to_diagnostic();
            diagnostic.file = None;
            return Some(diagnostic.expected("an input recording of the content folder"));
        }
    };
    ferro_input::InputRecording::from_ron(&text, input.path())
        .err()
        .map(|problems| {
            let first = problems
                .first()
                .map(ToString::to_string)
                .unwrap_or_default();
            Diagnostic::error(format!(
                "the recording `{input}` cannot be read (`ferro validate {input}` lists the \
                 problems)"
            ))
            .expected("an input recording")
            .found(first)
        })
}

/// Why a scenario of the manifest cannot be a golden source: the problem placed at its entry in
/// the manifest, and the errors of the scenario file itself (placed in that file).
struct Unusable {
    /// The problem, without a position: the caller places it at `scenarios[i]`.
    problem: Diagnostic,
    /// The errors that `ferro validate` reports in the scenario file.
    errors: Vec<Diagnostic>,
}

impl From<Diagnostic> for Unusable {
    fn from(problem: Diagnostic) -> Self {
        Self {
            problem,
            errors: Vec::new(),
        }
    }
}

/// The scenario `file` read, checked as `ferro validate` and `ferro scenario` check it (the
/// format, its input, its scene, the entities it names, `shot_camera`) and with screenshots,
/// with the camera of its screenshots; or why it cannot be a golden source. A mistake in the
/// scenario is a validation error before anything renders (ADR-0201), not a failed golden.
fn scenario_case(
    root: &ContentRoot,
    registry: &Registry,
    scenes: &mut SceneCache,
    file: &AssetPath,
) -> Result<ScenarioCase, Unusable> {
    let text = root.read_to_string(file).map_err(|error| {
        let mut diagnostic = error.to_diagnostic();
        diagnostic.file = None;
        diagnostic.expected("a scenario file of the content folder")
    })?;
    let errors: Vec<Diagnostic> = check_text(root, registry, file.path(), &text)
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect();
    if let Some(first) = errors.first() {
        let count = errors.len();
        let problem = Diagnostic::error(format!(
            "the scenario `{file}` is invalid ({count} error{}; `ferro validate {file}` lists \
             them)",
            if count == 1 { "" } else { "s" }
        ))
        .expected("a scenario that `ferro validate` accepts")
        .found(first.to_string());
        return Err(Unusable { problem, errors });
    }
    let scenario = Scenario::parse(&text, file.path()).map_err(|problem| {
        Diagnostic::error(format!(
            "the scenario `{file}` does not parse (`ferro validate {file}` lists the problems)"
        ))
        .expected("a scenario file")
        .found(problem.to_string())
    })?;
    if scenario.shots.is_empty() {
        return Err(Diagnostic::error(format!(
            "the scenario `{file}` takes no screenshots: it has no golden to compare"
        ))
        .expected("a scenario with `shots`")
        .found("shots: []")
        .into());
    }
    let camera = match &scenario.shot_camera {
        Some(camera) => camera.clone(),
        None => {
            let Some(scene) = scenes.load(root, registry, &scenario.scene) else {
                return Err(Diagnostic::error(format!(
                    "the scene `{}` of the scenario `{file}` does not load",
                    scenario.scene
                ))
                .expected("a scenario whose scene loads")
                .found(scenes.problem(&scenario.scene).message)
                .into());
            };
            default_camera(scene)
                .ok_or_else(|| {
                    Diagnostic::error(format!(
                        "the scene `{}` of the scenario `{file}` has no camera for its \
                         screenshots",
                        scenario.scene
                    ))
                    .expected("an entity with `Camera`, or `shot_camera` in the scenario")
                    .found("no camera")
                })?
                .to_owned()
        }
    };
    Ok(ScenarioCase {
        file: file.clone(),
        name: scenario_name(file.path()),
        scenario,
        camera,
    })
}

/// An error for every golden that two entries produce (a scene case and a scenario, or two
/// scenarios); two scene cases are reported by the manifest's own checks.
fn produced_twice(plan: &Plan) -> Vec<Diagnostic> {
    let mut first: BTreeMap<&GoldenId, &Source> = BTreeMap::new();
    let mut found = Vec::new();
    for golden in &plan.goldens {
        match first.get(&golden.id) {
            Some(earlier) => {
                let both_scenes = matches!(
                    (earlier, &golden.source),
                    (Source::Scene { .. }, Source::Scene { .. })
                );
                if !both_scenes {
                    found.push(
                        Diagnostic::error(format!(
                            "the golden `{}` is produced twice: by {} and by {}",
                            golden.id,
                            describe(earlier),
                            describe(&golden.source)
                        ))
                        .in_file(MANIFEST_FILE),
                    );
                }
            }
            None => {
                first.insert(&golden.id, &golden.source);
            }
        }
    }
    found
}

/// `scenes[0]` or `scenarios[1]`.
fn describe(source: &Source) -> String {
    match source {
        Source::Scene { case, .. } => format!("scenes[{case}]"),
        Source::Scenario { case, .. } => format!("scenarios[{case}]"),
    }
}

/// The references under `golden/` that no entry produces (they would never be compared), and
/// the misplaced or misnamed ones (ADR-0070), as errors about their files.
fn orphans(root: &ContentRoot, plan: &Plan) -> Vec<Diagnostic> {
    let references = match discover_references(root.path()) {
        Ok(references) => references,
        Err(error) => {
            return vec![
                Diagnostic::error(error.to_string())
                    .in_file(GOLDEN_DIR)
                    .expected("golden references named `golden/<scene>/<camera>_<tick>.png`"),
            ];
        }
    };
    let produced: BTreeSet<&GoldenId> = plan.goldens.iter().map(|golden| &golden.id).collect();
    let names: Vec<String> = plan.goldens.iter().map(|g| g.id.to_string()).collect();
    references
        .iter()
        .filter(|id| !produced.contains(id))
        .map(|id| {
            let file = format!("{GOLDEN_DIR}/{}/{}.png", id.scene(), id.file_stem());
            let why = if plan.has_manifest {
                format!("no entry of `{MANIFEST_FILE}` produces it")
            } else {
                format!("there is no `{MANIFEST_FILE}` to produce it")
            };
            let hint = suggest(&id.to_string(), names.iter().map(String::as_str))
                .map(|name| format!(" (did you mean `{name}`?)"))
                .unwrap_or_default();
            Diagnostic::error(format!(
                "the golden reference `{id}` would never be compared: {why}{hint}"
            ))
            .in_file(file)
            .expected(format!(
                "a scene entry or a scenario in `{MANIFEST_FILE}` that renders it, or no file"
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;
    use ferro_scene::{EntityData, Environment, SceneData};
    use serde_json::json;

    use super::{camera_names, default_camera, list};

    fn scene(cameras: &[(&str, bool)]) -> SceneData {
        SceneData {
            path: AssetPath::parse("scenes/a.ron").expect("a path"),
            seed: None,
            style: None,
            environment: Environment::default(),
            entities: cameras
                .iter()
                .map(|(name, primary)| EntityData {
                    name: (*name).to_owned(),
                    parent: None,
                    local: ferro_core::Transform::IDENTITY,
                    world: ferro_core::Transform::IDENTITY,
                    components: [("Camera".to_owned(), json!({"primary": primary}))]
                        .into_iter()
                        .collect(),
                })
                .collect(),
            materials: Default::default(),
            dependencies: Default::default(),
        }
    }

    #[test]
    fn the_default_camera_is_the_first_primary_then_the_first() {
        let both = scene(&[("cam_a", false), ("cam_b", true), ("cam_c", true)]);
        assert_eq!(default_camera(&both), Some("cam_b"));
        assert_eq!(camera_names(&both), ["cam_a", "cam_b", "cam_c"]);
        let plain = scene(&[("cam_a", false), ("cam_b", false)]);
        assert_eq!(default_camera(&plain), Some("cam_a"));
        assert_eq!(default_camera(&scene(&[])), None);
        assert_eq!(list(&[]), "none");
    }
}
