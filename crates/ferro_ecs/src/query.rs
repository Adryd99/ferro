//! Typed queries: `world.query::<(&A, &mut B)>()` with `With`/`Without` filters, yielding
//! `(Entity, items)` in entity order, with borrows checked at runtime (ADR-0010).
//!
//! A query borrows its columns when it is created and releases them when dropped, so a system
//! can hold several queries over different components at once. A conflicting borrow panics
//! with the query and the component in the message. Items for `&mut T` come from a cursor
//! that only moves forward on the sorted dense rows: this is what makes distinct mutable
//! references possible without `unsafe`.

use std::cell::{Ref, RefMut};
use std::iter::Copied;
use std::marker::PhantomData;
use std::slice;

use crate::allocator::AliveEntities;
use crate::component::{Component, assert_mutable};
use crate::entity::Entity;
pub use crate::storage::SparseIndex;
use crate::world::World;

mod sealed {
    /// Only `ferro_ecs` implements the query traits.
    pub trait Sealed {}
}

/// What a query fetches for each entity: `&T`, `&mut T`, `Option<&T>`, `Option<&mut T>`, or a
/// tuple of those (up to 8). Implemented by `ferro_ecs` only.
pub trait QueryData: sealed::Sealed {
    /// Borrows held while the query lives.
    #[doc(hidden)]
    type State<'w>;
    /// Cursor of one iteration over the borrowed columns.
    #[doc(hidden)]
    type Fetch<'s>;
    /// What is yielded for each matching entity.
    type Item<'s>;

    /// Borrows the columns; panics on a conflicting borrow (`query` describes the query).
    #[doc(hidden)]
    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w>;
    /// Pushes the indices of required components; false if one has no storage (no match).
    #[doc(hidden)]
    fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool;
    /// Starts an iteration.
    #[doc(hidden)]
    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s>;
    /// The item of `entity`, or `None` if it does not match; entities must come in
    /// increasing index order.
    #[doc(hidden)]
    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<Self::Item<'s>>;
    /// The item of `entity` by random access.
    #[doc(hidden)]
    fn get<'s, 'w: 's>(state: &'s mut Self::State<'w>, entity: Entity) -> Option<Self::Item<'s>>;
    /// Appends a description of each element (`&Position`) for messages.
    #[doc(hidden)]
    fn describe(out: &mut Vec<String>);
}

/// Which entities a query keeps: [`With<T>`], [`Without<T>`], `()` (all) or a tuple of filters
/// (up to 8, all must hold). Filters only check presence and never borrow component values.
pub trait QueryFilter: sealed::Sealed {
    /// Indices of the filtered components.
    #[doc(hidden)]
    type State<'w>;

    /// Looks up the indices of the filtered components.
    #[doc(hidden)]
    fn acquire(world: &World) -> Self::State<'_>;
    /// Pushes the indices of required components; false if one has no storage (no match).
    #[doc(hidden)]
    fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool;
    /// Whether `entity` passes the filter.
    #[doc(hidden)]
    fn matches(state: &Self::State<'_>, entity: Entity) -> bool;
    /// Appends a description of each filter (`With<Tag>`) for messages.
    #[doc(hidden)]
    fn describe(out: &mut Vec<String>);
}

/// Filter: keeps entities that have a `T` component (without borrowing it).
pub struct With<T>(PhantomData<fn() -> T>);

/// Filter: keeps entities that do not have a `T` component.
pub struct Without<T>(PhantomData<fn() -> T>);

/// Shared borrow of one component column, held by a query.
pub struct ReadColumn<'w, T> {
    index: &'w SparseIndex,
    values: Ref<'w, Vec<T>>,
}

/// Exclusive borrow of one component column, held by a query.
pub struct WriteColumn<'w, T> {
    index: &'w SparseIndex,
    values: RefMut<'w, Vec<T>>,
}

/// Read cursor of one iteration.
pub struct ReadFetch<'s, T> {
    index: &'s SparseIndex,
    values: &'s [T],
}

/// Write cursor of one iteration: moves forward on the sorted rows.
pub struct WriteFetch<'s, T> {
    index: &'s SparseIndex,
    values: slice::IterMut<'s, T>,
    next_row: usize,
}

impl<'s, T> ReadFetch<'s, T> {
    fn item(&self, entity: Entity) -> Option<&'s T> {
        let values: &'s [T] = self.values;
        values.get(self.index.row(entity)?)
    }
}

