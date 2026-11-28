//! Where a press aimed: the view at the moment of the click and what the screen showed then
//! (ADR-0009, ADR-0050).

use ferro_core::Tick;
use ferro_core::math::Vec3;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::frame::Press;
use crate::view::{LookSettings, ViewAngles};

/// The aim of one press: the view the player saw when clicking and the frame on screen, so a
/// shot leaves where the crosshair was and tests the targets where they were drawn.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Aim {
    /// Yaw of the view at the press, in degrees ([`ViewAngles`] conventions).
    pub yaw: f32,
    /// Pitch of the view at the press, in degrees.
    pub pitch: f32,
    /// Unit vector the view looked along at the press (-Z at yaw 0 and pitch 0).
    #[schemars(with = "[f32; 3]")]
    pub forward: Vec3,
    /// Fraction of the tick elapsed at the press, in [0, 1].
    pub at: f32,
    /// The newest tick on screen at the press: the frame showed the world interpolated with
    /// `alpha` from the state after the tick before it to the state after it. `None` while the
    /// screen still showed the world before tick 0.
    pub shown_tick: Option<Tick>,
    /// Interpolation factor of the frame on screen, in [0, 1].
    pub alpha: f32,
}

impl Aim {
    /// The aim of `press`, a press of the frame of `tick`, for a view that was `tick_start` at
    /// the start of the tick: `tick_start` turned by the mouse motion before the press, exactly
    /// the view drawn at that moment ([`crate::render_view`]). Mouse counts that are not finite
    /// (a faulty custom source) do not turn the view.
    pub fn at_press(
        tick_start: ViewAngles,
        press: &Press,
        tick: Tick,
        look: &LookSettings,
    ) -> Self {
        let view = if press.mouse_delta().is_finite() {
            tick_start.at_press(press, look)
        } else {
            tick_start
        };
        Self {
            yaw: view.yaw,
            pitch: view.pitch,
            forward: view.forward(),
            at: press.at,
            shown_tick: press.shown_tick(tick),
            alpha: press.alpha,
        }
    }

    /// The view at the press.
    pub fn view(&self) -> ViewAngles {
        ViewAngles::new(self.yaw, self.pitch)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_core::math::{Vec2, Vec3};

    use super::Aim;
    use crate::fixtures;
    use crate::frame::Press;
    use crate::view::{ViewAngles, render_view};

    #[test]
    fn the_aim_is_the_view_drawn_at_the_click() {
        let look = fixtures::look();
        let start = ViewAngles::new(90.0, 0.0);
        let press = Press {
            at: 0.375,
            mouse: [100.0, -50.0],
            alpha: 0.4,
            ..Press::new("Fire")
        };
        let aim = Aim::at_press(start, &press, Tick(12), &look);
        let drawn = render_view(start, Vec2::new(100.0, -50.0), &look);
        assert_eq!(aim.view(), drawn, "the shot leaves where the crosshair was");
        assert!((aim.yaw - 87.2).abs() < 1e-4, "2.8° to the right: {aim:?}");
        assert!((aim.pitch - 1.4).abs() < 1e-4, "1.4° up: {aim:?}");
        assert!(aim.forward.abs_diff_eq(drawn.forward(), 0.0));
        assert!((aim.forward.length() - 1.0).abs() < 1e-6);
        assert_eq!((aim.at, aim.alpha), (0.375, 0.4));
        assert_eq!(aim.shown_tick, Some(Tick(11)));
    }

    #[test]
    fn the_shown_tick_follows_ticks_behind() {
        let look = fixtures::look();
        let late = Press {
            ticks_behind: 2,
            ..Press::new("Fire")
        };
        let aim = Aim::at_press(ViewAngles::default(), &late, Tick(13), &look);
        assert_eq!(aim.shown_tick, Some(Tick(11)));
        assert_eq!(
            aim.view(),
            ViewAngles::default(),
            "no motion before the press"
        );
        assert!(aim.forward.abs_diff_eq(Vec3::NEG_Z, 1e-6));
        let first = Aim::at_press(ViewAngles::default(), &Press::new("Fire"), Tick(0), &look);
        assert_eq!(
            first.shown_tick, None,
            "the screen showed the world before tick 0"
        );
    }

    #[test]
    fn non_finite_mouse_samples_do_not_turn() {
        let press = Press {
            mouse: [f32::NAN, 1.0],
            ..Press::new("Fire")
        };
        let start = ViewAngles::new(10.0, 5.0);
        let aim = Aim::at_press(start, &press, Tick(3), &fixtures::look());
        assert_eq!(aim.view(), start);
    }

    #[test]
    fn serializes_as_plain_data() {
        let aim = Aim::at_press(
            ViewAngles::default(),
            &Press::new("Fire"),
            Tick(4),
            &fixtures::look(),
        );
        let json = serde_json::to_value(aim).expect("json");
        assert_eq!(json["shown_tick"], 3);
        assert_eq!(json["forward"].as_array().map(Vec::len), Some(3));
        assert_eq!(serde_json::from_value::<Aim>(json).expect("json"), aim);
    }
}
