//! Decals of a scene (design §6, ADR-0153, ADR-0154): the static [`Decal`] placed by an
//! entity, what a decal shows ([`DecalImage`]) and how it fades ([`DecalFade`]); the bullet holes
//! of shots use the same parts ([`crate::BulletHole`], ADR-0155).

use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::limits::{Checks, FieldIssue};

/// Largest `normal_strength` of a decal (the renderer's limit, ADR-0153).
pub const MAX_DECAL_NORMAL_STRENGTH: f32 = 4.0;

/// A cell of the engine's decal atlas, a 2 x 2 grid in row order from the top left (the cells
/// of `ferro_render::decals::AtlasDecal`); a game's own atlas keeps the same layout.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum DecalCell {
    /// A bullet hole: dark core, chipped crater (with relief in the normal map), soot halo.
    BulletHole,
    /// A scorch mark.
    Scorch,
    /// A dirt stain.
    Dirt,
    /// A painted arrow pointing up the texture (towards -v): signage.
    Arrow,
}

impl DecalCell {
    /// Every cell, in row order from the top left.
    pub const ALL: [Self; 4] = [Self::BulletHole, Self::Scorch, Self::Dirt, Self::Arrow];
}

/// What part of the frame's decal atlas a decal shows: `Cell(Arrow)`, or
/// `Rect(u_min: 0.0, v_min: 0.5, u_max: 0.5, v_max: 1.0)` in texture coordinates (`v` down).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum DecalImage {
    /// A cell of the atlas.
    Cell(DecalCell),
    /// A rectangle of the atlas: `0 <= min < max <= 1` on both axes.
    Rect {
        /// Left edge.
        u_min: f32,
        /// Top edge.
        v_min: f32,
        /// Right edge.
        u_max: f32,
        /// Bottom edge.
        v_max: f32,
    },
}

impl DecalImage {
    /// Whether the rectangle is inside the atlas and not empty (a cell always is).
    pub fn is_valid(&self) -> bool {
        match *self {
            Self::Cell(_) => true,
            Self::Rect {
                u_min,
                v_min,
                u_max,
                v_max,
            } => {
                (0.0 <= u_min && u_min < u_max && u_max <= 1.0)
                    && (0.0 <= v_min && v_min < v_max && v_max <= 1.0)
            }
        }
    }
}

/// How a decal fades (the renderer's `DecalFade`, with its defaults): with age, over the last
/// `fade_out` seconds of `lifetime`, and on surfaces turned away from its projection. A static
/// decal ages from the start of the scene, a bullet hole from the moment its round arrives.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DecalFade {
    /// Seconds until the decal is gone (> 0); none keeps it.
    pub lifetime: Option<f32>,
    /// Seconds of fading out at the end of the lifetime (0 to `lifetime`).
    pub fade_out: f32,
    /// Angle between a surface's normal and the decal's +Y up to which it is fully opaque, in
    /// degrees (0 to below 180).
    pub angle_start_degrees: f32,
    /// Angle from which nothing of the decal shows, in degrees (above the start, at most 180).
    pub angle_end_degrees: f32,
}

impl Default for DecalFade {
    /// Forever (a one-second fade-out once a lifetime is set), full up to 60° from the decal's
    /// axis, gone at 80°.
    fn default() -> Self {
        Self {
            lifetime: None,
            fade_out: 1.0,
            angle_start_degrees: 60.0,
            angle_end_degrees: 80.0,
        }
    }
}

/// A static decal of the scene (design §6: dirt, cracks, signage): `image` of the atlas projected
/// by the box of the entity's `Transform` scaled by `size` onto the opaque lit surfaces inside it
/// whose material receives decals (ADR-0153, ADR-0154). The box's +Y is the side it faces, the
/// projection runs along -Y and the texture lies on its XZ plane, `u` along +X and `v` along +Z:
/// on a floor the position is enough, on a wall facing +Z write `pitch_deg: 90`.
/// `"Decal": (image: Cell(Arrow), size: (0.45, 0.3, 0.75), roughness: 0.55)`.
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Decal {
    /// The part of the atlas it shows.
    pub image: DecalImage,
    /// Width (X), depth (Y) and height (Z) of the box in meters, in the entity's space (its scale
    /// multiplies them): finite and positive.
    #[serde(default = "unit_box")]
    pub size: [f32; 3],
    /// Linear RGB multiplier of the atlas color (finite, >= 0).
    #[serde(default = "white")]
    pub color: [f32; 3],
    /// Multiplier of the atlas coverage, 0 to 1.
    #[serde(default = "one")]
    pub opacity: f32,
    /// Roughness given to the surface where the decal covers it, 0 to 1; none keeps the
    /// surface's.
    #[serde(default)]
    pub roughness: Option<f32>,
    /// Strength of the atlas relief over the surface's normal, 0 to 4 (0 keeps the surface's).
    #[serde(default = "one")]
    pub normal_strength: f32,
    /// How it fades with age (from the start of the scene) and with the angle of the surface.
    #[serde(default)]
    pub fade: DecalFade,
}

