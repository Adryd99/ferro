//! Kinematic character controller: a vertical capsule moved by rapier's controller against the
//! `World` layer, with step climbing, a slope limit and ground snapping (ADR-0040, ADR-0041).
//!
//! Rapier slides the capsule along walls and slopes; steps and ground snapping are ours.
//! Rapier's autostep measures the step `min_width` ahead but advances only by the tick's move,
//! so a round capsule moving a few centimeters per tick (128 Hz) lands back on the step edge
//! and slides off: we use an up/side/down pass instead, as Quake and PhysX do. Like Source's
//! `StepMove`, the pass is tried whenever something shortens a move on the ground (a step, the
//! edge the capsule rides, a ramp: the slide keeps only `cos²` of the move up a slope) and the
//! farther move wins, so walkable ramps and stairs keep the full horizontal move. Rapier's snap
//! casts from inside the skin, so on large boxes the GJK error accumulates tick after tick and
//! the capsule sinks: our casts toward the ground start `GROUND_LIFT` (5 cm) above the capsule.
//!
//! Two details keep the feet still against walls: a vertical cast that only grazed a wall the
//! capsule rests against is repeated a skin away from it, and walking only rises up walkable
//! ramps (rapier nudges the capsule 0.1 mm along every normal it hits, which would otherwise add
//! up to climbing the foot of a steep slope).

use ferro_core::Diagnostic;
use ferro_core::math::Vec3;
use ferro_ecs::Component;
use rapier3d::control::{CharacterLength, KinematicCharacterController};
use rapier3d::geometry::{
    Collider as RapierCollider, ColliderHandle, Ray as RapierRay, Shape, ShapeCastHit,
};
use rapier3d::math::Pose as RapierPose;
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::pipeline::{QueryFilter as RapierFilter, QueryPipeline};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::body::{Collider, RigidBody};
use crate::error::{InvalidValue, PhysicsError, diagnostics};
use crate::layers::{CollisionLayers, Layer};
use crate::pose::Pose;
use crate::shapes::ColliderShape;
use crate::world::{PhysicsWorld, collider_info};

/// The character's capsule and how it climbs, loadable from RON. The body origin is at the
/// feet: the capsule floats `skin` above it, so a character standing on the ground has its
/// origin exactly on the ground. Defaults: ADR-0041. As a component, with a `Transform`, it makes
/// the entity a character (ADR-0042).
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterController {
    /// Capsule radius in meters (default 0.3).
    pub radius: f32,
    /// Total capsule height in meters, bottom to top (default 1.8).
    pub height: f32,
    /// Highest step climbed without jumping, in meters (default 0.35, 0 disables steps).
    pub step_height: f32,
    /// Steepest walkable slope in degrees; steeper surfaces act as walls (default 45).
    pub max_slope_degrees: f32,
    /// Drop followed while staying grounded, e.g. down stairs, in meters (default 0.35).
    pub snap_to_ground: f32,
    /// Gap kept between the capsule and the world, in meters (default 0.01).
    pub skin: f32,
}

impl Default for CharacterController {
    fn default() -> Self {
        Self {
            radius: 0.3,
            height: 1.8,
            step_height: 0.35,
            max_slope_degrees: 45.0,
            snap_to_ground: 0.35,
            skin: 0.01,
        }
    }
}

impl CharacterController {
    /// Content checks beyond parsing; empty when valid.
    pub fn validate(&self) -> Vec<Diagnostic> {
        diagnostics(self.problems())
    }

    fn problems(&self) -> Vec<InvalidValue> {
        let mut problems = Vec::new();
        let mut require = |ok: bool, field: &str, expected: &str, value: f32| {
            if !(ok && value.is_finite()) {
                problems.push(InvalidValue::new(field, expected, value.to_string()));
            }
        };
        require(
            self.radius > 0.0,
            "radius",
            "a finite value > 0",
            self.radius,
        );
        require(
            self.height >= 2.0 * self.radius,
            "height",
            "a finite value >= 2 * radius",
            self.height,
        );
        require(
            self.step_height >= 0.0 && self.step_height < self.height,
            "step_height",
            "a finite value in [0, height)",
            self.step_height,
        );
        require(
            self.max_slope_degrees > 0.0 && self.max_slope_degrees < 90.0,
            "max_slope_degrees",
            "an angle in (0, 90) degrees",
            self.max_slope_degrees,
        );
        require(
            self.snap_to_ground >= 0.0,
            "snap_to_ground",
            "a finite value >= 0",
            self.snap_to_ground,
        );
        require(
            self.skin > 0.0 && self.skin < self.radius,
            "skin",
            "a finite value in (0, radius)",
            self.skin,
        );
        problems
    }

    /// The movement collider: a Y capsule spanning `skin..skin + height` above the feet.
    pub fn collider(&self) -> Collider {
        Collider {
            friction: 0.0,
            ..Collider::new(ColliderShape::Capsule {
                half_height: (self.height * 0.5 - self.radius).max(0.0),
                radius: self.radius,
            })
            .with_offset(Pose::from_translation(Vec3::new(
                0.0,
                self.skin + self.height * 0.5,
                0.0,
            )))
        }
    }

    fn max_slope(&self) -> f32 {
        self.max_slope_degrees.to_radians()
    }

    /// Rapier's controller for the slide: steps and ground snapping are ours (module docs).
    fn rapier(&self) -> KinematicCharacterController {
        KinematicCharacterController {
            up: Vec3::Y,
            offset: CharacterLength::Absolute(self.skin),
            slide: true,
            autostep: None,
            max_slope_climb_angle: self.max_slope(),
            min_slope_slide_angle: self.max_slope(),
            snap_to_ground: None,
            ..KinematicCharacterController::default()
        }
    }

