//! The world: entities and their components, plus resources, events, commands and the
//! reflection registry (those parts live in their own modules as further `impl World` blocks).

use std::any::Any;
use std::cell::{Ref, RefCell};
use std::fmt;

use crate::allocator::Entities;
use crate::bundle::{Bundle, Sealed};
use crate::command::CommandBuffer;
use crate::component::{Component, Mutable};
use crate::entity::Entity;
use crate::error::EcsError;
use crate::event::EventQueues;
use crate::name::{Name, NameIndex};
use crate::registry::Registry;
use crate::resource::Resources;
use crate::storage::{Column, Columns};

/// All the state of a simulation: entities with their components, resources, event queues,
/// the command buffer and the reflection registry.
///
/// Structural changes (spawn, despawn, insert, remove) need `&mut World`; queries, resources,
/// events and commands work through `&World` with runtime-checked borrows (ADR-0010).
pub struct World {
    pub(crate) entities: Entities,
    pub(crate) columns: Columns,
    pub(crate) names: NameIndex,
    pub(crate) resources: Resources,
    pub(crate) events: EventQueues,
    pub(crate) commands: RefCell<CommandBuffer>,
    pub(crate) registry: Registry,
}

impl World {
    /// An empty world; [`Name`] is already registered for reflection.
    pub fn new() -> Self {
        let mut world = Self {
            entities: Entities::default(),
            columns: Columns::default(),
            names: NameIndex::default(),
            resources: Resources::default(),
            events: EventQueues::default(),
            commands: RefCell::new(CommandBuffer::default()),
            registry: Registry::default(),
        };
        world
            .register::<Name>()
            .expect("`Name` is a valid name and the registry is empty");
        world
    }

    /// Spawns an entity with the components of `bundle`. Fails (changing nothing) if the
    /// bundle has a [`Name`] that breaks the naming rule or is already used. Sends
    /// [`Spawned`](crate::Spawned) if that event is in the world.
    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> Result<Entity, EcsError> {
        bundle.check(self, None)?;
        let entity = self.entities.alloc();
        bundle.insert_into(self, entity, Sealed::new());
        self.notify_spawned(entity);
        Ok(entity)
    }

    /// Spawns an entity without components (sends [`Spawned`](crate::Spawned) like
    /// [`World::spawn`]).
    pub fn spawn_empty(&mut self) -> Entity {
        let entity = self.entities.alloc();
        self.notify_spawned(entity);
        entity
    }

