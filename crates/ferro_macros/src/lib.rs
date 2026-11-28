//! Derive macros for Ferro (Component and friends); the generated code refers to `ferro_ecs`.
//!
//! Use them through `ferro_ecs`, which re-exports them next to the traits they implement:
//!
//! ```text
//! use ferro_ecs::{Component, Event, Resource};
//!
//! #[derive(Component)]
//! struct Health { current: i32 }
//!
//! #[derive(Component)]
//! #[component(name = "BotBrain")]
//! struct Brain { reaction_ms: u32 }
//!
//! #[derive(Event)]
//! struct Kill {
//!     #[event(entity)] victim: ferro_ecs::Entity,
//!     #[event(by)] killer: ferro_ecs::Entity,
//! }
//! ```
//!
//! The name defaults to the type name and must match `[A-Za-z_][A-Za-z0-9_]*`, because it is
//! used in paths such as `Health.current` (ADR-0010). Derived components are mutable
//! (`type Mutability = ferro_ecs::Mutable`).

mod expand;

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

use crate::expand::Kind;

/// Derives `ferro_ecs::Component`; the name is the type name or `#[component(name = "...")]`.
#[proc_macro_derive(Component, attributes(component))]
pub fn derive_component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand::derive(Kind::Component, &input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `ferro_ecs::Resource`; the name is the type name or `#[resource(name = "...")]`.
#[proc_macro_derive(Resource, attributes(resource))]
pub fn derive_resource(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand::derive(Kind::Resource, &input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `ferro_ecs::Event`; the name is the type name or `#[event(name = "...")]`. A field
/// marked `#[event(entity)]` is the entity the event is about and one marked `#[event(by)]`
/// the entity that caused it (each an `Entity` or `Option<Entity>`); the event log writes
/// both with their names.
#[proc_macro_derive(Event, attributes(event))]
pub fn derive_event(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand::derive(Kind::Event, &input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