    fn walkable(&self, normal: Vec3) -> bool {
        normal.y > 0.0 && Vec3::Y.angle_between(normal) <= self.max_slope()
    }
}

/// What [`PhysicsWorld::move_character`] did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterMove {
    /// The translation actually applied (desired minus what the world blocked, plus steps and
    /// ground snapping), in meters.
    pub translation: Vec3,
    /// Touching walkable ground (or a step edge) after the move.
    pub grounded: bool,
    /// Unit outward normals of the surfaces the move ran into that are not ground: walls,
    /// slopes steeper than the limit, ceilings. In the order they were hit, without repeats;
    /// walkable ground, ramps and steps climbed never appear, nor the edge or slope a landing
    /// ends on. [`crate::movement::resolve_move`] clips the velocity against them.
    pub walls: Vec<Vec3>,
}

/// Moves shorter than wanted by more than this, in meters, count as blocked.
const STEP_EPSILON: f32 = 1.0e-4;
/// Wall normals closer than this (`1 - cos` of the angle between them) are the same wall.
const SAME_WALL: f32 = 1.0e-4;
/// Walkable ground whose normal has a `y` below this (tilted by more than about 0.8°) is a
/// ramp.
const LEVEL_Y: f32 = 0.9999;
/// On a landing, contacts whose normal points up by more than this (its `y`) are the edge or
/// slope landed on, not walls: a landing keeps its horizontal speed.
const LANDING_SUPPORT_Y: f32 = 1.0e-3;
/// How far past and above a step edge the walkable top is probed, in meters.
const STEP_PROBE: f32 = 0.05;
/// Casts towards the ground start this far above the capsule, so they never begin inside the
/// skin and their errors never accumulate from tick to tick (meters).
const GROUND_LIFT: f32 = 0.05;
/// A support this far below the resting position still counts as standing on it (meters).
const GROUND_TOLERANCE: f32 = 0.05;
/// The ground snap lifts the capsule off walkable ground (and only off it) by at most this much
/// per tick, in meters: enough to undo a shape-cast error, never enough to climb anything.
const MAX_SNAP_RISE: f32 = 1.0e-3;
/// A vertical cast stopped by a surface whose normal is this close to perpendicular to it (the
/// `|cos|` between normal and direction, about 3°) only grazed a wall the capsule rests
/// against: moving along a surface never closes the gap to it.
const GRAZE_COS: f32 = 0.05;
/// How many times a grazing vertical cast is repeated a skin away from the wall (a corner
/// needs two).
const GRAZE_RETRIES: usize = 2;

impl PhysicsWorld {
    /// Adds character `id`: a kinematic body with its feet at `feet` and the capsule of
    /// `controller` (usually [`CollisionLayers::player`] or [`CollisionLayers::bot`]). The body
    /// never rotates: the facing of a character is gameplay state, kept in its entity's
    /// transform (where its hitboxes follow it, ADR-0007), so its pose reads back with the
    /// identity rotation and [`PhysicsWorld::write_back`] copies only the translation. Change
    /// it with [`Self::set_character_controller`], `set_layers` or `set_pose`, never with
    /// `update_body` or `set_colliders` ([`PhysicsError::CharacterBody`]).
    pub fn add_character(
        &mut self,
        id: u64,
        feet: Vec3,
        controller: &CharacterController,
        layers: CollisionLayers,
    ) -> Result<(), PhysicsError> {
        if let Some(problem) = controller.problems().into_iter().next() {
            return Err(PhysicsError::Invalid {
                id,
                problem: problem.within("controller"),
            });
        }
        self.insert(
            id,
            Pose::from_translation(feet),
            &RigidBody::kinematic(),
            &[controller.collider()],
            layers,
            Some(*controller),
        )
    }

    /// Replaces the controller settings of character `id` and rebuilds its capsule.
    pub fn set_character_controller(
        &mut self,
        id: u64,
        controller: &CharacterController,
    ) -> Result<(), PhysicsError> {
        if let Some(problem) = controller.problems().into_iter().next() {
            return Err(PhysicsError::Invalid {
                id,
                problem: problem.within("controller"),
            });
        }
        let slot = self.bodies.get(&id).ok_or(PhysicsError::UnknownId { id })?;
        if slot.character.is_none() {
            return Err(PhysicsError::NotCharacter { id });
        }
        let layers = slot.layers;
        self.replace_colliders(id, &[controller.collider()], layers)?;
        if let Some(slot) = self.bodies.get_mut(&id) {
            slot.character = Some(*controller);
        }
        Ok(())
    }

    /// The controller settings of character `id`.
    pub fn character_controller(&self, id: u64) -> Option<&CharacterController> {
        self.bodies.get(&id)?.character.as_ref()
    }

