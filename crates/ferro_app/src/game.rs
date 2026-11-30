//! Games built on the engine and apps built from their scene files (design §3, ADR-0097).

use std::fmt;
use std::path::{Path, PathBuf};

use ferro_core::{AssetPath, AssetPathError, ContentRoot, Diagnostic};
use ferro_ecs::Registry;
use ferro_physics::CollisionFiles;
use ferro_scene::{LoadError, SceneData};
use thiserror::Error;

use crate::app::App;
use crate::builder::{AppBuilder, BuildError};
use crate::engine::{self, EngineError, EngineOptions, InputSetup};
use crate::hooks::{GameHooks, LiveSettings};
use crate::phase::Phase;
use crate::scene::BUILTIN_PREFIX;

/// Name of the engine's transform propagation system (first system of `PostUpdate`).
pub const PROPAGATE_TRANSFORMS: &str = "propagate_transforms";

/// Adds the engine's content to an app: the scene components and resources
/// (`ferro_scene::register`) and the `propagate_transforms` system, which keeps the
/// `Transform` of attached children in world space (ADR-0095, ADR-0096). [`Game::builder`]
/// calls it before the game's setup, so the system is the first of `PostUpdate`.
pub fn add_scene_content(builder: &mut AppBuilder) {
    builder.register_with(ferro_scene::register).add_system(
        Phase::PostUpdate,
        PROPAGATE_TRANSFORMS,
        ferro_scene::propagate_transforms,
    );
}

/// A game: a crate that registers its own components, resources, events and systems and
/// points at a content folder (design §3). The CLI links every game (ADR-0005).
#[derive(Clone, Copy)]
pub struct Game {
    /// Name used on the command line (`--game angle_trainer`).
    pub name: &'static str,
    /// One line describing the game.
    pub description: &'static str,
    /// The content folder; for a game crate
    /// `concat!(env!("CARGO_MANIFEST_DIR"), "/content")`.
    pub content_dir: &'static str,
    /// Registers the game's types and adds its systems.
    pub setup: fn(&mut AppBuilder),
}

impl fmt::Debug for Game {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Game")
            .field("name", &self.name)
            .field("content_dir", &self.content_dir)
            .finish_non_exhaustive()
    }
}

/// An app built from a scene file, with the scene it was built from.
pub struct SceneApp {
    /// The app, its scene spawned (state right after loading, before tick 0).
    pub app: App,
    /// The loaded scene: entities, materials for the renderer, dependencies for hot reload.
    pub scene: SceneData,
}

impl fmt::Debug for SceneApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SceneApp")
            .field("app", &self.app)
            .field("scene", &self.scene.path)
            .finish()
    }
}

/// Why an app could not be built from a scene file.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum SceneAppError {
    /// The scene (or something it references) has problems.
    #[error(transparent)]
    Load(LoadError),
    /// The app setup failed (the game's registrations or systems, or spawning the scene).
    #[error(transparent)]
    Build(BuildError),
    /// The engine's subsystems could not be set up from the content: sounds, bindings, or the
    /// recording to replay (ADR-0140).
    #[error(transparent)]
    Engine(EngineError),
}

impl SceneAppError {
    /// The problems as diagnostics: every load or content problem, or one per setup error.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::Load(error) => error.diagnostics.clone(),
            Self::Build(error) => error
                .errors
                .iter()
                .map(|error| Diagnostic::error(error.to_string()))
                .collect(),
            Self::Engine(error) => error.diagnostics(),
        }
    }
}

impl Game {
    /// The game's content folder (with the separators of the platform: `content_dir` ends
    /// with `/content` also on Windows).
    pub fn content_root(&self) -> ContentRoot {
        ContentRoot::new(
            Path::new(self.content_dir)
                .components()
                .collect::<PathBuf>(),
        )
    }

    /// A builder with the engine's content ([`add_scene_content`]), gameplay
    /// ([`crate::gameplay::add_gameplay`]) and subsystems ([`engine::add_subsystems`]), then
    /// the game's setup, then the audio systems ([`engine::add_audio_systems`]): the order of
    /// the systems of ADR-0140 with the gameplay systems first in their phases (ADR-0121). It
    /// has no audio engine and no input source yet ([`Game::scene_app_with`] adds them).
    pub fn builder(&self) -> AppBuilder {
        let mut builder = App::builder();
        add_scene_content(&mut builder);
        crate::gameplay::add_gameplay(&mut builder);
        engine::add_subsystems(&mut builder);
        (self.setup)(&mut builder);
        engine::add_audio_systems(&mut builder);
        builder
    }

    /// Every type an app of the game registers (for `ferro schema` and `ferro validate`).
    pub fn registry(&self) -> Registry {
        self.builder().registry().clone()
    }

    /// The hooks the game's setup registers for the runners (ADR-0176), read without building
    /// an app.
    pub fn hooks(&self) -> GameHooks {
        *self.builder().hooks()
    }

