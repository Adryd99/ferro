//! Simulation time: ticks and tick rate (design §4: fixed ticks, default 128 Hz).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Index of a simulation tick, starting at 0.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(transparent)]
pub struct Tick(pub u64);

impl Tick {
    /// The tick after this one.
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// Simulation ticks per second.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "u32", into = "u32")]
pub struct TickRate(u32);

/// A tick rate of zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("tick rate must be at least 1 Hz")]
pub struct TickRateError;

impl TickRate {
    /// 128 Hz, the default (design §4).
    pub const DEFAULT: Self = Self(128);

    /// A rate of `hz` ticks per second.
    pub fn new(hz: u32) -> Result<Self, TickRateError> {
        if hz == 0 {
            Err(TickRateError)
        } else {
            Ok(Self(hz))
        }
    }

    /// Ticks per second.
    pub fn hz(self) -> u32 {
        self.0
    }

    /// Duration of one tick in seconds, as used by the simulation.
    pub fn dt(self) -> f32 {
        1.0 / self.0 as f32
    }

    /// Duration of one tick in seconds with full precision (for the real-time loop only).
    pub fn dt_f64(self) -> f64 {
        1.0 / f64::from(self.0)
    }
}

impl Default for TickRate {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TryFrom<u32> for TickRate {
    type Error = TickRateError;

    fn try_from(hz: u32) -> Result<Self, Self::Error> {
        Self::new(hz)
    }
}

impl From<TickRate> for u32 {
    fn from(rate: TickRate) -> Self {
        rate.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Tick, TickRate};

    #[test]
    fn rates_and_ticks() {
        assert_eq!(TickRate::default().hz(), 128);
        assert!((TickRate::DEFAULT.dt() - 0.007_812_5).abs() < 1e-9);
        assert!(TickRate::new(0).is_err());
        assert_eq!(Tick(41).next(), Tick(42));
        assert_eq!(serde_json::to_string(&Tick(7)).expect("json"), "7");
        assert!(serde_json::from_str::<TickRate>("0").is_err());
        assert_eq!(
            serde_json::from_str::<TickRate>("64").expect("json").hz(),
            64
        );
    }
}
