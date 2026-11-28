//! The input of one tick as the simulation reads it: actions, never keys (ADR-0050).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::Tick;
use ferro_core::math::Vec2;
use ferro_ecs::Resource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One press of a `Button` action with its sub-tick sample (ADR-0009): when it happened inside
/// the tick, how far the mouse had moved by then and what the screen showed at that moment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Press {
    /// The action that went down.
    pub action: String,
    /// Fraction of the tick elapsed at the press, in [0, 1].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub at: f32,
    /// Raw mouse motion of this tick before the press, in counts (x right, y down).
    #[serde(default, skip_serializing_if = "is_zero2")]
    pub mouse: [f32; 2],
    /// How many ticks before the press's tick `T` the newest tick on screen was, at least 1:
    /// the frame showed the world interpolated with `alpha` from the state after tick
    /// `T - ticks_behind - 1` to the state after tick `T - ticks_behind`. More than 1 when the
    /// click came after a tick boundary but before the next frame was drawn.
    #[serde(default = "one_tick", skip_serializing_if = "is_one_tick")]
    pub ticks_behind: u32,
    /// Render interpolation factor of the frame on screen at the press, in [0, 1].
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub alpha: f32,
}

impl Press {
    /// A press of `action` at the start of the tick, with the previous tick fully shown.
    pub fn new(action: impl Into<String>) -> Self {
        Self {
            action: action.into(),
            at: 0.0,
            mouse: [0.0; 2],
            ticks_behind: 1,
            alpha: 1.0,
        }
    }

    /// The mouse motion before the press as a vector.
    pub fn mouse_delta(&self) -> Vec2 {
        Vec2::from(self.mouse)
    }

    /// For a press in `tick`: the newest tick on screen (the frame interpolated towards its
    /// state with `alpha`), or `None` while the screen still showed the world before tick 0.
    pub fn shown_tick(&self, tick: Tick) -> Option<Tick> {
        tick.0.checked_sub(u64::from(self.ticks_behind)).map(Tick)
    }

    /// What the screen showed at the press.
    pub fn shown(&self) -> Shown {
        Shown::new(self.ticks_behind, self.alpha)
    }
}

/// What the screen showed at a press (ADR-0009): the world interpolated with `alpha` towards
/// the state of the tick `ticks_behind` ticks before the press's tick. A bare alpha converts to
/// `Shown` with `ticks_behind` 1: the usual case of a click during the tick after the one shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    /// Ticks between the press's tick and the newest tick on screen (at least 1).
    pub ticks_behind: u32,
    /// Interpolation factor of the frame, in [0, 1].
    pub alpha: f32,
}

impl Shown {
    /// The screen `ticks_behind` ticks behind the press, interpolated with `alpha`.
    pub fn new(ticks_behind: u32, alpha: f32) -> Self {
        Self {
            ticks_behind,
            alpha,
        }
    }
}

impl Default for Shown {
    /// The previous tick fully shown.
    fn default() -> Self {
        Self::new(1, 1.0)
    }
}

impl From<f32> for Shown {
    /// `alpha` towards the previous tick.
    fn from(alpha: f32) -> Self {
        Self::new(1, alpha)
    }
}

/// Everything the simulation learns about input at one tick. Sets and maps are sorted, so the
/// frame (and its serialization) never depends on event or binding order.
///
/// In a world it is also a registered resource, part of the simulated state (ADR-0052): the
/// frame of the tick being simulated, written by [`crate::input_read`] at the start of every
/// tick; between ticks, the frame of the last tick that ran.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema, Resource)]
#[serde(deny_unknown_fields)]
pub struct InputFrame {
    /// The tick this input belongs to.
    pub tick: Tick,
    /// Every press of a `Button` action during the tick, in chronological order, each with
    /// its sub-tick sample. A press and a release inside the same tick both register.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presses: Vec<Press>,
    /// `Button` actions that went up during the tick.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub released: BTreeSet<String>,
    /// `Button` actions down at the end of the tick.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub held: BTreeSet<String>,
    /// Values of `Axis1` actions at the end of the tick; actions at 0 are omitted.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub axes: BTreeMap<String, f32>,
    /// Values of `Axis2` actions; zeros omitted. The action bound to `MouseMotion` (`Look`)
    /// holds the tick's mouse counts (equal to `mouse`), an event like `mouse` itself; actions
    /// bound to gamepad sticks hold the stick position at the end of the tick, a state.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub axes2: BTreeMap<String, [f32; 2]>,
    /// Total raw mouse motion of the tick in counts (x right, y down).
    #[serde(default, skip_serializing_if = "is_zero2")]
    pub mouse: [f32; 2],
}

