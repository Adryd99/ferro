//! The golden manifest, `content/golden/golden.ron` (ADR-0201): the scenes to capture and the
//! scenarios whose screenshots are goldens, the golden images a scene case produces, and the
//! checks that need no other content (format, names, views, sizes, tolerances, duplicates).
//!
//! ```ron
//! Golden(
//!     scenes: [
//!         (scene: "scenes/style_reference.ron", cameras: ["cam_overview"], views: ["lit", "ao"]),
//!     ],
//!     scenarios: ["scenarios/headshot_on_course.ron"],
//! )
//! ```
//!
//! What only the content can tell (the scene loads, the cameras are entities with `Camera`, the
//! recording and the scenarios exist, references nothing produces) is checked by the CLI with
//! the game's content.

use std::collections::{BTreeMap, BTreeSet};

use ferro_app::render::View;
use ferro_core::{AssetPath, Diagnostic, RonSlice, suggest};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::layout::{GoldenId, SCENARIO_PREFIX, scene_name};
use crate::compare::ImageTolerance;
use crate::scenario::{DEFAULT_SHOT_SIZE, max_shot_side};

/// The manifest's path in a game's content folder.
pub const MANIFEST_FILE: &str = "golden/golden.ron";

/// What `ferro golden` renders: `Golden(scenes: [...], scenarios: [...])`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename = "Golden", deny_unknown_fields)]
pub struct GoldenManifest {
    /// Captures of scenes: every camera, view and tick of each entry is a golden.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<SceneCase>,
    /// Scenarios whose screenshots are goldens (`golden/scenario-<name>/`, ADR-0200).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenarios: Vec<AssetPath>,
}

/// Captures of one scene: the app is built as `ferro render` builds it (seed, input recording),
/// run to the last tick and captured after every tick of `ticks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneCase {
    /// The scene file (`scenes/style_reference.ron`); its file name names the golden folder.
    pub scene: AssetPath,
    /// Camera entities to capture from (full names, at least one).
    pub cameras: Vec<String>,
    /// Ticks whose state is captured (the state after the tick; default `[0]`).
    #[serde(default = "default_ticks")]
    pub ticks: Vec<u64>,
    /// Views to capture: `lit` (the final image) or a debug view (default `["lit"]`).
    #[serde(default = "default_views")]
    pub views: Vec<String>,
    /// Width and height in pixels (default 960 x 540).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(u32, u32)>,
    /// Seed of the world RNG (default: the scene's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// An input recording replayed while simulating (`recordings/a.input.ron`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<AssetPath>,
    /// The comparison's limits; fields left out keep the default of ADR-0070.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<ImageTolerance>,
}

fn default_ticks() -> Vec<u64> {
    vec![0]
}

fn default_views() -> Vec<String> {
    vec![View::LIT.name().to_owned()]
}

/// One golden image of a scene case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseGolden {
    /// Its name: `<scene>/<camera>[-<view>]@<tick>`.
    pub id: GoldenId,
    /// The camera entity.
    pub camera: String,
    /// What the image shows.
    pub view: View,
    /// The tick whose state is shown.
    pub tick: u64,
}

impl SceneCase {
    /// The golden folder: the scene's file name without the extension.
    pub fn folder(&self) -> String {
        scene_name(&self.scene)
    }

    /// Width and height of the images.
    pub fn size(&self) -> (u32, u32) {
        self.size.unwrap_or(DEFAULT_SHOT_SIZE)
    }

    /// The comparison's limits.
    pub fn tolerance(&self) -> ImageTolerance {
        self.tolerance.unwrap_or_default()
    }

    /// The views that exist, in order and without repeats (`final` is `lit`); the others are
    /// errors of [`GoldenManifest::check`].
    pub fn known_views(&self) -> Vec<View> {
        let mut views = Vec::new();
        for name in &self.views {
            if let Ok(view) = name.parse::<View>()
                && !views.contains(&view)
            {
                views.push(view);
            }
        }
        views
    }

