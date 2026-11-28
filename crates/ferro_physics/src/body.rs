//! Rigid bodies and movement colliders as plain data: ECS components and RON content.

use ferro_core::Diagnostic;
use ferro_ecs::Component;
use rapier3d::dynamics::RigidBodyType;
use rapier3d::geometry::ColliderBuilder;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{InvalidValue, diagnostics};
use crate::layers::CollisionLayers;
use crate::pose::Pose;
use crate::shapes::ColliderShape;

/// How a body moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum BodyKind {
    /// Never moves on its own (level geometry); can be teleported.
    Static,
    /// Moved by the solver: gravity, contacts, velocities.
    Dynamic,
    /// Moved by gameplay through kinematic targets; pushes dynamic bodies, ignores forces.
    Kinematic,
}

/// A rigid body: `RigidBody(kind: Dynamic)`; the other fields are optional. As a component it
/// sits next to a [`Collider`], which alone makes a static body (ADR-0042).
#[derive(Component, Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RigidBody {
    /// How the body moves.
    pub kind: BodyKind,
    /// Multiplier of the world gravity for dynamic bodies (default 1, 0 floats).
    #[serde(default = "default_gravity_scale")]
    pub gravity_scale: f32,
    /// Continuous collision detection for fast dynamic bodies (default off).
    #[serde(default)]
    pub ccd: bool,
}

fn default_gravity_scale() -> f32 {
    1.0
}

impl RigidBody {
    /// A body of `kind` with default options.
    pub const fn new(kind: BodyKind) -> Self {
        Self {
            kind,
            gravity_scale: 1.0,
            ccd: false,
        }
    }

    /// A static body.
    pub const fn fixed() -> Self {
        Self::new(BodyKind::Static)
    }

    /// A dynamic body.
    pub const fn dynamic() -> Self {
        Self::new(BodyKind::Dynamic)
    }

    /// A kinematic body.
    pub const fn kinematic() -> Self {
        Self::new(BodyKind::Kinematic)
    }

    /// Content checks beyond parsing; empty when valid.
    pub fn validate(&self) -> Vec<Diagnostic> {
        diagnostics(self.check().err().into_iter().collect())
    }

    pub(crate) fn check(&self) -> Result<(), InvalidValue> {
        if self.gravity_scale.is_finite() {
            Ok(())
        } else {
            Err(InvalidValue::new(
                "gravity_scale",
                "a finite number",
                self.gravity_scale.to_string(),
            ))
        }
    }

    pub(crate) fn rapier_type(&self) -> RigidBodyType {
        match self.kind {
            BodyKind::Static => RigidBodyType::Fixed,
            BodyKind::Dynamic => RigidBodyType::Dynamic,
            BodyKind::Kinematic => RigidBodyType::KinematicPositionBased,
        }
    }
}

/// A movement collider attached to a body: `Collider(shape: Box(half_extents: (1, 1, 1)))`. As a
/// component there is one per entity, and with a `Transform` it makes the entity a body
/// (ADR-0042).
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Collider {
    /// The shape, in the collider's local frame.
    pub shape: ColliderShape,
    /// Pose of the collider relative to its body (default identity).
    #[serde(default)]
    pub offset: Pose,
    /// Coulomb friction coefficient, averaged with the other collider's (default 0.5).
    #[serde(default = "default_friction")]
    pub friction: f32,
    /// Bounciness in [0, 1], averaged with the other collider's (default 0).
    #[serde(default)]
    pub restitution: f32,
    /// A sensor detects overlaps but never pushes anything (default false).
    #[serde(default)]
    pub sensor: bool,
}

/// The friction of a collider that does not set it.
pub(crate) fn default_friction() -> f32 {
    0.5
}

/// The largest collider piece (a box, hull or mesh triangle), in meters across, on which the
/// character controller's shape casts stay precise. Measured running across floors: 400 m
/// across, under 0.1 mm of error; 800 m across, the feet sink by up to 30 cm (ADR-0040). Half of
/// the size measured fine, so level geometry gets split early.
pub const MAX_PRECISE_SIZE: f32 = 200.0;

impl Collider {
    /// A solid collider with default material and no offset.
    pub fn new(shape: ColliderShape) -> Self {
        Self {
            shape,
            offset: Pose::IDENTITY,
            friction: default_friction(),
            restitution: 0.0,
            sensor: false,
        }
    }

    /// A copy placed at `offset` relative to the body.
    pub fn with_offset(self, offset: Pose) -> Self {
        Self { offset, ..self }
    }

    /// A copy that is a sensor.
    pub fn as_sensor(self) -> Self {
        Self {
            sensor: true,
            ..self
        }
    }

