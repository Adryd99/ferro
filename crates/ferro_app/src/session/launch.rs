//! The choices of the start menu (ADR-0176): the runner's `start.*` keys. `start.scene` is the
//! scene the next `Play` builds; the others are the game's, given to its `launch` hook.

use ferro_core::{AssetPath, ContentRoot};
use ferro_ui::{MenuItem, Screen, Value, Values};

/// The prefix of the start menu's keys.
pub const PREFIX: &str = "start.";

/// The key of the scene to play.
pub const SCENE: &str = "start.scene";

/// The values of the start menu's keys.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchChoices {
    values: Values,
}

impl LaunchChoices {
    /// The choices of a session that plays `scene`: `start.scene` only.
    pub fn new(scene: &AssetPath) -> Self {
        Self {
            values: Values::new().with(SCENE, scene.to_string()),
        }
    }

    /// Gives every `start.*` row of `screen` (the start menu) that has no value yet the value of
    /// its first option (a choice) or its smallest value (a slider).
    pub fn fill_from(&mut self, screen: &Screen) {
        let Some(menu) = &screen.menu else {
            return;
        };
        for item in &menu.items {
            let (key, first) = match item {
                MenuItem::Choice { key, options, .. } => {
                    (key, options.first().map(ferro_ui::ChoiceOption::value))
                }
                MenuItem::Slider { key, min, .. } => (key, Some(Value::Number(*min))),
                MenuItem::Button { .. } => continue,
            };
            if key.starts_with(PREFIX)
                && self.values.get(key).is_none()
                && let Some(first) = first
            {
                self.values.set(key.clone(), first);
            }
        }
    }

    /// Sets the choice `key`.
    ///
    /// # Errors
    ///
    /// A key outside `start.*`, or a `start.scene` that is not a content path.
    pub fn set(&mut self, key: &str, value: &Value) -> Result<(), String> {
        if !key.starts_with(PREFIX) {
            return Err(format!(
                "`{key}` is not a choice of the start menu (`{PREFIX}*`)"
            ));
        }
        if key == SCENE {
            let Value::Text(text) = value else {
                return Err(format!(
                    "`{SCENE}` expects the content path of a scene, found {value}"
                ));
            };
            AssetPath::parse(text).map_err(|error| format!("`{SCENE}`: {error}"))?;
        }
        self.values.set(key, value.clone());
        Ok(())
    }

    /// The scene to play.
    pub fn scene(&self) -> Option<AssetPath> {
        match self.values.get(SCENE)? {
            Value::Text(text) => AssetPath::parse(text).ok(),
            _ => None,
        }
    }

    /// Every choice, `start.scene` included.
    pub fn values(&self) -> &Values {
        &self.values
    }

    /// The content files the game's choices name: every `start.*` text other than
    /// `start.scene` that is the content path of a file under `root` (`difficulty/pro.ron`), in
    /// the order of the keys. The game's `launch` hook reads them, so hot reload watches them
    /// like the files of the scene (ADR-0176).
    pub fn files(&self, root: &ContentRoot) -> Vec<AssetPath> {
        self.values
            .0
            .iter()
            .filter(|(key, _)| key.as_str() != SCENE)
            .filter_map(|(_, value)| match value {
                Value::Text(text) => AssetPath::parse(text).ok(),
                Value::Number(_) | Value::Bool(_) => None,
            })
            .filter(|path| root.exists(path))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, ContentRoot};
    use ferro_ui::{Value, parse_screen};

    use super::{LaunchChoices, SCENE};

    #[test]
    fn choices_start_at_the_scene_and_the_first_options() {
        let scene = AssetPath::parse("scenes/trainer_map.ron").expect("path");
        let mut choices = LaunchChoices::new(&scene);
        assert_eq!(choices.scene(), Some(scene));
        let screen = parse_screen(
            r#"Screen(menu: (items: [
                Choice(id: "scene", label: "SCENE", key: "start.scene",
                       options: [(label: "WIDE", value: Text("scenes/drills/wide.ron"))]),
                Choice(id: "difficulty", label: "DIFFICULTY", key: "start.difficulty",
                       options: [(label: "SCENE'S", value: Text("")),
                                 (label: "PRO", value: Text("difficulty/pro.ron"))]),
                Slider(id: "rounds", label: "ROUNDS", key: "start.rounds", min: 5, max: 20, step: 5),
                Slider(id: "fov", label: "FOV", key: "settings.fov", min: 60, max: 120, step: 1),
                Button(id: "play", label: "PLAY", action: Play),
            ]))"#,
            "ui/start.ron",
        )
        .expect("valid");
        choices.fill_from(&screen);
        let values = choices.values();
        assert_eq!(
            values.get(SCENE),
            Some(&Value::Text("scenes/trainer_map.ron".into())),
            "the session's scene, not the first option"
        );
        assert_eq!(
            values.get("start.difficulty"),
            Some(&Value::Text(String::new()))
        );
        assert_eq!(values.get("start.rounds"), Some(&Value::Number(5.0)));
        assert_eq!(
            values.get("settings.fov"),
            None,
            "not a choice of the start menu"
        );

        choices
            .set(SCENE, &Value::Text("scenes/drills/wide.ron".into()))
            .expect("a scene");
        assert_eq!(
            choices.scene().map(|scene| scene.to_string()),
            Some("scenes/drills/wide.ron".to_owned())
        );
        for (key, value) in [
            (SCENE, Value::Text("../outside.ron".into())),
            (SCENE, Value::Number(1.0)),
            ("settings.fov", Value::Number(90.0)),
        ] {
            assert!(choices.set(key, &value).is_err(), "{key} = {value}");
        }
        choices
            .set(
                "start.difficulty",
                &Value::Text("difficulty/pro.ron".into()),
            )
            .expect("a game choice");
        assert_eq!(
            choices.values().get("start.difficulty"),
            Some(&Value::Text("difficulty/pro.ron".into()))
        );
    }

    #[test]
    fn the_files_of_the_choices_are_the_existing_content_paths_but_the_scene() {
        let dir = tempfile::tempdir().expect("folder");
        for file in ["difficulty/pro.ron", "scenes/drills/wide.ron"] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
            std::fs::write(path, "Prefab()").expect("write");
        }
        let root = ContentRoot::new(dir.path());
        let mut choices =
            LaunchChoices::new(&AssetPath::parse("scenes/drills/wide.ron").expect("path"));
        assert!(choices.files(&root).is_empty(), "the scene is not a choice");
        for (key, value) in [
            ("start.difficulty", Value::Text("difficulty/pro.ron".into())),
            ("start.map", Value::Text("maps/missing.ron".into())),
            ("start.mode", Value::Text(String::new())),
            ("start.rounds", Value::Number(10.0)),
        ] {
            choices.set(key, &value).expect("a game choice");
        }
        assert_eq!(
            choices.files(&root),
            [AssetPath::parse("difficulty/pro.ron").expect("path")],
            "only existing files"
        );
    }
}
