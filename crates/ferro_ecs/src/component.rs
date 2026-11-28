//! The traits that make a type a component, a resource or an event, and their impls for the
//! shared types of `ferro_core`.

use ferro_core::{DebugLines, SimTime, Transform, WorldRng};

use crate::entity::Entity;

/// Data attached to entities: a plain struct or enum without logic, usually
/// `#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]`.
///
/// The derived name must be usable in field paths such as `Health.current`, so a name with
/// spaces or dots is a compile error:
///
/// ```compile_fail
/// #[derive(ferro_ecs::Component)]
/// #[component(name = "Bot Brain")]
/// struct Brain;
/// ```
pub trait Component: Send + Sync + 'static {
    /// Stable name used by the registry, scene files, snapshots and the CLI (the type name
    /// unless overridden with `#[component(name = "...")]`).
    const NAME: &'static str;

    /// [`Mutable`] for ordinary components (what the derive generates); [`Immutable`] for
    /// components that must never change in place, like [`crate::Name`] whose unique index
    /// would go stale. `&mut T` in queries and `World::get_mut` need `Mutable`, so the check
    /// happens at type-checking time (`cargo check` already rejects `&mut Name`).
    type Mutability;
}

/// Marker for [`Component::Mutability`]: the component can be borrowed mutably.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mutable {}

/// Marker for [`Component::Mutability`]: the component can only be replaced with
/// `World::insert`, never borrowed mutably.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Immutable {}

/// A typed singleton of the world (time, random numbers, configuration).
pub trait Resource: Send + Sync + 'static {
    /// Stable name used by the registry and snapshots.
    const NAME: &'static str;
}

/// A typed message sent during a tick and read by later systems of the same tick (ADR-0010).
///
/// At most one field is the entity of the event, and at most one (another) the entity that
/// caused it:
///
/// ```compile_fail
/// #[derive(ferro_ecs::Event)]
/// struct Kill {
///     #[event(entity)]
///     killer: ferro_ecs::Entity,
///     #[event(entity)]
///     victim: ferro_ecs::Entity,
/// }
/// ```
pub trait Event: Send + Sync + 'static {
    /// Stable name, the `kind` of the event in the event log.
    const NAME: &'static str;

    /// The entity the event is about, if any (the field marked `#[event(entity)]`); the event
    /// log writes it with the entity's name.
    fn entity(&self) -> Option<Entity> {
        None
    }

    /// The entity that caused the event, if any (the field marked `#[event(by)]`, e.g. the
    /// shooter of a kill); the event log writes it with the entity's name.
    fn by(&self) -> Option<Entity> {
        None
    }
}

/// Field types that can be the entity of an event: `Entity` and `Option<Entity>`.
pub trait EventEntity {
    /// The entity, if any.
    fn event_entity(&self) -> Option<Entity>;
}

impl EventEntity for Entity {
    fn event_entity(&self) -> Option<Entity> {
        Some(*self)
    }
}

impl EventEntity for Option<Entity> {
    fn event_entity(&self) -> Option<Entity> {
        *self
    }
}

impl Component for Transform {
    const NAME: &'static str = "Transform";
    type Mutability = Mutable;
}

impl Resource for SimTime {
    const NAME: &'static str = "SimTime";
}

impl Resource for WorldRng {
    const NAME: &'static str = "WorldRng";
}

impl Resource for DebugLines {
    const NAME: &'static str = "DebugLines";
}