impl InputFrame {
    /// A tick without any input.
    pub fn empty(tick: Tick) -> Self {
        Self {
            tick,
            ..Self::default()
        }
    }

    /// The frame of a later `tick` in which nothing happened: the same held buttons, `Axis1`
    /// values and stick positions, but no presses, releases or mouse motion, and so no value
    /// for `mouse_motion_action`, the `Axis2` action bound to `MouseMotion` (ADR-0051).
    /// Sparse recordings omit such frames.
    pub fn carried_over(&self, tick: Tick, mouse_motion_action: Option<&str>) -> Self {
        let mut axes2 = self.axes2.clone();
        if let Some(action) = mouse_motion_action {
            axes2.remove(action);
        }
        Self {
            tick,
            presses: Vec::new(),
            released: BTreeSet::new(),
            held: self.held.clone(),
            axes: self.axes.clone(),
            axes2,
            mouse: [0.0; 2],
        }
    }

    /// True if this frame is `previous` carried over (see [`InputFrame::carried_over`]): no
    /// presses, releases or mouse motion, the same held buttons and `Axis1` values, and the
    /// same `Axis2` values except the one of `mouse_motion_action`, which must be absent.
    pub fn continues(&self, previous: &InputFrame, mouse_motion_action: Option<&str>) -> bool {
        let kept = previous
            .axes2
            .iter()
            .filter(|(name, _)| Some(name.as_str()) != mouse_motion_action);
        self.presses.is_empty()
            && self.released.is_empty()
            && self.mouse == [0.0; 2]
            && self.held == previous.held
            && self.axes == previous.axes
            && self.axes2.iter().eq(kept)
    }

    /// True if `action` was pressed at least once during the tick.
    pub fn is_pressed(&self, action: &str) -> bool {
        self.presses.iter().any(|press| press.action == action)
    }

    /// True if `action` went up during the tick.
    pub fn is_released(&self, action: &str) -> bool {
        self.released.contains(action)
    }

    /// True if `action` is down at the end of the tick.
    pub fn is_held(&self, action: &str) -> bool {
        self.held.contains(action)
    }

    /// The sorted set of actions pressed during the tick.
    pub fn pressed(&self) -> BTreeSet<&str> {
        self.presses
            .iter()
            .map(|press| press.action.as_str())
            .collect()
    }

    /// The presses of one action during the tick, in chronological order.
    pub fn presses_of<'a>(&'a self, action: &'a str) -> impl Iterator<Item = &'a Press> + 'a {
        self.presses
            .iter()
            .filter(move |press| press.action == action)
    }

    /// Value of an `Axis1` action (0 when absent).
    pub fn axis(&self, action: &str) -> f32 {
        self.axes.get(action).copied().unwrap_or(0.0)
    }

    /// Value of an `Axis2` action (zero when absent).
    pub fn axis2(&self, action: &str) -> Vec2 {
        self.axes2
            .get(action)
            .copied()
            .map_or(Vec2::ZERO, Vec2::from)
    }

    /// Total raw mouse motion of the tick as a vector.
    pub fn mouse_delta(&self) -> Vec2 {
        Vec2::from(self.mouse)
    }
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

fn is_zero2(value: &[f32; 2]) -> bool {
    *value == [0.0; 2]
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}

fn one() -> f32 {
    1.0
}

fn is_one_tick(value: &u32) -> bool {
    *value == 1
}

