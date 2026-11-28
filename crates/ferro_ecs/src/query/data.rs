//! What a query fetches: `&T`, `&mut T`, `Option<&T>`, `Option<&mut T>` and tuples, with the
//! column borrows and the per-iteration cursors behind them.

use std::any::TypeId;
use std::cell::{Ref, RefMut};
use std::slice;

use super::sealed;
use crate::component::{Component, Mutable};
use crate::entity::Entity;
use crate::storage::{AbsentBorrow, SparseIndex};
use crate::world::World;

/// What a query fetches for each entity: `&T`, `&mut T`, `Option<&T>`, `Option<&mut T>`, or a
/// tuple of those (up to 8). Implemented by `ferro_ecs` only; `&mut T` needs a mutable
/// component ([`Mutable`]), so `&mut Name` is rejected by the type checker.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be fetched by a query",
    label = "not a query element",
    note = "query elements are `&T`, `&mut T`, `Option<&T>` and `Option<&mut T>` of components, \
            or tuples of them (up to 8)"
)]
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

/// Shared borrow of one component type, held by a query: the values of its column or, for a
/// type no entity ever had, a placeholder borrow that only takes part in conflict detection.
pub struct ReadColumn<'w, T> {
    column: Option<(&'w SparseIndex, Ref<'w, Vec<T>>)>,
    _absent: Option<AbsentBorrow<'w>>,
}

/// Exclusive borrow of one component type, held by a query (a placeholder borrow for a type
/// no entity ever had).
pub struct WriteColumn<'w, T> {
    column: Option<(&'w SparseIndex, RefMut<'w, Vec<T>>)>,
    _absent: Option<AbsentBorrow<'w>>,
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

/// Panics for a borrow conflict, naming the query and the component.
fn conflict(query: &str, component: &str, access: &str) -> ! {
    panic!(
        "query {query} cannot {access} component `{component}`: it is already borrowed by \
         another live query, by this same query or by a World::get guard; drop the other \
         borrow first or merge the queries"
    )
}

impl<'w, T: Component> ReadColumn<'w, T> {
    /// Borrows the values of `T` (or its placeholder); panics on a conflicting borrow.
    fn acquire(world: &'w World, query: &dyn Fn() -> String) -> Self {
        match world.column::<T>() {
            Some(column) => match column.values.try_borrow() {
                Ok(values) => Self {
                    column: Some((&column.index, values)),
                    _absent: None,
                },
                Err(_) => conflict(&query(), T::NAME, "read"),
            },
            None => match world.columns.absent().read(TypeId::of::<T>()) {
                Some(borrow) => Self {
                    column: None,
                    _absent: Some(borrow),
                },
                None => conflict(&query(), T::NAME, "read"),
            },
        }
    }

    /// The sparse index of the column, if the type has one.
    fn index(&self) -> Option<&'w SparseIndex> {
        self.column.as_ref().map(|(index, _)| *index)
    }

    fn fetch(&self) -> Option<ReadFetch<'_, T>> {
        self.column.as_ref().map(|(index, values)| ReadFetch {
            index,
            values: values.as_slice(),
        })
    }

    fn get(&self, entity: Entity) -> Option<&T> {
        let (index, values) = self.column.as_ref()?;
        values.get(index.row(entity)?)
    }
}

impl<'w, T: Component> WriteColumn<'w, T> {
    /// Borrows the values of `T` (or its placeholder) exclusively; panics on a conflicting
    /// borrow.
    fn acquire(world: &'w World, query: &dyn Fn() -> String) -> Self {
        match world.column::<T>() {
            Some(column) => match column.values.try_borrow_mut() {
                Ok(values) => Self {
                    column: Some((&column.index, values)),
                    _absent: None,
                },
                Err(_) => conflict(&query(), T::NAME, "write"),
            },
            None => match world.columns.absent().write(TypeId::of::<T>()) {
                Some(borrow) => Self {
                    column: None,
                    _absent: Some(borrow),
                },
                None => conflict(&query(), T::NAME, "write"),
            },
        }
    }

    /// The sparse index of the column, if the type has one.
    fn index(&self) -> Option<&'w SparseIndex> {
        self.column.as_ref().map(|(index, _)| *index)
    }

    fn fetch(&mut self) -> Option<WriteFetch<'_, T>> {
        self.column.as_mut().map(|(index, values)| WriteFetch {
            index,
            values: values.iter_mut(),
            next_row: 0,
        })
    }

    fn get(&mut self, entity: Entity) -> Option<&mut T> {
        let (index, values) = self.column.as_mut()?;
        let row = index.row(entity)?;
        values.get_mut(row)
    }
}

