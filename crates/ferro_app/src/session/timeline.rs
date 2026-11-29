//! The clock of a session (ADR-0112): real time minus pauses, the app's fixed step, and the raw
//! events of every tick with their time inside it (ADR-0050). Pure logic: the caller passes
//! the clock.

use std::time::Duration;

use ferro_input::{RawEvent, RawInput};

use crate::fixed_step::FixedStep;

/// One tick in clock units (nanoseconds × Hz), as in [`FixedStep`]: exact at every tick rate.
const TICK: u128 = 1_000_000_000;

/// What one frame does to the simulation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameTicks {
    /// For each tick to run now, in order, the raw events of its interval: push them into the
    /// live accumulator right before that tick runs.
    pub ticks: Vec<Vec<RawEvent>>,
    /// Raw events after the last tick run: they belong to the open tick and are pushed after
    /// the ticks, so that the view follows their mouse motion right away.
    pub open: Vec<RawEvent>,
    /// Whole ticks of time thrown away by the catch-up limit (the oldest time of the frame).
    pub dropped: u64,
    /// Interpolation factor after the ticks: the elapsed fraction of the open tick.
    pub alpha: f32,
}

/// The game clock of a session and its fixed step.
///
/// The game clock is the real clock minus the time spent paused, starting at the first frame:
/// while paused nothing accumulates, so a pause never makes the loop catch up. Every frame
/// [`Timeline::frame`] says how many ticks are due and hands each one the events stamped
/// inside its interval, with `at` = the elapsed fraction of that interval.
#[derive(Debug, Clone)]
pub struct Timeline {
    step: FixedStep,
    hz: u128,
    /// Clock time of the first frame: the game clock starts there.
    origin: Option<Duration>,
    /// Clock time spent in finished pauses.
    paused_total: Duration,
    /// Clock time at which the current pause started.
    paused_since: Option<Duration>,
    /// Game time of the last frame.
    last: Duration,
    /// Game time at which the open tick started, in clock units.
    open: u128,
    /// Raw events not given to a tick yet, with their game time in clock units.
    pending: Vec<(u128, RawInput)>,
}

impl Timeline {
    /// A timeline driven by `step` (the app's tick rate and catch-up limit).
    pub fn new(step: FixedStep) -> Self {
        let hz = u128::from(step.rate().hz());
        Self {
            step,
            hz,
            origin: None,
            paused_total: Duration::ZERO,
            paused_since: None,
            last: Duration::ZERO,
            open: 0,
            pending: Vec::new(),
        }
    }

    /// The game time at the clock time `now`: zero before the first frame, frozen while
    /// paused.
    pub fn game_time(&self, now: Duration) -> Duration {
        let Some(origin) = self.origin else {
            return Duration::ZERO;
        };
        let pausing = self
            .paused_since
            .map_or(Duration::ZERO, |since| now.saturating_sub(since));
        now.saturating_sub(origin)
            .saturating_sub(self.paused_total)
            .saturating_sub(pausing)
    }

    /// Game time in clock units, never before the last frame (events are stamped in order).
    fn units(&self, now: Duration) -> u128 {
        let game = self.game_time(now).max(self.last);
        game.as_nanos().saturating_mul(self.hz)
    }

    /// Stamps the raw event `input` that arrived at the clock time `now`; the next
    /// [`Timeline::frame`] gives it to its tick.
    pub fn push(&mut self, now: Duration, input: RawInput) {
        let at = self.units(now);
        self.pending.push((at, input));
    }

    /// Stops the game clock at `now` (no effect if already paused). Before the first frame the
    /// clock has not started: the first frame then starts it stopped.
    pub fn pause(&mut self, now: Duration) {
        if self.paused_since.is_none() {
            self.paused_since = Some(now);
        }
    }

    /// Starts the game clock again at `now`: the paused time never counts (before the first
    /// frame there is no game time to keep).
    pub fn resume(&mut self, now: Duration) {
        if let Some(since) = self.paused_since.take()
            && self.origin.is_some()
        {
            self.paused_total += now.saturating_sub(since);
        }
    }

    /// Whether the game clock is stopped.
    pub fn is_paused(&self) -> bool {
        self.paused_since.is_some()
    }

    /// The interpolation factor now: the elapsed fraction of the open tick at the last frame.
    pub fn alpha(&self) -> f32 {
        self.step.alpha()
    }

    /// Starts a new simulation at the game time of `now` (the world was rebuilt at tick 0):
    /// the open tick starts now and the events not given to a tick yet are dropped.
    pub fn restart(&mut self, now: Duration) {
        self.step.reset();
        let game = if self.origin.is_some() {
            self.game_time(now).max(self.last)
        } else {
            Duration::ZERO
        };
        self.last = game;
        self.open = game.as_nanos().saturating_mul(self.hz);
        self.pending.clear();
    }

