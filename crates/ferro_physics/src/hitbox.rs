//! Hitboxes and hitscan: named damage volumes tested at explicit poses (ADR-0007, ADR-0009).
//!
//! Hitboxes never enter rapier, so they never collide with movement colliders; the caller passes
//! the pose of each target, usually the interpolated pose the player saw when clicking.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use ferro_core::Diagnostic;
use ferro_core::math::Vec3;
use ferro_ecs::Component;
use rapier3d::geometry::Ray as RapierRay;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{InvalidValue, diagnostics};
use crate::pose::Pose;
use crate::query::{Ray, query_reach};
use crate::shapes::PrimitiveShape;

/// One named damage volume, fixed to the entity's pose (not to bones, ADR-0007).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hitbox {
    /// Name reported by hits, e.g. `head`; unique within its [`Hitboxes`].
    pub name: String,
    /// The volume.
    pub shape: PrimitiveShape,
    /// Pose relative to the entity (default identity).
    #[serde(default)]
    pub offset: Pose,
    /// Damage multiplier of hits on this volume (default 1).
    #[serde(default = "default_multiplier")]
    pub damage_multiplier: f32,
}

fn default_multiplier() -> f32 {
    1.0
}

/// The hitboxes of an entity: `Hitboxes(parts: [(name: "head", shape: Sphere(radius: 0.12),
/// offset: (translation: (0.0, 1.62, 0.0)), damage_multiplier: 4.0), ...])`. As a component the
/// volumes follow the entity's `Transform` (ADR-0007, ADR-0042).
#[derive(Component, Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hitboxes {
    /// The volumes; where they overlap, the one the ray enters first is hit.
    pub parts: Vec<Hitbox>,
}

impl Hitboxes {
    /// The volume called `name`.
    pub fn get(&self, name: &str) -> Option<&Hitbox> {
        self.parts.iter().find(|part| part.name == name)
    }

    /// Content checks: unique non-empty names, valid shapes and poses, multipliers >= 0.
    pub fn validate(&self) -> Vec<Diagnostic> {
        diagnostics(self.problems())
    }

    fn problems(&self) -> Vec<InvalidValue> {
        let mut problems = Vec::new();
        let mut names = BTreeSet::new();
        for (index, part) in self.parts.iter().enumerate() {
            let at = format!("parts[{index}]");
            if part.name.trim().is_empty() {
                problems.push(InvalidValue::new(
                    format!("{at}.name"),
                    "a non-empty name",
                    format!("{:?}", part.name),
                ));
            } else if !names.insert(part.name.as_str()) {
                problems.push(InvalidValue::new(
                    format!("{at}.name"),
                    "a name not used by another part",
                    format!("{:?} twice", part.name),
                ));
            }
            if let Err(problem) = part.shape.check() {
                problems.push(problem.within(&format!("{at}.shape")));
            }
            if let Err(problem) = part.offset.check(&format!("{at}.offset")) {
                problems.push(problem);
            }
            if !(part.damage_multiplier.is_finite() && part.damage_multiplier >= 0.0) {
                problems.push(InvalidValue::new(
                    format!("{at}.damage_multiplier"),
                    "a finite value >= 0",
                    part.damage_multiplier.to_string(),
                ));
            }
        }
        problems
    }
}

/// A candidate for [`hitscan`]: an entity id, its hitboxes and the pose to test them at.
#[derive(Debug, Clone, Copy)]
pub struct HitscanTarget<'a> {
    /// User id reported by the hit.
    pub id: u64,
    /// Pose of the entity (e.g. interpolated with the `alpha` the player saw, ADR-0009).
    pub pose: Pose,
    /// The entity's hitboxes.
    pub hitboxes: &'a Hitboxes,
}