/// Pushes `index` as a required column; false (no match) if the type has no column.
fn require<'w>(index: Option<&'w SparseIndex>, out: &mut Vec<&'w SparseIndex>) -> bool {
    match index {
        Some(index) => {
            out.push(index);
            true
        }
        None => false,
    }
}

impl<T: Component> sealed::Sealed for &T {}
impl<T: Component> sealed::Sealed for &mut T {}
impl<T: Component> sealed::Sealed for Option<&T> {}
impl<T: Component> sealed::Sealed for Option<&mut T> {}

impl<T: Component> QueryData for &T {
    type State<'w> = ReadColumn<'w, T>;
    type Fetch<'s> = Option<ReadFetch<'s, T>>;
    type Item<'s> = &'s T;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        ReadColumn::acquire(world, query)
    }

    fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool {
        require(state.index(), out)
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.fetch()
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<&'s T> {
        fetch.as_ref()?.item(entity)
    }

    fn get<'s, 'w: 's>(state: &'s mut Self::State<'w>, entity: Entity) -> Option<&'s T> {
        state.get(entity)
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("&{}", T::NAME));
    }
}

impl<T: Component<Mutability = Mutable>> QueryData for &mut T {
    type State<'w> = WriteColumn<'w, T>;
    type Fetch<'s> = Option<WriteFetch<'s, T>>;
    type Item<'s> = &'s mut T;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        WriteColumn::acquire(world, query)
    }

    fn required<'w>(state: &Self::State<'w>, out: &mut Vec<&'w SparseIndex>) -> bool {
        require(state.index(), out)
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.fetch()
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<&'s mut T> {
        fetch.as_mut()?.next(entity)
    }

    fn get<'s, 'w: 's>(state: &'s mut Self::State<'w>, entity: Entity) -> Option<&'s mut T> {
        state.get(entity)
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("&mut {}", T::NAME));
    }
}

impl<T: Component> QueryData for Option<&T> {
    type State<'w> = ReadColumn<'w, T>;
    type Fetch<'s> = Option<ReadFetch<'s, T>>;
    type Item<'s> = Option<&'s T>;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        ReadColumn::acquire(world, query)
    }

    fn required<'w>(_: &Self::State<'w>, _: &mut Vec<&'w SparseIndex>) -> bool {
        true
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.fetch()
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<Option<&'s T>> {
        Some(fetch.as_ref().and_then(|fetch| fetch.item(entity)))
    }

    fn get<'s, 'w: 's>(state: &'s mut Self::State<'w>, entity: Entity) -> Option<Option<&'s T>> {
        Some(state.get(entity))
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("Option<&{}>", T::NAME));
    }
}

impl<T: Component<Mutability = Mutable>> QueryData for Option<&mut T> {
    type State<'w> = WriteColumn<'w, T>;
    type Fetch<'s> = Option<WriteFetch<'s, T>>;
    type Item<'s> = Option<&'s mut T>;

    fn acquire<'w>(world: &'w World, query: &dyn Fn() -> String) -> Self::State<'w> {
        WriteColumn::acquire(world, query)
    }

    fn required<'w>(_: &Self::State<'w>, _: &mut Vec<&'w SparseIndex>) -> bool {
        true
    }

    fn fetch<'s, 'w: 's>(state: &'s mut Self::State<'w>) -> Self::Fetch<'s> {
        state.fetch()
    }

    fn item<'s>(fetch: &mut Self::Fetch<'s>, entity: Entity) -> Option<Option<&'s mut T>> {
        Some(fetch.as_mut().and_then(|fetch| fetch.next(entity)))
    }

    fn get<'s, 'w: 's>(
        state: &'s mut Self::State<'w>,
        entity: Entity,
    ) -> Option<Option<&'s mut T>> {
        Some(state.get(entity))
    }

    fn describe(out: &mut Vec<String>) {
        out.push(format!("Option<&mut {}>", T::NAME));
    }
}

macro_rules! tuple_data {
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
    };
}

tuple_data!(A);
tuple_data!(A, B);
tuple_data!(A, B, C);
tuple_data!(A, B, C, D);
tuple_data!(A, B, C, D, E);
tuple_data!(A, B, C, D, E, F);
tuple_data!(A, B, C, D, E, F, G);
tuple_data!(A, B, C, D, E, F, G, H);