    /// The raw events not given to a tick yet, as events of the open tick, without moving the
    /// clock: the ticks a paused session steps (ADR-0210) see them as the next tick would.
    pub fn take_open(&mut self) -> Vec<RawEvent> {
        let open = self.open;
        self.pending
            .drain(..)
            .map(|(time, input)| RawEvent::new(fraction(time.saturating_sub(open)), input))
            .collect()
    }

    /// The frame at the clock time `now`: the ticks due since the last frame, each with the
    /// events of its interval, and the events of the open tick. The first frame starts the
    /// game clock (stopped, after a pause before it) and runs no tick.
    pub fn frame(&mut self, now: Duration) -> FrameTicks {
        if self.origin.is_none() {
            self.origin = Some(now);
            self.last = Duration::ZERO;
            self.open = 0;
            // The pause starts with the clock: no time before the first frame counts.
            if self.paused_since.is_some() {
                self.paused_since = Some(now);
            }
        }
        let game = self.game_time(now).max(self.last);
        let steps = self.step.advance(game - self.last);
        self.last = game;
        let due = u128::from(steps.ticks) + u128::from(steps.dropped);
        let first = self.open + u128::from(steps.dropped) * TICK;
        let open = self.open + due * TICK;
        let mut ticks: Vec<Vec<RawEvent>> = vec![Vec::new(); steps.ticks as usize];
        let mut open_events = Vec::new();
        for (time, input) in self.pending.drain(..) {
            if time >= open || ticks.is_empty() {
                open_events.push(RawEvent::new(fraction(time.saturating_sub(open)), input));
                continue;
            }
            let (index, at) = if time < first {
                (0, 0.0)
            } else {
                let elapsed = time - first;
                let index = (elapsed / TICK).min(ticks.len() as u128 - 1);
                (index as usize, fraction(elapsed - index * TICK))
            };
            ticks[index].push(RawEvent::new(at, input));
        }
        self.open = open;
        FrameTicks {
            ticks,
            open: open_events,
            dropped: steps.dropped,
            alpha: self.step.alpha(),
        }
    }
}

