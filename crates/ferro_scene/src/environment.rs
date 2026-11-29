//! Light and look of a scene (design §5, ADR-0096, ADR-0113): the [`Environment`] and [`Style`]
//! resources, registered so that they are part of snapshots and of the state hash.

use ferro_core::AssetPath;
use ferro_ecs::Resource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::limits::{Checks, FieldIssue};
use crate::probe_volume::ProbeVolume;

/// Sky, sun and light probes of a scene: `environment: Environment(...)` in a scene file. A
/// scene without one gets the default: the renderer's procedural sky and sun.
///
/// The indirect light comes from the sky (the image of `sky_hdri`, else the procedural `sky`)
/// and the probes (ADR-0102); its overall strength is the style's `indirect_intensity`
/// (ADR-0105). There is no uniform ambient light (ADR-0113). `ferro bake` fills `probe_volume`
/// with the probes it writes to `probes` (ADR-0192).
#[derive(Resource, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// HDR sky image, equirectangular and twice as wide as tall (`.hdr`, `.exr` or a float
    /// `.ktx2`): the background and the image-based light (ADR-0102). Without one the
    /// procedural `sky` is both.
    #[serde(default)]
    pub sky_hdri: Option<AssetPath>,
    /// Multiplier of the sky image's radiance, background and light alike (>= 0).
    #[serde(default = "one")]
    pub hdri_intensity: f32,
    /// Rotation of the sky image around +Y in degrees, counterclockwise seen from above.
    #[serde(default)]
    pub hdri_rotation_degrees: f32,
    /// The procedural sky: the background and the indirect light without `sky_hdri`.
    #[serde(default)]
    pub sky: Sky,
    /// The directional sun light.
    #[serde(default)]
    pub sun: Sun,
    /// Baked light probes (`baked/<scene>.probes`, written by `ferro bake`, ADR-0191).
    #[serde(default)]
    pub probes: Option<AssetPath>,
    /// The box `ferro bake` fills with probes (ADR-0192); a scene without one cannot be baked.
    /// Left out of snapshots when unset, so it does not change the state of other scenes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_volume: Option<ProbeVolume>,
}

fn one() -> f32 {
    1.0
}

impl Default for Environment {
    /// No sky image, the default procedural sky and sun, no probes.
    fn default() -> Self {
        Self {
            sky_hdri: None,
            hdri_intensity: 1.0,
            hdri_rotation_degrees: 0.0,
            sky: Sky::default(),
            sun: Sun::default(),
            probes: None,
            probe_volume: None,
        }
    }
}

impl Environment {
    /// Every field outside its valid range, in field order (`sky.intensity`): the limits of the
    /// renderer's scene validation (ADR-0102), then those of the probe volume
    /// (`probe_volume.spacing`, ADR-0192), which only the bake uses.
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        checks.non_negative("hdri_intensity", self.hdri_intensity);
        checks.require(
            "hdri_rotation_degrees",
            self.hdri_rotation_degrees.is_finite(),
            "finite degrees",
            self.hdri_rotation_degrees,
        );
        checks.color("sky.zenith", self.sky.zenith);
        checks.color("sky.horizon", self.sky.horizon);
        checks.color("sky.ground", self.sky.ground);
        checks.non_negative("sky.intensity", self.sky.intensity);
        let direction = self.sun.direction;
        let length_squared = direction.iter().map(|c| c * c).sum::<f32>();
        checks.require(
            "sun.direction",
            direction.iter().all(|c| c.is_finite()) && length_squared > 1e-12,
            "a finite, non-zero direction",
            format!("{direction:?}"),
        );
        checks.color("sun.color", self.sun.color);
        checks.non_negative("sun.intensity", self.sun.intensity);
        if let Some(volume) = &self.probe_volume {
            volume.check(&mut checks);
        }
        checks.finish()
    }
}

/// The procedural sky of an [`Environment`] (ADR-0024, ADR-0102): a gradient from the horizon
/// to the zenith above the horizon and the ground color below it, in linear RGB radiance.
/// `Sky(zenith: (0.18, 0.34, 0.72), horizon: (0.55, 0.68, 0.9), ground: (0.28, 0.26, 0.23),
/// intensity: 1.0)` is the default, the renderer's clear day.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Sky {
    /// Radiance straight up.
    pub zenith: [f32; 3],
    /// Radiance at the horizon.
    pub horizon: [f32; 3],
    /// Radiance below the horizon.
    pub ground: [f32; 3],
    /// Multiplier of the three colors.
    pub intensity: f32,
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            zenith: [0.18, 0.34, 0.72],
            horizon: [0.55, 0.68, 0.90],
            ground: [0.28, 0.26, 0.23],
            intensity: 1.0,
        }
    }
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