    /// Moves character `id` by `desired` meters this tick against the `World` layer (never
    /// sensors, never itself): slides along walls, climbs steps up to `step_height`, treats
    /// slopes steeper than the limit as walls and snaps to the ground. The result becomes the
    /// body's kinematic target, reached at the next [`PhysicsWorld::step`]; moves within one
    /// tick chain from the previous target. Applies pending structural changes first
    /// ([`PhysicsWorld::refresh`]).
    pub fn move_character(
        &mut self,
        id: u64,
        desired: Vec3,
        dt: f32,
    ) -> Result<CharacterMove, PhysicsError> {
        if !desired.is_finite() {
            return Err(PhysicsError::Invalid {
                id,
                problem: InvalidValue::new(
                    "desired",
                    "three finite values",
                    format!("{:?}", desired.to_array()),
                ),
            });
        }
        if !(dt.is_finite() && dt > 0.0) {
            return Err(PhysicsError::InvalidTimeStep { dt });
        }
        self.refresh();
        let slot = self.bodies.get(&id).ok_or(PhysicsError::UnknownId { id })?;
        let controller = slot.character.ok_or(PhysicsError::NotCharacter { id })?;
        let body_handle = slot.handle;
        let capsule = *slot
            .colliders
            .first()
            .ok_or(PhysicsError::MissingCapsule { id })?;
        let start = *self
            .rapier
            .bodies
            .get(body_handle)
            .ok_or(PhysicsError::UnknownId { id })?
            .next_position();
        let movement = self.sweep_character(id, capsule, &start, &controller, desired, dt)?;
        let body = self
            .rapier
            .bodies
            .get_mut(body_handle)
            .ok_or(PhysicsError::UnknownId { id })?;
        body.set_next_kinematic_translation(start.translation + movement.translation);
        Ok(movement)
    }

    fn sweep_character(
        &self,
        id: u64,
        capsule: ColliderHandle,
        start: &RapierPose,
        controller: &CharacterController,
        desired: Vec3,
        dt: f32,
    ) -> Result<CharacterMove, PhysicsError> {
        let collider = self
            .rapier
            .colliders
            .get(capsule)
            .ok_or(PhysicsError::MissingCapsule { id })?;
        let local = collider
            .position_wrt_parent()
            .copied()
            .unwrap_or(RapierPose::IDENTITY);
        let shape_pose = *start * local;
        let world_only = |_: ColliderHandle, other: &RapierCollider| {
            let (other_id, _, membership) = collider_info(other);
            other_id != id && membership.contains(Layer::World)
        };
        let filter = RapierFilter::new().exclude_sensors().predicate(&world_only);
        let queries = self.rapier.query_pipeline_with_filter(filter);
        let sweep = CharacterSweep {
            queries: &queries,
            shape: collider.shape(),
            start: shape_pose,
            controller,
            dt,
        };
        Ok(sweep.run(desired))
    }
}

/// What rapier's slide did.
struct Slide {
    /// The translation it allows.
    translation: Vec3,
    /// Normals of the surfaces it ran into that are not walkable, once each.
    walls: Vec<Vec3>,
    /// It met walkable ground that is not level: a ramp, the one reason to rise when walking.
    ramp: bool,
}

/// One controller move: rapier's slide, our step pass when something shortened it on the
/// ground, then our ground snap.
struct CharacterSweep<'q, 'a> {
    queries: &'q QueryPipeline<'a>,
    shape: &'q dyn Shape,
    start: RapierPose,
    controller: &'q CharacterController,
    dt: f32,
}

impl CharacterSweep<'_, '_> {
    fn run(&self, desired: Vec3) -> CharacterMove {
        let rising = desired.y > 0.0;
        let on_ground = !rising && self.ground_below(&self.start, GROUND_TOLERANCE).is_some();
        if !on_ground {
            let Slide {
                translation,
                mut walls,
                ..
            } = self.slide(&self.start, desired);
            let end = self.start.append_translation(translation);
            let grounded = !rising && self.ground_below(&end, GROUND_TOLERANCE).is_some();
            if grounded {
                // Landing: what points up is the edge or slope landed on.
                walls.retain(|normal| normal.y <= LANDING_SUPPORT_Y);
            }
            return CharacterMove {
                translation,
                grounded,
                walls,
            };
        }
        // On the ground the snap below keeps the capsule down: pushing it into the floor only
        // trips rapier's slide (it can stall when it starts inside the skin).
        let horizontal = Vec3::new(desired.x, 0.0, desired.z);
        let Slide {
            mut translation,
            walls,
            ramp,
        } = self.slide(&self.start, horizontal);
        // Whatever shortened the move (a step, a ramp, a wall), try going over it: the step
        // pass is kept only if it goes farther (Source's `StepMove`).
        if self.controller.step_height > 0.0
            && let Some(stepped) = self.step_up(horizontal, translation)
        {
            return stepped;
        }
        // Walking only rises up ramps: the slide's nudges off a steep face would otherwise add
        // up to climbing it, a tenth of a millimeter per tick.
        if !ramp {
            translation.y = translation.y.min(0.0);
        }
        // Stay on the ground: follow it down (slopes, stairs) up to `snap_to_ground`.
        let end = self.start.append_translation(translation);
        match self.ground_below(&end, self.controller.snap_to_ground) {
            Some(drop) => CharacterMove {
                translation: translation - Vec3::Y * drop,
                grounded: true,
                walls,
            },
            None => CharacterMove {
                translation,
                grounded: false,
                walls,
            },
        }
    }

    /// Rapier's move: slides along walls and slopes.
    fn slide(&self, from: &RapierPose, translation: Vec3) -> Slide {
        let mut walls: Vec<Vec3> = Vec::new();
        let mut ramp = false;
        let moved = self.controller.rapier().move_shape(
            self.dt,
            self.queries,
            self.shape,
            from,
            translation,
            |collision| {
                let Some(normal) = collision.hit.normal1.try_normalize() else {
                    return;
                };
                if self.controller.walkable(normal) {
                    ramp |= normal.y < LEVEL_Y;
                } else if !walls.iter().any(|wall| wall.dot(normal) > 1.0 - SAME_WALL) {
                    walls.push(normal);
                }
            },
        );
        Slide {
            translation: moved.translation,
            walls,
            ramp,
        }
    }

