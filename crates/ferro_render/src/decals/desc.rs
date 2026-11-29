//! A decal of the scene as plain data (ADR-0153): its box, its cell of the atlas, its color and
//! how it fades with age and with the angle of the surface; the atlas every decal of a frame
//! samples.

use ferro_core::math::{Mat4, Quat, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::culling::Sphere;
use crate::error::RenderError;
use crate::handle::TextureHandle;

/// Most static decals a scene may list (ADR-0153).
pub const MAX_DECALS: usize = 1024;
/// Largest [`DecalDesc::normal_strength`].
const MAX_NORMAL_STRENGTH: f32 = 4.0;
/// Smallest determinant of a decal box: a box flattened to (almost) nothing projects nothing.
const MIN_BOX_VOLUME: f32 = 1e-12;
/// Below this length the way down a surface is undefined: floors and ceilings orient their
/// decals along +Z instead (about 3° from horizontal).
const MIN_SLOPE: f32 = 0.05;

/// The textures every decal of a frame samples (ADR-0153): one atlas, whose cells the decals
/// choose with [`DecalDesc::rect`]. Its cells need a transparent margin (the decal sampler
/// filters across cell borders up to mip 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecalAtlas {
    /// Color and coverage: an sRGB texture whose alpha is the coverage (straight alpha).
    pub albedo: TextureHandle,
    /// Tangent-space normals in the decal's plane (linear format, green up, ADR-0021), laid out
    /// like `albedo`: the relief the decals add to the surface's; without it every decal keeps
    /// the surface normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<TextureHandle>,
}

impl DecalAtlas {
    /// An atlas of colors only.
    pub fn new(albedo: TextureHandle) -> Self {
        Self {
            albedo,
            normal: None,
        }
    }
}

/// How a decal fades out (ADR-0153): at the end of its life, and on surfaces turned away from
/// its projection (so it does not smear over walls nearly parallel to it, nor show on the back
/// of a thin wall).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DecalFade {
    /// Seconds after [`DecalDesc::start_time`] when the decal is gone; none keeps it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifetime: Option<f32>,
    /// Seconds of fading out at the end of the lifetime (0 = it disappears at once).
    pub fade_out: f32,
    /// Angle between a surface's normal and the decal's +Y up to which the decal is fully
    /// opaque, in degrees.
    pub angle_start_degrees: f32,
    /// Angle from which nothing of the decal shows, in degrees (above the start, at most 180).
    pub angle_end_degrees: f32,
}

impl Default for DecalFade {
    /// Forever, with a one-second fade-out if a lifetime is set, and full up to 60° from the
    /// decal's axis, gone at 80°.
    fn default() -> Self {
        Self {
            lifetime: None,
            fade_out: 1.0,
            angle_start_degrees: 60.0,
            angle_end_degrees: 80.0,
        }
    }
}

impl DecalFade {
    /// A decal that lasts `lifetime` seconds, fading out over the last `fade_out` of them.
    pub fn lasting(lifetime: f32, fade_out: f32) -> Self {
        Self {
            lifetime: Some(lifetime),
            fade_out,
            ..Self::default()
        }
    }
}

/// A box-projected decal (design §6, ADR-0153): the unit cube `[-0.5, 0.5]³` of `transform`
/// projects a rectangle of the frame's [`DecalAtlas`] along its -Y axis onto the opaque lit
/// surfaces inside it (materials with `receive_decals`), changing their albedo and, if the
/// decal says so, their roughness and normal.
///
/// The box's +Y is the side the decal faces (the normal of the surface that receives it), the
/// texture lies on its XZ plane with `u` along +X and `v` along +Z (down), like
/// `procedural::plane` seen from above; the scale is the width (X), the depth of the box (Y)
/// and the height (Z). The impact emitters use the same axes (ADR-0150: +Y is the surface
/// normal), so one matrix places the sparks and, scaled, the hole.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DecalDesc {
    /// Box-to-world matrix (finite and invertible), 16 values column by column.
    #[schemars(with = "[f32; 16]")]
    pub transform: Mat4,
    /// Rectangle of the atlas: `[u_min, v_min, u_max, v_max]`, `0 <= min < max <= 1`.
    pub rect: [f32; 4],
    /// Linear RGB multiplier of the atlas color.
    pub color: [f32; 3],
    /// Multiplier of the atlas coverage, 0 to 1.
    pub opacity: f32,
    /// Roughness the decal gives the surface where it covers it (0 to 1); none keeps the
    /// surface's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    /// Strength of the atlas relief, 0 to 4: it tilts the surface's shading normal (its normal
    /// map included) like a second normal map; 0, or a flat texel of the atlas, keeps it.
    pub normal_strength: f32,
    /// Scene time when the decal appears, in seconds (the time base of
    /// [`crate::RenderScene::time`]).
    pub start_time: f64,
    /// How it fades with age and with the angle of the surface.
    pub fade: DecalFade,
}