/// The hitbox struck by a hitscan ray.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HitboxHit {
    /// User id of the target.
    pub id: u64,
    /// Name of the hitbox.
    pub hitbox: String,
    /// Distance from the ray origin in meters.
    pub distance: f32,
    /// World-space impact point.
    pub point: Vec3,
    /// World-space surface normal at the impact (zero if the ray starts inside the volume).
    pub normal: Vec3,
    /// The hitbox's damage multiplier.
    pub damage_multiplier: f32,
}

/// Casts `ray` against the hitboxes of `targets` and returns the closest hit within
/// `max_distance` (`f32::INFINITY` for no limit), skipping target `exclude` (the shooter). Ties
/// are broken by smaller id, then by part order, so the result never depends on the order of
/// `targets` for distinct ids. Invalid hitbox shapes or target poses, a zero or non-finite
/// direction and a negative or NaN distance never hit. Walls are not tested here: see
/// [`crate::PhysicsWorld::hitscan`].
pub fn hitscan(
    ray: Ray,
    max_distance: f32,
    targets: &[HitscanTarget<'_>],
    exclude: Option<u64>,
) -> Option<HitboxHit> {
    let (origin, direction) = ray.normalized()?;
    let max_distance = query_reach(max_distance)?;
    let rapier_ray = RapierRay::new(origin, direction);
    let mut best: Option<Candidate<'_>> = None;
    for target in targets.iter().filter(|t| Some(t.id) != exclude) {
        if target.pose.check("pose").is_err() {
            continue;
        }
        for (index, part) in target.hitboxes.parts.iter().enumerate() {
            if part.shape.check().is_err() {
                continue;
            }
            let pose = target.pose.mul_pose(&part.offset).to_rapier();
            let Some(hit) = part.shape.cast_ray(&pose, &rapier_ray, max_distance) else {
                continue;
            };
            let candidate = Candidate {
                distance: hit.time_of_impact,
                id: target.id,
                index,
                part,
                normal: hit.normal,
            };
            if best
                .as_ref()
                .is_none_or(|b| candidate.cmp_key(b) == Ordering::Less)
            {
                best = Some(candidate);
            }
        }
    }
    best.map(|c| HitboxHit {
        id: c.id,
        hitbox: c.part.name.clone(),
        distance: c.distance,
        point: origin + direction * c.distance,
        normal: c.normal,
        damage_multiplier: c.part.damage_multiplier,
    })
}

struct Candidate<'a> {
    distance: f32,
    id: u64,
    index: usize,
    part: &'a Hitbox,
    normal: Vec3,
}

