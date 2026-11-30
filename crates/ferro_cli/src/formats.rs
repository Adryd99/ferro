//! The file formats the CLI knows (ADR-0099, ADR-0131, ADR-0154, ADR-0192): what `ferro
//! validate` checks and `ferro schema` describes, besides the components, resources and events
//! of the game.

use ferro_core::{AssetPath, COLLISION_SUFFIX};
use ferro_render::bake::PROBE_FILE_EXTENSION;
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
    /// `particles/**/*.ron`, a particle effect (`ferro_render`).
    Particles,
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
    /// `*.meta.ron`, the manifest of an imported asset (`ferro_assets`).
    AssetMeta,
    /// `*.collision.ron`, the collision shapes of an imported model (`ferro_core`, read by
    /// `ferro_physics`).
    Collision,
    /// `import.ron` at the content root, the import budgets and settings (`ferro_assets`).
    ImportConfig,
    /// `golden/golden.ron`, what `ferro golden` renders (`ferro_testkit`, ADR-0201).
    GoldenManifest,
    /// `style/**/*.ron`, the global look of a game (`ferro_render`, ADR-0105, ADR-0204).
    Style,
    /// A state snapshot (`ferro inspect --out`, `snapshot.json` of a run); not content.
    Snapshot,
    /// `*.probes`, baked light probes (`ferro_render::bake`, ADR-0191): binary with a RON
    /// header.
    Probes,
}

impl Format {
    /// Every format, in the order `ferro schema` lists them.
    pub const ALL: [Self; 16] = [
        Self::Scene,
        Self::Prefab,
        Self::Material,
        Self::Particles,
        Self::Bindings,
        Self::InputRecording,
        Self::Sound,
        Self::Screen,
        Self::Scenario,
        Self::AssetMeta,
        Self::Collision,
        Self::ImportConfig,
        Self::GoldenManifest,
        Self::Style,
        Self::Snapshot,
        Self::Probes,
    ];