    /// The game's live settings for a played session, from its content folder `root`: `None`
    /// for a game without them (ADR-0176).
    ///
    /// # Errors
    ///
    /// The problems of the game's settings (file, line, field).
    pub fn live_settings(
        &self,
        root: &ContentRoot,
    ) -> Option<Result<LiveSettings, Vec<Diagnostic>>> {
        self.hooks().live_settings.map(|hook| hook(root))
    }

    /// Loads and checks the scene file `scene` under `root` with the game's types.
    pub fn load_scene(
        &self,
        root: &ContentRoot,
        scene: &AssetPath,
    ) -> Result<SceneData, LoadError> {
        ferro_scene::load_scene(root, &self.registry(), scene)
    }

    /// Builds an app of the game from the scene file `scene` under `root` (ADR-0097): the
    /// scene is loaded and checked first (every problem at once), then the seed is the one of
    /// the game's setup, replaced by the scene's, replaced by `seed` (`--seed`), and a startup
    /// function `scene` spawns the entities and resources. No input source, sounds on the null
    /// backend: [`Game::scene_app_with`] with the default [`EngineOptions`].
    pub fn scene_app(
        &self,
        root: &ContentRoot,
        scene: &AssetPath,
        seed: Option<u64>,
    ) -> Result<SceneApp, SceneAppError> {
        self.scene_app_with(root, scene, seed, EngineOptions::default())
    }

    /// [`Game::scene_app`] with the engine's subsystems set up by `options` (ADR-0140): the
    /// audio engine is loaded from `root` before the app is built; the input source is checked
    /// before (a replay against the game's bindings, which also gives the app the recording's
    /// tick rate) and installed after the startup functions, so a replay's look settings win.
    /// The physics reads collision files through `root` (`CollisionFiles`, ADR-0130, ADR-0211),
    /// given before the build, so the bodies of `CollisionFile` entities exist before tick 0.
    pub fn scene_app_with(
        &self,
        root: &ContentRoot,
        scene: &AssetPath,
        seed: Option<u64>,
        options: EngineOptions,
    ) -> Result<SceneApp, SceneAppError> {
        let mut builder = self.builder();
        let data = ferro_scene::load_scene(root, builder.registry(), scene)
            .map_err(SceneAppError::Load)?;
        if let Some(seed) = data.seed {
            builder.seed(seed);
        }
        if let Some(seed) = seed {
            builder.seed(seed);
        }
        let input = InputSetup::prepare(options.input, root).map_err(SceneAppError::Engine)?;
        if let Some(rate) = input.tick_rate() {
            builder.tick_rate(rate);
        }
        let audio = engine::load_audio(root, options.audio).map_err(SceneAppError::Engine)?;
        builder
            .insert_resource(audio)
            .insert_resource(CollisionFiles::new(root.clone()));
        let spawn = data.clone();
        builder.add_startup("scene", move |world| spawn.spawn(world).map(drop));
        let mut app = builder.build().map_err(SceneAppError::Build)?;
        input
            .install(app.world_mut())
            .map_err(SceneAppError::Engine)?;
        Ok(SceneApp { app, scene: data })
    }
}

/// A scene named on the command line: `builtin:<name>` or a path under the content folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneId {
    /// A scene written in code (`builtin:arena`): the name after the prefix.
    Builtin(String),
    /// A scene file (`scenes/range_a.ron`).
    File(AssetPath),
}

impl SceneId {
    /// Parses `text`: `builtin:<name>`, otherwise a relative asset path.
    pub fn parse(text: &str) -> Result<Self, AssetPathError> {
        match text.strip_prefix(BUILTIN_PREFIX) {
            Some(name) => Ok(Self::Builtin(name.to_owned())),
            None => AssetPath::parse(text).map(Self::File),
        }
    }
}

impl fmt::Display for SceneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Builtin(name) => write!(f, "{BUILTIN_PREFIX}{name}"),
            Self::File(path) => write!(f, "{path}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Game, SceneId};

    #[test]
    fn the_content_folder_uses_the_separators_of_the_platform() {
        let game = Game {
            name: "test",
            description: "a test game",
            content_dir: "games/test/content",
            setup: |_| {},
        };
        assert_eq!(
            game.content_root().path(),
            Path::new("games").join("test").join("content")
        );
    }

    #[test]
    fn scene_ids_are_builtin_names_or_asset_paths() {
        assert_eq!(
            SceneId::parse("builtin:arena"),
            Ok(SceneId::Builtin("arena".to_owned()))
        );
        let file = SceneId::parse("scenes/range_a.ron").expect("a path");
        assert_eq!(file.to_string(), "scenes/range_a.ron");
        assert!(matches!(file, SceneId::File(_)));
        assert!(SceneId::parse("../escape.ron").is_err());
        assert_eq!(
            SceneId::Builtin("empty".to_owned()).to_string(),
            "builtin:empty"
        );
    }
}
