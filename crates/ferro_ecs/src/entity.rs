//! Entity handles: `(index, generation)` pairs written as `"3v0"` (ADR-0010).

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// Handle of an entity: a slot index and the generation of that slot. A despawned entity's
/// slot is reused with a higher generation, so stale handles never refer to live entities.
/// Ordered by `(index, generation)`; written as `"<index>v<generation>"`, e.g. `"3v0"`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    /// The handle with this slot index and generation (for tools and tests; game code gets
    /// handles from `spawn` and queries).
    pub const fn from_raw(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// Slot index.
    pub const fn index(self) -> u32 {
        self.index
    }

    /// Generation of the slot: how many entities used it before this one.
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

impl fmt::Display for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}v{}", self.index, self.generation)
    }
}

impl fmt::Debug for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Entity({self})")
    }
}

/// A string that is not an entity handle.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not an entity id: expected `<index>v<generation>`, e.g. `3v0`")]
pub struct EntityParseError(String);

impl FromStr for Entity {
    type Err = EntityParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = || EntityParseError(text.to_owned());
        let (index, generation) = text.split_once('v').ok_or_else(error)?;
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if !digits(index) || !digits(generation) {
            return Err(error());
        }
        Ok(Self {
            index: index.parse().map_err(|_| error())?,
            generation: generation.parse().map_err(|_| error())?,
        })
    }
}

impl Serialize for Entity {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Entity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = Cow::<str>::deserialize(deserializer)?;
        text.parse().map_err(D::Error::custom)
    }
}

impl JsonSchema for Entity {
    fn schema_name() -> Cow<'static, str> {
        "Entity".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Entity handle: slot index and generation, e.g. 3v0.",
            "pattern": "^[0-9]+v[0-9]+$"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Entity;

    #[test]
    fn ordered_by_index_then_generation() {
        let mut list = vec![
            Entity::from_raw(2, 0),
            Entity::from_raw(1, 5),
            Entity::from_raw(1, 2),
        ];
        list.sort();
        assert_eq!(
            list,
            [
                Entity::from_raw(1, 2),
                Entity::from_raw(1, 5),
                Entity::from_raw(2, 0)
            ]
        );
    }

    #[test]
    fn text_form_round_trips() {
        let entity = Entity::from_raw(3, 1);
        assert_eq!(entity.to_string(), "3v1");
        assert_eq!(format!("{entity:?}"), "Entity(3v1)");
        assert_eq!("3v1".parse::<Entity>(), Ok(entity));
        for bad in [
            "",
            "3",
            "v1",
            "3v",
            "3v1v2",
            "-3v1",
            "3 v1",
            "99999999999v0",
        ] {
            assert!(bad.parse::<Entity>().is_err(), "{bad:?} must be rejected");
        }
        let json = serde_json::to_string(&entity).expect("serialize");
        assert_eq!(json, "\"3v1\"");
        assert_eq!(
            serde_json::from_str::<Entity>(&json).expect("deserialize"),
            entity
        );
        let err = serde_json::from_str::<Entity>("\"x\"").expect_err("bad id");
        assert!(err.to_string().contains("expected `<index>v<generation>`"));
    }
}
