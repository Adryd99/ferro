//! How the shots of a shooter look and sound (design §6, §8, ADR-0155): presentation configured
//! by content, read by the engine's shot effects in `ferro_app` from every `Shot` event.

use ferro_core::AssetPath;
use ferro_ecs::Component;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::decal::{DecalCell, DecalFade, DecalImage, Look, LookFields, image_issue, look_issues};
use crate::limits::{Checks, FieldIssue};

/// Most effect files in one list of a [`ShotEffects`].
pub const MAX_SHOT_EFFECT_FILES: usize = 8;

/// Speed of a round in m/s by default: that of the engine's reference tracer
/// (`particles/tracer.ron`, ADR-0152).
pub const DEFAULT_TRACER_SPEED: f32 = 250.0;

/// Slowest round in m/s: at 1 m/s or more a round crosses any finite distance in a finite time,
/// so every round arrives at a time the renderer accepts (ADR-0155).
pub const MIN_TRACER_SPEED: f32 = 1.0;

/// Smallest edge of a bullet hole's box in meters (1 mm): a box the renderer can project, whose
/// volume stays well above its minimum (ADR-0153, ADR-0155).
pub const MIN_HOLE_SIZE: f32 = 0.001;

/// Largest edge of a bullet hole's box in meters: the mark of one shot (a scorch included) is
/// at most a meter wide; above it the value is a mistake (centimeters written as meters).
pub const MAX_HOLE_SIZE: f32 = 1.0;

/// The effects and the sound of every shot of the entity (the shooter, next to its `Hitscan`;
/// ADR-0155): particle effects at the muzzle and from the muzzle to the hit, on the surface hit
/// (world geometry or a character's hitbox), a bullet hole on world geometry, and a sound event.
/// Every list may be empty and every file is a path of the content folder:
///
/// ```ron
/// "ShotEffects": (
///     muzzle: ["particles/muzzle_flash.ron"],
///     muzzle_offset: (0.12, -0.1, -0.5),
///     tracer: "particles/tracer.ron",
///     impact: ["particles/impact_sparks.ron", "particles/dust.ron"],
///     blood: ["particles/blood.ron"],
///     hole: (size: 0.07, roughness: 0.95),
///     sound: "sounds/rifle_shot.ron",
/// )
/// ```
///
/// Presentation only (ADR-0007): the effects never change the simulation; the sound is a
/// request of the tick of the shot (`PlaySound`), like those of the game.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ShotEffects {
    /// Effects at the muzzle at every shot, their -Z along the shot (a muzzle flash).
    pub muzzle: Vec<AssetPath>,
    /// Where the muzzle is from the eye the shot leaves, in meters along the axes of the view
    /// (+X right, +Y up, -Z forward, along the shot): (0, 0, 0) is the eye; a first-person
    /// weapon is to the right, below and in front of it.
    pub muzzle_offset: [f32; 3],
    /// Effect of the round, from the muzzle towards the point hit (-Z along its way), removed
    /// when the round arrives.
    pub tracer: Option<AssetPath>,
    /// Speed of the round in m/s (finite, at least 1): the round arrives `distance /
    /// tracer_speed` seconds after the shot, when the tracer goes and the impact, the blood and
    /// the hole appear. The default is the speed of the reference tracer.
    pub tracer_speed: f32,
    /// Effects where a shot hits world geometry, their +Y along the surface normal (sparks,
    /// dust).
    pub impact: Vec<AssetPath>,
    /// Effects where a shot hits a hitbox (a character), their +Y along the surface normal.
    pub blood: Vec<AssetPath>,
    /// The bullet hole a shot leaves on world geometry; none leaves nothing.
    pub hole: Option<BulletHole>,
    /// The sound event of every shot (`sounds/rifle_shot.ron`), played by the shooter from the
    /// eye the shot leaves.
    pub sound: Option<AssetPath>,
}

impl Default for ShotEffects {
    /// No effect, no hole, no sound; the muzzle at the eye and the reference tracer's speed.
    fn default() -> Self {
        Self {
            muzzle: Vec::new(),
            muzzle_offset: [0.0; 3],
            tracer: None,
            tracer_speed: DEFAULT_TRACER_SPEED,
            impact: Vec::new(),
            blood: Vec::new(),
            hole: None,
            sound: None,
        }
    }
}

/// The decal a shot leaves where it hits world geometry (ADR-0153, ADR-0155): the fields of a
/// scene `Decal` in a cubic box of `size` meters centered on the impact, facing along the
/// surface normal. Without a lifetime a hole stays until the ring of holes overwrites it (the
/// 256 most recent are kept, design §6).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BulletHole {
    /// The part of the atlas it shows (the atlas's bullet hole by default).
    pub image: DecalImage,
    /// Edge of the box in meters, from 0.001 (1 mm) to 1.
    pub size: f32,
    /// Linear RGB multiplier of the atlas color (finite, >= 0).
    pub color: [f32; 3],
    /// Multiplier of the atlas coverage, 0 to 1.
    pub opacity: f32,
    /// Roughness given to the surface where the hole covers it, 0 to 1; none keeps the
    /// surface's.
    pub roughness: Option<f32>,
    /// Strength of the atlas relief (the crater) over the surface's normal, 0 to 4.
    pub normal_strength: f32,
    /// How it fades with age (from the moment the round arrives) and with the angle of the
    /// surface.
    pub fade: DecalFade,
}

