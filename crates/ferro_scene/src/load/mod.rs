//! The content loader (ADR-0094): reads scene, prefab and material files from a
//! [`ContentRoot`], resolves prefabs (once each, with cycle detection), applies `components` and
//! `overrides` through the registry, checks every reference, and collects every problem as a
//! [`Diagnostic`] instead of stopping at the first.

mod entity;
mod prefab;
mod refs;
mod scene;
mod written;

use std::collections::BTreeMap;
use std::fmt;

use ferro_core::{AssetPath, ContentRoot, Diagnostic, TextPos, Transform};
use ferro_ecs::Registry;
use serde_json::Value;

use crate::error::{LoadError, sorted};
use crate::material::Material;
use crate::scene_data::{Dependency, SceneData};

/// Loads a scene file and everything it references (ADR-0094): `Ok` only when nothing is
/// wrong, otherwise every problem found, sorted by file, line and column. Component values are
/// read with the types registered in `registry` (the game's and the engine's,
/// `ferro_scene::register`).
pub fn load_scene(
    root: &ContentRoot,
    registry: &Registry,
    scene: &AssetPath,
) -> Result<SceneData, LoadError> {
    let mut loader = Loader::new(root, registry);
    let data = loader.scene(scene);
    loader.finish(scene, data)
}

/// Checks a prefab file on its own (its components, references and children, recursively):
/// every problem found, sorted; empty when the prefab is valid.
pub fn check_prefab(
    root: &ContentRoot,
    registry: &Registry,
    prefab: &AssetPath,
) -> Vec<Diagnostic> {
    let mut loader = Loader::new(root, registry);
    loader.top_prefab(prefab);
    sorted(loader.diagnostics)
}

/// Loads and checks a material file (field ranges, textures).
pub fn load_material(root: &ContentRoot, material: &AssetPath) -> Result<Material, LoadError> {
    let registry = Registry::default();
    let mut loader = Loader::new(root, &registry);
    let data = loader.load_material(material);
    loader.finish(material, data)
}

/// Where something is written, for messages that cite a second position.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spot {
    file: String,
    pos: TextPos,
}

impl fmt::Display for Spot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.pos.line, self.pos.column)
    }
}

/// An entity resolved from a file, before names are joined and entities flattened: a scene
/// entity, or a child of an entity or a prefab.
#[derive(Debug, Clone)]
struct Template {
    /// The name segment as written.
    name: String,
    /// Where the name is written.
    at: Spot,
    /// Field path of the name.
    name_field: String,
    /// Transform relative to the parent.
    local: Transform,
    /// Components in the registry's JSON form.
    components: BTreeMap<String, Value>,
    /// Children: the prefab's, then the entity's own.
    children: Vec<Template>,
}

/// A prefab file, resolved: what every instance starts from.
#[derive(Debug, Clone)]
struct Prefab {
    /// The file.
    path: AssetPath,
    /// Components in the registry's JSON form.
    components: BTreeMap<String, Value>,
    /// Where each component is written in the prefab.
    written_at: BTreeMap<String, Spot>,
    /// Child entities.
    children: Vec<Template>,
}

/// One load: caches, the stack of prefabs being loaded, dependencies and diagnostics.
struct Loader<'r> {
    root: &'r ContentRoot,
    registry: &'r Registry,
    /// Resolved prefabs; `None` for files that could not be read or parsed.
    prefabs: BTreeMap<AssetPath, Option<Prefab>>,
    /// Checked materials; `None` for files that could not be read or parsed.
    materials: BTreeMap<AssetPath, Option<Material>>,
    /// Prefabs being loaded, outermost first (cycle detection).
    loading: Vec<AssetPath>,
    dependencies: BTreeMap<AssetPath, Dependency>,
    diagnostics: Vec<Diagnostic>,
}

impl<'r> Loader<'r> {
    fn new(root: &'r ContentRoot, registry: &'r Registry) -> Self {
        Self {
            root,
            registry,
            prefabs: BTreeMap::new(),
            materials: BTreeMap::new(),
            loading: Vec::new(),
            dependencies: BTreeMap::new(),
            diagnostics: Vec::new(),
        }
    }

    fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// The text of `file`; a problem is reported on the file itself (a reference to it was
    /// already checked where it is written).
    fn read(&mut self, file: &AssetPath) -> Option<String> {
        match self.root.read_to_string(file) {
            Ok(text) => Some(text),
            Err(error) => {
                self.push(error.to_diagnostic());
                None
            }
        }
    }

    /// Records that the scene uses `file` as `kind` (the costliest kind wins).
    fn depend(&mut self, file: &AssetPath, kind: Dependency) {
        let entry = self
            .dependencies
            .entry(file.without_label())
            .or_insert(kind);
        *entry = (*entry).max(kind);
    }

    /// The result of the load: `value` if no error was found, otherwise every diagnostic.
    fn finish<T>(self, file: &AssetPath, value: Option<T>) -> Result<T, LoadError> {
        let mut diagnostics = sorted(self.diagnostics);
        let failed = diagnostics.iter().any(Diagnostic::is_error);
        match value {
            Some(value) if !failed => Ok(value),
            _ => {
                if !failed {
                    diagnostics.push(
                        Diagnostic::error(format!("`{file}` could not be loaded"))
                            .in_file(file.path()),
                    );
                }
                Err(LoadError {
                    file: file.path().to_owned(),
                    diagnostics,
                })
            }
        }
    }
}