fn unit_box() -> [f32; 3] {
    [1.0; 3]
}

fn white() -> [f32; 3] {
    [1.0; 3]
}

fn one() -> f32 {
    1.0
}

impl Decal {
    /// A decal of `image` in a one-meter box, white, opaque, forever.
    pub fn new(image: DecalImage) -> Self {
        Self {
            image,
            size: unit_box(),
            color: white(),
            opacity: 1.0,
            roughness: None,
            normal_strength: 1.0,
            fade: DecalFade::default(),
        }
    }

    /// Every field outside its valid range, in field order (the limits of ADR-0153).
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        image_issue(&mut checks, DECAL_FIELDS.image, self.image);
        let size = self.size;
        checks.require(
            "size",
            size.iter().all(|s| s.is_finite() && *s > 0.0),
            "finite sizes > 0 in meters",
            format!("{size:?}"),
        );
        look_issues(
            &mut checks,
            &DECAL_FIELDS,
            &Look {
                color: self.color,
                opacity: self.opacity,
                roughness: self.roughness,
                normal_strength: self.normal_strength,
                fade: self.fade,
            },
        );
        checks.finish()
    }
}

/// How a decal colors the surface and fades: the part a scene decal and a bullet hole share.
pub(crate) struct Look {
    pub(crate) color: [f32; 3],
    pub(crate) opacity: f32,
    pub(crate) roughness: Option<f32>,
    pub(crate) normal_strength: f32,
    pub(crate) fade: DecalFade,
}

/// The field paths of a [`Look`] inside a component value.
pub(crate) struct LookFields {
    pub(crate) image: &'static str,
    pub(crate) color: &'static str,
    pub(crate) opacity: &'static str,
    pub(crate) roughness: &'static str,
    pub(crate) normal_strength: &'static str,
    pub(crate) lifetime: &'static str,
    pub(crate) fade_out: &'static str,
    pub(crate) angle_start: &'static str,
    pub(crate) angle_end: &'static str,
}

/// The fields of a [`Decal`].
const DECAL_FIELDS: LookFields = LookFields {
    image: "image",
    color: "color",
    opacity: "opacity",
    roughness: "roughness",
    normal_strength: "normal_strength",
    lifetime: "fade.lifetime",
    fade_out: "fade.fade_out",
    angle_start: "fade.angle_start_degrees",
    angle_end: "fade.angle_end_degrees",
};

/// Records the issue of a decal's `image` at `field`, if it has one.
pub(crate) fn image_issue(checks: &mut Checks, field: &'static str, image: DecalImage) {
    checks.require(
        field,
        image.is_valid(),
        "a cell, or a rectangle with 0 <= min < max <= 1",
        format!("{image:?}"),
    );
}