impl Default for BulletHole {
    /// The atlas's bullet hole in a 7 cm box, white, opaque, forever.
    fn default() -> Self {
        Self {
            image: DecalImage::Cell(DecalCell::BulletHole),
            size: 0.07,
            color: [1.0; 3],
            opacity: 1.0,
            roughness: None,
            normal_strength: 1.0,
            fade: DecalFade::default(),
        }
    }
}

/// The fields of the [`BulletHole`] of a [`ShotEffects`].
const HOLE_FIELDS: LookFields = LookFields {
    image: "hole.image",
    color: "hole.color",
    opacity: "hole.opacity",
    roughness: "hole.roughness",
    normal_strength: "hole.normal_strength",
    lifetime: "hole.fade.lifetime",
    fade_out: "hole.fade.fade_out",
    angle_start: "hole.fade.angle_start_degrees",
    angle_end: "hole.fade.angle_end_degrees",
};

impl BulletHole {
    /// Every field outside its valid range, as fields of a [`ShotEffects`] (`hole.size`).
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        self.check(&mut checks);
        checks.finish()
    }

    fn check(&self, checks: &mut Checks) {
        image_issue(checks, HOLE_FIELDS.image, self.image);
        checks.require(
            "hole.size",
            (MIN_HOLE_SIZE..=MAX_HOLE_SIZE).contains(&self.size),
            "a size in meters from 0.001 (1 mm) to 1",
            self.size,
        );
        look_issues(
            checks,
            &HOLE_FIELDS,
            &Look {
                color: self.color,
                opacity: self.opacity,
                roughness: self.roughness,
                normal_strength: self.normal_strength,
                fade: self.fade,
            },
        );
    }
}

impl ShotEffects {
    /// Every field outside its valid range, in field order.
    pub fn issues(&self) -> Vec<FieldIssue> {
        let mut checks = Checks::default();
        effect_list(&mut checks, "muzzle", &self.muzzle);
        let offset = self.muzzle_offset;
        checks.require(
            "muzzle_offset",
            offset.iter().all(|value| value.is_finite()),
            "a finite offset in meters",
            format!("{offset:?}"),
        );
        checks.require(
            "tracer_speed",
            is_round_speed(self.tracer_speed),
            "a finite speed of at least 1 m/s",
            self.tracer_speed,
        );
        effect_list(&mut checks, "impact", &self.impact);
        effect_list(&mut checks, "blood", &self.blood);
        if let Some(hole) = &self.hole {
            hole.check(&mut checks);
        }
        checks.finish()
    }

    /// The speed of the rounds in m/s: `tracer_speed` within its limits, otherwise
    /// [`DEFAULT_TRACER_SPEED`], the safe value the shots fall back to (ADR-0155).
    pub fn round_speed(&self) -> f32 {
        if is_round_speed(self.tracer_speed) {
            self.tracer_speed
        } else {
            DEFAULT_TRACER_SPEED
        }
    }

    /// Whether the shots have anything to show or play.
    pub fn is_empty(&self) -> bool {
        self.muzzle.is_empty()
            && self.tracer.is_none()
            && self.impact.is_empty()
            && self.blood.is_empty()
            && self.hole.is_none()
            && self.sound.is_none()
    }

    /// Every particle effect file named, with its field (`impact[1]`), in field order.
    pub fn effect_files(&self) -> Vec<(String, &AssetPath)> {
        let mut files: Vec<(String, &AssetPath)> = Vec::new();
        for (index, path) in self.muzzle.iter().enumerate() {
            files.push((format!("muzzle[{index}]"), path));
        }
        if let Some(tracer) = &self.tracer {
            files.push(("tracer".to_owned(), tracer));
        }
        for (index, path) in self.impact.iter().enumerate() {
            files.push((format!("impact[{index}]"), path));
        }
        for (index, path) in self.blood.iter().enumerate() {
            files.push((format!("blood[{index}]"), path));
        }
        files
    }
}

/// Whether `speed` is a valid `tracer_speed`: finite and at least [`MIN_TRACER_SPEED`].
fn is_round_speed(speed: f32) -> bool {
    speed.is_finite() && speed >= MIN_TRACER_SPEED
}

