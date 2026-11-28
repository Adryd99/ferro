//! Scene files (ADR-0094): the document, its references, and the entities flattened in spawn
//! order with their full names.

use ferro_core::{AssetPath, Diagnostic, RonSlice};
use ferro_ecs::MAX_NAME_LEN;

use super::written::Written;
use super::{Loader, Template};
use crate::format::SceneFile;
use crate::scene_data::{Dependency, EntityData, SceneData};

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
        if let Some(environment) = &scene.environment {
            let files = [
                ("environment.sky_hdri", &environment.sky_hdri),
                ("environment.probes", &environment.probes),
            ];
            for (field, file) in files {
                if let Some(file) = file {
                    self.reference(&written, field, file, Dependency::Asset);
                }
            }
        }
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
            environment: scene.environment.unwrap_or_default(),
            entities,
            materials,
            dependencies: self.dependencies.clone(),
        })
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
