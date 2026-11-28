//! Scene queries with deterministic results (ADR-0040): the closest hit is the minimum of
//! (distance, id, collider index) over every candidate, so ties never depend on the BVH.

use std::cmp::Ordering;

use ferro_core::math::Vec3;
use rapier3d::geometry::{
    BoundingVolume, Collider as RapierCollider, ColliderHandle, Ray as RapierRay,
};
use rapier3d::math::Pose as RapierPose;
use rapier3d::parry::query::{ShapeCastOptions, ShapeCastStatus};
use rapier3d::pipeline::{QueryFilter as RapierFilter, QueryPipeline};
use serde::{Deserialize, Serialize};

use crate::hitbox::{HitboxHit, HitscanTarget, hitscan};
use crate::layers::{Layer, QueryFilter};
use crate::pose::Pose;
use crate::shapes::PrimitiveShape;
use crate::world::{PhysicsWorld, collider_info};

/// A half-line from `origin` along `direction` (any non-zero length; distances are meters).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ray {
    /// Start point in meters.
    pub origin: Vec3,
    /// Direction; normalized by the queries.
    pub direction: Vec3,
}

impl Ray {
    /// A ray from `origin` along `direction`.
    pub fn new(origin: Vec3, direction: Vec3) -> Self {
        Self { origin, direction }
    }

    /// The point `distance` meters along the ray (origin if the direction is zero).
    pub fn point_at(&self, distance: f32) -> Vec3 {
        self.origin + self.direction.normalize_or_zero() * distance
    }

    /// Origin and unit direction, or `None` for a zero or non-finite ray.
    pub(crate) fn normalized(&self) -> Option<(Vec3, Vec3)> {
        if !self.origin.is_finite() {
            return None;
        }
        self.direction
            .try_normalize()
            .map(|direction| (self.origin, direction))
    }
}

/// A collider struck by a ray.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RayHit {
    /// User id of the body.
    pub id: u64,
    /// Index of the collider in the body's collider list.
    pub collider: u32,
    /// Distance from the ray origin in meters (0 if the ray starts inside a solid shape).
    pub distance: f32,
    /// World-space impact point.
    pub point: Vec3,
    /// World-space surface normal (zero if the ray starts inside).
    pub normal: Vec3,
}

/// A collider struck by a swept shape.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShapeHit {
    /// User id of the body.
    pub id: u64,
    /// Index of the collider in the body's collider list.
    pub collider: u32,
    /// Distance travelled before the contact, in meters (0 if overlapping at the start).
    pub distance: f32,
    /// World-space contact point on the struck collider; if the shapes overlap at the start,
    /// the swept shape's starting position (as a ray starting inside reports its origin).
    pub point: Vec3,
    /// World-space unit outward normal of the struck collider at the contact (zero if the
    /// shapes overlap at the start).
    pub normal: Vec3,
}

/// What a shot hit first (see [`PhysicsWorld::hitscan`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ShotHit {
    /// A movement collider (usually a wall).
    World(RayHit),
    /// A hitbox.
    Hitbox(HitboxHit),
}

impl ShotHit {
    /// Distance from the shot origin in meters.
    pub fn distance(&self) -> f32 {
        match self {
            Self::World(hit) => hit.distance,
            Self::Hitbox(hit) => hit.distance,
        }
    }
}

fn order(a: (f32, u64, u32), b: (f32, u64, u32)) -> Ordering {
    a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
}

fn ray_order(a: &RayHit, b: &RayHit) -> Ordering {
    order(
        (a.distance, a.id, a.collider),
        (b.distance, b.id, b.collider),
    )
}

/// The distance a query may travel: `max_distance` itself, `f32::MAX` for `+inf` (no limit),
/// `None` (nothing is hit) for a negative or NaN distance. Every query and hitscan uses it.
pub(crate) fn query_reach(max_distance: f32) -> Option<f32> {
    (max_distance >= 0.0).then(|| max_distance.min(f32::MAX))
}

/// The bodies a query may return on top of what its filter says, by id: all of them for the
/// id-based API, those of live entities for the ECS queries (ADR-0042).
pub(crate) type Among<'a> = &'a dyn Fn(u64) -> bool;

/// Every body ([`Among`]).
pub(crate) fn every_body(_: u64) -> bool {
    true
}

