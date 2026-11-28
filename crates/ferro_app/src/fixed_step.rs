//! Fixed-step driver for a real-time loop (design §4, ADR-0013): turns the real time of each
//! frame into a number of ticks to run and an interpolation factor. Pure logic: it never
//! reads a clock, the loop passes it the frame time.

use std::time::Duration;

use ferro_core::TickRate;

/// One tick, in accumulator units (nanoseconds × Hz): exact at every tick rate.
const TICK: u128 = 1_000_000_000;

/// What to do in one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameSteps {
    /// Ticks to run now (at most the catch-up limit).
    pub ticks: u32,
    /// Whole ticks of time thrown away because they exceeded the limit (the simulation is
    /// running slower than real time).
    pub dropped: u64,
}

/// Accumulator of a fixed-step loop.
///
/// Time is accumulated in nanoseconds × Hz, so a tick is exactly 10⁹ units whatever the tick
/// rate: no drift, and the number of ticks for a given total time is exact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedStep {
    rate: TickRate,
    max_catch_up: u32,
    accumulator: u128,
}

impl FixedStep {
    /// Default maximum number of ticks per frame: 8, i.e. 62.5 ms at 128 Hz.
    pub const DEFAULT_MAX_CATCH_UP: u32 = 8;

    /// A driver at `rate` running at most `max_catch_up` ticks per frame (at least 1).
    pub fn new(rate: TickRate, max_catch_up: u32) -> Self {
        Self {
            rate,
            max_catch_up: max_catch_up.max(1),
            accumulator: 0,
        }
    }

    /// The tick rate.
    pub fn rate(&self) -> TickRate {
        self.rate
    }

    /// The maximum number of ticks per frame.
    pub fn max_catch_up(&self) -> u32 {
        self.max_catch_up
    }

    /// Adds the real time of a frame and returns how many ticks to run now. Whole ticks beyond
    /// the catch-up limit are dropped; the fraction of a tick is kept for the next frame.
    pub fn advance(&mut self, frame_time: Duration) -> FrameSteps {
        let added = frame_time
            .as_nanos()
            .saturating_mul(u128::from(self.rate.hz()));
        self.accumulator = self.accumulator.saturating_add(added);
        let due = self.accumulator / TICK;
        self.accumulator %= TICK;
        let limit = u128::from(self.max_catch_up);
        if due > limit {
            FrameSteps {
                ticks: self.max_catch_up,
                dropped: u64::try_from(due - limit).unwrap_or(u64::MAX),
            }
        } else {
            FrameSteps {
                ticks: u32::try_from(due).unwrap_or(self.max_catch_up),
                dropped: 0,
            }
        }
    }

    /// Interpolation factor in `[0, 1)`: the fraction of a tick accumulated after the last
    /// tick, to blend the previous and the current state when rendering.
    pub fn alpha(&self) -> f32 {
        let alpha = (self.accumulator as f64 / TICK as f64) as f32;
        if alpha < 1.0 {
            alpha
        } else {
            1.0f32.next_down()
        }
    }

    /// Forgets the accumulated time (after loading, a pause or a breakpoint).
    pub fn reset(&mut self) {
        self.accumulator = 0;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ferro_core::TickRate;

    use super::{FixedStep, FrameSteps};

    fn rate(hz: u32) -> TickRate {
        TickRate::new(hz).expect("valid rate")
    }

    #[test]
    fn whole_ticks_run_and_the_fraction_carries_over() {
        let mut step = FixedStep::new(rate(128), 8);
        // 1/128 s = 7.8125 ms exactly.
        assert_eq!(step.advance(Duration::from_micros(7_812)).ticks, 0);
        assert!((step.alpha() - 0.999_936).abs() < 1e-5, "{}", step.alpha());
        assert_eq!(step.advance(Duration::from_nanos(500)).ticks, 1);
        assert!(step.alpha() < 0.001);
        assert_eq!(
            step.advance(Duration::from_micros(15_625)),
            FrameSteps {
                ticks: 2,
                dropped: 0
            }
        );
    }

    #[test]
    fn no_drift_at_rates_that_do_not_divide_a_second() {
        // 60 Hz: 16.666… ms per tick. Sixty frames adding up to exactly one second (frame
        // times rounded to the nanosecond, as a real clock gives them) are exactly 60 ticks.
        let mut step = FixedStep::new(rate(60), 8);
        let mut ticks = 0;
        for i in 0..60 {
            let nanos = if i % 3 == 0 { 16_666_666 } else { 16_666_667 };
            ticks += step.advance(Duration::from_nanos(nanos)).ticks;
        }
        assert_eq!(ticks, 60);
        assert_eq!(step.alpha(), 0.0, "exactly one second accumulated");
    }

    #[test]
    fn catch_up_is_limited_and_the_excess_dropped() {
        let mut step = FixedStep::new(rate(128), 8);
        // A 100 ms hitch is 12.8 ticks: 8 run, 4 whole ticks dropped, 0.8 kept.
        let frame = step.advance(Duration::from_millis(100));
        assert_eq!(
            frame,
            FrameSteps {
                ticks: 8,
                dropped: 4
            }
        );
        assert!((step.alpha() - 0.8).abs() < 1e-6);
        // A ten-minute stall does not overflow anything.
        let frame = step.advance(Duration::from_secs(600));
        assert_eq!(frame.ticks, 8);
        assert_eq!(frame.dropped, 600 * 128 - 8);
    }

    #[test]
    fn reset_alpha_bounds_and_limits() {
        let mut step = FixedStep::new(rate(1), 0);
        assert_eq!(step.max_catch_up(), 1, "at least one tick per frame");
        assert_eq!(step.advance(Duration::from_nanos(999_999_999)).ticks, 0);
        assert!(step.alpha() < 1.0, "alpha stays below 1: {}", step.alpha());
        step.reset();
        assert_eq!(step.alpha(), 0.0);
        assert_eq!(step.rate().hz(), 1);
        assert_eq!(step.advance(Duration::ZERO), FrameSteps::default());
    }
}