impl Default for DecalDesc {
    /// A one-meter box at the origin showing the whole atlas, white and opaque, from time 0
    /// forever.
    fn default() -> Self {
        Self {
            transform: Mat4::IDENTITY,
            rect: [0.0, 0.0, 1.0, 1.0],
            color: [1.0; 3],
            opacity: 1.0,
            roughness: None,
            normal_strength: 1.0,
            start_time: 0.0,
            fade: DecalFade::default(),
        }
    }
}

fn invalid(field: String, expected: &str, found: impl std::fmt::Display) -> RenderError {
    RenderError::InvalidScene {
        field,
        expected: expected.to_owned(),
        found: found.to_string(),
    }
}

impl DecalDesc {
    /// The default decal with box `transform`.
    pub fn new(transform: Mat4) -> Self {
        Self {
            transform,
            ..Self::default()
        }
    }

    /// The default decal on a surface: its box centered on `point`, +Y along `normal`, `size`
    /// meters wide (X), deep (Y) and high (Z), turned by `spin_degrees` around the normal
    /// (counterclockwise seen from the front).
    ///
    /// Without spin the texture's `v` runs down the surface (upright on walls); on surfaces
    /// within about 3° of horizontal it runs along +Z, as with an identity box on a floor. A
    /// zero `normal` counts as +Y.
    pub fn on_surface(point: Vec3, normal: Vec3, size: Vec3, spin_degrees: f32) -> Self {
        let n = normal.normalize_or(Vec3::Y);
        let slope = Vec3::NEG_Y - n * n.dot(Vec3::NEG_Y);
        let down = if slope.length() >= MIN_SLOPE {
            slope.normalize()
        } else {
            (Vec3::Z - n * n.z).normalize_or(Vec3::Z)
        };
        let spin = Quat::from_axis_angle(n, spin_degrees.to_radians());
        let across = spin * n.cross(down);
        let down = spin * down;
        let transform = Mat4::from_cols(
            (across * size.x).extend(0.0),
            (n * size.y).extend(0.0),
            (down * size.z).extend(0.0),
            point.extend(1.0),
        );
        Self::new(transform)
    }

    /// The opacity at scene time `time`: [`Self::opacity`] from [`Self::start_time`] on, fading
    /// linearly to zero over the last `fade.fade_out` seconds of `fade.lifetime`; zero before
    /// the start and after the end.
    pub fn opacity_at(&self, time: f64) -> f32 {
        let age = time - self.start_time;
        if age.is_nan() || age < 0.0 {
            return 0.0;
        }
        let Some(lifetime) = self.fade.lifetime else {
            return self.opacity;
        };
        let remaining = f64::from(lifetime) - age;
        if remaining <= 0.0 {
            return 0.0;
        }
        let fade_out = f64::from(self.fade.fade_out);
        let factor = if fade_out > 0.0 {
            (remaining / fade_out).min(1.0)
        } else {
            1.0
        };
        self.opacity * factor as f32
    }

    /// World bounding sphere of the box (the cube's, transformed like an instance's).
    pub(crate) fn bounds(&self) -> Sphere {
        Sphere {
            center: Vec3::ZERO,
            radius: 0.5 * 3f32.sqrt(),
        }
        .transformed(&self.transform)
    }