impl PhysicsWorld {
    /// Runs `f` with rapier queries restricted to the colliders `filter` accepts, of the bodies
    /// `among` accepts.
    fn with_queries<R>(
        &self,
        filter: &QueryFilter,
        among: Among<'_>,
        f: impl FnOnce(&QueryPipeline<'_>) -> R,
    ) -> R {
        let accepts = |_: ColliderHandle, collider: &RapierCollider| {
            let (id, _, membership) = collider_info(collider);
            filter.accepts(id, membership, collider.is_sensor()) && among(id)
        };
        let queries = self
            .rapier
            .query_pipeline_with_filter(RapierFilter::new().predicate(&accepts));
        f(&queries)
    }

    /// The closest collider hit by `ray` within `max_distance` meters (`f32::INFINITY` for no
    /// limit); ties go to the smaller id, then the smaller collider index. Degenerate input
    /// (zero or non-finite ray, negative or NaN distance) never hits.
    pub fn raycast(&self, ray: Ray, max_distance: f32, filter: &QueryFilter) -> Option<RayHit> {
        self.raycast_among(ray, max_distance, filter, &every_body)
    }

    /// [`Self::raycast`] among the bodies `among` accepts.
    pub(crate) fn raycast_among(
        &self,
        ray: Ray,
        max_distance: f32,
        filter: &QueryFilter,
        among: Among<'_>,
    ) -> Option<RayHit> {
        self.ray_hits(ray, max_distance, filter, among)
            .into_iter()
            .min_by(ray_order)
    }

    /// Every collider hit by `ray` within `max_distance` (one hit per collider, where the ray
    /// enters it), sorted by distance, then id, then collider index.
    pub fn raycast_all(&self, ray: Ray, max_distance: f32, filter: &QueryFilter) -> Vec<RayHit> {
        self.raycast_all_among(ray, max_distance, filter, &every_body)
    }

    /// [`Self::raycast_all`] among the bodies `among` accepts.
    pub(crate) fn raycast_all_among(
        &self,
        ray: Ray,
        max_distance: f32,
        filter: &QueryFilter,
        among: Among<'_>,
    ) -> Vec<RayHit> {
        let mut hits = self.ray_hits(ray, max_distance, filter, among);
        hits.sort_by(ray_order);
        hits
    }

    fn ray_hits(
        &self,
        ray: Ray,
        max_distance: f32,
        filter: &QueryFilter,
        among: Among<'_>,
    ) -> Vec<RayHit> {
        let (Some((origin, direction)), Some(reach)) =
            (ray.normalized(), query_reach(max_distance))
        else {
            return Vec::new();
        };
        let rapier_ray = RapierRay::new(origin, direction);
        self.with_queries(filter, among, |queries| {
            queries
                .intersect_ray(rapier_ray, reach, true)
                .map(|(_, collider, hit)| {
                    let (id, index, _) = collider_info(collider);
                    RayHit {
                        id,
                        collider: index,
                        distance: hit.time_of_impact,
                        point: origin + direction * hit.time_of_impact,
                        normal: hit.normal,
                    }
                })
                .collect()
        })
    }

    /// Sweeps `shape` from `pose` along `direction` for up to `max_distance` meters
    /// (`f32::INFINITY` for no limit) and returns the first collider it touches (ties: smaller
    /// id, then collider index). Degenerate input (invalid shape, zero direction, non-finite
    /// pose, negative or NaN distance) never hits.
    pub fn shapecast(
        &self,
        shape: &PrimitiveShape,
        pose: Pose,
        direction: Vec3,
        max_distance: f32,
        filter: &QueryFilter,
    ) -> Option<ShapeHit> {
        self.shapecast_among(shape, pose, direction, max_distance, filter, &every_body)
    }

    /// [`Self::shapecast`] among the bodies `among` accepts.
    pub(crate) fn shapecast_among(
        &self,
        shape: &PrimitiveShape,
        pose: Pose,
        direction: Vec3,
        max_distance: f32,
        filter: &QueryFilter,
        among: Among<'_>,
    ) -> Option<ShapeHit> {
        if shape.check().is_err() || pose.check("pose").is_err() {
            return None;
        }
        let reach = query_reach(max_distance)?;
        let direction = direction.try_normalize()?;
        let cast = shape.to_shared();
        let start = pose.to_rapier();
        let end = RapierPose::from_parts(start.translation + direction * reach, start.rotation);
        let swept = cast.compute_aabb(&start).merged(&cast.compute_aabb(&end));
        let options = ShapeCastOptions {
            max_time_of_impact: reach,
            target_distance: 0.0,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        self.with_queries(filter, among, |queries| {
            queries
                .intersect_aabb_conservative(swept)
                .filter_map(|(_, collider)| {
                    let at = collider.position();
                    // The collider is the first shape, so the witness and normal are its own.
                    let hit = queries
                        .dispatcher
                        .cast_shapes(
                            &at.inv_mul(&start),
                            at.rotation.inverse() * direction,
                            collider.shape(),
                            cast.as_ref(),
                            options,
                        )
                        .ok()??;
                    let (id, index, _) = collider_info(collider);
                    // Overlapping at the start, parry's geometry is a penetration estimate
                    // (for two balls not even a unit normal): report the start, as rays do.
                    let (point, normal) =
                        if hit.status == ShapeCastStatus::PenetratingOrWithinTargetDist {
                            (pose.translation, Vec3::ZERO)
                        } else {
                            (
                                at * hit.witness1,
                                (at.rotation * hit.normal1).normalize_or_zero(),
                            )
                        };
                    Some(ShapeHit {
                        id,
                        collider: index,
                        distance: hit.time_of_impact,
                        point,
                        normal,
                    })
                })
                .min_by(|a, b| {
                    order(
                        (a.distance, a.id, a.collider),
                        (b.distance, b.id, b.collider),
                    )
                })
        })
    }

    /// The ids of the bodies with a collider overlapping `shape` at `pose`, ascending and
    /// unique (trigger volumes need [`QueryFilter::with_sensors`]). Degenerate input overlaps
    /// nothing.
    pub fn overlap(&self, shape: &PrimitiveShape, pose: Pose, filter: &QueryFilter) -> Vec<u64> {
        self.overlap_among(shape, pose, filter, &every_body)
    }

    /// [`Self::overlap`] among the bodies `among` accepts.
    pub(crate) fn overlap_among(
        &self,
        shape: &PrimitiveShape,
        pose: Pose,
        filter: &QueryFilter,
        among: Among<'_>,
    ) -> Vec<u64> {
        if shape.check().is_err() || pose.check("pose").is_err() {
            return Vec::new();
        }
        let probe = shape.to_shared();
        let mut ids: Vec<u64> = self.with_queries(filter, among, |queries| {
            queries
                .intersect_shape(pose.to_rapier(), probe.as_ref())
                .map(|(_, collider)| collider_info(collider).0)
                .collect()
        });
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// A hitscan shot within `max_distance` (`f32::INFINITY` for no limit): the closest of the
    /// solid world colliders accepted by `filter` (without the `Hitbox` layer: walls block,
    /// sensors never do, whatever `filter.sensors` says) and, if `filter` contains
    /// [`Layer::Hitbox`], the hitboxes of `targets` at their given poses (ADR-0009).
    /// `filter.exclude` skips the shooter in both. At equal distance the world wins.
    pub fn hitscan(
        &self,
        ray: Ray,
        max_distance: f32,
        filter: &QueryFilter,
        targets: &[HitscanTarget<'_>],
    ) -> Option<ShotHit> {
        self.hitscan_among(ray, max_distance, filter, targets, &every_body)
    }

    /// [`Self::hitscan`] with the world colliders of the bodies `among` accepts.
    pub(crate) fn hitscan_among(
        &self,
        ray: Ray,
        max_distance: f32,
        filter: &QueryFilter,
        targets: &[HitscanTarget<'_>],
        among: Among<'_>,
    ) -> Option<ShotHit> {
        let reach = query_reach(max_distance)?;
        let world_filter = QueryFilter {
            layers: filter.layers.without(Layer::Hitbox),
            exclude: filter.exclude,
            sensors: false,
        };
        let wall = if world_filter.layers.is_empty() {
            None
        } else {
            self.raycast_among(ray, reach, &world_filter, among)
        };
        let reach = wall.map_or(reach, |hit| hit.distance);
        let hitbox = if filter.layers.contains(Layer::Hitbox) {
            hitscan(ray, reach, targets, filter.exclude)
        } else {
            None
        };
        match (hitbox, wall) {
            (Some(hitbox), Some(wall)) if hitbox.distance < wall.distance => {
                Some(ShotHit::Hitbox(hitbox))
            }
            (_, Some(wall)) => Some(ShotHit::World(wall)),
            (hitbox, None) => hitbox.map(ShotHit::Hitbox),
        }
    }
}