    /// Content checks beyond parsing (sizes, meshes, material); empty when valid. Errors make
    /// the collider unusable; a warning flags a piece larger than [`MAX_PRECISE_SIZE`].
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut found = diagnostics(self.problems());
        let (field, size) = self.shape.largest_piece();
        if size > MAX_PRECISE_SIZE {
            found.push(
                Diagnostic::warning(format!(
                    "collider piece {size} m across: split it into pieces of at most \
                     {MAX_PRECISE_SIZE} m, or characters on it can sink"
                ))
                .field(format!("shape.{field}"))
                .expected(format!("pieces at most {MAX_PRECISE_SIZE} m across"))
                .found(format!("{size} m")),
            );
        }
        found
    }

    fn problems(&self) -> Vec<InvalidValue> {
        let mut problems = Vec::new();
        if let Err(problem) = self.shape.check() {
            problems.push(problem.within("shape"));
        }
        if let Err(problem) = self.offset.check("offset") {
            problems.push(problem);
        }
        if !(self.friction.is_finite() && self.friction >= 0.0) {
            problems.push(InvalidValue::new(
                "friction",
                "a finite value >= 0",
                self.friction.to_string(),
            ));
        }
        if !(self.restitution.is_finite() && (0.0..=1.0).contains(&self.restitution)) {
            problems.push(InvalidValue::new(
                "restitution",
                "a value in [0, 1]",
                self.restitution.to_string(),
            ));
        }
        problems
    }

    /// The rapier collider for body `id`, part `index`, with `layers`.
    pub(crate) fn to_rapier(
        &self,
        id: u64,
        index: u32,
        layers: CollisionLayers,
    ) -> Result<ColliderBuilder, InvalidValue> {
        if let Some(problem) = self.problems().into_iter().next() {
            return Err(problem);
        }
        let shape = self.shape.to_shared().map_err(|p| p.within("shape"))?;
        Ok(ColliderBuilder::new(shape)
            .position(self.offset.to_rapier())
            .friction(self.friction)
            .restitution(self.restitution)
            .sensor(self.sensor)
            .collision_groups(layers.groups())
            .user_data(crate::world::collider_user_data(id, index)))
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::{BodyKind, Collider, MAX_PRECISE_SIZE, RigidBody};
    use crate::layers::CollisionLayers;
    use crate::pose::Pose;
    use crate::shapes::ColliderShape;
    use crate::world::PhysicsWorld;

    #[test]
    fn ron_with_defaults() {
        let body: RigidBody =
            ferro_core::from_ron("RigidBody(kind: Dynamic)", "b.ron").expect("body");
        assert_eq!(body, RigidBody::dynamic());
        let collider: Collider = ferro_core::from_ron(
            "Collider(shape: Capsule(half_height: 0.6, radius: 0.3), offset: (translation: (0.0, 0.9, 0.0)), sensor: true)",
            "c.ron",
        )
        .expect("collider");
        assert_eq!(collider.friction, 0.5);
        assert_eq!(collider.restitution, 0.0);
        assert!(collider.sensor);
        assert_eq!(
            collider.offset,
            Pose::from_translation(Vec3::new(0.0, 0.9, 0.0))
        );
        let err = ferro_core::from_ron::<RigidBody>("RigidBody(kind: Kinematik)", "b.ron")
            .expect_err("bad kind");
        assert!(
            err.expected
                .as_deref()
                .is_some_and(|e| e.contains("`Kinematic`"))
        );
        assert_eq!(RigidBody::kinematic().kind, BodyKind::Kinematic);
    }

    #[test]
    fn validation_lists_every_problem() {
        let collider = Collider {
            friction: -1.0,
            restitution: 2.0,
            ..Collider::new(ColliderShape::Sphere { radius: -0.5 })
        };
        let fields: Vec<_> = collider
            .validate()
            .into_iter()
            .filter_map(|d| d.field)
            .collect();
        assert_eq!(fields, ["shape.radius", "friction", "restitution"]);
        assert!(
            Collider::new(ColliderShape::Sphere { radius: 0.5 })
                .validate()
                .is_empty()
        );
        let floating = RigidBody {
            gravity_scale: f32::INFINITY,
            ..RigidBody::dynamic()
        };
        assert_eq!(floating.validate().len(), 1);
    }

    #[test]
    fn oversized_pieces_get_a_warning() {
        let floor = Collider::new(ColliderShape::Box {
            half_extents: Vec3::new(150.0, 0.5, 20.0),
        });
        let found = floor.validate();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(!found[0].is_error());
        assert_eq!(found[0].field.as_deref(), Some("shape.half_extents"));
        assert_eq!(found[0].found.as_deref(), Some("300 m"));
        // A mesh is measured triangle by triangle: only the long one is reported.
        let mesh = Collider::new(ColliderShape::TriMesh {
            vertices: vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::Z,
                Vec3::new(250.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ],
            indices: vec![[0, 1, 2], [0, 3, 4]],
        });
        let fields: Vec<_> = mesh
            .validate()
            .into_iter()
            .filter_map(|d| d.field)
            .collect();
        assert_eq!(fields, ["shape.indices[1]"]);
        // A warning never blocks: the collider still builds.
        let mut world = PhysicsWorld::default();
        world
            .add_body(
                1,
                Pose::IDENTITY,
                &RigidBody::fixed(),
                &[floor, mesh],
                CollisionLayers::world(),
            )
            .expect("accepted");
        // Up to the limit, nothing to say.
        let largest = Collider::new(ColliderShape::Box {
            half_extents: Vec3::splat(0.5 * MAX_PRECISE_SIZE),
        });
        assert!(largest.validate().is_empty());
    }
}