/// The global look file a scene names (`style: "style/default.ron"`), in the renderer's style
/// format (`ferro_render::Style`, ADR-0105). Only the path is state: the look is presentation.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Style {
    /// The style file.
    pub file: AssetPath,
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::{Environment, Sky, Sun};
    use crate::probe_volume::ProbeVolume;

    #[test]
    fn the_design_environment_parses_as_written() {
        let text = r#"Environment(
        sky_hdri: "hdri/clear_noon.ktx2",
        sun: Sun(direction: (-0.4, -1.0, -0.3), color: (1.0, 0.96, 0.9), intensity: 6.0),
        probes: "baked/range_a.probes",
    )"#;
        let environment: Environment = RonSlice::document("s.ron", text).parse().expect("valid");
        assert_eq!(environment.sun, Sun::default());
        assert_eq!(environment.sky, Sky::default());
        assert_eq!(
            (
                environment.hdri_intensity,
                environment.hdri_rotation_degrees
            ),
            (1.0, 0.0)
        );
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
        let sky: Environment = RonSlice::document(
            "s.ron",
            "(sky: Sky(intensity: 0.5), hdri_intensity: 2, hdri_rotation_degrees: 90)",
        )
        .parse()
        .expect("valid");
        assert_eq!(sky.sky.intensity, 0.5);
        assert_eq!(sky.sky.zenith, Sky::default().zenith);
        assert_eq!((sky.hdri_intensity, sky.hdri_rotation_degrees), (2.0, 90.0));
    }

    #[test]
    fn defaults_mirror_the_renderer() {
        // Same values as `ferro_render::{Sun, Sky}::default()` (ADR-0096, ADR-0113; compared
        // with the renderer's in `ferro_app`, which sees both crates).
        assert_eq!(Sun::default().direction, [-0.4, -1.0, -0.3]);
        assert_eq!(Sun::default().color, [1.0, 0.96, 0.9]);
        assert_eq!(Sun::default().intensity, 6.0);
        let sky = Sky::default();
        assert_eq!(sky.zenith, [0.18, 0.34, 0.72]);
        assert_eq!(sky.horizon, [0.55, 0.68, 0.90]);
        assert_eq!(sky.ground, [0.28, 0.26, 0.23]);
        assert_eq!(sky.intensity, 1.0);
        assert!(Environment::default().issues().is_empty());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let err = RonSlice::document("s.ron", "(sun: Sun(intensty: 1))")
            .parse::<Environment>()
            .expect_err("typo");
        assert_eq!(err.field.as_deref(), Some("sun.intensty"));
        // The uniform ambient light of M3 is gone (ADR-0113).
        let err = RonSlice::document("s.ron", "(ambient: (intensity: 0.5))")
            .parse::<Environment>()
            .expect_err("removed");
        assert_eq!(err.field.as_deref(), Some("ambient"));
    }

    #[test]
    fn out_of_range_fields_are_listed() {
        let environment = Environment {
            hdri_intensity: -1.0,
            hdri_rotation_degrees: f32::INFINITY,
            sky: Sky {
                ground: [0.1, f32::NAN, 0.1],
                intensity: -0.5,
                ..Sky::default()
            },
            sun: Sun {
                direction: [0.0; 3],
                intensity: f32::NAN,
                ..Sun::default()
            },
            ..Environment::default()
        };
        let fields: Vec<&str> = environment.issues().iter().map(|i| i.field).collect();
        assert_eq!(
            fields,
            [
                "hdri_intensity",
                "hdri_rotation_degrees",
                "sky.ground",
                "sky.intensity",
                "sun.direction",
                "sun.intensity"
            ]
        );
        let volume = Environment {
            probe_volume: Some(ProbeVolume {
                spacing: -1.0,
                ..ProbeVolume::new([0.0; 3], [1.0; 3])
            }),
            ..Environment::default()
        };
        let fields: Vec<&str> = volume.issues().iter().map(|i| i.field).collect();
        assert_eq!(fields, ["probe_volume.spacing"]);
    }

    #[test]
    fn the_probe_volume_is_written_next_to_the_probes_and_only_when_set() {
        let text = r#"Environment(
        probes: "baked/fps_course.probes",
        probe_volume: ProbeVolume(min: (-19.5, -0.25, -19.5), max: (19.5, 3.5, 19.5)),
    )"#;
        let environment: Environment = RonSlice::document("s.ron", text).parse().expect("valid");
        let volume = environment.probe_volume.expect("a volume");
        assert_eq!(volume.min, [-19.5, -0.25, -19.5]);
        assert_eq!(volume.spacing, 1.0, "the default spacing");
        assert!(environment.issues().is_empty());
        // Unset, it is not in the JSON of snapshots: the state of scenes without a volume (and
        // their hashes) stays what it was.
        let plain = serde_json::to_value(Environment::default()).expect("json");
        assert!(plain.get("probe_volume").is_none(), "{plain}");
        assert_eq!(plain["probes"], serde_json::Value::Null);
        let with = serde_json::to_value(&environment).expect("json");
        assert_eq!(with["probe_volume"]["max"][1], 3.5);
        let back: Environment = serde_json::from_value(with).expect("round trip");
        assert_eq!(back, environment);
        let back: Environment = serde_json::from_value(plain).expect("round trip");
        assert_eq!(back, Environment::default());
    }
}