    /// Despawns `entity` with all its components; false if it was not alive. Sends
    /// [`Despawned`](crate::Despawned) first, if that event is in the world.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.entities.is_alive(entity) {
            return false;
        }
        self.notify_despawned(entity);
        for column in self.columns.iter_mut() {
            column.remove_entity(entity);
        }
        self.names.remove(entity);
        self.entities.free(entity)
    }

    /// Whether `entity` is alive.
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity)
    }

    /// Number of live entities.
    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    /// Live entities in increasing index order.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities.iter()
    }

    /// Inserts (or replaces) a component; returns the previous value. Fails if `entity` is
    /// not alive, or for a [`Name`] that breaks the naming rule or is used by another entity.
    pub fn insert<C: Component>(
        &mut self,
        entity: Entity,
        component: C,
    ) -> Result<Option<C>, EcsError> {
        self.ensure_alive(entity)?;
        self.check_component(&component, Some(entity))?;
        Ok(self.insert_checked(entity, component))
    }

    /// Inserts (or replaces) every component of `bundle`; nothing changes if it fails.
    pub fn insert_bundle<B: Bundle>(&mut self, entity: Entity, bundle: B) -> Result<(), EcsError> {
        self.ensure_alive(entity)?;
        bundle.check(self, Some(entity))?;
        bundle.insert_into(self, entity, Sealed::new());
        Ok(())
    }

    /// Removes a component and returns it (`None` if absent or `entity` is not alive).
    pub fn remove<C: Component>(&mut self, entity: Entity) -> Option<C> {
        let removed = self.columns.get_mut::<C>()?.remove(entity)?;
        if is_name::<C>() {
            self.names.remove(entity);
        }
        Some(removed)
    }

    /// The component of `entity`, borrowed until the guard is dropped.
    ///
    /// # Panics
    ///
    /// If the component is mutably borrowed by a live query.
    pub fn get<C: Component>(&self, entity: Entity) -> Option<Ref<'_, C>> {
        let column = self.columns.get::<C>()?;
        let row = column.index.row(entity)?;
        let values = column.values.try_borrow().unwrap_or_else(|_| {
            panic!(
                "World::get cannot read component `{}`: it is mutably borrowed by a live \
                 query; drop the query first or read through it",
                C::NAME
            )
        });
        Ref::filter_map(values, |values| values.get(row)).ok()
    }

    /// The component of `entity`, mutably (statically checked: no runtime borrow). Not
    /// available for immutable components such as [`Name`].
    pub fn get_mut<C: Component<Mutability = Mutable>>(
        &mut self,
        entity: Entity,
    ) -> Option<&mut C> {
        self.columns.get_mut::<C>()?.get_mut(entity)
    }

    /// Whether `entity` has a `C` component.
    pub fn contains<C: Component>(&self, entity: Entity) -> bool {
        self.columns
            .get::<C>()
            .is_some_and(|column| column.index.contains(entity))
    }

    /// Number of entities with a `C` component.
    pub fn component_count<C: Component>(&self) -> usize {
        self.columns
            .get::<C>()
            .map_or(0, |column| column.index.len())
    }

    /// The entity called `name`.
    pub fn find_by_name(&self, name: &str) -> Option<Entity> {
        self.names.find(name)
    }

    /// The name of `entity`, if it has one.
    pub fn name_of(&self, entity: Entity) -> Option<&str> {
        self.names.name_of(entity)
    }

    /// `Err(NoSuchEntity)` unless `entity` is alive.
    pub(crate) fn ensure_alive(&self, entity: Entity) -> Result<(), EcsError> {
        if self.entities.is_alive(entity) {
            Ok(())
        } else {
            Err(EcsError::NoSuchEntity(entity))
        }
    }

    /// Checks that `component` can be inserted on `entity` (`None`: a new entity).
    pub(crate) fn check_component<C: Component>(
        &self,
        component: &C,
        entity: Option<Entity>,
    ) -> Result<(), EcsError> {
        match (component as &dyn Any).downcast_ref::<Name>() {
            Some(name) => self.names.check(name.as_str(), entity),
            None => Ok(()),
        }
    }

    /// Inserts a component that passed [`World::check_component`] on a live entity.
    pub(crate) fn insert_checked<C: Component>(
        &mut self,
        entity: Entity,
        component: C,
    ) -> Option<C> {
        if let Some(name) = (&component as &dyn Any).downcast_ref::<Name>() {
            self.names.set(entity, name.as_str());
        }
        self.columns.get_or_create::<C>().insert(entity, component)
    }

    /// The storage of `C`, if any entity ever had one.
    pub(crate) fn column<C: Component>(&self) -> Option<&Column<C>> {
        self.columns.get::<C>()
    }
}

