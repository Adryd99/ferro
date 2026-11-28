//! Demo scenes written in code, run by `ferro sim builtin:<name>` and by the determinism
//! tests until scene files arrive (M2). They exist to exercise the loop, not as game logic:
//! the module is hidden from the documentation and the demo's components, resources and
//! events are private, so no game can build on them (ADR-0014).

pub mod arena;

use crate::scene::BuiltinScene;

/// `builtin:empty`: no entities and no systems, the cost of the loop alone.
pub const EMPTY: BuiltinScene = BuiltinScene {
    name: "empty",
    description: "no entities and no systems: the cost of the loop alone",
    setup: |_| {},
};

/// Every demo scene, by name.
pub const SCENES: [BuiltinScene; 2] = [arena::SCENE, EMPTY];