    /// Checks every field; errors name it as `<prefix>.<field>`, the prefix built only on
    /// failure (`decals[3]`, `bullet_holes.decals[0]`).
    pub(crate) fn validate(&self, prefix: &dyn Fn() -> String) -> Result<(), RenderError> {
        let field = |name: &str| format!("{}.{name}", prefix());
        let matrix = &self.transform;
        if !matrix.is_finite() {
            return Err(invalid(
                field("transform"),
                "a finite matrix",
                format!("{:?}", matrix.to_cols_array()),
            ));
        }
        let volume = matrix.determinant();
        if !(volume.is_finite() && volume.abs() > MIN_BOX_VOLUME) {
            return Err(invalid(
                field("transform"),
                "an invertible matrix: a box with width, depth and height",
                format!("a determinant of {volume}"),
            ));
        }
        let [u_min, v_min, u_max, v_max] = self.rect;
        if !(0.0 <= u_min && u_min < u_max && u_max <= 1.0)
            || !(0.0 <= v_min && v_min < v_max && v_max <= 1.0)
        {
            return Err(invalid(
                field("rect"),
                "[u_min, v_min, u_max, v_max] with 0 <= min < max <= 1",
                format!("{:?}", self.rect),
            ));
        }
        if let Some(channel) = self
            .color
            .iter()
            .position(|c| !(c.is_finite() && *c >= 0.0))
        {
            return Err(invalid(
                format!("{}[{channel}]", field("color")),
                "a finite value >= 0",
                self.color[channel],
            ));
        }
        let unit = "a value between 0 and 1";
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(invalid(field("opacity"), unit, self.opacity));
        }
        if let Some(roughness) = self.roughness
            && !(0.0..=1.0).contains(&roughness)
        {
            return Err(invalid(field("roughness"), unit, roughness));
        }
        if !(0.0..=MAX_NORMAL_STRENGTH).contains(&self.normal_strength) {
            return Err(invalid(
                field("normal_strength"),
                "a value between 0 and 4",
                self.normal_strength,
            ));
        }
        if !self.start_time.is_finite() {
            return Err(invalid(
                field("start_time"),
                "a finite time in seconds",
                self.start_time,
            ));
        }
        self.fade.validate(&|name| field(&format!("fade.{name}")))
    }
}

impl DecalFade {
    /// Checks the fade; `field` names a field of it on failure.
    fn validate(&self, field: &dyn Fn(&str) -> String) -> Result<(), RenderError> {
        if let Some(lifetime) = self.lifetime
            && !(lifetime.is_finite() && lifetime > 0.0)
        {
            return Err(invalid(
                field("lifetime"),
                "a finite duration > 0 in seconds",
                lifetime,
            ));
        }
        let longest = self.lifetime.unwrap_or(f32::INFINITY);
        if !(self.fade_out >= 0.0 && self.fade_out <= longest && self.fade_out.is_finite()) {
            return Err(invalid(
                field("fade_out"),
                "seconds between 0 and the lifetime",
                self.fade_out,
            ));
        }
        let (start, end) = (self.angle_start_degrees, self.angle_end_degrees);
        if !(0.0..180.0).contains(&start) {
            return Err(invalid(
                field("angle_start_degrees"),
                "degrees from 0 to below 180",
                start,
            ));
        }
        if !(end > start && end <= 180.0) {
            return Err(invalid(
                field("angle_end_degrees"),
                "degrees above angle_start_degrees, at most 180",
                end,
            ));
        }
        Ok(())
    }
}