/// Whether `C` is [`Name`].
fn is_name<C: Component>() -> bool {
    std::any::TypeId::of::<C>() == std::any::TypeId::of::<Name>()
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for World {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("World")
            .field("entities", &self.entities.len())
            .field("components", &self.registry.names())
            .field("resources", &self.registry.resource_names())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::World;
    use crate::entity::Entity;
    use crate::error::EcsError;
    use crate::name::Name;
    use crate::test_util::{Health, Position, Velocity};

    #[test]
    fn spawn_insert_get_remove_and_despawn() {
        let mut world = World::new();
        let a = world
            .spawn((Position::new(1.0, 0.0), Health::new(10)))
            .expect("spawn");
        let b = world.spawn(Position::new(2.0, 0.0)).expect("spawn");
        assert_eq!(world.entity_count(), 2);
        assert_eq!(world.component_count::<Position>(), 2);
        assert_eq!(world.component_count::<Health>(), 1);
        assert!(world.contains::<Health>(a));
        assert!(!world.contains::<Health>(b));
        assert_eq!(world.get::<Health>(a).map(|h| h.current), Some(10));

        assert_eq!(world.insert(b, Health::new(5)), Ok(None));
        let previous = world.insert(b, Health::new(6)).expect("insert");
        assert_eq!(previous.map(|h| h.current), Some(5));
        world.get_mut::<Health>(b).expect("health").current -= 1;
        assert_eq!(world.get::<Health>(b).map(|h| h.current), Some(5));
        assert_eq!(world.remove::<Health>(b).map(|h| h.current), Some(5));
        assert_eq!(world.remove::<Health>(b), None);
        assert_eq!(world.remove::<Velocity>(b), None, "type never stored");

        assert!(world.despawn(a));
        assert!(!world.despawn(a), "already despawned");
        assert!(!world.is_alive(a));
        assert_eq!(world.get::<Position>(a).map(|p| p.x), None);
        assert_eq!(world.component_count::<Health>(), 0);
        assert_eq!(world.entities().collect::<Vec<_>>(), [b]);
        assert_eq!(
            world.insert(a, Health::new(1)),
            Err(EcsError::NoSuchEntity(a)),
            "inserting on a dead entity is an error"
        );
    }

    #[test]
    fn despawned_slots_are_reused_with_a_new_generation() {
        let mut world = World::new();
        let old = world.spawn(Health::new(1)).expect("spawn");
        world.despawn(old);
        let new = world.spawn(Health::new(2)).expect("spawn");
        assert_eq!(new, Entity::from_raw(old.index(), old.generation() + 1));
        assert_eq!(
            world.get::<Health>(old).map(|h| h.current),
            None,
            "stale handle"
        );
        assert_eq!(world.get::<Health>(new).map(|h| h.current), Some(2));
    }

    #[test]
    fn names_are_unique_and_follow_the_entity() {
        let mut world = World::new();
        let bot = world
            .spawn((Name::new("bot_1"), Health::new(100)))
            .expect("spawn");
        assert_eq!(world.find_by_name("bot_1"), Some(bot));
        assert_eq!(world.name_of(bot), Some("bot_1"));

        let duplicate = world.spawn((Name::new("bot_1"), Health::new(1)));
        assert_eq!(
            duplicate,
            Err(EcsError::DuplicateName {
                name: "bot_1".to_owned(),
                owner: bot
            })
        );
        assert_eq!(world.entity_count(), 1, "a failed spawn changes nothing");
        assert!(matches!(
            world.spawn((Health::new(1), Name::new("bot 2"))),
            Err(EcsError::InvalidName { .. })
        ));
        assert_eq!(world.entity_count(), 1, "nor does an invalid name");

        let other = world.spawn(Health::new(1)).expect("spawn");
        assert!(world.insert(other, Name::new("bot_1")).is_err());
        world.insert(bot, Name::new("bot_7")).expect("rename");
        assert_eq!(world.find_by_name("bot_1"), None);
        assert_eq!(world.find_by_name("bot_7"), Some(bot));
        world
            .insert(other, Name::new("bot_1"))
            .expect("name is free again");

        assert_eq!(world.remove::<Name>(other), Some(Name::new("bot_1")));
        assert_eq!(world.find_by_name("bot_1"), None);
        world.despawn(bot);
        assert_eq!(
            world.find_by_name("bot_7"),
            None,
            "despawn releases the name"
        );
        world.spawn(Name::new("bot_7")).expect("name is free again");
    }

    #[test]
    fn bundles_insert_all_or_nothing() {
        let mut world = World::new();
        let taken = world.spawn(Name::new("taken")).expect("spawn");
        let entity = world.spawn(Position::new(0.0, 0.0)).expect("spawn");
        let result = world.insert_bundle(entity, (Health::new(3), Name::new("taken")));
        assert!(result.is_err());
        assert!(!world.contains::<Health>(entity), "nothing was inserted");
        world
            .insert_bundle(entity, (Health::new(3), (Velocity::new(1.0, 1.0), ())))
            .expect("nested bundle");
        assert!(world.contains::<Velocity>(entity));
        assert_eq!(world.spawn(()).map(|e| world.is_alive(e)), Ok(true));
        assert_eq!(world.find_by_name("taken"), Some(taken));
        let empty = world.spawn_empty();
        assert!(world.is_alive(empty));
    }

    #[test]
    #[should_panic(expected = "World::get cannot read component `Health`")]
    fn get_panics_while_a_query_writes_the_component() {
        let mut world = World::new();
        let entity = world.spawn(Health::new(1)).expect("spawn");
        let _writer = world.query::<&mut Health>();
        let _ = world.get::<Health>(entity);
    }

    #[test]
    fn world_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<World>();
    }
}
