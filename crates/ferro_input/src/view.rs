//! First-person view angles: raw mouse counts to yaw and pitch, the view to render between
//! ticks, and the aim at a press (ADR-0050, ADR-0009).

use ferro_core::math::{Quat, Vec2, Vec3};
use ferro_ecs::{Component, Resource};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::frame::Press;
use crate::sensitivity::Sensitivity;

/// Default pitch limit in degrees: just short of straight up or straight down.
pub const DEFAULT_MAX_PITCH: f32 = 89.0;

/// How mouse motion turns the view. Part of the simulation's configuration: recordings store it
/// so that a replay turns the view exactly as the session did (ADR-0051). In RON:
/// `(sensitivity: 0.028, invert_y: false, max_pitch: 89.0)`; the last two may be omitted.
///
/// In a world it is a registered resource (ADR-0052): the player's settings for live input, the
/// recording's header for a replay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema, Resource)]
#[serde(deny_unknown_fields)]
pub struct LookSettings {
    /// Degrees per mouse count.
    pub sensitivity: Sensitivity,
    /// Moving the mouse forward looks down instead of up.
    #[serde(default)]
    pub invert_y: bool,
    /// Largest pitch up or down, in degrees; values above 90 count as 90.
    #[serde(default = "default_max_pitch")]
    pub max_pitch: f32,
}

impl LookSettings {
    /// Settings with `sensitivity`, no inversion and the default pitch limit.
    pub fn new(sensitivity: Sensitivity) -> Self {
        Self {
            sensitivity,
            invert_y: false,
            max_pitch: DEFAULT_MAX_PITCH,
        }
    }

    /// The pitch limit actually applied: |max_pitch| up to 90, the default if not finite.
    pub fn pitch_limit(&self) -> f32 {
        if self.max_pitch.is_finite() {
            self.max_pitch.abs().min(90.0)
        } else {
            DEFAULT_MAX_PITCH
        }
    }

    /// True if both settings turn the view identically for any mouse motion: the same `f32`
    /// degrees per count, inversion and applied pitch limit. Settings that rotate alike can
    /// still be different values of the simulated state, with different state hashes (ADR-0052).
    pub fn rotates_like(&self, other: &LookSettings) -> bool {
        self.sensitivity.degrees_per_count() == other.sensitivity.degrees_per_count()
            && self.invert_y == other.invert_y
            && self.pitch_limit() == other.pitch_limit()
    }
}

impl Default for LookSettings {
    /// The default sensitivity ([`Sensitivity::default`]), no inversion, the default pitch limit.
    fn default() -> Self {
        Self::new(Sensitivity::default())
    }
}

fn default_max_pitch() -> f32 {
    DEFAULT_MAX_PITCH
}

/// Yaw and pitch of a first-person view, in degrees. Yaw turns around +Y and is positive to
/// the left (as `Transform::from_yaw_degrees`), kept in [0, 360) by [`ViewAngles::rotated`];
/// pitch is positive up. Yaw 0 and pitch 0 look along -Z.
///
/// As a registered component (ADR-0052) it is the view of an entity marked
/// [`crate::InputControlled`] after the input of the last tick: [`crate::input_look`] turns it
/// by each frame's mouse motion.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema, Component)]
#[serde(deny_unknown_fields)]
pub struct ViewAngles {
    /// Degrees around +Y, positive to the left.
    pub yaw: f32,
    /// Degrees above the horizon.
    pub pitch: f32,
}

impl ViewAngles {
    /// A view with the given yaw and pitch in degrees.
    pub fn new(yaw: f32, pitch: f32) -> Self {
        Self { yaw, pitch }
    }

    /// The view after `counts` of raw mouse motion (x right, y down): moving right lowers
    /// the yaw, moving down lowers the pitch (unless inverted); pitch is clamped to the limit
    /// and yaw wrapped into [0, 360). The tick applies its total motion with this function and
    /// the renderer its pending motion, so both agree exactly.
    pub fn rotated(self, counts: Vec2, look: &LookSettings) -> Self {
        let degrees_per_count = look.sensitivity.degrees_per_count();
        let dy = if look.invert_y { -counts.y } else { counts.y };
        let limit = look.pitch_limit();
        Self {
            yaw: wrap_degrees(self.yaw - counts.x * degrees_per_count),
            pitch: (self.pitch - dy * degrees_per_count).clamp(-limit, limit),
        }
    }

    /// The view at the moment of `press`, starting from the previous tick's view: what the
    /// player was aiming at when clicking (ADR-0009).
    pub fn at_press(self, press: &Press, look: &LookSettings) -> Self {
        self.rotated(press.mouse_delta(), look)
    }

    /// Orientation as a quaternion: yaw around +Y, then pitch around the local +X.
    pub fn rotation(self) -> Quat {
        Quat::from_rotation_y(self.yaw.to_radians())
            * Quat::from_rotation_x(self.pitch.to_radians())
    }

    /// Unit vector the view looks along.
    pub fn forward(self) -> Vec3 {
        self.rotation() * Vec3::NEG_Z
    }
}

/// The view to render between ticks: the last tick's view turned by the mouse motion that no
/// tick has consumed yet ([`crate::InputAccumulator::pending_mouse_delta`]), so the camera
/// follows the mouse without waiting for the next tick.
pub fn render_view(last_tick: ViewAngles, pending_counts: Vec2, look: &LookSettings) -> ViewAngles {
    last_tick.rotated(pending_counts, look)
}

