//! Bundles: one component or a tuple of bundles, inserted together by `spawn`, `insert_bundle`
//! and the command buffer.
//!
//! The methods of [`Bundle`] are implementation details: `insert_into` skips the checks that
//! `spawn` and `insert_bundle` make (live entity, valid and unique names), so it takes a
//! [`Sealed`] token that only this crate can create.

use crate::component::Component;
use crate::entity::Entity;
use crate::error::EcsError;
use crate::world::World;

/// Proof that a call comes from inside `ferro_ecs`; nothing outside the crate can create one
/// (or even name the type).
pub struct Sealed(());

impl Sealed {
    /// The token, for the world's own insertions.
    pub(crate) const fn new() -> Self {
        Self(())
    }
}

/// A set of components inserted together: any [`Component`], `()` or a tuple of bundles (up
/// to 12 elements, nestable). Pass bundles to [`World::spawn`], [`World::insert_bundle`] or the
/// command buffer; their methods cannot be called from outside `ferro_ecs`:
///
/// ```compile_fail
/// # use ferro_ecs::{Bundle, Entity, Name, World};
/// let mut world = World::new();
/// // The token that would allow writing to a dead entity without checks is unreachable.
/// Name::new("x").insert_into(&mut world, Entity::from_raw(5, 0), ferro_ecs::bundle::Sealed);
/// ```
pub trait Bundle: Send + Sync + 'static {
    /// Checks that inserting the bundle on `entity` (`None` for a new entity) would succeed:
    /// names must follow the naming rule and be unused by other entities.
    #[doc(hidden)]
    fn check(&self, world: &World, entity: Option<Entity>) -> Result<(), EcsError>;

    /// Inserts every component on `entity`, which is alive and passed [`Bundle::check`].
    #[doc(hidden)]
    fn insert_into(self, world: &mut World, entity: Entity, token: Sealed);

    /// Appends the component names, in order (for messages).
    #[doc(hidden)]
    fn component_names(names: &mut Vec<&'static str>);
}

impl<C: Component> Bundle for C {
    fn check(&self, world: &World, entity: Option<Entity>) -> Result<(), EcsError> {
        world.check_component(self, entity)
    }

    fn insert_into(self, world: &mut World, entity: Entity, _: Sealed) {
        world.insert_checked(entity, self);
    }

    fn component_names(names: &mut Vec<&'static str>) {
        names.push(C::NAME);
    }
}

impl Bundle for () {
    fn check(&self, _: &World, _: Option<Entity>) -> Result<(), EcsError> {
        Ok(())
    }

    fn insert_into(self, _: &mut World, _: Entity, _: Sealed) {}

    fn component_names(_: &mut Vec<&'static str>) {}
}

macro_rules! tuple_bundle {
    ($($name:ident),+) => {
        impl<$($name: Bundle),+> Bundle for ($($name,)+) {
            fn check(&self, world: &World, entity: Option<Entity>) -> Result<(), EcsError> {
                #[allow(non_snake_case)]
                let ($($name,)+) = self;
                $($name.check(world, entity)?;)+
                Ok(())
            }

            fn insert_into(self, world: &mut World, entity: Entity, _: Sealed) {
                #[allow(non_snake_case)]
                let ($($name,)+) = self;
                $($name.insert_into(world, entity, Sealed::new());)+
            }

            fn component_names(names: &mut Vec<&'static str>) {
                $($name::component_names(names);)+
            }
        }
    };
}

tuple_bundle!(A);
tuple_bundle!(A, B);
tuple_bundle!(A, B, C);
tuple_bundle!(A, B, C, D);
tuple_bundle!(A, B, C, D, E);
tuple_bundle!(A, B, C, D, E, F);
tuple_bundle!(A, B, C, D, E, F, G);
tuple_bundle!(A, B, C, D, E, F, G, H);
tuple_bundle!(A, B, C, D, E, F, G, H, I);
tuple_bundle!(A, B, C, D, E, F, G, H, I, J);
tuple_bundle!(A, B, C, D, E, F, G, H, I, J, K);
tuple_bundle!(A, B, C, D, E, F, G, H, I, J, K, L);

/// `(A, B, C)`: the component names of a bundle, for messages.
pub(crate) fn describe<B: Bundle>() -> String {
    let mut names = Vec::new();
    B::component_names(&mut names);
    format!("({})", names.join(", "))
}
