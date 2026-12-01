//! Deterministic tick/millisecond conversions for Blackout.

use ferro_core::{Tick, TickRate};

/// Whole ticks covering `ms` milliseconds at `rate`, rounded up.
pub fn ticks_for_ms(ms: u32, rate: TickRate) -> u32 {
    if ms == 0 {
        return 0;
    }
    let ticks = (u64::from(ms) * u64::from(rate.hz())).div_ceil(1000);
    u32::try_from(ticks).unwrap_or(u32::MAX)
}

/// Tick `offset` ticks after `now`, saturating.
pub const fn after(now: Tick, offset: u32) -> Tick {
    Tick(now.0.saturating_add(offset as u64))
}

/// Seconds elapsed between `start` and `end`.
pub fn elapsed_secs(start: Tick, end: Tick, rate: TickRate) -> f32 {
    let ticks = end.0.saturating_sub(start.0);
    (ticks as f64 / f64::from(rate.hz())) as f32
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::{after, elapsed_secs, ticks_for_ms};

    #[test]
    fn blackout_tick_math_is_exact() {
        let rate = TickRate::DEFAULT;
        assert_eq!(ticks_for_ms(1000, rate), 128);
        assert_eq!(after(Tick(12), 16), Tick(28));
        assert!((elapsed_secs(Tick(0), Tick(256), rate) - 2.0).abs() < 1e-6);
    }
}
