//! Validated names used by scenario scripts: game actions and entity paths.

use std::borrow::Cow;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// A name that is not a valid [`ActionName`] or [`EntityPath`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NameError {
    /// Not an identifier.
    #[error(
        "action name `{0}` must be an identifier (letters, digits and `_`, not starting with a \
         digit), e.g. `Fire`"
    )]
    Action(String),
    /// Empty, with empty parts or with spaces.
    #[error("entity path `{0}` must be names separated by `/`, without spaces or empty parts")]
    EntityPath(String),
}

/// Name of a game action (`Fire`, `MoveForward`), from the game's `input/bindings.ron`.
///
/// Written as a bare RON identifier (`action: Fire`, as in the design) or as a string
/// (`"Fire"`, and in JSON); serialized as a string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActionName(String);

impl ActionName {
    /// Validates `name` (an identifier).
    pub fn new(name: impl Into<String>) -> Result<Self, NameError> {
        let name = name.into();
        let mut chars = name.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if valid {
            Ok(Self(name))
        } else {
            Err(NameError::Action(name))
        }
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ActionName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ActionName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ActionName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // An untagged enum receives a bare RON identifier (`Fire`) as a string, exactly like a
        // quoted string; any other deserializer just gives the string.
        #[derive(Deserialize)]
        #[serde(untagged, expecting = "an action name such as `Fire`")]
        enum Repr {
            Name(String),
        }
        let Repr::Name(name) = Repr::deserialize(deserializer)?;
        Self::new(name).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for ActionName {
    fn schema_name() -> Cow<'static, str> {
        "ActionName".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Name of a game action from input/bindings.ron (a bare identifier in RON, e.g. Fire).",
            "pattern": "^[A-Za-z_][A-Za-z0-9_]*$"
        })
    }
}

/// An entity name with an optional `/part`: a child entity or a hitbox (`bot_1/head`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EntityPath(String);

impl EntityPath {
    /// Validates `text`: non-empty names separated by `/`, without whitespace.
    pub fn parse(text: &str) -> Result<Self, NameError> {
        let valid = text
            .split('/')
            .all(|part| !part.is_empty() && !part.chars().any(char::is_whitespace));
        if valid {
            Ok(Self(text.to_owned()))
        } else {
            Err(NameError::EntityPath(text.to_owned()))
        }
    }

    /// The entity name (before the first `/`).
    pub fn entity(&self) -> &str {
        self.0.split('/').next().unwrap_or(&self.0)
    }

    /// What follows the entity name, if anything (`head` in `bot_1/head`).
    pub fn part(&self) -> Option<&str> {
        self.0.split_once('/').map(|(_, part)| part)
    }

    /// The whole path.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EntityPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for EntityPath {
    type Error = NameError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<EntityPath> for String {
    fn from(path: EntityPath) -> Self {
        path.0
    }
}

impl JsonSchema for EntityPath {
    fn schema_name() -> Cow<'static, str> {
        "EntityPath".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Entity name with an optional /part (child entity or hitbox), e.g. bot_1/head.",
            "pattern": "^[^/\\s]+(/[^/\\s]+)*$"
        })
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::{ActionName, EntityPath, NameError};

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Step {
        action: Option<ActionName>,
    }

    #[test]
    fn actions_are_identifiers_in_ron_strings_or_json() {
        let bare: Step = ferro_core::from_ron("(action: Fire)", "s.ron").expect("identifier");
        assert_eq!(bare.action.as_ref().map(ActionName::as_str), Some("Fire"));
        let quoted: Step = ferro_core::from_ron("(action: \"Jump\")", "s.ron").expect("string");
        assert_eq!(quoted.action.as_ref().map(ActionName::as_str), Some("Jump"));
        let json: ActionName = serde_json::from_str("\"MoveForward\"").expect("json");
        assert_eq!(json.to_string(), "MoveForward");
        assert_eq!(
            serde_json::to_string(&json).expect("serialize"),
            "\"MoveForward\""
        );
        let none: Step = ferro_core::from_ron("()", "s.ron").expect("optional");
        assert!(none.action.is_none());
        assert!(ferro_core::from_ron::<Step>("(action: \"2x\")", "s.ron").is_err());
        assert!(ferro_core::from_ron::<Step>("(action: 3)", "s.ron").is_err());
        assert_eq!(
            ActionName::new("move forward"),
            Err(NameError::Action("move forward".to_owned()))
        );
    }

    #[test]
    fn entity_paths_split_entity_and_part() {
        let path = EntityPath::parse("bot_1/head").expect("valid");
        assert_eq!((path.entity(), path.part()), ("bot_1", Some("head")));
        let plain = EntityPath::parse("player").expect("valid");
        assert_eq!((plain.entity(), plain.part()), ("player", None));
        for bad in ["", "/head", "bot_1/", "bot 1", "a//b"] {
            assert!(EntityPath::parse(bad).is_err(), "{bad:?}");
        }
        let json: EntityPath = serde_json::from_str("\"bot_1/head\"").expect("json");
        assert_eq!(json, path);
        assert!(serde_json::from_str::<EntityPath>("\"bot_1/\"").is_err());
    }
}