/// `degrees` wrapped into [0, 360).
fn wrap_degrees(degrees: f32) -> f32 {
    let wrapped = degrees.rem_euclid(360.0);
    // A tiny negative input can round up to exactly 360.
    if wrapped >= 360.0 { 0.0 } else { wrapped }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Vec2, Vec3};

    use super::{LookSettings, ViewAngles, render_view, wrap_degrees};
    use crate::frame::Press;
    use crate::sensitivity::Sensitivity;

    fn look() -> LookSettings {
        LookSettings::new(Sensitivity::valorant(0.4).expect("valid")) // 0.028°/count
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn mouse_right_turns_right_and_down_looks_down() {
        let view = ViewAngles::default().rotated(Vec2::new(1000.0, 0.0), &look());
        assert!(close(view.yaw, 360.0 - 28.0), "{view:?}"); // 1000 × 0.028 = 28° to the right
        let view = ViewAngles::new(10.0, 0.0).rotated(Vec2::new(0.0, 500.0), &look());
        assert!(
            close(view.pitch, -14.0) && close(view.yaw, 10.0),
            "{view:?}"
        );
        let inverted = LookSettings {
            invert_y: true,
            ..look()
        };
        let view = ViewAngles::new(10.0, 0.0).rotated(Vec2::new(0.0, 500.0), &inverted);
        assert!(close(view.pitch, 14.0), "{view:?}");
        let view = ViewAngles::new(350.0, 0.0).rotated(Vec2::new(-500.0, 0.0), &look());
        assert!(close(view.yaw, 4.0), "wraps past 360: {view:?}");
    }

    #[test]
    fn pitch_is_clamped() {
        let view = ViewAngles::default().rotated(Vec2::new(0.0, -100_000.0), &look());
        assert_eq!(view.pitch, 89.0);
        let view = view.rotated(Vec2::new(0.0, 1.0e6), &look());
        assert_eq!(view.pitch, -89.0);
        let mut settings = look();
        settings.max_pitch = f32::NAN;
        assert_eq!(
            ViewAngles::default()
                .rotated(Vec2::new(0.0, -1e6), &settings)
                .pitch,
            89.0
        );
        settings.max_pitch = 120.0;
        assert_eq!(
            ViewAngles::default()
                .rotated(Vec2::new(0.0, -1e6), &settings)
                .pitch,
            90.0
        );
    }

    #[test]
    fn forward_follows_engine_conventions() {
        let forward = ViewAngles::default().forward();
        assert!(forward.abs_diff_eq(Vec3::NEG_Z, 1e-6), "{forward}");
        let left = ViewAngles::new(90.0, 0.0).forward();
        assert!(
            left.abs_diff_eq(Vec3::NEG_X, 1e-6),
            "yaw 90 looks left: {left}"
        );
        let up = ViewAngles::new(0.0, 45.0).forward();
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert!(up.abs_diff_eq(Vec3::new(0.0, half, -half), 1e-6), "{up}");
        let both = ViewAngles::new(90.0, 45.0).forward();
        assert!(
            both.abs_diff_eq(Vec3::new(-half, half, 0.0), 1e-6),
            "{both}"
        );
    }

    #[test]
    fn render_view_and_shot_agree_with_the_tick() {
        let last_tick = ViewAngles::new(45.0, 5.0);
        let settings = look();
        let pending = Vec2::new(12.0, -3.0);
        let shown = render_view(last_tick, pending, &settings);
        assert_eq!(shown, last_tick.rotated(pending, &settings));
        let press = Press {
            mouse: pending.to_array(),
            ..Press::new("Fire")
        };
        assert_eq!(
            last_tick.at_press(&press, &settings),
            shown,
            "the shot leaves where the crosshair was on screen"
        );
        assert_eq!(render_view(last_tick, Vec2::ZERO, &settings), last_tick);
    }

    #[test]
    fn look_settings_serialize_and_compare_by_effect() {
        let settings = look();
        let text = crate::ron_text::write(&settings, "", 0).expect("ron");
        assert_eq!(
            text,
            format!(
                "(sensitivity: {:?}, invert_y: false, max_pitch: 89.0)\n",
                0.07_f64 * 0.4
            )
        );
        let back: LookSettings = ferro_core::from_ron(&text, "a.ron").expect("valid");
        assert_eq!(back, settings);
        let short: LookSettings =
            ferro_core::from_ron("(sensitivity: 0.028)", "a.ron").expect("defaults fill in");
        assert!(!short.invert_y && short.max_pitch == 89.0);
        assert!(short.rotates_like(&settings), "same f32 degrees per count");
        let err = ferro_core::from_ron::<LookSettings>("(sensitivity: 0.0)", "a.ron")
            .expect_err("zero sensitivity");
        assert_eq!(err.line, Some(1));
        let err = ferro_core::from_ron::<LookSettings>("(sensitivity: 1.0, fov: 90.0)", "a.ron")
            .expect_err("unknown field");
        assert_eq!(err.found.as_deref(), Some("`fov`"));

        let mut capped = settings;
        capped.max_pitch = 120.0;
        let mut ninety = settings;
        ninety.max_pitch = 90.0;
        assert!(capped.rotates_like(&ninety) && capped != ninety);
        let mut inverted = settings;
        inverted.invert_y = true;
        assert!(!inverted.rotates_like(&settings));
        let faster = LookSettings::new(Sensitivity::valorant(0.5).expect("valid"));
        assert!(!faster.rotates_like(&settings));
    }

    #[test]
    fn wrapping() {
        assert_eq!(wrap_degrees(-90.0), 270.0);
        assert_eq!(wrap_degrees(720.0), 0.0);
        assert!(wrap_degrees(-1e-9) < 360.0);
        assert_eq!(
            serde_json::to_string(&ViewAngles::new(1.5, -2.0)).expect("json"),
            r#"{"yaw":1.5,"pitch":-2.0}"#
        );
    }
}
