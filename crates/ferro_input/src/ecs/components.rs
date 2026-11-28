//! Components of the entities the input controls (ADR-0052); [`ViewAngles`] is the third one.

use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::view::ViewAngles;

/// Marks an entity whose [`ViewAngles`] the input turns: every tick [`crate::input_look`] turns
/// the view of each marked entity by the frame's mouse motion. A plain marker, `{}` in JSON.
#[derive(
    Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq,
)]
#[serde(deny_unknown_fields)]
pub struct InputControlled {}

/// The view of an input-controlled entity at the start of the tick, before the tick's mouse
/// motion turned its [`ViewAngles`]: where the sub-tick aim of every press starts (ADR-0009,
/// [`crate::Aim`]). [`crate::input_look`] writes it (adding it if missing), so between ticks it
/// holds the start of the last tick that ran.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TickStartView {
    /// Degrees around +Y, positive to the left.
    pub yaw: f32,
    /// Degrees above the horizon.
    pub pitch: f32,
}

impl TickStartView {
    /// The view as [`ViewAngles`].
    pub fn angles(self) -> ViewAngles {
        ViewAngles::new(self.yaw, self.pitch)
    }
}

impl From<ViewAngles> for TickStartView {
    fn from(view: ViewAngles) -> Self {
        Self {
            yaw: view.yaw,
            pitch: view.pitch,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{InputControlled, TickStartView};
    use crate::view::ViewAngles;

    #[test]
    fn plain_data_in_json() {
        assert_eq!(
            serde_json::to_string(&InputControlled {}).expect("json"),
            "{}"
        );
        assert!(serde_json::from_str::<InputControlled>(r#"{"speed": 1}"#).is_err());
        let start = TickStartView::from(ViewAngles::new(12.5, -3.0));
        assert_eq!(start.angles(), ViewAngles::new(12.5, -3.0));
        assert_eq!(
            serde_json::to_string(&start).expect("json"),
            r#"{"yaw":12.5,"pitch":-3.0}"#
        );
    }
}
