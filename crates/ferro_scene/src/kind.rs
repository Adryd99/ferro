//! The content formats of this crate, their JSON Schemas (`ferro schema`) and their checks
//! (`ferro validate`).

use ferro_core::{AssetPath, ContentRoot, Diagnostic, SourceMap};
use ferro_ecs::Registry;
use schemars::{JsonSchema, Schema};
use serde::{Deserialize, Serialize};

use crate::format::{PrefabFile, SceneFile};
use crate::load::{check_prefab, load_material, load_scene};
use crate::material::Material;

/// A content format read by `ferro_scene`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    /// `Scene(...)`, in `scenes/`.
    Scene,
    /// `Prefab(...)`, in `prefabs/`.
    Prefab,
    /// `Material(...)`, in `materials/`.
    Material,
}

impl ContentKind {
    /// Every kind.
    pub const ALL: [Self; 3] = [Self::Scene, Self::Prefab, Self::Material];

    /// Lowercase name (`scene`), as in `ferro schema scene`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Scene => "scene",
            Self::Prefab => "prefab",
            Self::Material => "material",
        }
    }

    /// The kind called `name` (`scene`, `prefab`, `material`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The struct name written at the top of a file (`Scene`).
    pub fn struct_name(self) -> &'static str {
        match self {
            Self::Scene => "Scene",
            Self::Prefab => "Prefab",
            Self::Material => "Material",
        }
    }

    /// The conventional folder of files of this kind (`scenes`).
    pub fn folder(self) -> &'static str {
        match self {
            Self::Scene => "scenes",
            Self::Prefab => "prefabs",
            Self::Material => "materials",
        }
    }

    /// The kind of the RON file `path` whose text is `text`: the struct name written at the
    /// top when it is `Scene`, `Prefab` or `Material`; otherwise (another struct name, a value
    /// without one, or no value at all) the first folder of the path, so that a mistyped
    /// `Scen(...)` or an empty file in `scenes/` is still checked as a scene and reported.
    /// `None` for files outside `scenes/`, `prefabs/` and `materials/` that do not name a kind
    /// (other formats).
    pub fn detect(path: &AssetPath, text: &str) -> Option<Self> {
        let map = SourceMap::new(text);
        let named = map
            .root()
            .and_then(|root| root.name.as_deref())
            .and_then(|name| {
                Self::ALL
                    .into_iter()
                    .find(|kind| kind.struct_name() == name)
            });
        named.or_else(|| {
            let folder = path.path().split('/').next()?;
            Self::ALL.into_iter().find(|kind| kind.folder() == folder)
        })
    }

    /// The JSON Schema of the format.
    pub fn schema(self) -> Schema {
        match self {
            Self::Scene => schemars::schema_for!(SceneFile),
            Self::Prefab => schemars::schema_for!(PrefabFile),
            Self::Material => schemars::schema_for!(Material),
        }
    }

    /// Checks the file `path` as this kind, with everything it references: every problem,
    /// sorted by file, line and column; empty when the file is valid.
    pub fn check(
        self,
        root: &ContentRoot,
        registry: &Registry,
        path: &AssetPath,
    ) -> Vec<Diagnostic> {
        match self {
            Self::Scene => load_scene(root, registry, path)
                .err()
                .map(|error| error.diagnostics)
                .unwrap_or_default(),
            Self::Prefab => check_prefab(root, registry, path),
            Self::Material => load_material(root, path)
                .err()
                .map(|error| error.diagnostics)
                .unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::ContentKind;

    fn path(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid path")
    }

    #[test]
    fn kinds_come_from_the_struct_name_or_the_folder() {
        let detect = |file: &str, text: &str| ContentKind::detect(&path(file), text);
        assert_eq!(
            detect("misc/a.ron", "// comment\nScene(entities: [])"),
            Some(ContentKind::Scene)
        );
        assert_eq!(
            detect("scenes/a.ron", "Prefab()"),
            Some(ContentKind::Prefab)
        );
        assert_eq!(
            detect("prefabs/a.ron", "(components: {})"),
            Some(ContentKind::Prefab)
        );
        assert_eq!(detect("materials/a.ron", "()"), Some(ContentKind::Material));
        assert_eq!(detect("input/bindings.ron", "Bindings()"), None);
        assert_eq!(detect("style/default.ron", "()"), None);
        assert_eq!(detect("misc/empty.ron", "// nothing"), None);
        // In the three folders a file is of the folder's kind unless it names another one, so
        // a mistyped name or a missing value is reported by the check instead of skipped.
        assert_eq!(
            detect("scenes/typo.ron", "Scen(entities: [])"),
            Some(ContentKind::Scene)
        );
        assert_eq!(
            detect("scenes/empty.ron", "// nothing"),
            Some(ContentKind::Scene)
        );
        assert_eq!(
            detect("prefabs/p.ron", "Prefb()"),
            Some(ContentKind::Prefab)
        );
        assert_eq!(
            detect("materials/m.ron", "Materal(model: Unlit)"),
            Some(ContentKind::Material)
        );
        assert_eq!(
            detect("materials/empty.ron", ""),
            Some(ContentKind::Material)
        );
        assert_eq!(ContentKind::from_name("prefab"), Some(ContentKind::Prefab));
        assert_eq!(ContentKind::from_name("Prefab"), None);
    }

    #[test]
    fn schemas_describe_the_formats() {
        let scene = ContentKind::Scene.schema();
        let scene = scene.as_value();
        assert_eq!(scene["title"], "Scene");
        for field in ["seed", "style", "environment", "entities"] {
            assert!(scene["properties"][field].is_object(), "{field}");
        }
        let text = serde_json::to_string(scene).expect("json");
        for expected in [
            "\"Entity\"",
            "ComponentValue",
            "TransformDesc",
            "ferro-asset-path",
        ] {
            assert!(text.contains(expected), "{expected} in {text}");
        }
        assert_eq!(ContentKind::Prefab.schema().as_value()["title"], "Prefab");
        let material = ContentKind::Material.schema();
        assert!(material.as_value()["properties"]["uv_scale"].is_object());
    }
}