    /// How far down the capsule at `pose` must move to rest `skin` above its support, or `None`
    /// if no support lies within `reach` below. A support is walkable ground, the edge of a
    /// walkable top (a step), or a steep face next to walkable ground right under the capsule
    /// (the foot of a wall-like ramp); a steep slope alone never supports. The result is
    /// negative if the capsule sank into walkable ground (never more than [`MAX_SNAP_RISE`]);
    /// other supports never lift it, or pushing against the foot of a steep slope would climb
    /// it a little every tick.
    fn ground_below(&self, pose: &RapierPose, reach: f32) -> Option<f32> {
        let lifted = pose.append_translation(Vec3::Y * GROUND_LIFT);
        let (origin, hit) = self.vertical_cast(&lifted, Vec3::NEG_Y, GROUND_LIFT + reach)?;
        let walkable = self.controller.walkable(hit.normal1);
        let max_rise = if walkable { MAX_SNAP_RISE } else { 0.0 };
        let drop = (hit.time_of_impact - GROUND_LIFT).max(-max_rise);
        let axis = origin.translation;
        let outward =
            Vec3::new(hit.witness1.x - axis.x, 0.0, hit.witness1.z - axis.z).normalize_or_zero();
        let supported = hit.normal1.y > 0.0
            && (walkable
                || self.walkable_ahead(hit.witness1, outward)
                || self.walkable_under(pose, drop));
        supported.then_some(drop)
    }

    /// True if walkable ground lies right under the capsule axis, at most `drop` plus the
    /// tolerance below the capsule bottom (plus the skin).
    fn walkable_under(&self, pose: &RapierPose, drop: f32) -> bool {
        let bottom = pose.translation - Vec3::Y * (self.controller.height * 0.5);
        let origin = bottom + Vec3::Y * GROUND_LIFT;
        let reach = GROUND_LIFT + self.controller.skin + drop.max(0.0) + GROUND_TOLERANCE;
        self.queries
            .cast_ray_and_get_normal(&RapierRay::new(origin, Vec3::NEG_Y), reach, true)
            .is_some_and(|(_, hit)| {
                hit.time_of_impact > 0.0 && self.controller.walkable(hit.normal)
            })
    }

    /// Up, side and down passes: lift by the step height, move by `horizontal`, drop back. Kept
    /// only if the `plain` move fell short and this one goes farther, landing on walkable ground
    /// or on the edge of a walkable top (a step, not a steep ramp). Its walls are those of the
    /// side pass: the riser climbed is not one.
    fn step_up(&self, horizontal: Vec3, plain: Vec3) -> Option<CharacterMove> {
        let direction = horizontal.try_normalize()?;
        let achieved = plain.dot(direction);
        if achieved >= horizontal.length() - STEP_EPSILON {
            return None;
        }
        let step = self.controller.step_height;
        let lift = self
            .vertical_cast(&self.start, Vec3::Y, step)
            .map_or(step, |(_, hit)| hit.time_of_impact.min(step));
        if lift <= STEP_EPSILON {
            return None;
        }
        let lifted = self.start.append_translation(Vec3::Y * lift);
        let Slide {
            translation: side,
            walls,
            ..
        } = self.slide(&lifted, horizontal);
        let side = Vec3::new(side.x, 0.0, side.z);
        if side.dot(direction) <= achieved + STEP_EPSILON {
            return None;
        }
        let over = lifted.append_translation(side);
        let (_, landing) = self.vertical_cast(&over, Vec3::NEG_Y, lift + self.controller.skin)?;
        // The support must be within one step of the feet at the start of the move, so resting
        // on an edge mid-climb never adds up to more than `step_height`.
        let feet = self.start.translation.y - self.controller.height * 0.5 - self.controller.skin;
        if landing.witness1.y > feet + step + STEP_EPSILON {
            return None;
        }
        if !(self.controller.walkable(landing.normal1)
            || self.walkable_ahead(landing.witness1, direction))
        {
            return None;
        }
        let landed = over.translation - Vec3::Y * landing.time_of_impact;
        Some(CharacterMove {
            translation: landed - self.start.translation,
            grounded: true,
            walls,
        })
    }

    /// Casts the capsule from `from` up or down (`direction` is `Y` or `-Y`), stopping `skin`
    /// short; returns the hit and the pose it was cast from. A wall the capsule rests against
    /// is within the skin, so the cast can stop on it although it never blocks a vertical
    /// move: then the cast is repeated a skin away from that wall (twice in a corner).
    fn vertical_cast(
        &self,
        from: &RapierPose,
        direction: Vec3,
        distance: f32,
    ) -> Option<(RapierPose, ShapeCastHit)> {
        let mut origin = *from;
        let mut hit = self.cast(&origin, direction, distance)?;
        for _ in 0..GRAZE_RETRIES {
            let along = hit.normal1.dot(direction);
            if along.abs() >= GRAZE_COS {
                break;
            }
            let Some(away) = (hit.normal1 - direction * along).try_normalize() else {
                break;
            };
            origin = origin.append_translation(away * self.controller.skin);
            hit = self.cast(&origin, direction, distance)?;
        }
        Some((origin, hit))
    }

