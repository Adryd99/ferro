//! References to other files (ADR-0094, ADR-0096): every asset path must exist under the
//! content folder with the same letter case; materials are read and checked once each.

use ferro_core::{AssetPath, Diagnostic, RonSlice};
use ferro_ecs::Component;
use serde_json::Value;

use super::Loader;
use super::entity::Scope;
use super::written::Written;
use crate::limits::component_issues;
use crate::material::Material;
use crate::mesh::MeshRenderer;
use crate::scene_data::Dependency;

impl Loader<'_> {
    /// Checks that `path`, written at `field` of `written`, exists; records it as a dependency.
    /// A missing file (or one with another letter case) is reported at the reference.
    pub(super) fn reference(
        &mut self,
        written: &Written<'_>,
        field: &str,
        path: &AssetPath,
        kind: Dependency,
    ) -> bool {
        match self.root.resolve(path) {
            Ok(_) => {
                self.depend(path, kind);
                true
            }
            Err(error) => {
                let about_file = error.to_diagnostic();
                let mut diagnostic = Diagnostic::error(about_file.message);
                diagnostic.expected = about_file.expected;
                diagnostic.found = about_file.found;
                self.push(written.at_value(diagnostic, field));
                false
            }
        }
    }

    /// Checks what a component value read from `slice` refers to (asset paths found through
    /// its schema, ADR-0093) and the engine's own rules for it (one mesh source and a valid
    /// material for `MeshRenderer`, the ranges of cameras and lights).
    pub(super) fn check_value(
        &mut self,
        component: &str,
        value: &Value,
        slice: &RonSlice<'_>,
        scope: Scope,
    ) {
        let written = Written::new(slice.clone());
        let references = self
            .registry
            .asset_paths(component, value)
            .unwrap_or_default();
        for (field, path) in references {
            if scope == Scope::Written && !written.has(&field) {
                continue;
            }
            let material = component == MeshRenderer::NAME && field == "material";
            let kind = if material {
                Dependency::Material
            } else {
                Dependency::Asset
            };
            if self.reference(&written, &field, &path, kind) && material {
                self.material(&path);
            }
        }
        if component == MeshRenderer::NAME {
            self.mesh_source(value, &written);
        }
        self.ranges(component, value, &written, scope);
    }

    /// Reports the fields of a camera or light outside their limits (ADR-0110), at the field;
    /// in an override only the fields it writes (the others are checked where they come from).
    fn ranges(&mut self, component: &str, value: &Value, written: &Written<'_>, scope: Scope) {
        for issue in component_issues(component, value).unwrap_or_default() {
            if scope == Scope::Written && !written.has(issue.field) {
                continue;
            }
            let diagnostic = Diagnostic::error(format!(
                "`{component}` field `{}` is out of range",
                issue.field
            ))
            .expected(issue.expected)
            .found(issue.found);
            self.push(written.at_value(diagnostic, issue.field));
        }
    }

    /// Reports a `MeshRenderer` without exactly one of `mesh` and `primitive`: at `primitive`
    /// if the value writes it, otherwise at `mesh`, otherwise at the value.
    fn mesh_source(&mut self, value: &Value, written: &Written<'_>) {
        let Ok(renderer) = serde_json::from_value::<MeshRenderer>(value.clone()) else {
            return;
        };
        let Some(problem) = renderer.source_problem() else {
            return;
        };
        let field = ["primitive", "mesh"]
            .into_iter()
            .find(|field| written.has(field))
            .unwrap_or("");
        let diagnostic = Diagnostic::error(problem)
            .expected("exactly one of `mesh` and `primitive`")
            .found(match (&renderer.mesh, &renderer.primitive) {
                (Some(mesh), Some(primitive)) => {
                    format!("mesh `{mesh}` and primitive {primitive:?}")
                }
                _ => "neither".to_owned(),
            });
        self.push(written.at_value(diagnostic, field));
    }

    /// Reads and checks the material file `path` once (its problems are reported in it).
    fn material(&mut self, path: &AssetPath) {
        let key = path.without_label();
        if self.materials.contains_key(&key) {
            return;
        }
        let material = self.load_material(&key);
        self.materials.insert(key, material);
    }

    /// Reads the material file `path`: field ranges and textures are checked.
    pub(super) fn load_material(&mut self, path: &AssetPath) -> Option<Material> {
        let text = self.read(path)?;
        let file = path.path().to_owned();
        let document = RonSlice::document(&file, &text);
        let material: Material = match document.parse() {
            Ok(material) => material,
            Err(diagnostic) => {
                self.push(diagnostic);
                return None;
            }
        };
        let written = Written::new(document);
        for issue in material.issues() {
            let diagnostic =
                Diagnostic::error(format!("material field `{}` is out of range", issue.field))
                    .expected(issue.expected)
                    .found(issue.found);
            self.push(written.at_value(diagnostic, issue.field));
        }
        for (field, texture) in material.textures() {
            self.reference(&written, field, texture, Dependency::Asset);
        }
        Some(material)
    }
}