/// Records the issues of `look`, a decal's color and fade, named by `fields`.
pub(crate) fn look_issues(checks: &mut Checks, fields: &LookFields, look: &Look) {
    checks.color(fields.color, look.color);
    let unit = "a value between 0 and 1";
    checks.require(
        fields.opacity,
        (0.0..=1.0).contains(&look.opacity),
        unit,
        look.opacity,
    );
    if let Some(roughness) = look.roughness {
        checks.require(
            fields.roughness,
            (0.0..=1.0).contains(&roughness),
            unit,
            roughness,
        );
    }
    checks.require(
        fields.normal_strength,
        (0.0..=MAX_DECAL_NORMAL_STRENGTH).contains(&look.normal_strength),
        "a value between 0 and 4",
        look.normal_strength,
    );
    let fade = look.fade;
    if let Some(lifetime) = fade.lifetime {
        checks.require(
            fields.lifetime,
            lifetime.is_finite() && lifetime > 0.0,
            "a finite duration > 0 in seconds",
            lifetime,
        );
    }
    let longest = fade.lifetime.unwrap_or(f32::INFINITY);
    checks.require_related(
        fields.fade_out,
        fields.lifetime,
        fade.fade_out.is_finite() && fade.fade_out >= 0.0 && fade.fade_out <= longest,
        "seconds between 0 and the lifetime",
        format_args!("{} (`lifetime` is {:?})", fade.fade_out, fade.lifetime),
    );
    let (start, end) = (fade.angle_start_degrees, fade.angle_end_degrees);
    checks.require(
        fields.angle_start,
        (0.0..180.0).contains(&start),
        "degrees from 0 to below 180",
        start,
    );
    checks.require_related(
        fields.angle_end,
        fields.angle_start,
        end > start && end <= 180.0,
        "degrees above `angle_start_degrees`, at most 180",
        format_args!("{end} (`angle_start_degrees` is {start})"),
    );
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::{Decal, DecalCell, DecalFade, DecalImage};

    #[test]
    fn a_written_decal_takes_the_renderer_defaults() {
        let decal: Decal = RonSlice::document("s.ron", "(image: Cell(Arrow))")
            .parse()
            .expect("valid");
        assert_eq!(decal, Decal::new(DecalImage::Cell(DecalCell::Arrow)));
        // Same values as `ferro_render::DecalDesc::default()` and `DecalFade::default()`
        // (compared in `ferro_app`).
        assert_eq!(
            (
                decal.size,
                decal.color,
                decal.opacity,
                decal.normal_strength
            ),
            ([1.0; 3], [1.0; 3], 1.0, 1.0)
        );
        assert_eq!(decal.roughness, None);
        assert_eq!(
            decal.fade,
            DecalFade {
                lifetime: None,
                fade_out: 1.0,
                angle_start_degrees: 60.0,
                angle_end_degrees: 80.0
            }
        );
        assert!(decal.issues().is_empty());
        let sign: Decal = RonSlice::document(
            "s.ron",
            "(image: Rect(u_min: 0.5, v_min: 0.5, u_max: 1.0, v_max: 1.0), size: (0.45, 0.3, \
             0.75), roughness: 0.55, fade: (lifetime: 30, fade_out: 5))",
        )
        .parse()
        .expect("valid");
        assert_eq!(sign.roughness, Some(0.55));
        assert_eq!(sign.fade.lifetime, Some(30.0));
        assert_eq!(sign.fade.angle_end_degrees, 80.0, "the other fade defaults");
        assert!(sign.issues().is_empty());
    }

    #[test]
    fn the_image_is_required_and_typos_are_errors() {
        let missing = RonSlice::document("s.ron", "(size: (1, 1, 1))")
            .parse::<Decal>()
            .expect_err("no image");
        assert!(missing.message.contains("image"), "{}", missing.message);
        let typo = RonSlice::document("s.ron", "(image: Cell(Arow))")
            .parse::<Decal>()
            .expect_err("unknown cell");
        assert!(
            typo.message.contains("did you mean `Arrow`?"),
            "{}",
            typo.message
        );
        assert_eq!(
            serde_json::to_value(DecalImage::Cell(DecalCell::Dirt)).expect("json"),
            serde_json::json!({"Cell": "Dirt"})
        );
    }

    #[test]
    fn out_of_range_fields_are_listed() {
        let decal = Decal {
            image: DecalImage::Rect {
                u_min: 0.5,
                v_min: 0.0,
                u_max: 0.5,
                v_max: 1.0,
            },
            size: [1.0, 0.0, 1.0],
            color: [1.0, -1.0, 0.0],
            opacity: 1.5,
            roughness: Some(2.0),
            normal_strength: 5.0,
            fade: DecalFade {
                lifetime: Some(0.0),
                fade_out: 3.0,
                angle_start_degrees: 90.0,
                angle_end_degrees: 80.0,
            },
        };
        let fields: Vec<&str> = decal.issues().iter().map(|i| i.field).collect();
        assert_eq!(
            fields,
            [
                "image",
                "size",
                "color",
                "opacity",
                "roughness",
                "normal_strength",
                "fade.lifetime",
                "fade.fade_out",
                "fade.angle_end_degrees"
            ]
        );
        let issues = decal.issues();
        let end = issues
            .iter()
            .find(|issue| issue.field == "fade.angle_end_degrees")
            .expect("angle");
        assert_eq!(end.related, Some("fade.angle_start_degrees"));
        assert_eq!(end.found, "80 (`angle_start_degrees` is 90)");
        let nan = Decal {
            opacity: f32::NAN,
            ..Decal::new(DecalImage::Cell(DecalCell::Dirt))
        };
        assert_eq!(nan.issues()[0].field, "opacity");
        let forever = Decal {
            fade: DecalFade {
                fade_out: 100.0,
                ..DecalFade::default()
            },
            ..Decal::new(DecalImage::Cell(DecalCell::Dirt))
        };
        assert!(
            forever.issues().is_empty(),
            "without a lifetime any finite fade-out is fine"
        );
    }
}