/// `units` as a fraction of a tick, in [0, 1].
fn fraction(units: u128) -> f32 {
    ((units as f64) / (TICK as f64)).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ferro_core::TickRate;
    use ferro_input::{Key, RawEvent, RawInput};

    use super::Timeline;
    use crate::fixed_step::FixedStep;

    /// 100 Hz: one tick is exactly 10 ms, so the fractions are easy to read.
    fn timeline(max_catch_up: u32) -> Timeline {
        Timeline::new(FixedStep::new(
            TickRate::new(100).expect("rate"),
            max_catch_up,
        ))
    }

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn key(name: Key) -> RawInput {
        RawInput::key_down(name)
    }

    #[test]
    fn the_first_frame_starts_the_clock_and_ticks_follow_the_game_time() {
        let mut line = timeline(8);
        let first = line.frame(ms(500));
        assert!(first.ticks.is_empty(), "the first frame runs no tick");
        assert_eq!(first.alpha, 0.0);
        assert_eq!(line.frame(ms(504)).ticks.len(), 0);
        assert!((line.alpha() - 0.4).abs() < 1e-6, "{}", line.alpha());
        assert_eq!(line.frame(ms(510)).ticks.len(), 1);
        assert_eq!(line.frame(ms(535)).ticks.len(), 2);
        assert!((line.alpha() - 0.5).abs() < 1e-6, "{}", line.alpha());
    }

    #[test]
    fn events_go_to_the_tick_of_their_interval_with_their_fraction() {
        let mut line = timeline(8);
        line.frame(ms(0));
        // Ticks 0, 1, 2 cover [0, 10), [10, 20), [20, 30) ms; the open tick starts at 30.
        line.push(ms(2), key(Key::KeyW));
        line.push(ms(15), RawInput::motion(4.0, 0.0));
        line.push(ms(15), key(Key::KeyA));
        line.push(ms(29), key(Key::KeyS));
        line.push(ms(33), RawInput::motion(1.0, 1.0));
        let frame = line.frame(ms(35));
        assert_eq!(frame.ticks.len(), 3);
        let at = |events: &[RawEvent]| events.iter().map(|e| e.at).collect::<Vec<_>>();
        assert_eq!(at(&frame.ticks[0]), [0.2]);
        assert_eq!(frame.ticks[0][0].input, key(Key::KeyW));
        assert_eq!(at(&frame.ticks[1]), [0.5, 0.5], "same time, same order");
        assert_eq!(frame.ticks[1][1].input, key(Key::KeyA));
        assert!((frame.ticks[2][0].at - 0.9).abs() < 1e-6);
        assert_eq!(frame.open.len(), 1);
        assert!((frame.open[0].at - 0.3).abs() < 1e-6);
        assert!((frame.alpha - 0.5).abs() < 1e-6);
        let next = line.frame(ms(36));
        assert!(
            next.ticks.is_empty() && next.open.is_empty(),
            "events go once"
        );
    }

    #[test]
    fn the_catch_up_limit_drops_the_oldest_time_and_its_events_start_the_first_tick() {
        let mut line = timeline(2);
        line.frame(ms(0));
        line.push(ms(5), key(Key::KeyW)); // in dropped time
        line.push(ms(42), key(Key::KeyA)); // in the first tick run: [40, 50)
        line.push(ms(57), key(Key::KeyD)); // in the second: [50, 60)
        line.push(ms(61), key(Key::KeyS)); // in the open tick
        let frame = line.frame(ms(65));
        assert_eq!(frame.dropped, 4, "6 ticks due, 2 run");
        assert_eq!(frame.ticks.len(), 2);
        let first: Vec<(f32, RawInput)> = frame.ticks[0].iter().map(|e| (e.at, e.input)).collect();
        assert_eq!(first[0], (0.0, key(Key::KeyW)));
        assert!((first[1].0 - 0.2).abs() < 1e-6 && first[1].1 == key(Key::KeyA));
        assert!((frame.ticks[1][0].at - 0.7).abs() < 1e-6);
        assert!((frame.open[0].at - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_pause_stops_the_game_clock_without_catching_up_afterwards() {
        let mut line = timeline(8);
        line.frame(ms(0));
        line.frame(ms(14));
        line.push(ms(16), RawInput::FocusLost);
        line.pause(ms(16));
        assert!(line.is_paused());
        let paused = line.frame(ms(60));
        assert!(paused.ticks.is_empty(), "no tick while paused");
        assert_eq!(paused.open.len(), 1, "the focus loss reaches the open tick");
        assert!((paused.open[0].at - 0.6).abs() < 1e-6);
        assert!(
            (paused.alpha - 0.6).abs() < 1e-6,
            "the frame stays where it was"
        );
        assert!(line.frame(ms(5_000)).ticks.is_empty());
        line.resume(ms(5_000));
        assert_eq!(line.game_time(ms(5_000)), ms(16));
        // 4 ms after the resume the open tick (started at 10) ends: one tick, no burst.
        assert_eq!(line.frame(ms(5_004)).ticks.len(), 1);
        assert_eq!(line.frame(ms(5_014)).ticks.len(), 1);
    }

    #[test]
    fn a_restart_opens_tick_zero_now() {
        let mut line = timeline(8);
        line.frame(ms(0));
        line.frame(ms(25));
        line.push(ms(26), key(Key::KeyW));
        line.restart(ms(27));
        let frame = line.frame(ms(30));
        assert!(frame.ticks.is_empty() && frame.open.is_empty());
        assert!((frame.alpha - 0.3).abs() < 1e-6, "{}", frame.alpha);
        assert_eq!(line.frame(ms(37)).ticks.len(), 1);
    }

    #[test]
    fn events_before_the_first_frame_open_the_first_tick() {
        let mut line = timeline(8);
        line.push(ms(3), key(Key::KeyW));
        let frame = line.frame(ms(10));
        assert_eq!(frame.open, [RawEvent::new(0.0, key(Key::KeyW))]);
    }

    #[test]
    fn a_pause_before_the_first_frame_starts_the_clock_stopped() {
        let mut line = timeline(8);
        line.push(ms(2), RawInput::FocusLost);
        line.pause(ms(3));
        assert!(line.is_paused());
        let first = line.frame(ms(10));
        assert!(first.ticks.is_empty());
        assert_eq!(first.open, [RawEvent::new(0.0, RawInput::FocusLost)]);
        assert!(line.frame(ms(500)).ticks.is_empty(), "no tick while paused");
        assert_eq!(line.game_time(ms(500)), Duration::ZERO);
        line.resume(ms(500));
        assert_eq!(
            line.game_time(ms(500)),
            Duration::ZERO,
            "nothing to catch up"
        );
        assert!(line.frame(ms(505)).ticks.is_empty());
        assert_eq!(
            line.frame(ms(510)).ticks.len(),
            1,
            "the clock runs from the resume"
        );
    }

    #[test]
    fn a_pause_and_a_resume_before_the_first_frame_change_nothing() {
        let mut line = timeline(8);
        line.pause(ms(1));
        line.resume(ms(5));
        assert!(!line.is_paused());
        line.frame(ms(10));
        assert_eq!(line.game_time(ms(20)), ms(10));
        assert_eq!(line.frame(ms(20)).ticks.len(), 1);
    }

    #[test]
    fn events_not_given_to_a_tick_are_taken_without_moving_the_clock() {
        let mut line = timeline(8);
        line.frame(ms(0));
        line.frame(ms(14));
        // The open tick started at 10 ms.
        line.push(ms(16), RawInput::FocusLost);
        line.pause(ms(16));
        let held = line.take_open();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].input, RawInput::FocusLost);
        assert!((held[0].at - 0.6).abs() < 1e-6, "{}", held[0].at);
        let next = line.frame(ms(30));
        assert!(
            next.ticks.is_empty() && next.open.is_empty(),
            "events go once"
        );
        assert_eq!(line.game_time(ms(30)), ms(16), "the clock did not move");
    }
}