impl Candidate<'_> {
    fn cmp_key(&self, other: &Self) -> Ordering {
        self.distance
            .total_cmp(&other.distance)
            .then(self.id.cmp(&other.id))
            .then(self.index.cmp(&other.index))
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Quat, Vec3};

    use super::{Hitbox, Hitboxes, HitscanTarget, hitscan};
    use crate::pose::Pose;
    use crate::query::Ray;
    use crate::shapes::PrimitiveShape;

    fn sphere(name: &str, y: f32, radius: f32, multiplier: f32) -> Hitbox {
        Hitbox {
            name: name.to_owned(),
            shape: PrimitiveShape::Sphere { radius },
            offset: Pose::from_translation(Vec3::new(0.0, y, 0.0)),
            damage_multiplier: multiplier,
        }
    }

    #[test]
    fn closest_volume_wins_and_exclusion_applies() {
        let hitboxes = Hitboxes {
            parts: vec![
                sphere("head", 1.6, 0.15, 4.0),
                sphere("body", 1.2, 0.3, 1.0),
            ],
        };
        let near = HitscanTarget {
            id: 2,
            pose: Pose::from_translation(Vec3::new(0.0, 0.0, -5.0)),
            hitboxes: &hitboxes,
        };
        let far = HitscanTarget {
            id: 1,
            pose: Pose::from_translation(Vec3::new(0.0, 0.0, -10.0)),
            hitboxes: &hitboxes,
        };
        let ray = Ray::new(Vec3::new(0.0, 1.6, 0.0), Vec3::NEG_Z);
        let hit = hitscan(ray, 100.0, &[far, near], None).expect("hit");
        assert_eq!((hit.id, hit.hitbox.as_str()), (2, "head"));
        assert!((hit.distance - 4.85).abs() < 1e-4, "{}", hit.distance);
        assert!(hit.normal.abs_diff_eq(Vec3::Z, 1e-4));
        assert_eq!(hit.damage_multiplier, 4.0);
        let behind = hitscan(ray, 100.0, &[far, near], Some(2)).expect("hit through");
        assert_eq!(behind.id, 1);
        assert!(
            hitscan(ray, 4.0, &[far, near], None).is_none(),
            "out of range"
        );
        assert!(hitscan(Ray::new(Vec3::ZERO, Vec3::ZERO), 10.0, &[near], None).is_none());
    }

    #[test]
    fn rotated_targets_carry_their_offsets() {
        let hitboxes = Hitboxes {
            parts: vec![sphere("tip", 1.0, 0.1, 2.0)],
        };
        // Lying on its side: the +Y offset now points along -X.
        let target = HitscanTarget {
            id: 5,
            pose: Pose::new(
                Vec3::new(0.0, 0.0, -3.0),
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            ),
            hitboxes: &hitboxes,
        };
        let ray = Ray::new(Vec3::new(-1.0, 0.0, 0.0), Vec3::NEG_Z);
        assert_eq!(
            hitscan(ray, 10.0, &[target], None).map(|h| h.hitbox),
            Some("tip".to_owned())
        );
    }

    #[test]
    fn ties_prefer_smaller_ids_whatever_the_order() {
        let hitboxes = Hitboxes {
            parts: vec![sphere("body", 0.0, 0.5, 1.0)],
        };
        let a = HitscanTarget {
            id: 9,
            pose: Pose::from_translation(Vec3::new(0.0, 0.0, -2.0)),
            hitboxes: &hitboxes,
        };
        let b = HitscanTarget { id: 4, ..a };
        let ray = Ray::new(Vec3::ZERO, Vec3::NEG_Z);
        assert_eq!(hitscan(ray, 10.0, &[a, b], None).map(|h| h.id), Some(4));
        assert_eq!(hitscan(ray, 10.0, &[b, a], None).map(|h| h.id), Some(4));
    }

    #[test]
    fn validation_reports_names_and_multipliers() {
        let hitboxes = Hitboxes {
            parts: vec![
                sphere("head", 1.6, 0.15, 4.0),
                sphere("head", 1.2, 0.3, -1.0),
                sphere("", 0.5, 0.0, 1.0),
            ],
        };
        let fields: Vec<_> = hitboxes
            .validate()
            .into_iter()
            .filter_map(|d| d.field)
            .collect();
        assert_eq!(
            fields,
            [
                "parts[1].name",
                "parts[1].damage_multiplier",
                "parts[2].name",
                "parts[2].shape.radius"
            ]
        );
        assert!(hitboxes.get("head").is_some());
    }

    #[test]
    fn ron_hitboxes() {
        let text = r#"Hitboxes(parts: [
            (name: "head", shape: Sphere(radius: 0.12), offset: (translation: (0.0, 1.62, 0.0)), damage_multiplier: 4.0),
            (name: "body", shape: Box(half_extents: (0.22, 0.3, 0.14)), offset: (translation: (0.0, 1.2, 0.0))),
            (name: "legs", shape: Capsule(half_height: 0.3, radius: 0.14), offset: (translation: (0.0, 0.5, 0.0)), damage_multiplier: 0.75),
        ])"#;
        let hitboxes: Hitboxes = ferro_core::from_ron(text, "prefabs/bot.ron").expect("hitboxes");
        assert_eq!(hitboxes.parts.len(), 3);
        assert_eq!(hitboxes.get("body").map(|b| b.damage_multiplier), Some(1.0));
        assert!(hitboxes.validate().is_empty());
    }
}
