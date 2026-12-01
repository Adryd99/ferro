//! Deterministic tick/millisecond/second conversions for Kinetic Run speedrun timing.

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

/// Whole milliseconds elapsed between `start` and `end`.
pub fn elapsed_ms(start: Tick, end: Tick, rate: TickRate) -> u32 {
    let ticks = end.0.saturating_sub(start.0);
    let ms = (ticks * 1000) / u64::from(rate.hz());
    u32::try_from(ms).unwrap_or(u32::MAX)
}

/// Seconds represented by `ms` milliseconds.
pub fn ms_to_secs(ms: u32) -> f64 {
    f64::from(ms) / 1000.0
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::{after, elapsed_ms, ms_to_secs, ticks_for_ms};

    #[test]
    fn speedrun_timing_is_exact_at_128_hz() {
        let rate = TickRate::DEFAULT;
        assert_eq!(ticks_for_ms(1000, rate), 128);
        assert_eq!(after(Tick(5), 10), Tick(15));
        assert_eq!(elapsed_ms(Tick(0), Tick(128), rate), 1000);
        assert!((ms_to_secs(1500) - 1.5).abs() < 1e-9);
    }
}