/// Records the issue of the list of effect files `field`, if it is too long.
fn effect_list(checks: &mut Checks, field: &'static str, list: &[AssetPath]) {
    checks.require(
        field,
        list.len() <= MAX_SHOT_EFFECT_FILES,
        "at most 8 effect files",
        format_args!("{} files", list.len()),
    );
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;

    use super::{
        BulletHole, DEFAULT_TRACER_SPEED, MAX_HOLE_SIZE, MIN_HOLE_SIZE, MIN_TRACER_SPEED,
        ShotEffects,
    };
    use crate::decal::{DecalCell, DecalFade, DecalImage};

    /// The example of the type's documentation.
    const RIFLE: &str = r#"(
    muzzle: ["particles/muzzle_flash.ron"],
    muzzle_offset: (0.12, -0.1, -0.5),
    tracer: "particles/tracer.ron",
    impact: ["particles/impact_sparks.ron", "particles/dust.ron"],
    blood: ["particles/blood.ron"],
    hole: (size: 0.07, roughness: 0.95),
    sound: "sounds/rifle_shot.ron",
)"#;

    #[test]
    fn the_documented_rifle_parses_with_its_defaults() {
        let effects: ShotEffects = RonSlice::document("p.ron", RIFLE).parse().expect("valid");
        assert_eq!(effects.muzzle_offset, [0.12, -0.1, -0.5]);
        assert_eq!(effects.tracer_speed, DEFAULT_TRACER_SPEED);
        assert_eq!(effects.impact.len(), 2);
        let hole = effects.hole.expect("a hole");
        assert_eq!(
            hole,
            BulletHole {
                roughness: Some(0.95),
                ..BulletHole::default()
            }
        );
        assert_eq!(hole.image, DecalImage::Cell(DecalCell::BulletHole));
        assert_eq!(hole.fade, DecalFade::default(), "kept until overwritten");
        assert!(effects.issues().is_empty());
        assert!(!effects.is_empty());
        let files: Vec<String> = effects
            .effect_files()
            .iter()
            .map(|(field, path)| format!("{field}={path}"))
            .collect();
        assert_eq!(
            files,
            [
                "muzzle[0]=particles/muzzle_flash.ron",
                "tracer=particles/tracer.ron",
                "impact[0]=particles/impact_sparks.ron",
                "impact[1]=particles/dust.ron",
                "blood[0]=particles/blood.ron"
            ]
        );
        let none: ShotEffects = RonSlice::document("p.ron", "()").parse().expect("valid");
        assert_eq!(none, ShotEffects::default());
        assert!(none.is_empty() && none.effect_files().is_empty());
    }

    #[test]
    fn out_of_range_fields_are_listed() {
        let path = ferro_core::AssetPath::parse("particles/a.ron").expect("a path");
        let effects = ShotEffects {
            impact: vec![path; 9],
            muzzle_offset: [0.0, f32::NAN, 0.0],
            tracer_speed: 0.0,
            hole: Some(BulletHole {
                size: -1.0,
                opacity: 2.0,
                ..BulletHole::default()
            }),
            ..ShotEffects::default()
        };
        let fields: Vec<&str> = effects.issues().iter().map(|i| i.field).collect();
        assert_eq!(
            fields,
            [
                "muzzle_offset",
                "tracer_speed",
                "impact",
                "hole.size",
                "hole.opacity"
            ],
            "in the order of the fields"
        );
        let typo = RonSlice::document("p.ron", "(hole: (sise: 0.1))")
            .parse::<ShotEffects>()
            .expect_err("typo");
        assert!(
            typo.message.contains("did you mean `size`?"),
            "{}",
            typo.message
        );
    }

    /// The fields of the issues of `effects`.
    fn issue_fields(effects: &ShotEffects) -> Vec<&'static str> {
        effects.issues().iter().map(|issue| issue.field).collect()
    }

    #[test]
    fn every_accepted_hole_and_speed_can_be_drawn() {
        // Holes too small to project (a box volume below the renderer's 1e-12) or too large
        // for a mark of one shot are out of range, and so are rounds so slow that their flight
        // overflows to an infinite time (ADR-0155).
        let with_hole = |size: f32| ShotEffects {
            hole: Some(BulletHole {
                size,
                ..BulletHole::default()
            }),
            ..ShotEffects::default()
        };
        for size in [1e-4, 0.0, 1.5, f32::INFINITY, f32::NAN] {
            assert_eq!(issue_fields(&with_hole(size)), ["hole.size"], "size {size}");
        }
        for size in [MIN_HOLE_SIZE, 0.07, MAX_HOLE_SIZE] {
            assert!(issue_fields(&with_hole(size)).is_empty(), "size {size}");
        }
        let issue = &with_hole(1e-4).issues()[0];
        assert_eq!(issue.expected, "a size in meters from 0.001 (1 mm) to 1");
        assert_eq!(issue.found, "0.0001");

        let with_speed = |tracer_speed: f32| ShotEffects {
            tracer_speed,
            ..ShotEffects::default()
        };
        for speed in [1e-40, 0.5, -250.0, f32::INFINITY, f32::NAN] {
            let effects = with_speed(speed);
            assert_eq!(issue_fields(&effects), ["tracer_speed"], "speed {speed}");
            assert_eq!(
                effects.round_speed(),
                DEFAULT_TRACER_SPEED,
                "the safe value"
            );
        }
        for speed in [MIN_TRACER_SPEED, 900.0, f32::MAX] {
            let effects = with_speed(speed);
            assert!(issue_fields(&effects).is_empty(), "speed {speed}");
            assert_eq!(effects.round_speed(), speed);
        }
    }
}
