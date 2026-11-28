//! Which entities a query keeps: `With<T>`, `Without<T>`, `()` and tuples. Filters only check
//! presence in the sparse indices and never borrow component values.

use std::marker::PhantomData;

use super::sealed;
use crate::component::Component;
use crate::entity::Entity;
use crate::storage::SparseIndex;
use crate::world::World;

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

impl<T: Component> sealed::Sealed for With<T> {}
impl<T: Component> sealed::Sealed for Without<T> {}
impl sealed::Sealed for () {}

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

macro_rules! tuple_filter {
    ($($name:ident),+) => {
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

tuple_filter!(A);
tuple_filter!(A, B);
tuple_filter!(A, B, C);
tuple_filter!(A, B, C, D);
tuple_filter!(A, B, C, D, E);
tuple_filter!(A, B, C, D, E, F);
tuple_filter!(A, B, C, D, E, F, G);
tuple_filter!(A, B, C, D, E, F, G, H);
