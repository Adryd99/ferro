//! Test data shared by the unit tests.

use crate::bindings::Bindings;
use crate::sensitivity::Sensitivity;
use crate::view::LookSettings;

/// The sample bindings file (`tests/data/bindings.ron`), also used by the integration tests.
pub(crate) const BINDINGS: &str = include_str!("../tests/data/bindings.ron");

/// The sample bindings, validated.
pub(crate) fn bindings() -> Bindings {
    Bindings::from_ron(BINDINGS, "tests/data/bindings.ron").expect("the fixture is valid")
}

/// Look settings of the test sessions: 0.028° per count (the turn speed of Valorant 0.4),
/// default inversion and pitch limit.
pub(crate) fn look() -> LookSettings {
    LookSettings::new(Sensitivity::from_degrees_per_count(0.028).expect("valid"))
}
