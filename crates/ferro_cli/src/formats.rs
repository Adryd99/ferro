//! The file formats the CLI knows (ADR-0099): what `ferro validate` checks and `ferro schema`
//! describes, besides the components, resources and events of the game.

use ferro_core::AssetPath;
use ferro_scene::ContentKind;
use schemars::Schema;

/// A file format of the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Format {
    /// `Scene(...)`, in `scenes/` (`ferro_scene`).
    Scene,
    /// `Prefab(...)`, in `prefabs/` (`ferro_scene`).
    Prefab,
    /// `Material(...)`, in `materials/` (`ferro_scene`).
    Material,
    /// `input/bindings.ron` (`ferro_input`).
    Bindings,
    /// `*.input.ron`, a recorded input session (`ferro_input`).
    InputRecording,
    /// `sounds/**/*.ron`, a sound event (`ferro_audio`).
    Sound,
    /// `ui/**/*.ron`, a HUD or menu screen (`ferro_ui`).
    Screen,
    /// `scenarios/**/*.ron`, a gameplay test (`ferro_testkit`).
    Scenario,
    /// A state snapshot (`ferro inspect --out`, `snapshot.json` of a run); not content.
    Snapshot,
}

impl Format {
    /// Every format, in the order `ferro schema` lists them.
    pub const ALL: [Self; 9] = [
        Self::Scene,
        Self::Prefab,
        Self::Material,
        Self::Bindings,
        Self::InputRecording,
        Self::Sound,
        Self::Screen,
        Self::Scenario,
        Self::Snapshot,
    ];

    /// The name on the command line (`ferro schema input_recording`) and in JSON output.
    pub fn name(self) -> &'static str {
        match self {
            Self::Scene => "scene",
            Self::Prefab => "prefab",
            Self::Material => "material",
            Self::Bindings => "bindings",
            Self::InputRecording => "input_recording",
            Self::Sound => "sound",
            Self::Screen => "screen",
            Self::Scenario => "scenario",
            Self::Snapshot => "snapshot",
        }
    }

    /// One line saying where files of the format live.
    pub fn description(self) -> &'static str {
        match self {
            Self::Scene => "scene file: Scene(seed, style, environment, entities), in scenes/",
            Self::Prefab => "prefab file: Prefab(components, children), in prefabs/",
            Self::Material => "material file: Material(model, albedo, ...), in materials/",
            Self::Bindings => "input bindings: input/bindings.ron",
            Self::InputRecording => "recorded input session: *.input.ron",
            Self::Sound => "sound event: sounds/**/*.ron",
            Self::Screen => "HUD or menu screen: ui/**/*.ron",
            Self::Scenario => "gameplay test: scenarios/**/*.ron",
            Self::Snapshot => "state snapshot: ferro inspect --out, snapshot.json of a run",
        }
    }

    /// The format called `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|format| format.name() == name)
    }

    /// The JSON Schema of the format, generated from the types that read it.
    pub fn schema(self) -> Schema {
        match self {
            Self::Scene => ContentKind::Scene.schema(),
            Self::Prefab => ContentKind::Prefab.schema(),
            Self::Material => ContentKind::Material.schema(),
            Self::Bindings => schemars::schema_for!(ferro_input::BindingsFile),
            Self::InputRecording => schemars::schema_for!(ferro_input::InputRecording),
            Self::Sound => schemars::schema_for!(ferro_audio::SoundDef),
            Self::Screen => schemars::schema_for!(ferro_ui::Screen),
            Self::Scenario => schemars::schema_for!(ferro_testkit::Scenario),
            Self::Snapshot => schemars::schema_for!(ferro_ecs::Snapshot),
        }
    }

    /// The format of the content file `path` whose text is `text`, if `ferro validate` knows
    /// it: `input/bindings.ron`, `*.input.ron`, a scene, prefab or material
    /// ([`ContentKind::detect`]: the struct name, otherwise the folder, even when the file
    /// names another struct or has no value), then by folder: `sounds/`, `ui/`, `scenarios/`.
    pub fn detect(path: &AssetPath, text: &str) -> Option<Self> {
        let path_text = path.path();
        if path_text == "input/bindings.ron" {
            return Some(Self::Bindings);
        }
        if path_text.ends_with(".input.ron") {
            return Some(Self::InputRecording);
        }
        if let Some(kind) = ContentKind::detect(path, text) {
            return Some(match kind {
                ContentKind::Scene => Self::Scene,
                ContentKind::Prefab => Self::Prefab,
                ContentKind::Material => Self::Material,
            });
        }
        match path_text.split('/').next() {
            Some("sounds") => Some(Self::Sound),
            Some("ui") => Some(Self::Screen),
            Some("scenarios") => Some(Self::Scenario),
            _ => None,
        }
    }

    /// The `ferro_scene` kind of a scene, prefab or material.
    pub fn content_kind(self) -> Option<ContentKind> {
        match self {
            Self::Scene => Some(ContentKind::Scene),
            Self::Prefab => Some(ContentKind::Prefab),
            Self::Material => Some(ContentKind::Material),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::Format;

    fn detect(path: &str, text: &str) -> Option<Format> {
        Format::detect(&AssetPath::parse(path).expect("valid path"), text)
    }

    #[test]
    fn files_are_recognized_by_name_struct_and_folder() {
        assert_eq!(detect("input/bindings.ron", "()"), Some(Format::Bindings));
        assert_eq!(
            detect("recordings/peek.input.ron", "InputRecording()"),
            Some(Format::InputRecording)
        );
        assert_eq!(detect("scenes/a.ron", "Scene()"), Some(Format::Scene));
        assert_eq!(detect("misc/b.ron", "Prefab()"), Some(Format::Prefab));
        assert_eq!(detect("materials/c.ron", "()"), Some(Format::Material));
        assert_eq!(
            detect("sounds/guns/shot.ron", "SoundDef()"),
            Some(Format::Sound)
        );
        assert_eq!(detect("ui/hud.ron", "Screen()"), Some(Format::Screen));
        assert_eq!(
            detect("scenarios/t.ron", "Scenario()"),
            Some(Format::Scenario)
        );
        assert_eq!(detect("style/default.ron", "()"), None);
        assert_eq!(detect("input/other.ron", "()"), None);
        // A mistyped struct name or an empty file in scenes/, prefabs/ or materials/ is
        // validated (and fails), not skipped.
        assert_eq!(detect("scenes/typo.ron", "Scen()"), Some(Format::Scene));
        assert_eq!(detect("scenes/empty.ron", "// none"), Some(Format::Scene));
        assert_eq!(detect("prefabs/p.ron", "Prefb()"), Some(Format::Prefab));
        assert_eq!(
            detect("materials/m.ron", "Materal()"),
            Some(Format::Material)
        );
        assert_eq!(detect("sounds/empty.ron", ""), Some(Format::Sound));
    }

    #[test]
    fn every_format_has_a_name_and_a_schema() {
        for format in Format::ALL {
            assert_eq!(Format::from_name(format.name()), Some(format));
            let schema = format.schema();
            assert!(schema.as_value().is_object(), "{}", format.name());
        }
        assert_eq!(Format::from_name("Scene"), None);
        assert_eq!(
            Format::Scenario.schema().as_value()["title"],
            "Scenario",
            "generated from the type"
        );
    }
}
