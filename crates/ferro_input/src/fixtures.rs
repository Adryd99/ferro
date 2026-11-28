//! Test data shared by the unit tests.

use crate::bindings::Bindings;

/// The sample bindings file (`tests/data/bindings.ron`), also used by the integration tests.
pub(crate) const BINDINGS: &str = include_str!("../tests/data/bindings.ron");

/// The sample bindings, validated.
pub(crate) fn bindings() -> Bindings {
    Bindings::from_ron(BINDINGS, "tests/data/bindings.ron").expect("the fixture is valid")
}