    /// Casts the capsule from `from` along the unit `direction`, stopping `skin` short.
    fn cast(&self, from: &RapierPose, direction: Vec3, distance: f32) -> Option<ShapeCastHit> {
        self.queries
            .cast_shape(
                from,
                direction,
                self.shape,
                ShapeCastOptions {
                    target_distance: self.controller.skin,
                    stop_at_penetration: false,
                    max_time_of_impact: distance,
                    compute_impact_geometry_on_penetration: true,
                },
            )
            .map(|(_, hit)| hit)
    }

    /// True if, just past `contact` along `direction`, a walkable surface lies right below:
    /// the top of a step. On a steep ramp the probe starts inside the ramp and fails.
    fn walkable_ahead(&self, contact: Vec3, direction: Vec3) -> bool {
        let origin = contact + direction * STEP_PROBE + Vec3::Y * STEP_PROBE;
        self.queries
            .cast_ray_and_get_normal(&RapierRay::new(origin, Vec3::NEG_Y), 2.0 * STEP_PROBE, true)
            .is_some_and(|(_, hit)| {
                hit.time_of_impact > 0.0 && self.controller.walkable(hit.normal)
            })
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Quat, Vec3};

    use super::CharacterController;
    use crate::body::{Collider, RigidBody};
    use crate::error::PhysicsError;
    use crate::layers::CollisionLayers;
    use crate::pose::Pose;
    use crate::shapes::ColliderShape;
    use crate::world::PhysicsWorld;

    const DT: f32 = 1.0 / 128.0;

    fn add_box(world: &mut PhysicsWorld, id: u64, pose: Pose, half: Vec3, layers: CollisionLayers) {
        world
            .add_body(
                id,
                pose,
                &RigidBody::fixed(),
                &[Collider::new(ColliderShape::Box { half_extents: half })],
                layers,
            )
            .expect("box");
    }

    fn floor_world() -> PhysicsWorld {
        let mut world = PhysicsWorld::default();
        add_box(
            &mut world,
            1,
            Pose::from_translation(Vec3::new(0.0, -0.5, 0.0)),
            Vec3::new(20.0, 0.5, 20.0),
            CollisionLayers::world(),
        );
        world
    }

    /// Walks the character along +X at `speed` for `ticks` (no gravity: the controller's snap
    /// keeps it on the ground); returns whether it ended grounded.
    fn walk(world: &mut PhysicsWorld, id: u64, speed: f32, ticks: u32) -> bool {
        let mut grounded = false;
        for _ in 0..ticks {
            let movement = world
                .move_character(id, Vec3::new(speed * DT, 0.0, 0.0), DT)
                .expect("move");
            grounded = movement.grounded;
            world.step(DT).expect("step");
        }
        grounded
    }

    #[test]
    fn defaults_are_valid_and_ron_loadable() {
        assert!(CharacterController::default().validate().is_empty());
        let parsed: CharacterController =
            ferro_core::from_ron("CharacterController(step_height: 0.4)", "c.ron").expect("ron");
        assert_eq!(parsed.step_height, 0.4);
        assert_eq!(parsed.radius, CharacterController::default().radius);
        let bad = CharacterController {
            height: 0.4,
            step_height: 1.0,
            max_slope_degrees: 95.0,
            ..CharacterController::default()
        };
        let fields: Vec<_> = bad.validate().into_iter().filter_map(|d| d.field).collect();
        assert_eq!(fields, ["height", "step_height", "max_slope_degrees"]);
    }

    #[test]
    fn standing_on_the_ground_keeps_the_origin_on_it() {
        let mut world = floor_world();
        world
            .add_character(
                10,
                Vec3::ZERO,
                &CharacterController::default(),
                CollisionLayers::player(),
            )
            .expect("add");
        assert!(
            walk(&mut world, 10, 0.0, 64),
            "idle on the floor is grounded"
        );
        assert!(
            walk(&mut world, 10, 3.0, 256),
            "walking on the floor stays grounded"
        );
        let feet = world.pose(10).expect("pose").translation;
        assert!(feet.y.abs() < 1.0e-3, "origin on the floor: {feet}");
        assert!(
            (feet.x - 6.0).abs() < 0.01,
            "free walking keeps its speed: {feet}"
        );
    }

    #[test]
    fn climbs_steps_but_not_tall_boxes() {
        let mut world = floor_world();
        let controller = CharacterController::default();
        // 0.3 m steps on two lanes and a 0.6 m box on a third; all start at x = 2.
        for (id, z, height) in [(2, 0.0, 0.3), (3, 5.0, 0.6), (4, -5.0, 0.3)] {
            add_box(
                &mut world,
                id,
                Pose::from_translation(Vec3::new(10.0, height * 0.5, z)),
                Vec3::new(8.0, height * 0.5, 1.0),
                CollisionLayers::world(),
            );
        }
        world
            .add_character(10, Vec3::ZERO, &controller, CollisionLayers::player())
            .expect("a");
        world
            .add_character(
                11,
                Vec3::new(0.0, 0.0, 5.0),
                &controller,
                CollisionLayers::player(),
            )
            .expect("b");
        world
            .add_character(
                12,
                Vec3::new(0.0, 0.0, -5.0),
                &controller,
                CollisionLayers::player(),
            )
            .expect("c");
        // Walking (2.7 cm per tick) and running (5.3 cm per tick): both much less than the
        // capsule radius per tick.
        for (id, speed) in [(10, 3.51), (12, 6.75)] {
            assert!(walk(&mut world, id, speed, 128), "grounded on the step");
            let on_step = world.pose(id).expect("pose").translation;
            assert!(
                on_step.x > 2.5,
                "walked onto the step at {speed} m/s: {on_step}"
            );
            assert!(
                (on_step.y - 0.3).abs() < 0.005,
                "standing on the step: {on_step}"
            );
        }
        walk(&mut world, 11, 3.51, 128);
        let blocked = world.pose(11).expect("pose").translation;
        assert!(
            blocked.x < 2.0 - controller.radius,
            "stopped by the box: {blocked}"
        );
        assert!(blocked.y.abs() < 0.005, "still on the floor: {blocked}");
    }

