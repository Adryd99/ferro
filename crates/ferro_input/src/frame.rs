//! The input of one tick as the simulation reads it: actions, never keys (ADR-0050).

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::Tick;
use ferro_core::math::Vec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One press of a `Button` action with its sub-tick sample (ADR-0009): when it happened inside
/// the tick, how far the mouse had moved by then and which interpolation the player was seeing.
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
    /// Render interpolation factor of the frame on screen at the press, in [0, 1].
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub alpha: f32,
}

impl Press {
    /// A press of `action` at the start of the tick, with the latest tick fully shown.
    pub fn new(action: impl Into<String>) -> Self {
        Self {
            action: action.into(),
            at: 0.0,
            mouse: [0.0; 2],
            alpha: 1.0,
        }
    }

    /// The mouse motion before the press as a vector.
    pub fn mouse_delta(&self) -> Vec2 {
        Vec2::from(self.mouse)
    }
}

/// Everything the simulation learns about input at one tick. Sets and maps are sorted, so the
/// frame (and its serialization) never depends on event or binding order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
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
    /// Values of `Axis2` actions for the tick (mouse counts or stick position); zeros omitted.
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

    /// The frame of a later `tick` in which nothing happened: same held buttons and axis
    /// values, no presses, releases or mouse motion. Sparse recordings omit such frames.
    pub fn carried_over(&self, tick: Tick) -> Self {
        Self {
            tick,
            presses: Vec::new(),
            released: BTreeSet::new(),
            held: self.held.clone(),
            axes: self.axes.clone(),
            axes2: self.axes2.clone(),
            mouse: [0.0; 2],
        }
    }

    /// True if this frame is `previous` carried over (see [`InputFrame::carried_over`]): no
    /// presses, releases or mouse motion, and the same held buttons and axis values.
    pub fn continues(&self, previous: &InputFrame) -> bool {
        self.presses.is_empty()
            && self.released.is_empty()
            && self.mouse == [0.0; 2]
            && self.held == previous.held
            && self.axes == previous.axes
            && self.axes2 == previous.axes2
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

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_core::math::Vec2;

    use super::{InputFrame, Press};

    fn sample() -> InputFrame {
        let mut frame = InputFrame::empty(Tick(12));
        frame.presses = vec![
            Press {
                action: "Fire".into(),
                at: 0.375,
                mouse: [12.0, -3.0],
                alpha: 0.4,
            },
            Press::new("Jump"),
            Press {
                at: 0.75,
                ..Press::new("Fire")
            },
        ];
        frame.released.insert("Fire".into());
        frame.held.extend(["Walk".to_owned(), "Fire".to_owned()]);
        frame.axes.insert("MoveForward".into(), 1.0);
        frame.axes2.insert("Look".into(), [20.0, -5.0]);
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
    fn carried_over_keeps_state_and_drops_events() {
        let next = sample().carried_over(Tick(13));
        assert_eq!(next.tick, Tick(13));
        assert!(next.presses.is_empty() && next.released.is_empty());
        assert_eq!(next.mouse, [0.0; 2]);
        assert_eq!(next.held, sample().held);
        assert_eq!(next.axes, sample().axes);
        assert_eq!(next.axes2, sample().axes2);
    }

    #[test]
    fn continues_matches_carried_over() {
        let previous = sample();
        let next = previous.carried_over(Tick(13));
        assert!(next.continues(&previous));
        assert!(
            !previous.continues(&previous),
            "presses and mouse are events"
        );
        let mut changed = next.clone();
        changed.axes.insert("MoveRight".into(), -1.0);
        assert!(!changed.continues(&previous));
        let mut moved = next.clone();
        moved.mouse = [0.0, 1.0];
        assert!(!moved.continues(&previous));
        assert!(InputFrame::empty(Tick(4)).continues(&InputFrame::default()));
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
            "a press at the tick start with alpha 1 is just its action"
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