impl<'s, T> WriteFetch<'s, T> {
    fn next(&mut self, entity: Entity) -> Option<&'s mut T> {
        let row = self.index.row(entity)?;
        let skip = row.checked_sub(self.next_row)?;
        let value = self.values.nth(skip)?;
        self.next_row = row + 1;
        Some(value)
    }
}

impl<'w, T> ReadColumn<'w, T> {
    fn fetch(&self) -> ReadFetch<'_, T> {
        ReadFetch {
            index: self.index,
            values: &self.values,
        }
    }

    fn get(&self, entity: Entity) -> Option<&T> {
        self.values.get(self.index.row(entity)?)
    }
}

impl<'w, T> WriteColumn<'w, T> {
    fn fetch(&mut self) -> WriteFetch<'_, T> {
        WriteFetch {
            index: self.index,
            values: self.values.iter_mut(),
            next_row: 0,
        }
    }

    fn get(&mut self, entity: Entity) -> Option<&mut T> {
        let row = self.index.row(entity)?;
        self.values.get_mut(row)
    }
}

/// Panics for a borrow conflict, naming the query and the component.
fn conflict(query: &str, component: &str, access: &str) -> ! {
    panic!(
        "query {query} cannot {access} component `{component}`: it is already borrowed by \
         another live query, by this same query or by a World::get guard; drop the other \
         borrow first or merge the queries"
    )
}

fn read_column<'w, T: Component>(
    world: &'w World,
    query: &dyn Fn() -> String,
) -> Option<ReadColumn<'w, T>> {
    let column = world.column::<T>()?;
    match column.values.try_borrow() {
        Ok(values) => Some(ReadColumn {
            index: &column.index,
            values,
        }),
        Err(_) => conflict(&query(), T::NAME, "read"),
    }
}

fn write_column<'w, T: Component>(
    world: &'w World,
    query: &dyn Fn() -> String,
) -> Option<WriteColumn<'w, T>> {
    let column = world.column::<T>()?;
    match column.values.try_borrow_mut() {
        Ok(values) => Some(WriteColumn {
            index: &column.index,
            values,
        }),
        Err(_) => conflict(&query(), T::NAME, "write"),
    }
}

impl<T: Component> sealed::Sealed for &T {}
impl<T: Component> sealed::Sealed for &mut T {}
impl<T: Component> sealed::Sealed for Option<&T> {}
impl<T: Component> sealed::Sealed for Option<&mut T> {}
impl<T: Component> sealed::Sealed for With<T> {}
impl<T: Component> sealed::Sealed for Without<T> {}
impl sealed::Sealed for () {}

impl<T: Component> QueryData for &T {
    type State<'w> = Option<ReadColumn<'w, T>>;
    type Fetch<'s> = Option<ReadFetch<'s, T>>;
    type Item<'s> = &'s T;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        read_column(world, query)
    }

    fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool {
        match state {
            Some(column) => {
                out.push(column.index);
                true
            }
            None => false,
        }
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.as_ref().map(ReadColumn::fetch)
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<&'s T> {
        fetch.as_ref()?.item(entity)
    }

    fn get<'s, 'w: 's>(state: &'s mut Self::State<'w>, entity: Entity) -> Option<&'s T> {
        state.as_ref()?.get(entity)
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("&{}", T::NAME));
    }
}

impl<T: Component> QueryData for &mut T {
    type State<'w> = Option<WriteColumn<'w, T>>;
    type Fetch<'s> = Option<WriteFetch<'s, T>>;
    type Item<'s> = &'s mut T;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        const { assert_mutable::<T>() };
        write_column(world, query)
    }

    fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool {
        match state {
            Some(column) => {
                out.push(column.index);
                true
            }
            None => false,
        }
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.as_mut().map(WriteColumn::fetch)
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<&'s mut T> {
        fetch.as_mut()?.next(entity)
    }

    fn get<'s, 'w: 's>(state: &'s mut Self::State<'w>, entity: Entity) -> Option<&'s mut T> {
        state.as_mut()?.get(entity)
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("&mut {}", T::NAME));
    }
}