    #[test]
    fn the_step_limit_is_sharp() {
        let controller = CharacterController::default();
        for (height, climbs) in [(0.35, true), (0.36, false), (0.4, false)] {
            let mut world = floor_world();
            add_box(
                &mut world,
                2,
                Pose::from_translation(Vec3::new(10.0, height * 0.5, 0.0)),
                Vec3::new(8.0, height * 0.5, 1.0),
                CollisionLayers::world(),
            );
            world
                .add_character(10, Vec3::ZERO, &controller, CollisionLayers::player())
                .expect("add");
            // Long enough to try many times against the edge.
            walk(&mut world, 10, 3.51, 384);
            let feet = world.pose(10).expect("pose").translation;
            assert_eq!(feet.y > height - 0.01, climbs, "{height} m step: {feet}");
        }
    }

    #[test]
    fn long_runs_on_large_floors_do_not_sink() {
        // A 400 m floor, twice `MAX_PRECISE_SIZE` and the largest measured precise: shape-cast
        // errors must not accumulate over 20 s of running (800 m boxes sink by up to 30 cm).
        let mut world = PhysicsWorld::default();
        add_box(
            &mut world,
            1,
            Pose::from_translation(Vec3::new(0.0, -0.5, 0.0)),
            Vec3::new(200.0, 0.5, 200.0),
            CollisionLayers::world(),
        );
        world
            .add_character(
                10,
                Vec3::ZERO,
                &CharacterController::default(),
                CollisionLayers::player(),
            )
            .expect("add");
        let mut lowest = 0.0_f32;
        for _ in 0..2048 {
            let movement = world
                .move_character(10, Vec3::new(6.75 * DT, 0.0, 0.0), DT)
                .expect("move");
            assert!(movement.grounded);
            world.step(DT).expect("step");
            lowest = lowest.min(world.pose(10).expect("pose").translation.y);
        }
        let feet = world.pose(10).expect("pose").translation;
        assert!(lowest > -0.02, "never sinks: lowest {lowest}");
        assert!(feet.y.abs() < 2.0e-3, "back on the floor: {feet}");
        assert!(
            (feet.x - 2048.0 * 6.75 * DT).abs() < 0.05,
            "keeps its speed: {feet}"
        );
    }

    #[test]
    fn walks_down_steps_staying_grounded() {
        let mut world = floor_world();
        // Start on a 0.3 m platform and walk off its edge onto the floor.
        add_box(
            &mut world,
            2,
            Pose::from_translation(Vec3::new(0.0, 0.15, 0.0)),
            Vec3::new(2.0, 0.15, 1.0),
            CollisionLayers::world(),
        );
        world
            .add_character(
                10,
                Vec3::new(0.0, 0.3, 0.0),
                &CharacterController::default(),
                CollisionLayers::player(),
            )
            .expect("add");
        let mut airborne_ticks = 0;
        for _ in 0..128 {
            let movement = world
                .move_character(10, Vec3::new(3.51 * DT, 0.0, 0.0), DT)
                .expect("move");
            if !movement.grounded {
                airborne_ticks += 1;
            }
            world.step(DT).expect("step");
        }
        let feet = world.pose(10).expect("pose").translation;
        assert!(
            feet.x > 3.0 && feet.y.abs() < 0.005,
            "down on the floor: {feet}"
        );
        assert!(
            airborne_ticks <= 2,
            "snapped down the step: {airborne_ticks} airborne ticks"
        );
    }

    #[test]
    fn walls_of_other_layers_and_sensors_do_not_block() {
        let mut world = floor_world();
        let controller = CharacterController::default();
        // A trigger volume and a debris-layer box on the path: neither is World.
        world
            .add_body(
                2,
                Pose::from_translation(Vec3::new(1.5, 1.0, 0.0)),
                &RigidBody::fixed(),
                &[Collider::new(ColliderShape::Box {
                    half_extents: Vec3::new(0.5, 1.0, 1.0),
                })
                .as_sensor()],
                CollisionLayers::trigger(),
            )
            .expect("trigger");
        add_box(
            &mut world,
            3,
            Pose::from_translation(Vec3::new(3.0, 1.0, 0.0)),
            Vec3::new(0.2, 1.0, 1.0),
            CollisionLayers::debris(),
        );
        // A real wall further on.
        add_box(
            &mut world,
            4,
            Pose::from_translation(Vec3::new(5.5, 1.0, 0.0)),
            Vec3::new(0.5, 1.0, 1.0),
            CollisionLayers::world(),
        );
        world
            .add_character(10, Vec3::ZERO, &controller, CollisionLayers::player())
            .expect("add");
        walk(&mut world, 10, 4.0, 256);
        let x = world.pose(10).expect("pose").translation.x;
        let wall_face = 5.0 - controller.radius;
        assert!(
            x > 4.0 && x <= wall_face,
            "passed the trigger and the debris, stopped at the wall: {x}"
        );
        assert!(wall_face - x < 0.05, "close to the wall: {x}");
    }

