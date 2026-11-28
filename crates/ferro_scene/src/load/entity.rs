//! Entities of scene and prefab files: name, transform, prefab, `components`, `overrides` and
//! children (ADR-0094).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::{Diagnostic, RonSlice, Transform, field_path, suggest};
use ferro_ecs::{EcsError, MAX_NAME_SEGMENT_LEN, Name};
use serde_json::Value;

use super::written::{Entry, Written};
use super::{Loader, Prefab, Spot, Template};
use crate::format::EntityFile;
use crate::register::RESERVED_COMPONENTS;
use crate::transform::TransformDesc;

/// Which map of an entity a component entry comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Map {
    /// `components`: new components.
    Components,
    /// `overrides`: changes to present components.
    Overrides,
}

impl Map {
    fn field(self) -> &'static str {
        match self {
            Self::Components => "components",
            Self::Overrides => "overrides",
        }
    }
}

/// Whether every reference of a value is checked or only the fields written in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    /// The whole value comes from where it is written.
    All,
    /// An override: fields not written in it come from the prefab, checked there.
    Written,
}

impl Loader<'_> {
    /// Resolves the entity written at `slice` (a scene entity or a child). `None` only when its
    /// own fields do not parse; otherwise every problem is reported and the entity is returned
    /// with what could be resolved, so that later checks (duplicate names) still run.
    pub(super) fn entity(&mut self, slice: RonSlice<'_>) -> Option<Template> {
        let file: EntityFile = match slice.parse() {
            Ok(file) => file,
            Err(diagnostic) => {
                self.push(diagnostic);
                return None;
            }
        };
        let written = Written::new(slice);
        self.check_segment(&written, &file.name);
        let local = self.transform(&written);
        let prefab = file
            .prefab
            .as_ref()
            .map(|path| self.prefab_ref(&written, "prefab", path));
        // `Some(None)`: the prefab could not be loaded, so its components are unknown.
        let base = prefab.as_ref().and_then(Option::as_ref);
        let mut components = base.map(|p| p.components.clone()).unwrap_or_default();
        self.components(&written, base, &mut components);
        if !matches!(prefab, Some(None)) {
            self.overrides(&written, &mut components);
        }
        let mut children = base.map(|p| p.children.clone()).unwrap_or_default();
        self.children(&written, &mut children, base);
        Some(Template {
            name: file.name,
            at: Spot {
                file: written.file().to_owned(),
                pos: written.value_pos("name"),
            },
            name_field: field_path::join_key(written.slice().path(), "name"),
            local,
            components,
            children,
        })
    }

    /// Reports a name that is not one valid segment.
    fn check_segment(&mut self, written: &Written<'_>, name: &str) {
        let problem = if name.contains('/') {
            Some(
                "a name in a file is one segment: write child entities under `children`, they \
                 are named `<parent>/<child>`"
                    .to_owned(),
            )
        } else {
            Name::validate(name).err().map(|error| match error {
                EcsError::InvalidName { reason, .. } => {
                    format!("invalid entity name `{name}`: {reason}")
                }
                other => other.to_string(),
            })
        };
        if let Some(message) = problem {
            let diagnostic = Diagnostic::error(message)
                .expected(format!(
                    "1 to {MAX_NAME_SEGMENT_LEN} ASCII letters, digits and `_`, not starting \
                     with a digit"
                ))
                .found(format!("`{name}`"));
            self.push(written.at_value(diagnostic, "name"));
        }
    }

    /// The entity's transform relative to its parent (the identity if not written or invalid).
    fn transform(&mut self, written: &Written<'_>) -> Transform {
        let Some(slice) = written.field("transform") else {
            return Transform::IDENTITY;
        };
        let desc: TransformDesc = match slice.parse() {
            Ok(desc) => desc,
            Err(diagnostic) => {
                self.push(diagnostic);
                return Transform::IDENTITY;
            }
        };
        match desc.to_transform() {
            Ok(transform) => transform,
            Err(error) => {
                let diagnostic = Diagnostic::error(error.to_string())
                    .expected(error.expected())
                    .found(error.found());
                self.push(Written::new(slice).at_value(diagnostic, error.field()));
                Transform::IDENTITY
            }
        }
    }

    /// Reads `components` into `out` (which starts with the prefab's); returns where each one
    /// is written.
    pub(super) fn components(
        &mut self,
        written: &Written<'_>,
        base: Option<&Prefab>,
        out: &mut BTreeMap<String, Value>,
    ) -> BTreeMap<String, Spot> {
        let mut seen = BTreeSet::new();
        let mut spots = BTreeMap::new();
        for entry in written.entries("components") {
            if !self.component_name(&entry, Map::Components, &mut seen) {
                continue;
            }
            if let Some(prefab) = base
                && prefab.components.contains_key(&entry.key)
            {
                let at = prefab
                    .written_at
                    .get(&entry.key)
                    .map(|spot| format!(" (at {spot})"))
                    .unwrap_or_default();
                let diagnostic = Diagnostic::error(format!(
                    "`{name}` is already a component of prefab `{prefab}`{at}; change its fields \
                     under `overrides`",
                    name = entry.key,
                    prefab = prefab.path,
                ))
                .expected("a component the prefab does not have, or an entry in `overrides`")
                .found(format!("`{}`", entry.key));
                self.push(entry.at_key(diagnostic));
                continue;
            }
            match self.registry.component_from_ron(&entry.key, &entry.value) {
                Ok(value) => {
                    self.check_value(&entry.key, &value, &entry.value, Scope::All);
                    spots.insert(
                        entry.key.clone(),
                        Spot {
                            file: written.file().to_owned(),
                            pos: entry.key_pos,
                        },
                    );
                    out.insert(entry.key, value);
                }
                Err(diagnostic) => self.push(diagnostic),
            }
        }
        spots
    }

    /// Applies `overrides` to `components`.
    fn overrides(&mut self, written: &Written<'_>, components: &mut BTreeMap<String, Value>) {
        let mut seen = BTreeSet::new();
        for entry in written.entries("overrides") {
            if !self.component_name(&entry, Map::Overrides, &mut seen) {
                continue;
            }
            let Some(current) = components.get(&entry.key) else {
                let present: Vec<String> =
                    components.keys().map(|name| format!("`{name}`")).collect();
                let present = if present.is_empty() {
                    "none".to_owned()
                } else {
                    present.join(", ")
                };
                let diagnostic = Diagnostic::error(format!(
                    "`overrides` changes `{name}`, but the entity has no `{name}`; add it under \
                     `components`",
                    name = entry.key
                ))
                .expected(format!("one of the entity's components ({present})"))
                .found(format!("`{}`", entry.key));
                self.push(entry.at_key(diagnostic));
                continue;
            };
            match self
                .registry
                .override_from_ron(&entry.key, current, &entry.value)
            {
                Ok(value) => {
                    self.check_value(&entry.key, &value, &entry.value, Scope::Written);
                    components.insert(entry.key, value);
                }
                Err(diagnostic) => self.push(diagnostic),
            }
        }
    }

    /// Whether the entry names a component that may be written in `map`; reports reserved,
    /// unknown and repeated names.
    fn component_name(&mut self, entry: &Entry<'_>, map: Map, seen: &mut BTreeSet<String>) -> bool {
        let name = entry.key.as_str();
        if RESERVED_COMPONENTS.contains(&name) {
            let instead = match name {
                "Name" => "the entity's `name`",
                "Transform" => "the entity's `transform: (pos: ..., yaw_deg: ...)`",
                _ => "the entity's `children`",
            };
            let diagnostic = Diagnostic::error(format!(
                "`{name}` is not written in `{map}`: it comes from {instead}",
                map = map.field()
            ))
            .expected("a component of the game or of the engine's content")
            .found(format!("`{name}`"));
            self.push(entry.at_key(diagnostic));
            return false;
        }
        if !self.registry.contains(name) {
            let names: Vec<&str> = self
                .registry
                .names()
                .into_iter()
                .filter(|known| !RESERVED_COMPONENTS.contains(known))
                .collect();
            let hint = suggest(name, names.iter().copied())
                .map(|close| format!("; did you mean `{close}`?"))
                .unwrap_or_default();
            let list: Vec<String> = names.iter().map(|known| format!("`{known}`")).collect();
            let diagnostic = Diagnostic::error(format!("unknown component `{name}`{hint}"))
                .expected(format!("one of {}", list.join(", ")))
                .found(format!("`{name}`"));
            self.push(entry.at_key(diagnostic));
            return false;
        }
        if !seen.insert(entry.key.clone()) {
            let diagnostic = Diagnostic::error(format!(
                "`{name}` is written twice in `{map}`",
                map = map.field()
            ))
            .expected("each component at most once")
            .found(format!("`{name}` twice"));
            self.push(entry.at_key(diagnostic));
            return false;
        }
        true
    }

    /// Resolves the `children` of `written` after those already in `children` (the prefab's).
    pub(super) fn children(
        &mut self,
        written: &Written<'_>,
        children: &mut Vec<Template>,
        base: Option<&Prefab>,
    ) {
        for slice in written.items("children") {
            let Some(child) = self.entity(slice) else {
                continue;
            };
            if let Some(first) = children.iter().find(|other| other.name == child.name) {
                let owner = match base {
                    Some(prefab)
                        if first.at.file == prefab.path.path()
                            && first.at.file != child.at.file =>
                    {
                        format!(" by a child of prefab `{}`", prefab.path)
                    }
                    _ => String::new(),
                };
                let diagnostic = Diagnostic::error(format!(
                    "child name `{name}` is already used{owner} at {at}; sibling names must be \
                     unique",
                    name = child.name,
                    at = first.at
                ))
                .in_file(child.at.file.clone())
                .at(child.at.pos.line, child.at.pos.column)
                .field(child.name_field.clone())
                .expected("a name no sibling uses")
                .found(format!("`{}`", child.name));
                self.push(diagnostic);
                continue;
            }
            children.push(child);
        }
    }
}
