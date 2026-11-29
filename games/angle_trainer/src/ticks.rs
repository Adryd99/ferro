//! Durations of the trainer's content, written in milliseconds, as ticks of the simulation.

use ferro_core::{Tick, TickRate};

/// The ticks that last at least `ms` milliseconds at `rate`: `ceil(ms × Hz / 1000)`, so 250 ms
/// are 32 ticks at 128 Hz and 220 ms are 29 (ADR-0171).
pub fn ticks_for_ms(ms: u32, rate: TickRate) -> u32 {
    let ticks = (u64::from(ms) * u64::from(rate.hz())).div_ceil(1000);
    u32::try_from(ticks).unwrap_or(u32::MAX)
}

/// The tick `ticks` after `tick`.
pub fn after(tick: Tick, ticks: u32) -> Tick {
    Tick(tick.0.saturating_add(u64::from(ticks)))
}

#[cfg(test)]
mod tests {
    use ferro_core::{Tick, TickRate};

    use super::{after, ticks_for_ms};

    #[test]
    fn milliseconds_round_up_to_whole_ticks() {
        let rate = TickRate::DEFAULT;
        assert_eq!(rate.hz(), 128);
        assert_eq!(ticks_for_ms(250, rate), 32, "exactly 32 ticks");
        assert_eq!(ticks_for_ms(220, rate), 29, "28.16 ticks round up");
        assert_eq!(ticks_for_ms(0, rate), 0);
        assert_eq!(ticks_for_ms(1, rate), 1);
        assert_eq!(ticks_for_ms(1000, TickRate::new(64).expect("rate")), 64);
        assert_eq!(ticks_for_ms(u32::MAX, rate), 549_755_814);
        assert_eq!(after(Tick(10), 5), Tick(15));
        assert_eq!(after(Tick(u64::MAX), 5), Tick(u64::MAX));
    }
}
