//! Entity-component-system: entities, components, resources, events, queries, command buffers and the reflection registry.
//!
//! Layer 1 of the engine (ADR-0005), designed for a deterministic fixed-tick simulation
//! (design §4, ADR-0010, ADR-0011):
//!
//! - [`Entity`]: `(index, generation)` handles from a deterministic allocator.
//! - Components are plain data (`#[derive(Component, Serialize, Deserialize, JsonSchema)]`)
//!   stored in one sparse set per type, always iterated in entity order.
//! - [`World::query`] gives typed queries (`(&A, &mut B)`, `Option<&C>`, [`With`],
//!   [`Without`]) with runtime-checked borrows, so a system can hold several at once.
//! - Resources are typed singletons; events are typed queues cleared every tick; the
//!   [`CommandBuffer`] defers structural changes to the `Commands` phase.
//! - The reflection registry gives access by name and JSON ([`World::set_field`]), JSON
//!   Schemas, [`Snapshot`]s and the [`World::state_hash`] used by determinism tests.
//! - [`World::restore`] rebuilds a world from a snapshot (same handles, same future) and
//!   [`Snapshot::diff`] lists what changed between two snapshots (ADR-0092).
//! - Content files reach components by name through the registry:
//!   [`Registry::component_from_ron`] reads a RON value with the component's own type, and
//!   [`Registry::override_from_ron`] applies a prefab override that changes only the listed
//!   fields (ADR-0091); [`Registry::asset_paths`] finds the files a value refers to.
//! - Entity names may be hierarchical, `bot_1/weapon` (ADR-0090).
//!
//! ```
//! use ferro_ecs::{Component, World};
//! use schemars::JsonSchema;
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
//! struct Health { current: i32 }
//!
//! let mut world = World::new();
//! world.register::<Health>()?;
//! let bot = world.spawn((ferro_ecs::Name::new("bot_1"), Health { current: 100 }))?;
//! for (_, health) in &mut world.query::<&mut Health>() {
//!     health.current -= 30;
//! }
//! world.set_field(bot, "Health.current", serde_json::json!(50))?;
//! assert_eq!(world.get_json(bot, "Health")?, serde_json::json!({"current": 50}));
//! # Ok::<(), ferro_ecs::EcsError>(())
//! ```
//!
//! # One tick
//!
//! The app (`ferro_app`) drives every tick the same way (ADR-0010, ADR-0011, ADR-0013):
//!
//! 1. [`World::clear_events_before`] the end of the previous tick: its events are dropped,
//!    those sent between the two ticks (startup functions, tools) are kept for this one;
//! 2. the systems of each phase, in declared order (`fn(&mut World)`), using queries,
//!    resources, events and [`World::commands`];
//! 3. [`World::apply_commands`] in the `Commands` phase, in submission order;
//! 4. the `Extract` systems, only when rendering (they must not record commands);
//! 5. advance the `ferro_core::SimTime` resource.
//!
//! The world is then the "state at tick N": [`World::event_records`] gives the event log of
//! the tick and [`World::state_hash`] its hash. [`Spawned`] and [`Despawned`] are sent for
//! every spawn and despawn when they are in the world.

// The derives refer to `::ferro_ecs`; this makes them usable inside this crate too.
extern crate self as ferro_ecs;

mod allocator;
mod bundle;
mod command;
mod component;
mod diff;
mod entity;
mod error;
mod event;
mod fields;
mod lifecycle;
mod merge;
mod name;
pub mod query;
mod reflect;
mod registry;
mod resource;
mod restore;
mod snapshot;
mod storage;
mod world;

#[cfg(test)]
mod test_util;

pub use bundle::Bundle;
pub use command::{CommandBuffer, CommandError, CommandReport};
pub use component::{Component, Event, EventEntity, Immutable, Mutable, Resource};
pub use diff::{Change, ChangeScope, SnapshotDiff};
pub use entity::{Entity, EntityParseError};
pub use error::EcsError;
pub use event::EventRecord;
pub use ferro_macros::{Component, Event, Resource};
pub use lifecycle::{Despawned, Spawned};
pub use name::{MAX_NAME_LEN, MAX_NAME_SEGMENT_LEN, Name};
pub use query::{Query, QueryData, QueryFilter, QueryIter, With, Without};
pub use registry::Registry;
pub use restore::SnapshotError;
pub use snapshot::{AllocatorSnapshot, EntitySnapshot, Snapshot, canonical_json};
pub use world::World;