impl<T: Component> QueryData for Option<&T> {
    type State<'w> = Option<ReadColumn<'w, T>>;
    type Fetch<'s> = Option<ReadFetch<'s, T>>;
    type Item<'s> = Option<&'s T>;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        read_column(world, query)
    }

    fn required<'w>(_: &Self::State<'w>, _: &mut Vec<&'w SparseIndex>) -> bool {
        true
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.as_ref().map(ReadColumn::fetch)
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<Option<&'s T>> {
        Some(fetch.as_ref().and_then(|fetch| fetch.item(entity)))
    }

    fn get<'s, 'w: 's>(state: &'s mut Self::State<'w>, entity: Entity) -> Option<Option<&'s T>> {
        Some(state.as_ref().and_then(|column| column.get(entity)))
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("Option<&{}>", T::NAME));
    }
}

impl<T: Component> QueryData for Option<&mut T> {
    type State<'w> = Option<WriteColumn<'w, T>>;
    type Fetch<'s> = Option<WriteFetch<'s, T>>;
    type Item<'s> = Option<&'s mut T>;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        const { assert_mutable::<T>() };
        write_column(world, query)
    }

    fn required<'w>(_: &Self::State<'w>, _: &mut Vec<&'w SparseIndex>) -> bool {
        true
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.as_mut().map(WriteColumn::fetch)
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<Option<&'s mut T>> {
        Some(fetch.as_mut().and_then(|fetch| fetch.next(entity)))
    }

    fn get<'s, 'w: 's>(
        state: &'s mut Self::State<'w>,
        entity: Entity,
    ) -> Option<Option<&'s mut T>> {
        Some(state.as_mut().and_then(|column| column.get(entity)))
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("Option<&mut {}>", T::NAME));
    }
}

macro_rules! tuple_query {
    ($($name:ident),+) => {
        impl<$($name),+> sealed::Sealed for ($($name,)+) {}

        impl<$($name: QueryData),+> QueryData for ($($name,)+) {
            type State<'w> = ($($name::State<'w>,)+);
            type Fetch<'s> = ($($name::Fetch<'s>,)+);
            type Item<'s> = ($($name::Item<'s>,)+);

            fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
                ($($name::acquire(world, query),)+)
            }

            fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool {
                #[allow(non_snake_case)]
                let ($($name,)+) = state;
                let mut complete = true;
                $(complete &= $name::required($name, out);)+
                complete
            }

            fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
                #[allow(non_snake_case)]
                let ($($name,)+) = state;
                ($($name::fetch($name),)+)
            }

            fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<Self::Item<'s>> {
                #[allow(non_snake_case)]
                let ($($name,)+) = fetch;
                Some(($($name::item($name, entity)?,)+))
            }

            fn get<'s, 'w: 's>(
                state: &'s mut Self::State<'w>,
                entity: Entity,
            ) -> Option<Self::Item<'s>> {
                #[allow(non_snake_case)]
                let ($($name,)+) = state;
                Some(($($name::get($name, entity)?,)+))
            }

            fn describe(out: &mut Vec<String>) {
                $($name::describe(out);)+
            }
        }

        impl<$($name: QueryFilter),+> QueryFilter for ($($name,)+) {
            type State<'w> = ($($name::State<'w>,)+);

            fn acquire(world: &World) -> Self::State<'_> {
                ($($name::acquire(world),)+)
            }

            fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool {
                #[allow(non_snake_case)]
                let ($($name,)+) = state;
                let mut complete = true;
                $(complete &= $name::required($name, out);)+
                complete
            }

            fn matches(state: &Self::State<'_>, entity: Entity) -> bool {
                #[allow(non_snake_case)]
                let ($($name,)+) = state;
                true $(&& $name::matches($name, entity))+
            }

            fn describe(out: &mut Vec<String>) {
                $($name::describe(out);)+
            }
        }
    };
}

tuple_query!(A);
tuple_query!(A, B);
tuple_query!(A, B, C);
tuple_query!(A, B, C, D);
tuple_query!(A, B, C, D, E);
tuple_query!(A, B, C, D, E, F);
tuple_query!(A, B, C, D, E, F, G);
tuple_query!(A, B, C, D, E, F, G, H);

impl QueryFilter for () {
    type State<'w> = ();

    fn acquire(_: &World) -> Self::State<'_> {}

    fn required<'w>(_: &Self::State<'w>, _: &mut Vec<&'w SparseIndex>) -> bool {
        true
    }

    fn matches(_: &Self::State<'_>, _: Entity) -> bool {
        true
    }

    fn describe(_: &mut Vec<String>) {}
}

impl<T: Component> QueryFilter for With<T> {
    type State<'w> = Option<&'w SparseIndex>;

