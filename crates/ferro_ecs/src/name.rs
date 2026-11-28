//! Stable entity names (`Name("bot_1")`) and their unique index (ADR-0010).

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::component::{Component, Immutable};
use crate::entity::Entity;
use crate::error::EcsError;

/// Longest entity name, in characters.
pub const MAX_NAME_LEN: usize = 64;

/// The stable name of an entity, unique in its world, used to refer to it from scene files,
/// scenarios and the CLI. Immutable: rename an entity by inserting a new `Name`.
///
/// A name is 1 to [`MAX_NAME_LEN`] ASCII letters, digits and `_`, not starting with a digit
/// (`bot_1`, `player_spawn`): the same rule as component names, so names never need quoting
/// and never look like an entity id (`3v0`) or a path (`bot_1/head`). The rule is checked when
/// the name is inserted.
///
/// ```compile_fail
/// # use ferro_ecs::{Name, World};
/// let world = World::new();
/// let _ = world.query::<&mut Name>(); // does not compile: Name is immutable
/// ```
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Name(String);

impl Name {
    /// A name; it must follow the naming rule and be unused when inserted.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The name as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Component for Name {
    const NAME: &'static str = "Name";
    type Mutability = Immutable;
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Name({:?})", self.0)
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Name {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Name {
    fn from(name: &str) -> Self {
        Self::new(name)
    }
}

impl From<String> for Name {
    fn from(name: String) -> Self {
        Self(name)
    }
}

/// Why `name` breaks the naming rule, if it does (positions count characters from 1).
fn rule_violation(name: &str) -> Option<String> {
    let Some(first) = name.chars().next() else {
        return Some("it is empty".to_owned());
    };
    if let Some((index, c)) = name
        .chars()
        .enumerate()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
    {
        return Some(format!(
            "character {c:?} at position {} is not allowed",
            index + 1
        ));
    }
    if first.is_ascii_digit() {
        return Some(format!("it starts with the digit {first:?}"));
    }
    let length = name.chars().count();
    (length > MAX_NAME_LEN).then(|| format!("it has {length} characters"))
}

/// Name → entity and entity → name, kept in sync with the `Name` components.
#[derive(Debug, Default)]
pub(crate) struct NameIndex {
    by_name: BTreeMap<String, Entity>,
    by_entity: BTreeMap<Entity, String>,
}

impl NameIndex {
    /// Whether `entity` (`None` for a new entity) may take `name`: it follows the naming rule
    /// and no other entity has it.
    pub(crate) fn check(&self, name: &str, entity: Option<Entity>) -> Result<(), EcsError> {
        if let Some(reason) = rule_violation(name) {
            return Err(EcsError::InvalidName {
                name: name.to_owned(),
                reason,
            });
        }
        match self.by_name.get(name) {
            Some(&owner) if Some(owner) != entity => Err(EcsError::DuplicateName {
                name: name.to_owned(),
                owner,
            }),
            _ => Ok(()),
        }
    }

    /// Gives `entity` the (checked) `name`, releasing its previous one.
    pub(crate) fn set(&mut self, entity: Entity, name: &str) {
        self.remove(entity);
        self.by_name.insert(name.to_owned(), entity);
        self.by_entity.insert(entity, name.to_owned());
    }

    /// Releases the name of `entity`, if any.
    pub(crate) fn remove(&mut self, entity: Entity) {
        if let Some(name) = self.by_entity.remove(&entity) {
            self.by_name.remove(&name);
        }
    }

    /// The entity called `name`.
    pub(crate) fn find(&self, name: &str) -> Option<Entity> {
        self.by_name.get(name).copied()
    }

    /// The name of `entity`.
    pub(crate) fn name_of(&self, entity: Entity) -> Option<&str> {
        self.by_entity.get(&entity).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_NAME_LEN, Name, NameIndex};
    use crate::entity::Entity;
    use crate::error::EcsError;

    #[test]
    fn names_are_unique() {
        let a = Entity::from_raw(0, 0);
        let b = Entity::from_raw(1, 0);
        let mut index = NameIndex::default();
        index.set(a, "bot_1");
        assert_eq!(index.check("bot_1", Some(a)), Ok(()), "same owner");
        assert_eq!(
            index.check("bot_1", Some(b)),
            Err(EcsError::DuplicateName {
                name: "bot_1".to_owned(),
                owner: a
            })
        );
        index.set(a, "bot_2");
        assert_eq!(index.find("bot_1"), None, "renaming releases the old name");
        assert_eq!(index.find("bot_2"), Some(a));
        assert_eq!(index.name_of(a), Some("bot_2"));
        index.remove(a);
        assert_eq!(index.find("bot_2"), None);
        assert_eq!(index.name_of(a), None);
    }

    #[test]
    fn names_follow_the_identifier_rule() {
        let index = NameIndex::default();
        let longest = "x".repeat(MAX_NAME_LEN);
        for valid in ["bot_1", "_hidden", "PlayerSpawn", "a", longest.as_str()] {
            assert_eq!(index.check(valid, None), Ok(()), "{valid:?}");
        }
        let too_long = "x".repeat(MAX_NAME_LEN + 1);
        let cases = [
            ("", "it is empty"),
            ("bot 1", "character ' ' at position 4 is not allowed"),
            ("bot_1/head", "character '/' at position 6 is not allowed"),
            ("bot.1", "character '.' at position 4 is not allowed"),
            ("crate-01", "character '-' at position 6 is not allowed"),
            ("3v0", "it starts with the digit '3'"),
            ("bötchen", "character 'ö' at position 2 is not allowed"),
            (too_long.as_str(), "it has 65 characters"),
        ];
        for (name, reason) in cases {
            assert_eq!(
                index.check(name, None),
                Err(EcsError::InvalidName {
                    name: name.to_owned(),
                    reason: reason.to_owned()
                }),
                "{name:?}"
            );
        }
        let message = index.check("bot 1", None).expect_err("invalid").to_string();
        assert_eq!(
            message,
            "invalid entity name `bot 1`: character ' ' at position 4 is not allowed; names \
             have 1 to 64 ASCII letters, digits and `_`, not starting with a digit"
        );
    }

    #[test]
    fn serializes_as_a_plain_string() {
        let name = Name::from("player_spawn");
        assert_eq!(
            serde_json::to_string(&name).expect("serialize"),
            "\"player_spawn\""
        );
        assert_eq!(format!("{name:?}"), "Name(\"player_spawn\")");
        assert_eq!(name.to_string(), "player_spawn");
        assert_eq!(name.as_ref(), "player_spawn");
    }
}
