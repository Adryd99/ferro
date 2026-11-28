//! Resources: typed singletons of the world (time, random numbers, configuration), each in
//! its own `RefCell` so that systems can borrow them next to queries.

use std::any::{Any, TypeId};
use std::cell::{Ref, RefCell, RefMut};
use std::collections::BTreeMap;

use crate::component::Resource;
use crate::world::World;

/// Resource storage: one `RefCell<R>` per type.
#[derive(Default)]
pub(crate) struct Resources {
    by_type: BTreeMap<TypeId, Box<dyn Any + Send>>,
}

impl Resources {
    /// Takes out the stored resource of type `type_id`, whatever its type.
    pub(crate) fn take(&mut self, type_id: TypeId) -> Option<Box<dyn Any + Send>> {
        self.by_type.remove(&type_id)
    }

    /// Stores a resource taken out with [`Resources::take`] (replacing any other).
    pub(crate) fn put(&mut self, type_id: TypeId, resource: Box<dyn Any + Send>) {
        self.by_type.insert(type_id, resource);
    }

    fn cell<R: Resource>(&self) -> Option<&RefCell<R>> {
        self.by_type.get(&TypeId::of::<R>())?.downcast_ref()
    }

    fn cell_mut<R: Resource>(&mut self) -> Option<&mut RefCell<R>> {
        self.by_type.get_mut(&TypeId::of::<R>())?.downcast_mut()
    }
}

impl World {
    /// Inserts (or replaces) a resource; returns the previous value.
    pub fn insert_resource<R: Resource>(&mut self, resource: R) -> Option<R> {
        if let Some(cell) = self.resources.cell_mut::<R>() {
            return Some(cell.replace(resource));
        }
        self.resources
            .by_type
            .insert(TypeId::of::<R>(), Box::new(RefCell::new(resource)));
        None
    }

    /// Removes a resource and returns it.
    pub fn remove_resource<R: Resource>(&mut self) -> Option<R> {
        let boxed = self.resources.by_type.remove(&TypeId::of::<R>())?;
        boxed
            .downcast::<RefCell<R>>()
            .ok()
            .map(|cell| cell.into_inner())
    }

    /// Whether the world has a resource of type `R`.
    pub fn contains_resource<R: Resource>(&self) -> bool {
        self.resources.by_type.contains_key(&TypeId::of::<R>())
    }

    /// The resource `R`, borrowed until the guard is dropped.
    ///
    /// # Panics
    ///
    /// If the resource is missing or mutably borrowed.
    pub fn resource<R: Resource>(&self) -> Ref<'_, R> {
        self.get_resource::<R>().unwrap_or_else(|| missing::<R>())
    }

    /// The resource `R`, mutably borrowed until the guard is dropped.
    ///
    /// # Panics
    ///
    /// If the resource is missing or already borrowed.
    pub fn resource_mut<R: Resource>(&self) -> RefMut<'_, R> {
        self.get_resource_mut::<R>()
            .unwrap_or_else(|| missing::<R>())
    }

    /// The resource `R` if present.
    ///
    /// # Panics
    ///
    /// If the resource is mutably borrowed.
    pub fn get_resource<R: Resource>(&self) -> Option<Ref<'_, R>> {
        let cell = self.resources.cell::<R>()?;
        Some(cell.try_borrow().unwrap_or_else(|_| {
            panic!(
                "cannot read resource `{}`: it is mutably borrowed (a World::resource_mut \
                 guard is still alive)",
                R::NAME
            )
        }))
    }

    /// The resource `R` if present, mutably.
    ///
    /// # Panics
    ///
    /// If the resource is already borrowed.
    pub fn get_resource_mut<R: Resource>(&self) -> Option<RefMut<'_, R>> {
        let cell = self.resources.cell::<R>()?;
        Some(cell.try_borrow_mut().unwrap_or_else(|_| {
            panic!(
                "cannot write resource `{}`: it is already borrowed (a World::resource or \
                 World::resource_mut guard is still alive)",
                R::NAME
            )
        }))
    }
}

fn missing<R: Resource>() -> ! {
    panic!(
        "resource `{}` is not in the world; insert it with World::insert_resource during setup",
        R::NAME
    )
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, WorldRng};

    use crate::world::World;

    #[test]
    fn insert_read_write_and_remove() {
        let mut world = World::new();
        assert!(!world.contains_resource::<WorldRng>());
        assert!(world.get_resource::<WorldRng>().is_none());
        assert!(world.insert_resource(WorldRng::new(3)).is_none());
        let first = world.resource_mut::<WorldRng>().stream("test").next_u64();
        assert_eq!(world.resource::<WorldRng>().seed(), 3);
        let previous = world.insert_resource(WorldRng::new(4));
        assert_eq!(previous.map(|rng| rng.seed()), Some(3));
        world.insert_resource(SimTime::default());
        {
            // Different resources can be borrowed at the same time.
            let time = world.resource::<SimTime>();
            let mut rng = world.resource_mut::<WorldRng>();
            assert_ne!(rng.stream("test").next_u64(), first, "seed 4 differs");
            assert_eq!(time.tick.0, 0);
        }
        assert_eq!(
            world.remove_resource::<WorldRng>().map(|r| r.seed()),
            Some(4)
        );
        assert!(world.remove_resource::<WorldRng>().is_none());
    }

    #[test]
    #[should_panic(expected = "resource `SimTime` is not in the world")]
    fn missing_resources_panic_with_a_hint() {
        let _ = World::new().resource::<SimTime>();
    }

    #[test]
    #[should_panic(expected = "cannot write resource `WorldRng`: it is already borrowed")]
    fn conflicting_resource_borrows_panic() {
        let mut world = World::new();
        world.insert_resource(WorldRng::new(0));
        let _read = world.resource::<WorldRng>();
        let _write = world.resource_mut::<WorldRng>();
    }
}
