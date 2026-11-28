//! Simulation time as seen by systems (design §4): the tick being simulated and the fixed step.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::tick::{Tick, TickRate};

/// The simulation clock (an ECS resource). Systems read time only from here, never from the
/// real clock: one tick always lasts exactly [`SimTime::dt`] seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimTime {
    /// Index of the tick being simulated: 0 during the first tick; the app advances it after
    /// the last phase of every tick, so after N ticks it is N.
    pub tick: Tick,
    /// Fixed tick rate of the simulation.
    pub rate: TickRate,
}

impl SimTime {
    /// A clock at tick 0 running at `rate`.
    pub fn new(rate: TickRate) -> Self {
        Self {
            tick: Tick(0),
            rate,
        }
    }

    /// Duration of one tick in seconds (the fixed step used by the systems).
    pub fn dt(&self) -> f32 {
        self.rate.dt()
    }

    /// Simulated seconds elapsed before the current tick (`tick / rate`).
    pub fn elapsed_secs(&self) -> f64 {
        self.tick.0 as f64 / f64::from(self.rate.hz())
    }

    /// Moves to the next tick.
    pub fn advance(&mut self) {
        self.tick = self.tick.next();
    }
}

#[cfg(test)]
mod tests {
    use super::SimTime;
    use crate::tick::{Tick, TickRate};

    #[test]
    fn advances_one_fixed_step_at_a_time() {
        let mut time = SimTime::new(TickRate::new(64).expect("valid rate"));
        assert_eq!(time.tick, Tick(0));
        assert_eq!(time.elapsed_secs(), 0.0);
        for _ in 0..128 {
            time.advance();
        }
        assert_eq!(time.tick, Tick(128));
        assert_eq!(time.elapsed_secs(), 2.0);
        assert!((time.dt() - 1.0 / 64.0).abs() < 1e-9);
        assert_eq!(SimTime::default().rate, TickRate::DEFAULT);
    }

    #[test]
    fn serializes_as_tick_and_rate() {
        let time = SimTime {
            tick: Tick(5),
            rate: TickRate::DEFAULT,
        };
        let json = serde_json::to_value(time).expect("serialize");
        assert_eq!(json, serde_json::json!({"tick": 5, "rate": 128}));
        assert_eq!(
            serde_json::from_value::<SimTime>(json).expect("deserialize"),
            time
        );
        assert!(serde_json::from_str::<SimTime>(r#"{"tick":1,"rate":0}"#).is_err());
    }
}