    /// The goldens of this case, one per camera, view and tick (in that nesting order); a
    /// camera listed twice counts once (a warning of [`GoldenManifest::check`]) and names that
    /// cannot name a file are left out (errors of [`GoldenManifest::check`]).
    pub fn goldens(&self) -> Vec<CaseGolden> {
        let folder = self.folder();
        let ticks: BTreeSet<u64> = self.ticks.iter().copied().collect();
        let mut cameras = BTreeSet::new();
        let mut goldens = Vec::new();
        for camera in self.cameras.iter().filter(|c| cameras.insert(c.as_str())) {
            for view in self.known_views() {
                let suffix = (view != View::LIT).then(|| view.name());
                for &tick in &ticks {
                    if let Ok(id) = GoldenId::for_shot(&folder, camera, suffix, tick) {
                        goldens.push(CaseGolden {
                            id,
                            camera: camera.clone(),
                            view,
                            tick,
                        });
                    }
                }
            }
        }
        goldens
    }

    /// The last tick to run to (the largest of `ticks`), `None` without ticks.
    pub fn last_tick(&self) -> Option<u64> {
        self.ticks.iter().copied().max()
    }
}

impl GoldenManifest {
    /// Parses the manifest text of `file`: syntax, unknown fields and wrong types are reported
    /// with line, column and field.
    pub fn parse(text: &str, file: &str) -> Result<Self, Diagnostic> {
        ferro_core::from_ron(text, file)
    }

    /// Every golden of the scene cases, with the index of its case.
    pub fn scene_goldens(&self) -> Vec<(usize, CaseGolden)> {
        self.scenes
            .iter()
            .enumerate()
            .flat_map(|(index, case)| case.goldens().into_iter().map(move |g| (index, g)))
            .collect()
    }

    /// The problems that need no other content, at their place in `text` (the manifest `file`):
    /// empty lists, camera names and scene names that cannot name a golden file, the reserved
    /// `scenario-` prefix, unknown views (with a "did you mean"), sizes, tolerances, repeated
    /// entries and goldens produced twice.
    pub fn check(&self, text: &str, file: &str) -> Vec<Diagnostic> {
        let document = RonSlice::document(file, text);
        let mut problems = Problems {
            document: &document,
            found: Vec::new(),
        };
        for (index, case) in self.scenes.iter().enumerate() {
            problems.scene_case(index, case);
        }
        problems.produced_twice(self);
        let mut seen = BTreeMap::new();
        for (index, scenario) in self.scenarios.iter().enumerate() {
            if let Some(first) = seen.insert(scenario.path(), index) {
                problems.error(
                    &format!("scenarios[{index}]"),
                    format!("the scenario `{scenario}` is listed twice"),
                    format!("each scenario once (it is already scenarios[{first}])"),
                    format!("\"{scenario}\""),
                );
            }
        }
        problems.found
    }
}

/// Collects the diagnostics of [`GoldenManifest::check`], placed in the file.
struct Problems<'a> {
    document: &'a RonSlice<'a>,
    found: Vec<Diagnostic>,
}