    fn acquire(world: &World) -> Self::State<'_> {
        world.column::<T>().map(|column| &column.index)
    }

    fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool {
        match state {
            Some(index) => {
                out.push(index);
                true
            }
            None => false,
        }
    }

    fn matches(state: &Self::State<'_>, entity: Entity) -> bool {
        state.is_some_and(|index| index.contains(entity))
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("With<{}>", T::NAME));
    }
}

impl<T: Component> QueryFilter for Without<T> {
    type State<'w> = Option<&'w SparseIndex>;

    fn acquire(world: &World) -> Self::State<'_> {
        world.column::<T>().map(|column| &column.index)
    }

    fn required<'w>(_: &Self::State<'w>, _: &mut Vec<&'w SparseIndex>) -> bool {
        true
    }

    fn matches(state: &Self::State<'_>, entity: Entity) -> bool {
        !state.is_some_and(|index| index.contains(entity))
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("Without<{}>", T::NAME));
    }
}

/// `(&A, &mut B) with (Without<C>)`: a query as written, for messages.
fn describe<Q: QueryData, F: QueryFilter>() -> String {
    let mut data = Vec::new();
    Q::describe(&mut data);
    let mut text = match data.as_slice() {
        [single] => single.clone(),
        _ => format!("({})", data.join(", ")),
    };
    let mut filters = Vec::new();
    F::describe(&mut filters);
    if !filters.is_empty() {
        text.push_str(&format!(" with ({})", filters.join(", ")));
    }
    text
}

/// Where a query finds its candidate entities.
#[derive(Clone, Copy)]
enum Driver<'w> {
    /// A required component has no storage: nothing matches.
    Nothing,
    /// Nothing is required: every live entity is a candidate.
    All,
    /// The smallest required column.
    Column(&'w SparseIndex),
}

/// A live query over the world: holds its borrows until dropped. Create it with
/// [`World::query`] or [`World::query_filtered`], then iterate with [`Query::iter`] (or
/// `for ... in &mut query`) or look up one entity with [`Query::get`].
pub struct Query<'w, Q: QueryData, F: QueryFilter = ()> {
    world: &'w World,
    state: Q::State<'w>,
    filter: F::State<'w>,
    driver: Driver<'w>,
}

impl<'w, Q: QueryData, F: QueryFilter> Query<'w, Q, F> {
    /// Borrows the columns of `Q` and chooses the driver column.
    fn new(world: &'w World) -> Self {
        let state = Q::acquire(world, &describe::<Q, F>);
        let filter = F::acquire(world);
        let mut required = Vec::new();
        let data_complete = Q::required(&state, &mut required);
        let filter_complete = F::required(&filter, &mut required);
        let driver = if !(data_complete && filter_complete) {
            Driver::Nothing
        } else {
            required
                .into_iter()
                .min_by_key(|index| index.len())
                .map_or(Driver::All, Driver::Column)
        };
        Self {
            world,
            state,
            filter,
            driver,
        }
    }

    /// Iterates the matching entities in increasing index order, yielding `(entity, items)`.
    pub fn iter(&mut self) -> QueryIter<'_, 'w, Q, F> {
        let candidates = match self.driver {
            Driver::Nothing => Candidates::Column([].iter().copied()),
            Driver::All => Candidates::All(self.world.entities.iter()),
            Driver::Column(index) => Candidates::Column(index.entities().iter().copied()),
        };
        QueryIter {
            candidates,
            fetch: Q::fetch(&mut self.state),
            filter: &self.filter,
        }
    }

    /// The items of `entity`, if it is alive and matches the query.
    pub fn get(&mut self, entity: Entity) -> Option<Q::Item<'_>> {
        if !self.world.is_alive(entity) || !F::matches(&self.filter, entity) {
            return None;
        }
        Q::get(&mut self.state, entity)
    }

    /// Number of matching entities.
    pub fn count(&mut self) -> usize {
        self.iter().count()
    }

    /// The matching entities, in increasing index order.
    pub fn entities(&mut self) -> Vec<Entity> {
        self.iter().map(|(entity, _)| entity).collect()
    }
}

