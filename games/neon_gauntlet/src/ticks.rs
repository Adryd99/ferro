//! Fixed-step tick conversions shared across Neon Gauntlet systems.

use ferro_core::{Tick, TickRate};

/// Whole ticks covering `ms` milliseconds at `rate`, rounded up (`0` stays `0`).
pub fn ticks_for_ms(ms: u32, rate: TickRate) -> u32 {
    if ms == 0 {
        return 0;
    }
    let numerator = u64::from(ms) * u64::from(rate.hz());
    let ticks = numerator.div_ceil(1000);
    u32::try_from(ticks).unwrap_or(u32::MAX)
}

/// The tick `offset` ticks after `now`, saturating on overflow.
pub const fn after(now: Tick, offset: u32) -> Tick {
    Tick(now.0.saturating_add(offset as u64))
}

/// Seconds elapsed between `start` and `end`, or `0.0` if `end <= start`.
pub fn elapsed_secs(start: Tick, end: Tick, rate: TickRate) -> f32 {
    let ticks = end.0.saturating_sub(start.0);
    (ticks as f64 / f64::from(rate.hz())) as f32
}

/// Seconds remaining from `now` until `target`, clamped at `0.0`.
pub fn remaining_secs(now: Tick, target: Tick, rate: TickRate) -> f32 {
    elapsed_secs(now, target, rate)
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::{after, elapsed_secs, remaining_secs, ticks_for_ms};

    #[test]
    fn tick_math_is_exact_at_128_hz() {
        let rate = TickRate::DEFAULT;
        assert_eq!(ticks_for_ms(0, rate), 0);
        assert_eq!(ticks_for_ms(1000, rate), 128);
        assert_eq!(ticks_for_ms(500, rate), 64);
        assert_eq!(after(Tick(10), 5), Tick(15));
        assert!((elapsed_secs(Tick(0), Tick(128), rate) - 1.0).abs() < 1e-6);
        assert_eq!(remaining_secs(Tick(20), Tick(10), rate), 0.0);
    }
}
