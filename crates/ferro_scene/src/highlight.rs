//! The enemy highlight of a scene (design §6, ADR-0101, ADR-0113): a component the game puts on
//! the entities the player must spot at once.

use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::limits::{Checks, FieldIssue};

/// Largest outline width of a [`Highlight`], in pixels (the renderer's limit, ADR-0101).
pub const MAX_OUTLINE_PX: f32 = 16.0;

/// A tint of the shaded color and an outline around the silhouette of everything the entity
/// and its children draw (`"Highlight": ()` on a bot highlights its body, head and weapon; a
/// child's own `Highlight` wins over its parent's). Off by default: no content has it unless the
/// game asks (design §6). The defaults are the renderer's: a 2-pixel red outline, no tint.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Highlight {
    /// Linear RGB radiance of the tint and the outline (HDR values allowed).
    pub color: [f32; 3],
    /// How far the shaded color moves towards `color`, 0 to 1 (0 = no tint).
    pub tint: f32,
    /// Width of the outline in pixels, 0 to 16 (0 = no outline; transparent materials take the
    /// tint only).
    pub outline_px: f32,
}

impl Default for Highlight {
    fn default() -> Self {
        Self {
            color: [1.0, 0.12, 0.08],
            tint: 0.0,
            outline_px: 2.0,
        }
    }
}

impl Highlight {
    /// Every field outside its valid range, in field order (the limits of ADR-0101).
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        checks.color("color", self.color);
        checks.require(
            "tint",
            (0.0..=1.0).contains(&self.tint),
            "a value between 0 and 1",
            self.tint,
        );
        checks.require(
            "outline_px",
            (0.0..=MAX_OUTLINE_PX).contains(&self.outline_px),
            "pixels between 0 and 16",
            self.outline_px,
        );
        checks.finish()
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::Highlight;

    #[test]
    fn the_defaults_are_the_renderer_outline() {
        // Same values as `ferro_render::Highlight::default()` (compared in `ferro_app`).
        let highlight: Highlight = RonSlice::document("s.ron", "()").parse().expect("defaults");
        assert_eq!(highlight, Highlight::default());
        assert_eq!(
            (highlight.color, highlight.tint, highlight.outline_px),
            ([1.0, 0.12, 0.08], 0.0, 2.0)
        );
        assert!(highlight.issues().is_empty());
    }

    #[test]
    fn out_of_range_fields_are_listed() {
        let highlight = Highlight {
            color: [1.0, -1.0, 0.0],
            tint: 1.5,
            outline_px: 17.0,
        };
        let fields: Vec<&str> = highlight.issues().iter().map(|i| i.field).collect();
        assert_eq!(fields, ["color", "tint", "outline_px"]);
        let nan = Highlight {
            tint: f32::NAN,
            ..Highlight::default()
        };
        assert_eq!(nan.issues()[0].field, "tint");
    }
}
