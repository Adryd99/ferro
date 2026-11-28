//! Prefab files (ADR-0094): read once per load, cycles reported with their chain.

use ferro_core::{AssetPath, Diagnostic, RonSlice};

use super::written::Written;
use super::{Loader, Prefab};
use crate::format::PrefabFile;
use crate::scene_data::Dependency;

impl Loader<'_> {
    /// The prefab `path`, referenced at `field` of `written`: loaded on first use, then taken
    /// from the cache. `None` if it is missing, part of a cycle, or does not parse (each
    /// reported once: at the reference, or in the prefab file).
    pub(super) fn prefab_ref(
        &mut self,
        written: &Written<'_>,
        field: &str,
        path: &AssetPath,
    ) -> Option<Prefab> {
        if path.label().is_some() {
            let diagnostic = Diagnostic::error(format!(
                "prefab path `{path}` has a `#` label, but a prefab is a whole file"
            ))
            .expected("a path without `#label`")
            .found(format!("`{path}`"));
            self.push(written.at_value(diagnostic, field));
            return None;
        }
        if let Some(start) = self.loading.iter().position(|loading| loading == path) {
            let chain: Vec<String> = self.loading[start..]
                .iter()
                .chain([path])
                .map(ToString::to_string)
                .collect();
            let chain = chain.join(" -> ");
            let diagnostic = Diagnostic::error(format!("prefab cycle: {chain}"))
                .expected("a prefab that does not contain itself")
                .found(chain);
            self.push(written.at_value(diagnostic, field));
            return None;
        }
        if let Some(cached) = self.prefabs.get(path) {
            return cached.clone();
        }
        if !self.reference(written, field, path, Dependency::Prefab) {
            return None;
        }
        self.loading.push(path.clone());
        let prefab = self.load_prefab(path);
        self.loading.pop();
        self.prefabs.insert(path.clone(), prefab.clone());
        prefab
    }

    /// Checks the prefab `path` on its own (for `ferro validate`).
    pub(super) fn top_prefab(&mut self, path: &AssetPath) {
        self.loading.push(path.clone());
        let prefab = self.load_prefab(path);
        self.loading.pop();
        self.prefabs.insert(path.clone(), prefab);
    }

    /// Reads and resolves the prefab file `path`.
    fn load_prefab(&mut self, path: &AssetPath) -> Option<Prefab> {
        let text = self.read(path)?;
        self.depend(path, Dependency::Prefab);
        let file = path.path().to_owned();
        let document = RonSlice::document(&file, &text);
        if let Err(diagnostic) = document.parse::<PrefabFile>() {
            self.push(diagnostic);
            return None;
        }
        let written = Written::new(document);
        let mut components = Default::default();
        let written_at = self.components(&written, None, &mut components);
        let mut children = Vec::new();
        self.children(&written, &mut children, None);
        Some(Prefab {
            path: path.clone(),
            components,
            written_at,
            children,
        })
    }
}
