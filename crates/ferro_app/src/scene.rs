//! Scenes written in code, selected as `builtin:<name>`: the engine's demos, next to the scene
//! files of games ([`crate::Game::scene_app`]).

use crate::app::App;
use crate::builder::{AppBuilder, BuildError};

/// Prefix of code-defined scenes on the command line (`builtin:arena`).
pub const BUILTIN_PREFIX: &str = "builtin:";

/// A scene written in code: a function that configures an app (registrations, resources,
/// systems, startup functions and its default seed).
#[derive(Debug, Clone, Copy)]
pub struct BuiltinScene {
    /// The name after `builtin:`.
    pub name: &'static str,
    /// One line describing the scene.
    pub description: &'static str,
    /// Configures the app.
    pub setup: fn(&mut AppBuilder),
}

impl BuiltinScene {
    /// `builtin:<name>`.
    pub fn id(&self) -> String {
        format!("{BUILTIN_PREFIX}{}", self.name)
    }

    /// Builds the app of the scene; `seed` replaces the scene's own seed.
    pub fn build(&self, seed: Option<u64>) -> Result<App, BuildError> {
        let mut builder = App::builder();
        (self.setup)(&mut builder);
        if let Some(seed) = seed {
            builder.seed(seed);
        }
        builder.build()
    }
}

/// The scene called `id` (`builtin:<name>`) among `scenes`.
pub fn find_builtin<'a>(scenes: &'a [BuiltinScene], id: &str) -> Option<&'a BuiltinScene> {
    let name = id.strip_prefix(BUILTIN_PREFIX)?;
    scenes.iter().find(|scene| scene.name == name)
}

#[cfg(test)]
mod tests {
    use super::{BuiltinScene, find_builtin};

    const SCENES: [BuiltinScene; 2] = [
        BuiltinScene {
            name: "a",
            description: "first",
            setup: |builder| {
                builder.seed(7);
            },
        },
        BuiltinScene {
            name: "b",
            description: "second",
            setup: |_| {},
        },
    ];

    #[test]
    fn scenes_are_found_by_their_builtin_id() {
        assert_eq!(
            find_builtin(&SCENES, "builtin:b").map(|s| s.name),
            Some("b")
        );
        assert!(
            find_builtin(&SCENES, "b").is_none(),
            "the prefix is required"
        );
        assert!(find_builtin(&SCENES, "builtin:c").is_none());
        assert_eq!(SCENES[0].id(), "builtin:a");
    }

    #[test]
    fn the_seed_override_wins_over_the_scene_seed() {
        assert_eq!(SCENES[0].build(None).expect("build").seed(), 7);
        assert_eq!(SCENES[0].build(Some(3)).expect("build").seed(), 3);
        assert_eq!(SCENES[1].build(None).expect("build").seed(), 0);
    }
}