/// The world axes of a decal box at its center: `(across, normal, down)`, unit length (tests).
#[cfg(test)]
pub(crate) fn box_axes(decal: &DecalDesc) -> (Vec3, Vec3, Vec3) {
    use ferro_core::math::Vec4;
    let axis = |column: Vec4| column.truncate().normalize();
    let matrix = decal.transform;
    (
        axis(matrix.x_axis),
        axis(matrix.y_axis),
        axis(matrix.z_axis),
    )
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Vec3};

    use super::{DecalAtlas, DecalDesc, DecalFade, box_axes};
    use crate::error::RenderError;
    use crate::handle::TextureHandle;

    fn field(decal: &DecalDesc) -> String {
        match decal.validate(&|| "decals[2]".to_owned()) {
            Err(RenderError::InvalidScene { field, .. }) => field,
            other => panic!("expected an invalid decal, got {other:?}"),
        }
    }

    #[test]
    fn invalid_decals_name_the_field() {
        let base = DecalDesc::default();
        assert!(base.validate(&|| "decals[0]".to_owned()).is_ok());
        let flat = DecalDesc::new(Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)));
        assert_eq!(field(&flat), "decals[2].transform");
        let broken = DecalDesc::new(Mat4::from_translation(Vec3::new(f32::NAN, 0.0, 0.0)));
        assert_eq!(field(&broken), "decals[2].transform");
        let cases = [
            (
                DecalDesc {
                    rect: [0.5, 0.0, 0.5, 1.0],
                    ..base
                },
                "decals[2].rect",
            ),
            (
                DecalDesc {
                    rect: [0.0, 0.0, 1.0, 1.5],
                    ..base
                },
                "decals[2].rect",
            ),
            (
                DecalDesc {
                    color: [1.0, -1.0, 0.0],
                    ..base
                },
                "decals[2].color[1]",
            ),
            (
                DecalDesc {
                    opacity: 1.5,
                    ..base
                },
                "decals[2].opacity",
            ),
            (
                DecalDesc {
                    roughness: Some(-0.1),
                    ..base
                },
                "decals[2].roughness",
            ),
            (
                DecalDesc {
                    normal_strength: 5.0,
                    ..base
                },
                "decals[2].normal_strength",
            ),
            (
                DecalDesc {
                    start_time: f64::INFINITY,
                    ..base
                },
                "decals[2].start_time",
            ),
            (
                DecalDesc {
                    fade: DecalFade::lasting(0.0, 0.0),
                    ..base
                },
                "decals[2].fade.lifetime",
            ),
            (
                DecalDesc {
                    fade: DecalFade::lasting(2.0, 3.0),
                    ..base
                },
                "decals[2].fade.fade_out",
            ),
            (
                DecalDesc {
                    fade: DecalFade {
                        angle_start_degrees: 70.0,
                        angle_end_degrees: 70.0,
                        ..DecalFade::default()
                    },
                    ..base
                },
                "decals[2].fade.angle_end_degrees",
            ),
            (
                DecalDesc {
                    fade: DecalFade {
                        angle_start_degrees: -1.0,
                        ..DecalFade::default()
                    },
                    ..base
                },
                "decals[2].fade.angle_start_degrees",
            ),
        ];
        for (decal, expected) in cases {
            assert_eq!(field(&decal), expected);
        }
        let error = flat
            .validate(&|| "bullet_holes.decals[0]".to_owned())
            .expect_err("flat");
        assert_eq!(
            error.to_string(),
            "render scene: field `bullet_holes.decals[0].transform`: expected an invertible \
             matrix: a box with width, depth and height, found a determinant of 0"
        );
    }

    #[test]
    fn opacity_follows_the_age() {
        let decal = DecalDesc {
            opacity: 0.8,
            start_time: 10.0,
            fade: DecalFade::lasting(4.0, 2.0),
            ..DecalDesc::default()
        };
        assert_eq!(decal.opacity_at(9.99), 0.0, "not yet");
        assert_eq!(decal.opacity_at(10.0), 0.8);
        assert_eq!(decal.opacity_at(12.0), 0.8, "the fade-out starts");
        assert!((decal.opacity_at(13.0) - 0.4).abs() < 1e-6);
        assert_eq!(decal.opacity_at(14.0), 0.0, "gone");
        assert_eq!(decal.opacity_at(f64::NAN), 0.0);
        let forever = DecalDesc::default();
        assert_eq!(forever.opacity_at(1.0e6), 1.0);
        let sudden = DecalDesc {
            fade: DecalFade::lasting(1.0, 0.0),
            ..DecalDesc::default()
        };
        assert_eq!(sudden.opacity_at(0.999), 1.0);
        assert_eq!(sudden.opacity_at(1.0), 0.0);
    }

    #[test]
    fn on_surface_boxes_stand_upright_on_walls_and_follow_z_on_floors() {
        let size = Vec3::new(0.2, 0.1, 0.4);
        // A floor: the identity orientation, scaled.
        let floor = DecalDesc::on_surface(Vec3::new(1.0, 0.0, 2.0), Vec3::Y, size, 0.0);
        let expected = Mat4::from_scale_rotation_translation(
            size,
            ferro_core::math::Quat::IDENTITY,
            Vec3::new(1.0, 0.0, 2.0),
        );
        assert!(floor.transform.abs_diff_eq(expected, 1e-6));
        // A wall facing +Z: u to the right (+X), v down (-Y).
        let wall = DecalDesc::on_surface(Vec3::ZERO, Vec3::new(0.0, 0.0, 3.0), size, 0.0);
        let (across, normal, down) = box_axes(&wall);
        assert!(across.abs_diff_eq(Vec3::X, 1e-6), "{across}");
        assert!(normal.abs_diff_eq(Vec3::Z, 1e-6));
        assert!(down.abs_diff_eq(Vec3::NEG_Y, 1e-6), "{down}");
        // A wall facing -Z, seen from -Z: its right is -X.
        let back = DecalDesc::on_surface(Vec3::ZERO, Vec3::NEG_Z, size, 0.0);
        let (across, _, down) = box_axes(&back);
        assert!(across.abs_diff_eq(Vec3::NEG_X, 1e-6) && down.abs_diff_eq(Vec3::NEG_Y, 1e-6));
        // A quarter turn counterclockwise points u up.
        let turned = DecalDesc::on_surface(Vec3::ZERO, Vec3::Z, size, 90.0);
        let (across, _, _) = box_axes(&turned);
        assert!(across.abs_diff_eq(Vec3::Y, 1e-5), "{across}");
        // Every box keeps its handedness and its size.
        for decal in [floor, wall, back, turned] {
            assert!(decal.transform.determinant() > 0.0);
            assert!((decal.transform.y_axis.truncate().length() - 0.1).abs() < 1e-6);
            assert!(decal.validate(&|| "decals[0]".to_owned()).is_ok());
        }
        let sloped = DecalDesc::on_surface(Vec3::ZERO, Vec3::new(0.0, 1.0, 1.0), size, 0.0);
        let (_, normal, down) = box_axes(&sloped);
        assert!(
            down.y < 0.0 && down.dot(normal).abs() < 1e-6,
            "down the slope"
        );
    }

    #[test]
    fn bounds_contain_the_box() {
        let decal = DecalDesc::on_surface(
            Vec3::new(0.0, 1.0, -2.0),
            Vec3::Z,
            Vec3::new(2.0, 0.5, 1.0),
            30.0,
        );
        let sphere = decal.bounds();
        for corner in 0..8 {
            let local = Vec3::new(
                if corner & 1 == 0 { -0.5 } else { 0.5 },
                if corner & 2 == 0 { -0.5 } else { 0.5 },
                if corner & 4 == 0 { -0.5 } else { 0.5 },
            );
            let world = decal.transform.transform_point3(local);
            assert!(world.distance(sphere.center) <= sphere.radius + 1e-5);
        }
    }

    #[test]
    fn decals_round_trip_through_ron_and_json() {
        let text = "(rect: (0.5, 0.0, 1.0, 0.5), roughness: Some(0.9), start_time: 2.5, \
                    fade: (lifetime: Some(30.0), fade_out: 5.0))";
        let decal: DecalDesc = ferro_core::from_ron(text, "scenes/test.ron").expect("ron");
        assert_eq!(decal.rect, [0.5, 0.0, 1.0, 0.5]);
        assert_eq!(decal.fade.lifetime, Some(30.0));
        assert_eq!(decal.fade.angle_end_degrees, 80.0, "defaults fill the rest");
        let json = serde_json::to_string(&decal).expect("json");
        let back: DecalDesc = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, decal);
        let error = ferro_core::from_ron::<DecalDesc>("(colour: (1, 0, 0))", "scenes/test.ron")
            .expect_err("typo");
        assert_eq!(error.field.as_deref(), Some("DecalDesc.colour"));
        let atlas = DecalAtlas::new(TextureHandle::new(3));
        assert_eq!(
            serde_json::to_string(&atlas).expect("json"),
            r#"{"albedo":3}"#
        );
    }
}
