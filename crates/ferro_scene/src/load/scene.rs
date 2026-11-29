//! Scene files (ADR-0094): the document, its references, and the entities flattened in spawn
//! order with their full names.

use ferro_core::{AssetPath, Diagnostic, RonSlice};
use ferro_ecs::{MAX_NAME_LEN, Resource};

use super::written::Written;
use super::{Loader, Template};
use crate::environment::Environment;
use crate::format::SceneFile;
use crate::scene_data::{Dependency, EntityData, SceneData};

/// The field of the environment that names the baked light probes (ADR-0191).
const PROBES_FIELD: &str = "probes";

impl Loader<'_> {
    /// Loads the scene file `path`; the result is only meaningful if no error was reported.
    pub(super) fn scene(&mut self, path: &AssetPath) -> Option<SceneData> {
        let text = self.read(path)?;
        self.depend(path, Dependency::Scene);
        let file = path.path().to_owned();
        let document = RonSlice::document(&file, &text);
        let scene: SceneFile = match document.parse() {
            Ok(scene) => scene,
            Err(diagnostic) => {
                self.push(diagnostic);
                return None;
            }
        };
        let written = Written::new(document);
        if let Some(style) = &scene.style {
            self.reference(&written, "style", style, Dependency::Style);
        }
        let environment = written
            .field("environment")
            .and_then(|slice| self.environment(slice));
        let mut roots: Vec<Template> = Vec::new();
        for slice in written.items("entities") {
            let Some(entity) = self.entity(slice) else {
                continue;
            };
            if let Some(first) = roots.iter().find(|root| root.name == entity.name) {
                let diagnostic = Diagnostic::error(format!(
                    "entity name `{name}` is already used at {at}; entity names must be unique",
                    name = entity.name,
                    at = first.at
                ))
                .in_file(entity.at.file.clone())
                .at(entity.at.pos.line, entity.at.pos.column)
                .field(entity.name_field.clone())
                .expected("a name no other entity uses")
                .found(format!("`{}`", entity.name));
                self.push(diagnostic);
                continue;
            }
            roots.push(entity);
        }
        let mut entities = Vec::new();
        self.flatten(&roots, None, &mut entities);
        let materials = self
            .materials
            .iter()
            .filter_map(|(path, material)| Some((path.clone(), material.clone()?)))
            .collect();
        Some(SceneData {
            path: path.clone(),
            seed: scene.seed,
            style: scene.style,
            environment: environment.unwrap_or_default(),
            entities,
            materials,
            dependencies: self.dependencies.clone(),
        })
    }

    /// Reads the scene's `environment`, written in `slice`, and checks the files it names and
    /// the ranges of its values (at the field, ADR-0113). The files are found through the schema
    /// of the registered `Environment` resource (ADR-0093), so a field added later is checked
    /// too. `None` when it is written `None` or does not parse (reported, and the rest of the
    /// scene is still checked).
    fn environment(&mut self, slice: RonSlice<'_>) -> Option<Environment> {
        let environment = match slice.parse::<Option<Environment>>() {
            Ok(environment) => environment?,
            Err(diagnostic) => {
                self.push(diagnostic);
                return None;
            }
        };
        let written = Written::new(slice);
        let references = serde_json::to_value(&environment)
            .map_err(|err| {
                Diagnostic::error(format!("the environment cannot be written as JSON: {err}"))
            })
            .and_then(|value| {
                self.registry
                    .resource_asset_paths(Environment::NAME, &value)
                    .map_err(|err| err.to_diagnostic())
            });
        match references {
            Ok(references) => {
                for (field, file) in references {
                    if field == PROBES_FIELD {
                        // The output of `ferro bake` (ADR-0192): the bake writes it, so a scene
                        // may name it before it exists; `ferro validate` reports it missing.
                        // A dependency either way: hot reload sees it appear.
                        self.depend(&file, Dependency::Asset);
                        continue;
                    }
                    self.reference(&written, &field, &file, Dependency::Asset);
                }
            }
            Err(diagnostic) => self.push(written.at_value(diagnostic, "")),
        }
        for issue in environment.issues() {
            let diagnostic = Diagnostic::error(format!(
                "`Environment` field `{}` is out of range",
                issue.field
            ))
            .expected(issue.expected)
            .found(issue.found);
            self.push(written.at_value(diagnostic, issue.field));
        }
        Some(environment)
    }

    /// Appends `templates` (children of `parent`, an index into `out`) and their descendants
    /// depth-first, joining names and composing world transforms.
    fn flatten(
        &mut self,
        templates: &[Template],
        parent: Option<usize>,
        out: &mut Vec<EntityData>,
    ) {
        for template in templates {
            let (name, world) = match parent.and_then(|index| out.get(index)) {
                Some(parent) => (
                    format!("{}/{}", parent.name, template.name),
                    parent.world.mul_transform(&template.local),
                ),
                None => (template.name.clone(), template.local),
            };
            // The segments were checked where they are written: only the total length of a
            // deep name can be wrong here.
            let length = name.chars().count();
            if length > MAX_NAME_LEN {
                let diagnostic = Diagnostic::error(format!(
                    "the full entity name `{name}` has {length} characters, more than \
                     {MAX_NAME_LEN}"
                ))
                .in_file(template.at.file.clone())
                .at(template.at.pos.line, template.at.pos.column)
                .field(template.name_field.clone())
                .expected(format!(
                    "a full name (`parent/child`) of at most {MAX_NAME_LEN} characters"
                ))
                .found(format!("{length} characters"));
                self.push(diagnostic);
            }
            out.push(EntityData {
                name,
                parent,
                local: template.local,
                world,
                components: template.components.clone(),
            });
            let index = out.len() - 1;
            self.flatten(&template.children, Some(index), out);
        }
    }
}