impl<'s, 'w, Q: QueryData, F: QueryFilter> IntoIterator for &'s mut Query<'w, Q, F> {
    type Item = (Entity, Q::Item<'s>);
    type IntoIter = QueryIter<'s, 'w, Q, F>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Candidate entities of one iteration.
enum Candidates<'s> {
    /// The rows of the driver column (or nothing).
    Column(Copied<slice::Iter<'s, Entity>>),
    /// Every live entity.
    All(AliveEntities<'s>),
}

impl Iterator for Candidates<'_> {
    type Item = Entity;

    fn next(&mut self) -> Option<Entity> {
        match self {
            Self::Column(entities) => entities.next(),
            Self::All(entities) => entities.next(),
        }
    }
}

/// Iterator over the matches of a [`Query`], in increasing entity index order.
pub struct QueryIter<'s, 'w, Q: QueryData, F: QueryFilter> {
    candidates: Candidates<'s>,
    fetch: Q::Fetch<'s>,
    filter: &'s F::State<'w>,
}

impl<'s, Q: QueryData, F: QueryFilter> Iterator for QueryIter<'s, '_, Q, F> {
    type Item = (Entity, Q::Item<'s>);

    fn next(&mut self) -> Option<Self::Item> {
        for entity in self.candidates.by_ref() {
            if !F::matches(self.filter, entity) {
                continue;
            }
            if let Some(item) = Q::item(&mut self.fetch, entity) {
                return Some((entity, item));
            }
        }
        None
    }
}

impl World {
    /// A query over the components in `Q`, e.g. `world.query::<(&Position, &mut Velocity)>()`.
    ///
    /// # Panics
    ///
    /// If a component in `Q` is already borrowed incompatibly (by another live query, a
    /// [`World::get`] guard, or twice by `Q` itself).
    pub fn query<Q: QueryData>(&self) -> Query<'_, Q> {
        Query::new(self)
    }

    /// A query with filters, e.g. `world.query_filtered::<&Health, (With<Bot>, Without<Dead>)>()`.
    ///
    /// # Panics
    ///
    /// As [`World::query`].
    pub fn query_filtered<Q: QueryData, F: QueryFilter>(&self) -> Query<'_, Q, F> {
        Query::new(self)
    }
}

#[cfg(test)]
mod tests {
    use super::{With, Without};
    use crate::entity::Entity;
    use crate::name::Name;
    use crate::test_util::{Health, Position, Tag, Velocity};
    use crate::world::World;

    /// Five entities spawned out of index order of their components.
    fn world() -> (World, Vec<Entity>) {
        let mut world = World::new();
        let mut entities = Vec::new();
        for i in 0..5 {
            entities.push(world.spawn(Position::new(i as f32, 0.0)).expect("spawn"));
        }
        // Insert components in reverse order: iteration must still follow entity order.
        for &i in &[4, 2, 0] {
            world
                .insert(entities[i], Velocity::new(1.0, i as f32))
                .expect("insert");
        }
        world.insert(entities[3], Tag).expect("insert");
        world.insert(entities[2], Tag).expect("insert");
        (world, entities)
    }

    #[test]
    fn results_follow_entity_order() {
        let (world, e) = world();
        let mut query = world.query::<(&Position, &Velocity)>();
        let found: Vec<(Entity, f32)> =
            query.iter().map(|(entity, (p, _))| (entity, p.x)).collect();
        assert_eq!(found, [(e[0], 0.0), (e[2], 2.0), (e[4], 4.0)]);
        assert_eq!(query.count(), 3);
    }

    #[test]
    fn mutation_through_the_query_is_visible_afterwards() {
        let (world, e) = world();
        for (_, (position, velocity)) in &mut world.query::<(&mut Position, &Velocity)>() {
            position.x += velocity.x;
            position.y += velocity.y;
        }
        let positions: Vec<(f32, f32)> = world
            .query::<&Position>()
            .iter()
            .map(|(_, p)| (p.x, p.y))
            .collect();
        assert_eq!(
            positions,
            [(1.0, 0.0), (1.0, 0.0), (3.0, 2.0), (3.0, 0.0), (5.0, 4.0)]
        );
        assert_eq!(world.get::<Position>(e[4]).map(|p| p.y), Some(4.0));
    }

