//! The values the HUD and the menus of a session read (ADR-0112): the runner's own keys and
//! fields of the world.
//!
//! UI keys hold only letters, digits, `_`, `-` and `.` (ADR-0080), so a world key is a field path
//! that starts with what it reads:
//!
//! - `Resource.field` — a field of a registered resource (`SimTime.tick`);
//! - `entity.Component.field` — a field of a component of the entity with that full name, `/`
//!   written `-` (`bot_1.Health.max`, `bot_1-head.Transform.translation.1`); entity names never
//!   contain `-` (ADR-0090), and a registered resource name wins over an entity name;
//! - the runner's keys (`settings.fov`, `frame.fps`, ...) come before both, and the game's keys
//!   (its `hud_values` hook, ADR-0176: `stats.accuracy`) come after the runner's and before the
//!   world's.
//!
//! Numbers, strings and booleans become [`Value`]s; objects, lists and `null` have no value.

use ferro_core::field_path::{self, PathSegment};
use ferro_ecs::World;
use ferro_ui::{Value, ValueSource, Values};
use serde_json::Value as Json;

/// A [`ValueSource`] over the runner's values, the game's and the world.
#[derive(Debug, Clone, Copy)]
pub struct SessionValues<'a> {
    /// The world the HUD shows.
    pub world: &'a World,
    /// The runner's keys (`settings.*`, `frame.*`, `run.*`, `game.*`, `notice.*`, `start.*`).
    pub runner: &'a Values,
    /// The game's keys (its `hud_values` hook), empty for a game without them.
    pub game: &'a Values,
}

impl ValueSource for SessionValues<'_> {
    fn value(&self, key: &str) -> Option<Value> {
        self.runner
            .get(key)
            .or_else(|| self.game.get(key))
            .cloned()
            .or_else(|| world_value(self.world, key))
    }
}

/// The value of `key` (`Resource.field` or `entity.Component.field`) in `world`, if it names a
/// number, a string or a boolean.
pub fn world_value(world: &World, key: &str) -> Option<Value> {
    let segments = field_path::segments(key)?;
    let (PathSegment::Key(first), rest) = segments.split_first()? else {
        return None;
    };
    let (json, fields) = if world.registry().resource_names().contains(&first.as_ref()) {
        (world.resource_json(first).ok()?, rest)
    } else {
        let (PathSegment::Key(component), fields) = rest.split_first()? else {
            return None;
        };
        let entity = world.find_by_name(&first.replace('-', "/"))?;
        (world.get_json(entity, component).ok()?, fields)
    };
    let mut value = &json;
    for field in fields {
        value = match field {
            PathSegment::Key(key) => value.get(key.as_ref())?,
            PathSegment::Index(index) => value.get(*index)?,
        };
    }
    match value {
        Json::Number(number) => number.as_f64().map(Value::Number),
        Json::String(text) => Some(Value::Text(text.clone())),
        Json::Bool(flag) => Some(Value::Bool(*flag)),
        Json::Null | Json::Array(_) | Json::Object(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;
    use ferro_core::{SimTime, TickRate, Transform};
    use ferro_ecs::{Name, World};
    use ferro_ui::{Value, ValueSource, Values};

    use super::{SessionValues, world_value};

    fn world() -> World {
        let mut world = World::new();
        world.register_resource::<SimTime>().expect("register");
        world.register::<Transform>().expect("register");
        world.insert_resource(SimTime::new(TickRate::DEFAULT));
        world
            .spawn((
                Name::new("bot_1/head"),
                Transform::from_translation(Vec3::new(8.0, 1.62, 4.0)),
            ))
            .expect("spawn");
        world
    }

    #[test]
    fn world_keys_read_components_and_resources() {
        let world = world();
        assert_eq!(
            world_value(&world, "SimTime.tick"),
            Some(Value::Number(0.0))
        );
        assert_eq!(
            world_value(&world, "SimTime.rate"),
            Some(Value::Number(128.0))
        );
        let y = world_value(&world, "bot_1-head.Transform.translation.1");
        assert!(
            matches!(y, Some(Value::Number(y)) if (y - 1.62).abs() < 1e-6),
            "{y:?}"
        );
        assert_eq!(
            world_value(&world, "bot_1-head.Transform.translation[0]"),
            Some(Value::Number(8.0))
        );
        for missing in [
            "bot_1-head.Transform.translation",
            "bot_1-head.Transform.nothing",
            "bot_1-head.Transform",
            "bot_2.Transform.scale.0",
            "bot_1-head.Health.max",
            "Transform.translation.0",
            "SimTime",
            "Nope.field",
            "SimTime..tick",
            "",
        ] {
            assert_eq!(world_value(&world, missing), None, "{missing}");
        }
    }

    #[test]
    fn every_world_key_is_a_valid_ui_key() {
        let screen = "Screen(nodes: [Text(text: Bind(key: \"bot_1-head.Transform.translation.1\")), \
                      Text(text: Bind(key: \"SimTime.tick\"))])";
        assert!(ferro_ui::parse_screen(screen, "hud.ron").is_ok());
    }

    #[test]
    fn runner_keys_come_first_then_the_games() {
        let world = world();
        let runner = Values::new()
            .with("frame.fps", 240.0)
            .with("SimTime.tick", "shadowed");
        let game = Values::new()
            .with("frame.fps", "the game's")
            .with("stats.accuracy", 72.5)
            .with("SimTime.rate", "the game's rate");
        let values = SessionValues {
            world: &world,
            runner: &runner,
            game: &game,
        };
        assert_eq!(values.value("frame.fps"), Some(Value::Number(240.0)));
        assert_eq!(
            values.value("SimTime.tick"),
            Some(Value::Text("shadowed".into()))
        );
        assert_eq!(values.value("stats.accuracy"), Some(Value::Number(72.5)));
        assert_eq!(
            values.value("SimTime.rate"),
            Some(Value::Text("the game's rate".into())),
            "the game's keys come before the world's"
        );
        assert_eq!(values.value("frame.ms"), None);
        let none = Values::new();
        let without_game = SessionValues {
            game: &none,
            ..values
        };
        assert_eq!(
            without_game.value("SimTime.rate"),
            Some(Value::Number(128.0))
        );
    }
}
