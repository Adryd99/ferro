//! Debug wireframes of colliders and hitboxes into [`DebugLines`] (design §8, `--debug-view
//! colliders`). Purely visual: never part of the simulated state.

use std::collections::BTreeSet;

use ferro_core::DebugLines;
use ferro_core::math::Vec3;
use rapier3d::geometry::Shape;
use rapier3d::math::Pose as RapierPose;

use crate::body::BodyKind;
use crate::hitbox::Hitboxes;
use crate::pose::Pose;
use crate::shapes::PrimitiveShape;
use crate::world::PhysicsWorld;

/// Linear RGBA colors of the wireframes.
pub mod colors {
    /// Static bodies (level geometry).
    pub const STATIC: [f32; 4] = [0.55, 0.55, 0.55, 1.0];
    /// Dynamic bodies.
    pub const DYNAMIC: [f32; 4] = [0.25, 0.6, 1.0, 1.0];
    /// Kinematic bodies, characters included.
    pub const KINEMATIC: [f32; 4] = [1.0, 0.75, 0.2, 1.0];
    /// Sensors of any body.
    pub const SENSOR: [f32; 4] = [0.85, 0.35, 1.0, 1.0];
    /// Hitboxes.
    pub const HITBOX: [f32; 4] = [1.0, 0.25, 0.25, 1.0];
}

/// Segments per full circle of spheres and capsules.
const SEGMENTS: u32 = 16;

impl PhysicsWorld {
    /// Appends the wireframe of every collider, bodies in ascending id order, colored by body
    /// kind ([`colors`]); sensors use [`colors::SENSOR`].
    pub fn debug_lines(&self, out: &mut DebugLines) {
        for slot in self.bodies.values() {
            let Some(body) = self.rapier.bodies.get(slot.handle) else {
                continue;
            };
            let body_color = match slot.kind {
                BodyKind::Static => colors::STATIC,
                BodyKind::Dynamic => colors::DYNAMIC,
                BodyKind::Kinematic => colors::KINEMATIC,
            };
            for handle in &slot.colliders {
                let Some(collider) = self.rapier.colliders.get(*handle) else {
                    continue;
                };
                let local = collider
                    .position_wrt_parent()
                    .copied()
                    .unwrap_or(RapierPose::IDENTITY);
                let pose = *body.position() * local;
                let color = if collider.is_sensor() {
                    colors::SENSOR
                } else {
                    body_color
                };
                draw_shape(out, collider.shape(), &pose, color);
            }
        }
    }
}

/// Appends the wireframes of `hitboxes` placed at `pose` (the same pose given to hitscan).
pub fn draw_hitboxes(out: &mut DebugLines, pose: Pose, hitboxes: &Hitboxes) {
    for part in &hitboxes.parts {
        if part.shape.check().is_err() {
            continue;
        }
        let at = pose.mul_pose(&part.offset);
        match part.shape {
            PrimitiveShape::Sphere { radius } => {
                out.sphere(at.translation, radius, SEGMENTS, colors::HITBOX);
            }
            PrimitiveShape::Box { half_extents } => {
                out.oriented_box(at.translation, at.rotation, half_extents, colors::HITBOX);
            }
            PrimitiveShape::Capsule {
                half_height,
                radius,
            } => {
                let axis = at.rotation * Vec3::Y * half_height;
                capsule(
                    out,
                    at.translation - axis,
                    at.translation + axis,
                    radius,
                    colors::HITBOX,
                );
            }
        }
    }
}

fn draw_shape(out: &mut DebugLines, shape: &dyn Shape, pose: &RapierPose, color: [f32; 4]) {
    if let Some(ball) = shape.as_ball() {
        out.sphere(pose.translation, ball.radius, SEGMENTS, color);
    } else if let Some(cuboid) = shape.as_cuboid() {
        out.oriented_box(pose.translation, pose.rotation, cuboid.half_extents, color);
    } else if let Some(shape) = shape.as_capsule() {
        capsule(
            out,
            pose * shape.segment.a,
            pose * shape.segment.b,
            shape.radius,
            color,
        );
    } else if let Some(hull) = shape.as_convex_polyhedron() {
        let points = hull.points();
        for edge in hull.edges() {
            let [a, b] = edge.vertices.map(|i| points.get(i as usize).copied());
            if let (Some(a), Some(b)) = (a, b) {
                out.line(pose * a, pose * b, color);
            }
        }
    } else if let Some(mesh) = shape.as_trimesh() {
        let vertices = mesh.vertices();
        let edges: BTreeSet<(u32, u32)> = mesh
            .indices()
            .iter()
            .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
            .map(|(a, b)| (a.min(b), a.max(b)))
            .collect();
        for (a, b) in edges {
            if let (Some(a), Some(b)) = (vertices.get(a as usize), vertices.get(b as usize)) {
                out.line(pose * *a, pose * *b, color);
            }
        }
    }
}