    #[test]
    fn slope_limit_turns_steep_ramps_into_walls() {
        let controller = CharacterController::default();
        for (degrees, climbs) in [(30.0_f32, true), (50.0, false), (60.0, false)] {
            let mut world = floor_world();
            let rotation = Quat::from_rotation_z(degrees.to_radians());
            // A long ramp rising along +X whose top face starts on the floor at x = 1.
            let half = Vec3::new(4.0, 0.1, 2.0);
            let center = Vec3::new(1.0, 0.0, 0.0) + rotation * Vec3::new(half.x, -half.y, 0.0);
            add_box(
                &mut world,
                2,
                Pose::new(center, rotation),
                half,
                CollisionLayers::world(),
            );
            world
                .add_character(10, Vec3::ZERO, &controller, CollisionLayers::player())
                .expect("add");
            // One second at 4 m/s.
            assert!(walk(&mut world, 10, 4.0, 128), "{degrees}°: grounded");
            let feet = world.pose(10).expect("pose").translation;
            if climbs {
                // The whole horizontal move, not the cos² rapier's slide keeps up a slope.
                assert!(
                    (feet.x - 4.0).abs() < 0.01,
                    "{degrees}° ramp at speed: {feet}"
                );
                let surface = (feet.x - 1.0) * degrees.to_radians().tan();
                assert!(feet.y > surface, "{degrees}° ramp: on it, {feet}");
            } else {
                // Pushing into it for a long time never climbs it.
                walk(&mut world, 10, 4.0, 1024);
                let feet = world.pose(10).expect("pose").translation;
                assert!(feet.x < 1.0 && feet.y < 0.01, "{degrees}° ramp: {feet}");
            }
        }
    }

    #[test]
    fn pushing_into_walls_and_corners_never_lifts_the_feet() {
        // A wall whose face is at x = 3 and one whose face is at z = -3: a corner at (3, -3).
        let mut world = floor_world();
        add_box(
            &mut world,
            2,
            Pose::from_translation(Vec3::new(3.5, 1.5, 0.0)),
            Vec3::new(0.5, 1.5, 3.5),
            CollisionLayers::world(),
        );
        add_box(
            &mut world,
            3,
            Pose::from_translation(Vec3::new(0.0, 1.5, -3.5)),
            Vec3::new(3.0, 1.5, 0.5),
            CollisionLayers::world(),
        );
        let controller = CharacterController::default();
        world
            .add_character(10, Vec3::ZERO, &controller, CollisionLayers::player())
            .expect("head-on");
        world
            .add_character(
                11,
                Vec3::new(0.0, 0.0, -1.0),
                &controller,
                CollisionLayers::player(),
            )
            .expect("corner");
        let diagonal = Vec3::new(1.0, 0.0, -1.0).normalize() * 4.0 * DT;
        let mut highest = 0.0_f32;
        for _ in 0..512 {
            world
                .move_character(10, Vec3::new(4.0 * DT, 0.0, 0.0), DT)
                .expect("move");
            world.move_character(11, diagonal, DT).expect("move");
            world.step(DT).expect("step");
            for id in [10, 11] {
                highest = highest.max(world.pose(id).expect("pose").translation.y.abs());
            }
        }
        // The vertical casts graze the walls the capsule rests against; they used to lift
        // the feet by a few millimeters, tick after tick.
        assert!(highest < 1.0e-4, "feet left the floor by {highest} m");
        let wall = 3.0 - controller.radius;
        let head_on = world.pose(10).expect("pose").translation;
        let corner = world.pose(11).expect("pose").translation;
        assert!(wall - head_on.x < 0.02, "against the wall: {head_on}");
        assert!(
            wall - corner.x < 0.02 && corner.z + wall < 0.02,
            "in the corner: {corner}"
        );
    }

    #[test]
    fn moves_report_walls_but_never_ground_ramps_or_steps() {
        // A 0.3 m step at x = 2 on one lane, a 30° ramp at x = 1 on another, a wall at x = 3 on
        // a third.
        let mut world = floor_world();
        add_box(
            &mut world,
            2,
            Pose::from_translation(Vec3::new(5.0, 0.15, 0.0)),
            Vec3::new(3.0, 0.15, 1.0),
            CollisionLayers::world(),
        );
        let rotation = Quat::from_rotation_z(30.0_f32.to_radians());
        let half = Vec3::new(4.0, 0.1, 1.0);
        let center = Vec3::new(1.0, 0.0, 5.0) + rotation * Vec3::new(half.x, -half.y, 0.0);
        add_box(
            &mut world,
            3,
            Pose::new(center, rotation),
            half,
            CollisionLayers::world(),
        );
        add_box(
            &mut world,
            4,
            Pose::from_translation(Vec3::new(3.5, 1.5, -5.0)),
            Vec3::new(0.5, 1.5, 1.0),
            CollisionLayers::world(),
        );
        let controller = CharacterController::default();
        for (id, z) in [(10, 0.0), (11, 5.0), (12, -5.0)] {
            world
                .add_character(
                    id,
                    Vec3::new(0.0, 0.0, z),
                    &controller,
                    CollisionLayers::player(),
                )
                .expect("add");
        }
        let mut first_wall = None;
        for tick in 0..128 {
            for id in [10, 11, 12] {
                let movement = world
                    .move_character(id, Vec3::new(3.5 * DT, 0.0, 0.0), DT)
                    .expect("move");
                if id == 12 {
                    if first_wall.is_none() && !movement.walls.is_empty() {
                        first_wall = Some((tick, movement.walls.clone()));
                    }
                } else {
                    assert!(movement.walls.is_empty(), "body {id}, tick {tick}");
                }
            }
            world.step(DT).expect("step");
        }
        let (tick, walls) = first_wall.expect("the wall is reported");
        let feet = world.pose(12).expect("pose").translation;
        assert!(walls[0].abs_diff_eq(Vec3::NEG_X, 1e-3), "{walls:?}");
        assert!(
            feet.x > 2.6,
            "reported when it got there (tick {tick}): {feet}"
        );
        assert!(
            world.pose(10).expect("pose").translation.y > 0.29,
            "on the step"
        );
        assert!(
            world.pose(11).expect("pose").translation.y > 1.0,
            "up the ramp"
        );
    }

