//! Frame pacing of a session (ADR-0112): the frame cap and the frame rate shown by the HUD.
//! Pure logic on clock times the caller passes.

use std::collections::VecDeque;
use std::time::Duration;

/// The frame cap: at most `cap` frames per second, 0 for no limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameLimiter {
    cap: u32,
}

impl FrameLimiter {
    /// A limiter of `cap` frames per second (0: none).
    pub fn new(cap: u32) -> Self {
        Self { cap }
    }

    /// The cap in frames per second, 0 for none.
    pub fn cap(&self) -> u32 {
        self.cap
    }

    /// The shortest time between two frame starts, `None` without a cap.
    pub fn interval(&self) -> Option<Duration> {
        (self.cap > 0).then(|| Duration::from_nanos(1_000_000_000 / u64::from(self.cap)))
    }

    /// The clock time at which the frame after one that started at `last_start` may start:
    /// `None` when a frame may start right away (no cap, or no frame yet).
    pub fn next_frame(&self, last_start: Option<Duration>) -> Option<Duration> {
        Some(last_start? + self.interval()?)
    }

    /// How long to wait at the clock time `now` before the next frame (zero when it is due).
    pub fn wait(&self, last_start: Option<Duration>, now: Duration) -> Duration {
        self.next_frame(last_start)
            .map_or(Duration::ZERO, |next| next.saturating_sub(now))
    }

    /// [`FrameLimiter::wait`], and after a frame the window could not present (`idle`: the
    /// window is minimized or hidden) at least [`IDLE_FRAME_WAIT`] after that frame started,
    /// so that the loop does not spin.
    pub fn wait_after(&self, last_start: Option<Duration>, now: Duration, idle: bool) -> Duration {
        let wait = self.wait(last_start, now);
        match last_start {
            Some(last) if idle => wait.max((last + IDLE_FRAME_WAIT).saturating_sub(now)),
            _ => wait,
        }
    }
}

/// The shortest time between two frames while the window cannot present them.
pub const IDLE_FRAME_WAIT: Duration = Duration::from_millis(20);

/// The frame rate over the last second and the time of the last frame, from the start times of
/// the presented frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameStats {
    /// Start times of the frames of the last second, oldest first.
    starts: VecDeque<Duration>,
    /// Time between the last two frames.
    last: Option<Duration>,
}

impl FrameStats {
    /// How far back the frame rate looks.
    pub const WINDOW: Duration = Duration::from_secs(1);

    /// Counts a frame that started at `start` (clock times in order).
    pub fn push(&mut self, start: Duration) {
        self.last = self
            .starts
            .back()
            .map(|previous| start.saturating_sub(*previous));
        self.starts.push_back(start);
        while let Some(oldest) = self.starts.front() {
            if start.saturating_sub(*oldest) > Self::WINDOW {
                self.starts.pop_front();
            } else {
                break;
            }
        }
    }

    /// Frames per second over the last second, 0 before two frames.
    pub fn fps(&self) -> f64 {
        match (self.starts.front(), self.starts.back()) {
            (Some(first), Some(last)) if self.starts.len() > 1 && last > first => {
                (self.starts.len() - 1) as f64 / (*last - *first).as_secs_f64()
            }
            _ => 0.0,
        }
    }

    /// Milliseconds between the last two frames, 0 before two frames.
    pub fn last_ms(&self) -> f64 {
        self.last.map_or(0.0, |time| time.as_secs_f64() * 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{FrameLimiter, FrameStats};

    #[test]
    fn the_frame_cap_spaces_frame_starts() {
        let none = FrameLimiter::new(0);
        assert_eq!(none.interval(), None);
        assert_eq!(
            none.wait(Some(Duration::from_millis(5)), Duration::ZERO),
            Duration::ZERO
        );
        let cap = FrameLimiter::new(240);
        assert_eq!(cap.interval(), Some(Duration::from_nanos(4_166_666)));
        assert_eq!(
            cap.next_frame(None),
            None,
            "the first frame starts right away"
        );
        let start = Duration::from_millis(100);
        assert_eq!(
            cap.next_frame(Some(start)),
            Some(start + Duration::from_nanos(4_166_666))
        );
        assert_eq!(
            cap.wait(Some(start), start + Duration::from_millis(1)),
            Duration::from_nanos(3_166_666)
        );
        assert_eq!(
            cap.wait(Some(start), start + Duration::from_millis(5)),
            Duration::ZERO,
            "a late frame starts at once"
        );
        assert_eq!(FrameLimiter::new(60).cap(), 60);
    }

    #[test]
    fn a_window_that_cannot_present_waits_between_frames() {
        let none = FrameLimiter::new(0);
        let start = Duration::from_millis(100);
        let now = start + Duration::from_millis(1);
        assert_eq!(none.wait_after(Some(start), now, false), Duration::ZERO);
        assert_eq!(
            none.wait_after(Some(start), now, true),
            Duration::from_millis(19),
            "20 ms after the skipped frame"
        );
        assert_eq!(
            none.wait_after(Some(start), start + Duration::from_millis(30), true),
            Duration::ZERO,
            "then it tries again"
        );
        assert_eq!(none.wait_after(None, now, true), Duration::ZERO);
        let cap = FrameLimiter::new(10);
        assert_eq!(
            cap.wait_after(Some(start), now, true),
            Duration::from_millis(99),
            "the longer wait wins"
        );
    }

    #[test]
    fn the_frame_rate_counts_the_last_second() {
        let mut stats = FrameStats::default();
        assert_eq!((stats.fps(), stats.last_ms()), (0.0, 0.0));
        for frame in 0..=240u64 {
            stats.push(Duration::from_nanos(frame * 4_166_667));
        }
        assert!((stats.fps() - 240.0).abs() < 0.5, "{}", stats.fps());
        assert!(
            (stats.last_ms() - 4.166_667).abs() < 1e-3,
            "{}",
            stats.last_ms()
        );
        // A stall: only the frames of the last second count.
        stats.push(Duration::from_secs(10));
        assert_eq!(stats.fps(), 0.0, "one frame in the last second");
        stats.push(Duration::from_millis(10_500));
        assert!((stats.fps() - 2.0).abs() < 1e-9);
    }
}