fn one_tick() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_core::math::Vec2;

    use super::{InputFrame, Press, Shown};

    const LOOK: Option<&str> = Some("Look");

    fn sample() -> InputFrame {
        let mut frame = InputFrame::empty(Tick(12));
        frame.presses = vec![
            Press {
                action: "Fire".into(),
                at: 0.375,
                mouse: [12.0, -3.0],
                ticks_behind: 1,
                alpha: 0.4,
            },
            Press::new("Jump"),
            Press {
                at: 0.75,
                ticks_behind: 2,
                ..Press::new("Fire")
            },
        ];
        frame.released.insert("Fire".into());
        frame.held.extend(["Walk".to_owned(), "Fire".to_owned()]);
        frame.axes.insert("MoveForward".into(), 1.0);
        frame.axes2.insert("Look".into(), [20.0, -5.0]);
        frame.axes2.insert("LookStick".into(), [0.5, 0.0]);
        frame.mouse = [20.0, -5.0];
        frame
    }

    #[test]
    fn queries() {
        let frame = sample();
        assert!(frame.is_pressed("Fire") && frame.is_pressed("Jump"));
        assert!(!frame.is_pressed("Walk"));
        assert_eq!(
            frame.pressed().into_iter().collect::<Vec<_>>(),
            ["Fire", "Jump"]
        );
        assert_eq!(frame.presses_of("Fire").count(), 2);
        assert!(frame.is_released("Fire") && frame.is_held("Walk"));
        assert_eq!(
            frame.held.iter().collect::<Vec<_>>(),
            ["Fire", "Walk"],
            "sorted"
        );
        assert_eq!(frame.axis("MoveForward"), 1.0);
        assert_eq!(frame.axis("MoveRight"), 0.0);
        assert_eq!(frame.axis2("Look"), Vec2::new(20.0, -5.0));
        assert_eq!(frame.axis2("Stick"), Vec2::ZERO);
        assert_eq!(frame.mouse_delta(), Vec2::new(20.0, -5.0));
        assert_eq!(frame.presses[0].mouse_delta(), Vec2::new(12.0, -3.0));
    }

    #[test]
    fn presses_name_the_tick_on_screen() {
        let frame = sample();
        assert_eq!(frame.presses[0].shown_tick(frame.tick), Some(Tick(11)));
        assert_eq!(frame.presses[2].shown_tick(frame.tick), Some(Tick(10)));
        assert_eq!(frame.presses[2].shown(), Shown::new(2, 1.0));
        assert_eq!(
            Press::new("Fire").shown_tick(Tick(0)),
            None,
            "before tick 0 the screen shows the initial world"
        );
        assert_eq!(Shown::from(0.25), Shown::new(1, 0.25));
        assert_eq!(Shown::default(), Press::new("Fire").shown());
    }

    #[test]
    fn carried_over_keeps_state_and_drops_events() {
        let next = sample().carried_over(Tick(13), LOOK);
        assert_eq!(next.tick, Tick(13));
        assert!(next.presses.is_empty() && next.released.is_empty());
        assert_eq!(next.mouse, [0.0; 2]);
        assert_eq!(next.held, sample().held);
        assert_eq!(next.axes, sample().axes);
        assert_eq!(
            next.axes2.keys().collect::<Vec<_>>(),
            ["LookStick"],
            "the stick position is a state, the mouse-driven Look an event"
        );
        assert_eq!(next.axis2("Look"), Vec2::ZERO);
        assert_eq!(
            next.carried_over(Tick(14), LOOK),
            next.carried_over(Tick(14), None)
        );
        assert_eq!(
            sample().carried_over(Tick(13), None).axes2,
            sample().axes2,
            "without a mouse action every Axis2 value is a state"
        );
    }

    #[test]
    fn continues_matches_carried_over() {
        let previous = sample();
        let next = previous.carried_over(Tick(13), LOOK);
        assert!(next.continues(&previous, LOOK));
        assert!(
            !previous.continues(&previous, LOOK),
            "presses and mouse are events"
        );
        let mut changed = next.clone();
        changed.axes.insert("MoveRight".into(), -1.0);
        assert!(!changed.continues(&previous, LOOK));
        let mut moved = next.clone();
        moved.mouse = [0.0, 1.0];
        assert!(!moved.continues(&previous, LOOK));
        let mut stale = next.clone();
        stale.axes2.insert("Look".into(), [20.0, -5.0]);
        assert!(
            !stale.continues(&previous, LOOK),
            "Look without mouse motion is not an idle tick"
        );
        assert!(
            stale.continues(&previous, None),
            "as a stick-like state it would be"
        );
        assert!(InputFrame::empty(Tick(4)).continues(&InputFrame::default(), LOOK));
    }

    #[test]
    fn serialization_omits_defaults() {
        let text =
            crate::ron_text::write(&InputFrame::empty(Tick(3)), "InputFrame", 0).expect("ron");
        assert_eq!(text, "InputFrame(tick: 3)\n");
        let json = serde_json::to_value(sample()).expect("json");
        assert_eq!(
            json["presses"][1],
            serde_json::json!({"action": "Jump"}),
            "a press at the tick start with the previous tick fully shown is just its action"
        );
        assert_eq!(
            json["presses"][2],
            serde_json::json!({"action": "Fire", "at": 0.75, "ticks_behind": 2})
        );
        let parsed: InputFrame = ferro_core::from_ron(
            "(tick: 12, presses: [(action: \"Jump\")], held: [\"Walk\"])",
            "a.ron",
        )
        .expect("defaults fill in");
        assert_eq!(parsed.presses[0], Press::new("Jump"));
        assert_eq!(
            serde_json::from_value::<InputFrame>(json).expect("json"),
            sample()
        );
    }
}