/// A capsule wireframe between the segment ends `a` and `b`: two rings, four side lines and
/// two half-circle arcs per cap.
fn capsule(out: &mut DebugLines, a: Vec3, b: Vec3, radius: f32, color: [f32; 4]) {
    let axis = (b - a).try_normalize().unwrap_or(Vec3::Y);
    let (u, v) = axis.any_orthonormal_pair();
    let ring = |center: Vec3, i: u32| {
        let angle = std::f32::consts::TAU * i as f32 / SEGMENTS as f32;
        center + (u * angle.cos() + v * angle.sin()) * radius
    };
    for i in 0..SEGMENTS {
        out.line(ring(a, i), ring(a, i + 1), color);
        out.line(ring(b, i), ring(b, i + 1), color);
    }
    for side in [u, -u, v, -v] {
        out.line(a + side * radius, b + side * radius, color);
    }
    let half = SEGMENTS / 2;
    for (center, outward) in [(b, axis), (a, -axis)] {
        for side in [u, v] {
            let arc = |i: u32| {
                let angle = std::f32::consts::PI * i as f32 / half as f32;
                center + (side * angle.cos() + outward * angle.sin()) * radius
            };
            for i in 0..half {
                out.line(arc(i), arc(i + 1), color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::DebugLines;
    use ferro_core::math::Vec3;

    use super::{colors, draw_hitboxes};
    use crate::body::{Collider, RigidBody};
    use crate::character::CharacterController;
    use crate::hitbox::{Hitbox, Hitboxes};
    use crate::layers::CollisionLayers;
    use crate::pose::Pose;
    use crate::shapes::{ColliderShape, PrimitiveShape};
    use crate::world::PhysicsWorld;

    #[test]
    fn colliders_are_drawn_in_id_order_with_kind_colors() {
        let mut world = PhysicsWorld::default();
        world
            .add_body(
                2,
                Pose::IDENTITY,
                &RigidBody::dynamic(),
                &[Collider::new(ColliderShape::Sphere { radius: 0.5 })],
                CollisionLayers::debris(),
            )
            .expect("ball");
        world
            .add_body(
                1,
                Pose::from_translation(Vec3::new(0.0, -1.0, 0.0)),
                &RigidBody::fixed(),
                &[
                    Collider::new(ColliderShape::Box {
                        half_extents: Vec3::ONE,
                    }),
                    Collider::new(ColliderShape::TriMesh {
                        vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::new(1.0, 0.0, 1.0)],
                        indices: vec![[0, 1, 2], [1, 3, 2]],
                    }),
                    Collider::new(ColliderShape::Sphere { radius: 2.0 }).as_sensor(),
                ],
                CollisionLayers::world(),
            )
            .expect("level");
        world
            .add_character(
                3,
                Vec3::new(5.0, 0.0, 0.0),
                &CharacterController::default(),
                CollisionLayers::player(),
            )
            .expect("character");
        let mut lines = DebugLines::default();
        world.debug_lines(&mut lines);
        let box_lines = 12;
        let mesh_lines = 5; // Two triangles sharing one edge.
        let sphere_lines = 3 * 16;
        let capsule_lines = 2 * 16 + 4 + 2 * 2 * 8;
        assert_eq!(
            lines.len(),
            box_lines + mesh_lines + sphere_lines + sphere_lines + capsule_lines
        );
        let all = lines.lines();
        assert_eq!(all[0].color, colors::STATIC, "id 1 first");
        assert_eq!(all[box_lines + mesh_lines].color, colors::SENSOR);
        assert_eq!(
            all[box_lines + mesh_lines + sphere_lines].color,
            colors::DYNAMIC
        );
        assert_eq!(all[all.len() - 1].color, colors::KINEMATIC);
        // The character capsule floats `skin` above its feet: from y = 0.01 to y = 1.81.
        let tail = &all[all.len() - capsule_lines..];
        let top = tail
            .iter()
            .map(|l| l.start.y.max(l.end.y))
            .fold(f32::MIN, f32::max);
        let bottom = tail
            .iter()
            .map(|l| l.start.y.min(l.end.y))
            .fold(f32::MAX, f32::min);
        assert!(
            (top - 1.81).abs() < 1e-4 && (bottom - 0.01).abs() < 1e-4,
            "{bottom}..{top}"
        );
    }

    #[test]
    fn hitboxes_follow_the_given_pose() {
        let hitboxes = Hitboxes {
            parts: vec![
                Hitbox {
                    name: "head".to_owned(),
                    shape: PrimitiveShape::Sphere { radius: 0.1 },
                    offset: Pose::from_translation(Vec3::new(0.0, 1.6, 0.0)),
                    damage_multiplier: 4.0,
                },
                Hitbox {
                    name: "legs".to_owned(),
                    shape: PrimitiveShape::Capsule {
                        half_height: 0.3,
                        radius: 0.1,
                    },
                    offset: Pose::from_translation(Vec3::new(0.0, 0.5, 0.0)),
                    damage_multiplier: 0.75,
                },
            ],
        };
        let mut lines = DebugLines::default();
        draw_hitboxes(
            &mut lines,
            Pose::from_translation(Vec3::new(10.0, 0.0, 0.0)),
            &hitboxes,
        );
        assert_eq!(lines.len(), 3 * 16 + 2 * 16 + 4 + 2 * 2 * 8);
        assert!(lines.lines().iter().all(|l| l.color == colors::HITBOX));
        assert!(
            lines
                .lines()
                .iter()
                .all(|l| (l.start.x - 10.0).abs() <= 0.1 + 1e-4)
        );
    }
}
