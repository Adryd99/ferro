//! Component, event and resource types shared by the unit tests (declared with the derives,
//! so the macros are exercised inside the crate too).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::entity::Entity;
use crate::{Component, Event};

/// 2D position.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Position {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

impl Position {
    pub(crate) fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// 2D velocity.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Velocity {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

impl Velocity {
    pub(crate) fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Hit points.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Health {
    pub(crate) current: i32,
    pub(crate) max: i32,
}

impl Health {
    pub(crate) fn new(value: i32) -> Self {
        Self {
            current: value,
            max: value,
        }
    }
}

/// A different type that claims the name `Health`.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[component(name = "Health")]
pub(crate) struct OtherHealth(pub(crate) u8);

/// A marker without data, never registered.
#[derive(Component, Clone, Debug, PartialEq)]
pub(crate) struct Tag;

/// Fixed slots and an optional label skipped when absent.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Loadout {
    pub(crate) slots: [u32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<String>,
}

/// A component without `deny_unknown_fields`: serde alone would ignore unknown keys.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub(crate) struct Loose {
    pub(crate) value: i32,
}

/// Damage dealt to an entity, maybe by another one.
#[derive(Event, Serialize, JsonSchema, Clone, Debug, PartialEq)]
pub(crate) struct Damage {
    #[event(entity)]
    pub(crate) target: Entity,
    #[event(by)]
    pub(crate) source: Option<Entity>,
    pub(crate) amount: i32,
}

/// An event that is added but not registered for the log.
#[derive(Event, Clone, Debug, PartialEq)]
pub(crate) struct Ping(pub(crate) i32);