    #[test]
    fn filters_and_optional_components() {
        let (world, e) = world();
        let with_tag = world.query_filtered::<&Position, With<Tag>>().entities();
        assert_eq!(with_tag, [e[2], e[3]]);
        let untagged_moving = world.query_filtered::<&Velocity, Without<Tag>>().entities();
        assert_eq!(untagged_moving, [e[0], e[4]]);
        let both = world
            .query_filtered::<&Position, (With<Velocity>, With<Tag>)>()
            .entities();
        assert_eq!(both, [e[2]]);

        let mut optional = world.query::<(&Position, Option<&Velocity>)>();
        let speeds: Vec<Option<f32>> = optional.iter().map(|(_, (_, v))| v.map(|v| v.y)).collect();
        assert_eq!(speeds, [Some(0.0), None, Some(2.0), None, Some(4.0)]);
        drop(optional);

        let mut writes = world.query::<(&Position, Option<&mut Velocity>)>();
        for (_, (_, velocity)) in &mut writes {
            if let Some(velocity) = velocity {
                velocity.x = 9.0;
            }
        }
        drop(writes);
        let xs: Vec<f32> = world
            .query::<&Velocity>()
            .iter()
            .map(|(_, v)| v.x)
            .collect();
        assert_eq!(xs, [9.0, 9.0, 9.0]);
    }

    #[test]
    fn missing_storage_matches_nothing_or_everything() {
        let (world, e) = world();
        assert_eq!(world.query::<&Health>().count(), 0);
        assert_eq!(world.query::<(&Position, &Health)>().count(), 0);
        assert_eq!(world.query_filtered::<&Position, With<Health>>().count(), 0);
        assert_eq!(
            world.query_filtered::<&Position, Without<Health>>().count(),
            5
        );
        let all = world.query::<Option<&Health>>().entities();
        assert_eq!(all, e, "only optional items: every live entity");
    }

    #[test]
    fn get_gives_random_access_with_filters() {
        let (mut world, e) = world();
        let mut query = world.query_filtered::<&mut Velocity, Without<Tag>>();
        assert!(query.get(e[2]).is_none(), "tagged");
        assert!(query.get(e[1]).is_none(), "no velocity");
        query.get(e[4]).expect("matches").x = 7.0;
        drop(query);
        assert_eq!(world.get::<Velocity>(e[4]).map(|v| v.x), Some(7.0));
        world.despawn(e[4]);
        assert!(world.query::<&Velocity>().get(e[4]).is_none(), "dead");
    }

    #[test]
    fn two_queries_over_disjoint_components_coexist() {
        let (mut world, e) = world();
        world.insert(e[0], Health::new(10)).expect("insert");
        world.insert(e[2], Health::new(20)).expect("insert");
        let mut movers = world.query::<(&Velocity, &Position)>();
        let mut healths = world.query::<&mut Health>();
        for (entity, (velocity, _)) in &mut movers {
            if let Some(health) = healths.get(entity) {
                health.current -= velocity.y as i32;
            }
        }
        drop((movers, healths));
        assert_eq!(world.get::<Health>(e[2]).map(|h| h.current), Some(18));
        // Reads of the same component from two queries are fine too.
        let _a = world.query::<&Position>();
        let _b = world.query::<(&Position, &Velocity)>();
    }

    #[test]
    #[should_panic(
        expected = "query &mut Position cannot write component `Position`: it is already borrowed"
    )]
    fn conflicting_queries_panic_naming_the_component() {
        let (world, _) = world();
        let _reader = world.query::<(&Position, &Velocity)>();
        let _writer = world.query::<&mut Position>();
    }

    #[test]
    #[should_panic(expected = "query (&Velocity, &mut Velocity) cannot write component `Velocity`")]
    fn a_query_cannot_borrow_the_same_component_twice() {
        let (world, _) = world();
        let _ = world.query::<(&Velocity, &mut Velocity)>();
    }

    #[test]
    #[should_panic(expected = "query &Position with (With<Tag>) cannot read component `Position`")]
    fn filtered_query_conflicts_mention_the_filters() {
        let (world, _) = world();
        let _writer = world.query::<&mut Position>();
        let _reader = world.query_filtered::<&Position, With<Tag>>();
    }

    #[test]
    fn filters_never_borrow_values() {
        let (world, _) = world();
        let mut writer = world.query::<&mut Tag>();
        // `With<Tag>` only reads presence, so it works while Tag is mutably borrowed.
        let tagged = world.query_filtered::<&Position, With<Tag>>().count();
        assert_eq!(tagged, 2);
        assert_eq!(writer.count(), 2);
    }

    #[test]
    fn names_can_be_read_by_queries() {
        let mut world = World::new();
        let bot = world
            .spawn((Name::new("bot"), Health::new(1)))
            .expect("spawn");
        let names: Vec<(Entity, String)> = world
            .query::<&Name>()
            .iter()
            .map(|(entity, name)| (entity, name.as_str().to_owned()))
            .collect();
        assert_eq!(names, [(bot, "bot".to_owned())]);
    }
}