    #[test]
    fn characters_refuse_changes_that_would_break_them() {
        let mut world = floor_world();
        let controller = CharacterController::default();
        world
            .add_character(10, Vec3::ZERO, &controller, CollisionLayers::player())
            .expect("add");
        let refused = Err(PhysicsError::CharacterBody { id: 10 });
        // A dynamic or static character would ignore its kinematic targets.
        assert_eq!(world.update_body(10, &RigidBody::dynamic()), refused);
        assert_eq!(world.update_body(10, &RigidBody::kinematic()), refused);
        // Another shape (or none) would not match the controller's step and snap math.
        let ball = Collider::new(ColliderShape::Sphere { radius: 0.5 });
        assert_eq!(
            world.set_colliders(10, &[ball], CollisionLayers::player()),
            refused
        );
        assert_eq!(
            world.set_colliders(10, &[], CollisionLayers::player()),
            refused
        );
        // Still a working character, and its moves are applied.
        assert_eq!(world.kind(10), Some(crate::body::BodyKind::Kinematic));
        let moved = world
            .move_character(10, Vec3::new(0.05, 0.0, 0.0), DT)
            .expect("move");
        world.step(DT).expect("step");
        assert!((moved.translation.x - 0.05).abs() < 1e-5, "{moved:?}");
        let feet = world.pose(10).expect("pose").translation;
        assert!((feet.x - 0.05).abs() < 1e-5, "{feet}");
        // The supported changes.
        world
            .set_layers(10, CollisionLayers::bot())
            .expect("new layers");
        let wider = CharacterController {
            radius: 0.4,
            ..controller
        };
        world
            .set_character_controller(10, &wider)
            .expect("new controller");
        assert!(walk(&mut world, 10, 3.0, 16), "moves with the new capsule");
    }

    #[test]
    fn characters_never_rotate_and_the_write_back_keeps_their_facing() {
        let mut world = floor_world();
        world
            .add_character(
                10,
                Vec3::ZERO,
                &CharacterController::default(),
                CollisionLayers::player(),
            )
            .expect("add");
        let yaw = Quat::from_rotation_y(1.0);
        let spot = Vec3::new(1.0, 0.0, 2.0);
        world.set_pose(10, Pose::new(spot, yaw)).expect("teleport");
        assert_eq!(world.pose(10), Some(Pose::from_translation(spot)));
        let tilted = Quat::from_rotation_x(0.5);
        world
            .set_kinematic_target(10, Pose::new(spot + Vec3::Z, tilted))
            .expect("target");
        world.step(DT).expect("step");
        let pose = world.pose(10).expect("pose");
        assert_eq!(pose.rotation, Quat::IDENTITY, "the capsule stays upright");
        assert!(pose.translation.abs_diff_eq(spot + Vec3::Z, 1e-5));
        // The write-back moves the entity and keeps the facing the gameplay gave it.
        let mut entity = ferro_core::Transform {
            translation: Vec3::ZERO,
            rotation: yaw,
            scale: Vec3::splat(2.0),
        };
        assert!(world.write_back(10, &mut entity));
        assert_eq!(entity.translation, pose.translation);
        assert_eq!(entity.rotation, yaw);
        assert_eq!(entity.scale, Vec3::splat(2.0));
        // Any other body writes its rotation back too.
        world
            .add_body(
                20,
                Pose::new(Vec3::new(0.0, 3.0, 0.0), yaw),
                &RigidBody::fixed(),
                &[Collider::new(ColliderShape::Sphere { radius: 0.5 })],
                CollisionLayers::world(),
            )
            .expect("prop");
        let mut prop = ferro_core::Transform::default();
        assert!(world.write_back(20, &mut prop));
        assert!(prop.rotation.abs_diff_eq(yaw, 1e-6));
        assert!(!world.write_back(99, &mut prop), "no such body");
    }

    #[test]
    fn misuse_is_reported() {
        let mut world = floor_world();
        assert_eq!(
            world.move_character(1, Vec3::X, DT),
            Err(PhysicsError::NotCharacter { id: 1 })
        );
        assert_eq!(
            world.move_character(99, Vec3::X, DT),
            Err(PhysicsError::UnknownId { id: 99 })
        );
        let bad = CharacterController {
            radius: 0.0,
            ..CharacterController::default()
        };
        assert!(matches!(
            world.add_character(5, Vec3::ZERO, &bad, CollisionLayers::player()),
            Err(PhysicsError::Invalid { id: 5, .. })
        ));
        world
            .add_character(
                5,
                Vec3::ZERO,
                &CharacterController::default(),
                CollisionLayers::player(),
            )
            .expect("add");
        let taller = CharacterController {
            height: 2.0,
            ..CharacterController::default()
        };
        world.set_character_controller(5, &taller).expect("update");
        assert_eq!(world.character_controller(5), Some(&taller));
        assert_eq!(
            world.set_character_controller(1, &taller),
            Err(PhysicsError::NotCharacter { id: 1 })
        );
    }
}