    /// The name on the command line (`ferro schema input_recording`) and in JSON output.
    pub fn name(self) -> &'static str {
        match self {
            Self::Scene => "scene",
            Self::Prefab => "prefab",
            Self::Material => "material",
            Self::Particles => "particles",
            Self::Bindings => "bindings",
            Self::InputRecording => "input_recording",
            Self::Sound => "sound",
            Self::Screen => "screen",
            Self::Scenario => "scenario",
            Self::AssetMeta => "asset_meta",
            Self::Collision => "collision",
            Self::ImportConfig => "import_config",
            Self::GoldenManifest => "golden_manifest",
            Self::Style => "style",
            Self::Snapshot => "snapshot",
            Self::Probes => "probes",
        }
    }

    /// One line saying where files of the format live.
    pub fn description(self) -> &'static str {
        match self {
            Self::Scene => "scene file: Scene(seed, style, environment, entities), in scenes/",
            Self::Prefab => "prefab file: Prefab(components, children), in prefabs/",
            Self::Material => "material file: Material(model, albedo, ...), in materials/",
            Self::Particles => "particle effect: ParticleEffect(emitters), in particles/",
            Self::Bindings => "input bindings: input/bindings.ron",
            Self::InputRecording => "recorded input session: *.input.ron",
            Self::Sound => "sound event: sounds/**/*.ron",
            Self::Screen => "HUD or menu screen: ui/**/*.ron",
            Self::Scenario => "gameplay test: scenarios/**/*.ron",
            Self::AssetMeta => "import manifest: *.meta.ron next to every imported asset",
            Self::Collision => "collision shapes of an imported model: *.collision.ron",
            Self::ImportConfig => "import budgets and settings: import.ron at the content root",
            Self::GoldenManifest => "goldens to render: golden/golden.ron (ferro golden)",
            Self::Style => {
                "global look of the game: Style(exposure_ev, bloom, lut, ...), in style/"
            }
            Self::Snapshot => "state snapshot: ferro inspect --out, snapshot.json of a run",
            Self::Probes => "baked light probes: baked/<scene>.probes (ferro bake), the RON header",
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
            Self::Particles => schemars::schema_for!(ferro_render::ParticleEffect),
            Self::Bindings => schemars::schema_for!(ferro_input::BindingsFile),
            Self::InputRecording => schemars::schema_for!(ferro_input::InputRecording),
            Self::Sound => schemars::schema_for!(ferro_audio::SoundDef),
            Self::Screen => schemars::schema_for!(ferro_ui::Screen),
            Self::Scenario => schemars::schema_for!(ferro_testkit::Scenario),
            Self::AssetMeta => schemars::schema_for!(ferro_assets::AssetMeta),
            Self::Collision => schemars::schema_for!(ferro_core::CollisionAsset),
            Self::ImportConfig => schemars::schema_for!(ferro_assets::pipeline::ImportConfig),
            Self::GoldenManifest => {
                schemars::schema_for!(ferro_testkit::golden::GoldenManifest)
            }
            Self::Style => schemars::schema_for!(ferro_render::Style),
            Self::Snapshot => schemars::schema_for!(ferro_ecs::Snapshot),
            Self::Probes => schemars::schema_for!(ferro_render::bake::ProbeHeader),
        }
    }

    /// The format of the content file `path` whose text is `text`, if `ferro validate` knows
    /// it: by name `*.probes` (binary: `text` is not used), `*.meta.ron`, `*.collision.ron`,
    /// `import.ron` (at the root), `golden/golden.ron`, `input/bindings.ron` and `*.input.ron`,
    /// a scene, prefab or material ([`ContentKind::detect`]: the struct name, otherwise the
    /// folder, even when the file names another struct or has no value), then by folder:
    /// `particles/`, `sounds/`, `ui/`, `scenarios/`, `style/`.
    pub fn detect(path: &AssetPath, text: &str) -> Option<Self> {
        if path.extension().as_deref() == Some(PROBE_FILE_EXTENSION) {
            return Some(Self::Probes);
        }
        let path_text = path.path();
        if path_text.ends_with(ferro_assets::meta::MANIFEST_SUFFIX) {
            return Some(Self::AssetMeta);
        }
        if path_text.ends_with(COLLISION_SUFFIX) {
            return Some(Self::Collision);
        }
        if path_text == ferro_assets::pipeline::CONFIG_FILE {
            return Some(Self::ImportConfig);
        }
        if path_text == ferro_testkit::golden::MANIFEST_FILE {
            return Some(Self::GoldenManifest);
        }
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
            Some("particles") => Some(Self::Particles),
            Some("sounds") => Some(Self::Sound),
            Some("ui") => Some(Self::Screen),
            Some("scenarios") => Some(Self::Scenario),
            Some("style") => Some(Self::Style),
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
            detect("particles/fx/sparks.ron", "ParticleEffect()"),
            Some(Format::Particles)
        );
        assert_eq!(detect("particles/empty.ron", ""), Some(Format::Particles));
        assert_eq!(
            detect("scenarios/t.ron", "Scenario()"),
            Some(Format::Scenario)
        );
        assert_eq!(detect("style/default.ron", "()"), Some(Format::Style));
        assert_eq!(
            detect("style/maps/dusk.ron", "Style()"),
            Some(Format::Style)
        );
        assert_eq!(detect("looks/dusk.ron", "Style()"), None, "by folder");
        assert_eq!(detect("input/other.ron", "()"), None);
        assert_eq!(
            detect(
                "processed/materials/rock_albedo.ktx2.meta.ron",
                "AssetMeta()"
            ),
            Some(Format::AssetMeta)
        );
        assert_eq!(
            detect("processed/props/crate.collision.ron", "CollisionAsset()"),
            Some(Format::Collision)
        );
        assert_eq!(detect("import.ron", "()"), Some(Format::ImportConfig));
        assert_eq!(detect("props/import.ron", "()"), None, "only at the root");
        assert_eq!(detect("baked/range_a.probes", ""), Some(Format::Probes));
        assert_eq!(detect("scenes/x.PROBES", ""), Some(Format::Probes));
        assert_eq!(
            detect("golden/golden.ron", "Golden()"),
            Some(Format::GoldenManifest)
        );
        assert_eq!(detect("golden/other.ron", "()"), None);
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