impl Problems<'_> {
    fn error(&mut self, field: &str, message: String, expected: String, found: String) {
        let diagnostic = Diagnostic::error(message).expected(expected).found(found);
        self.found.push(self.document.place(diagnostic, field));
    }

    fn warning(&mut self, field: &str, message: String) {
        self.found
            .push(self.document.place(Diagnostic::warning(message), field));
    }

    fn scene_case(&mut self, index: usize, case: &SceneCase) {
        let at = |field: &str| format!("scenes[{index}].{field}");
        let folder = case.folder();
        if folder.starts_with(SCENARIO_PREFIX) {
            self.error(
                &at("scene"),
                format!(
                    "the golden folder `{folder}` starts with `{SCENARIO_PREFIX}`, reserved for \
                     the screenshots of scenarios (ADR-0200)"
                ),
                format!("a scene file whose name does not start with `{SCENARIO_PREFIX}`"),
                format!("\"{}\"", case.scene),
            );
        } else if GoldenId::new(&folder, "camera", 0).is_err() {
            self.error(
                &at("scene"),
                format!("the scene file name `{folder}` cannot name a golden folder"),
                "a file name of letters, digits, `_` and `-`".to_owned(),
                format!("\"{}\"", case.scene),
            );
        }
        if case.cameras.is_empty() {
            self.error(
                &at("cameras"),
                "a scene case needs at least one camera".to_owned(),
                "camera entity names, such as [\"cam_overview\"]".to_owned(),
                "[]".to_owned(),
            );
        }
        let mut cameras = BTreeSet::new();
        for (i, camera) in case.cameras.iter().enumerate() {
            let field = at(&format!("cameras[{i}]"));
            if GoldenId::for_shot("scene", camera, None, 0).is_err() {
                self.error(
                    &field,
                    format!("the camera name `{camera}` cannot name a golden file"),
                    "an entity name of letters, digits, `_`, `-` and `/`".to_owned(),
                    format!("\"{camera}\""),
                );
            } else if !cameras.insert(camera.as_str()) {
                self.warning(&field, format!("the camera `{camera}` is listed twice"));
            }
        }
        if case.ticks.is_empty() {
            self.error(
                &at("ticks"),
                "a scene case needs at least one tick".to_owned(),
                "ticks such as [0]".to_owned(),
                "[]".to_owned(),
            );
        }
        let mut ticks = BTreeSet::new();
        for (i, tick) in case.ticks.iter().enumerate() {
            if !ticks.insert(*tick) {
                self.warning(
                    &at(&format!("ticks[{i}]")),
                    format!("the tick {tick} is listed twice"),
                );
            }
        }
        if case.views.is_empty() {
            self.error(
                &at("views"),
                "a scene case needs at least one view".to_owned(),
                "views such as [\"lit\"]".to_owned(),
                "[]".to_owned(),
            );
        }
        let names: Vec<&str> = View::all().into_iter().map(View::name).collect();
        for (i, view) in case.views.iter().enumerate() {
            if view.parse::<View>().is_err() {
                let hint = suggest(view, names.iter().copied())
                    .map(|name| format!(" (did you mean `{name}`?)"))
                    .unwrap_or_default();
                self.error(
                    &at(&format!("views[{i}]")),
                    format!("unknown view `{view}`{hint}"),
                    format!("one of: {}", names.join(", ")),
                    format!("\"{view}\""),
                );
            }
        }
        if let Some((width, height)) = case.size {
            let max = max_shot_side();
            if !(1..=max).contains(&width) || !(1..=max).contains(&height) {
                self.error(
                    &at("size"),
                    "image size out of range".to_owned(),
                    format!("a width and a height from 1 to {max} pixels"),
                    format!("({width}, {height})"),
                );
            }
        }
        if let Some(tolerance) = &case.tolerance
            && let Err(error) = tolerance.validate()
        {
            self.error(
                &at("tolerance"),
                error.to_string(),
                "max_delta_e >= 0 and max_differing_ratio from 0 to 1".to_owned(),
                format!(
                    "(max_delta_e: {}, max_differing_ratio: {})",
                    tolerance.max_delta_e, tolerance.max_differing_ratio
                ),
            );
        }
    }

    /// An error for every golden that two scene cases, or two cameras or views of one case,
    /// produce: one would overwrite the other's reference and outputs. `player/eye` and
    /// `player-eye` name the same file, as do the camera `cam-ao` and the view `ao` of `cam`.
    fn produced_twice(&mut self, manifest: &GoldenManifest) {
        let mut first: BTreeMap<GoldenId, (usize, CaseGolden)> = BTreeMap::new();
        let mut reported = BTreeSet::new();
        for (index, golden) in manifest.scene_goldens() {
            let Some((earlier, before)) = first.get(&golden.id) else {
                first.insert(golden.id.clone(), (index, golden));
                continue;
            };
            if !reported.insert(golden.id.clone()) {
                continue;
            }
            if *earlier != index {
                self.error(
                    &format!("scenes[{index}]"),
                    format!(
                        "the golden `{}` is produced by scenes[{earlier}] and scenes[{index}]",
                        golden.id
                    ),
                    "each golden from one scene case".to_owned(),
                    format!("scenes[{earlier}] and scenes[{index}]"),
                );
            } else {
                // `goldens()` lists each camera once: the pair differs.
                let camera = manifest.scenes[index]
                    .cameras
                    .iter()
                    .position(|camera| *camera == golden.camera)
                    .map_or_else(
                        || format!("scenes[{index}].cameras"),
                        |i| format!("scenes[{index}].cameras[{i}]"),
                    );
                self.error(
                    &camera,
                    format!(
                        "the golden `{}` is produced twice by scenes[{index}]: by the camera `{}` \
                         with the view `{}` and by the camera `{}` with the view `{}`",
                        golden.id,
                        before.camera,
                        before.view.name(),
                        golden.camera,
                        golden.view.name()
                    ),
                    "camera and view pairs that name different golden files (`/` in a camera \
                     name becomes `-`, a view other than `lit` adds `-<view>`)"
                        .to_owned(),
                    format!("\"{}\" and \"{}\"", before.camera, golden.camera),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_app::render::View;
    use ferro_core::Severity;

    use super::{GoldenManifest, MANIFEST_FILE};

    fn manifest(text: &str) -> GoldenManifest {
        GoldenManifest::parse(text, MANIFEST_FILE).expect("a valid manifest")
    }

    /// `(line, field, message)` of every problem of `text`.
    fn problems(text: &str) -> Vec<(Severity, u32, String, String)> {
        manifest(text)
            .check(text, MANIFEST_FILE)
            .into_iter()
            .map(|d| {
                (
                    d.severity,
                    d.line.unwrap_or_default(),
                    d.field.unwrap_or_default(),
                    d.message,
                )
            })
            .collect()
    }

    #[test]
    fn cases_expand_into_goldens_with_their_defaults() {
        let parsed = manifest(
            "Golden(\n  scenes: [\n    (scene: \"scenes/style_reference.ron\", cameras: \
             [\"cam_overview\", \"player/eye\"], views: [\"lit\", \"ao\", \"final\"], ticks: \
             [12, 0]),\n    (scene: \"scenes/range_a.ron\", cameras: [\"cam\"], size: (320, \
             180), seed: 3, input: \"recordings/a.input.ron\", tolerance: (max_delta_e: \
             3.0)),\n  ],\n  scenarios: [\"scenarios/headshot.ron\"],\n)",
        );
        assert_eq!(parsed.scenarios.len(), 1);
        let first = &parsed.scenes[0];
        assert_eq!(first.folder(), "style_reference");
        assert_eq!(first.size(), (960, 540));
        assert_eq!(
            first.known_views(),
            [View::LIT, "ao".parse().expect("a view")]
        );
        assert_eq!(first.last_tick(), Some(12));
        let names: Vec<String> = first.goldens().iter().map(|g| g.id.to_string()).collect();
        assert_eq!(
            names,
            [
                "style_reference/cam_overview@0",
                "style_reference/cam_overview@12",
                "style_reference/cam_overview-ao@0",
                "style_reference/cam_overview-ao@12",
                "style_reference/player-eye@0",
                "style_reference/player-eye@12",
                "style_reference/player-eye-ao@0",
                "style_reference/player-eye-ao@12",
            ]
        );
        let second = &parsed.scenes[1];
        assert_eq!(second.ticks, [0], "the default tick");
        assert_eq!(second.views, ["lit"], "the default view");
        assert_eq!(second.size(), (320, 180));
        assert_eq!(second.tolerance().max_delta_e, 3.0);
        assert_eq!(
            second.tolerance().max_differing_ratio,
            0.0001,
            "the other limit keeps its default"
        );
        assert_eq!(parsed.scene_goldens().len(), 9);
        assert!(parsed.check("", MANIFEST_FILE).is_empty());
        assert_eq!(manifest("Golden()"), GoldenManifest::default());
    }

    #[test]
    fn format_errors_have_a_line_and_a_field() {
        let error = GoldenManifest::parse(
            "Golden(\n  scenes: [(scene: \"scenes/a.ron\", camera: [\"x\"])],\n)",
            MANIFEST_FILE,
        )
        .expect_err("a typo");
        assert_eq!(error.file.as_deref(), Some(MANIFEST_FILE));
        assert_eq!(error.line, Some(2));
        assert!(error.message.contains("camera"), "{}", error.message);
        let missing = GoldenManifest::parse("Golden(scenes: [(scene: \"scenes/a.ron\")])", "g")
            .expect_err("cameras are required");
        assert!(missing.message.contains("cameras"), "{}", missing.message);
        assert!(
            GoldenManifest::parse("Goldens()", "g").is_err(),
            "the struct name"
        );
    }

    #[test]
    fn content_free_checks_point_at_the_values() {
        let text = "Golden(\n\
                    \x20 scenes: [\n\
                    \x20   (scene: \"scenes/scenario-x.ron\", cameras: [], ticks: [], views: []),\n\
                    \x20   (scene: \"scenes/a b.ron\", cameras: [\"cam one\", \"c\", \"c\"],\n\
                    \x20    views: [\"albedoo\", \"lit\"], size: (0, 10), ticks: [1, 1],\n\
                    \x20    tolerance: (max_differing_ratio: 2.0)),\n\
                    \x20   (scene: \"scenes/b.ron\", cameras: [\"cam\"]),\n\
                    \x20   (scene: \"other/b.ron\", cameras: [\"cam\"]),\n\
                    \x20 ],\n\
                    \x20 scenarios: [\"scenarios/s.ron\", \"scenarios/s.ron\"],\n\
                    )";
        let found = problems(text);
        let summary: Vec<(Severity, u32, &str)> = found
            .iter()
            .map(|(severity, line, field, _)| (*severity, *line, field.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (Severity::Error, 3, "scenes[0].scene"),
                (Severity::Error, 3, "scenes[0].cameras"),
                (Severity::Error, 3, "scenes[0].ticks"),
                (Severity::Error, 3, "scenes[0].views"),
                (Severity::Error, 4, "scenes[1].scene"),
                (Severity::Error, 4, "scenes[1].cameras[0]"),
                (Severity::Warning, 4, "scenes[1].cameras[2]"),
                (Severity::Warning, 5, "scenes[1].ticks[1]"),
                (Severity::Error, 5, "scenes[1].views[0]"),
                (Severity::Error, 5, "scenes[1].size"),
                (Severity::Error, 6, "scenes[1].tolerance"),
                (Severity::Error, 8, "scenes[3]"),
                (Severity::Error, 10, "scenarios[1]"),
            ]
        );
        let message = |field: &str| {
            found
                .iter()
                .find(|(_, _, f, _)| f == field)
                .map(|(_, _, _, m)| m.clone())
                .unwrap_or_default()
        };
        assert!(message("scenes[0].scene").contains("reserved for the screenshots"));
        assert_eq!(
            message("scenes[1].views[0]"),
            "unknown view `albedoo` (did you mean `albedo`?)"
        );
        assert_eq!(
            message("scenes[3]"),
            "the golden `b/cam@0` is produced by scenes[2] and scenes[3]"
        );
    }

    #[test]
    fn one_case_cannot_name_a_golden_file_twice() {
        let text = "Golden(\n\
                    \x20 scenes: [\n\
                    \x20   (scene: \"scenes/a.ron\", cameras: [\"player/eye\", \"player-eye\"]),\n\
                    \x20   (scene: \"scenes/b.ron\", cameras: [\"cam\", \"cam-ao\"], views: [\"ao\", \"lit\"]),\n\
                    \x20   (scene: \"scenes/c.ron\", cameras: [\"cam\", \"cam\"]),\n\
                    \x20 ],\n\
                    )";
        let found = problems(text);
        let summary: Vec<(Severity, u32, &str)> = found
            .iter()
            .map(|(severity, line, field, _)| (*severity, *line, field.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (Severity::Warning, 5, "scenes[2].cameras[1]"),
                (Severity::Error, 3, "scenes[0].cameras[1]"),
                (Severity::Error, 4, "scenes[1].cameras[1]"),
            ],
            "{found:?}"
        );
        assert_eq!(
            found[1].3,
            "the golden `a/player-eye@0` is produced twice by scenes[0]: by the camera \
             `player/eye` with the view `lit` and by the camera `player-eye` with the view `lit`"
        );
        assert_eq!(
            found[2].3,
            "the golden `b/cam-ao@0` is produced twice by scenes[1]: by the camera `cam` with \
             the view `ao` and by the camera `cam-ao` with the view `lit`"
        );
        // A camera listed twice is one camera: its golden is planned once.
        let names: Vec<String> = manifest(text).scenes[2]
            .goldens()
            .iter()
            .map(|g| g.id.to_string())
            .collect();
        assert_eq!(names, ["c/cam@0"]);
    }
}
