//! Light and look of a scene (design §5, ADR-0096): the [`Environment`] and [`Style`]
//! resources, registered so that they are part of snapshots and of the state hash.

use ferro_core::AssetPath;
use ferro_ecs::Resource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Sky, sun, ambient light and light probes of a scene: `environment: Environment(...)` in a
/// scene file. A scene without one gets the default.
#[derive(Resource, Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// HDR sky image for the background and image-based lighting (M4); without one the
    /// renderer draws its procedural sky.
    #[serde(default)]
    pub sky_hdri: Option<AssetPath>,
    /// The directional sun light.
    #[serde(default)]
    pub sun: Sun,
    /// Uniform ambient light, until image-based lighting (M4) replaces it.
    #[serde(default)]
    pub ambient: Ambient,
    /// Baked light probes (M10).
    #[serde(default)]
    pub probes: Option<AssetPath>,
}

/// The sun of an [`Environment`]: `Sun(direction: (-0.4, -1.0, -0.3), color: (1.0, 0.96, 0.9),
/// intensity: 6.0)`, which is also the default (the sun of the design §5 scene).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Sun {
    /// Direction in which sunlight travels (from the sun towards the scene); need not be unit.
    pub direction: [f32; 3],
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`.
    pub intensity: f32,
}

impl Default for Sun {
    fn default() -> Self {
        Self {
            direction: [-0.4, -1.0, -0.3],
            color: [1.0, 0.96, 0.9],
            intensity: 6.0,
        }
    }
}

/// Uniform ambient light of an [`Environment`]; the default is the renderer's soft sky tint.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Ambient {
    /// Linear RGB color.
    pub color: [f32; 3],
    /// Multiplier of `color`.
    pub intensity: f32,
}

impl Default for Ambient {
    fn default() -> Self {
        Self {
            color: [0.6, 0.7, 0.85],
            intensity: 0.5,
        }
    }
}

/// The global look file a scene names (`style: "style/default.ron"`). Its format belongs to
/// the renderer (M4); until then only its existence is checked.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Style {
    /// The style file.
    pub file: AssetPath,
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::{Ambient, Environment, Sun};

    #[test]
    fn the_design_environment_parses_as_written() {
        let text = r#"Environment(
        sky_hdri: "hdri/clear_noon.ktx2",
        sun: Sun(direction: (-0.4, -1.0, -0.3), color: (1.0, 0.96, 0.9), intensity: 6.0),
        probes: "baked/range_a.probes",
    )"#;
        let environment: Environment = RonSlice::document("s.ron", text).parse().expect("valid");
        assert_eq!(environment.sun, Sun::default());
        assert_eq!(environment.ambient, Ambient::default());
        assert_eq!(
            environment.sky_hdri.map(|p| p.to_string()).as_deref(),
            Some("hdri/clear_noon.ktx2")
        );
        let empty: Environment = RonSlice::document("s.ron", "()").parse().expect("defaults");
        assert_eq!(empty, Environment::default());
        let partial: Sun = RonSlice::document("s.ron", "(intensity: 2)")
            .parse()
            .expect("ok");
        assert_eq!(partial.direction, Sun::default().direction);
        assert_eq!(partial.intensity, 2.0);
    }

    #[test]
    fn defaults_mirror_the_renderer() {
        // Same values as `ferro_render::{Sun, Ambient}::default()` (ADR-0096).
        assert_eq!(Sun::default().direction, [-0.4, -1.0, -0.3]);
        assert_eq!(Sun::default().color, [1.0, 0.96, 0.9]);
        assert_eq!(Sun::default().intensity, 6.0);
        assert_eq!(Ambient::default().color, [0.6, 0.7, 0.85]);
        assert_eq!(Ambient::default().intensity, 0.5);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let err = RonSlice::document("s.ron", "(sun: Sun(intensty: 1))")
            .parse::<Environment>()
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("sun.intensty"));
    }
}
