//! A CPU reference of `cs_simulate` (`shaders/particle_simulate.wgsl`) without collisions, for
//! the tests that compare it with what the GPU computed: birth from the hash, closed-form
//! motion and the curves over the life.

use std::f32::consts::PI;

use ferro_core::math::{Mat3, Mat4, Vec3};

use super::format::{ParticleEmitter, Shape};
use super::gpu::rotation_of;
use super::hash::{Stream, particle_random};

/// What the reference computes for one particle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Expected {
    pub position: Vec3,
    pub velocity: Vec3,
    pub size: f32,
    pub opacity: f32,
    pub color: [f32; 3],
    pub angle: f32,
}

/// WGSL `basis_around`.
fn basis_around(n: Vec3) -> Mat3 {
    let s = if n.z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    let t = Vec3::new(1.0 + s * n.x * n.x * a, s * b, -s * n.x);
    let bitangent = Vec3::new(b, s + n.y * n.y * a, -n.y);
    Mat3::from_cols(t, bitangent, n)
}

/// WGSL `cone_direction`.
fn cone_direction(axis: Vec3, cos_half: f32, u1: f32, u2: f32) -> Vec3 {
    let cos_theta = 1.0 + (cos_half - 1.0) * u1;
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let phi = 2.0 * PI * u2;
    basis_around(axis) * Vec3::new(sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta)
}

/// WGSL `drag_terms`.
fn drag_terms(k: f32, t: f32) -> (f32, f32) {
    let kt = k * t;
    if kt < 1e-3 {
        return (
            t * (1.0 - 0.5 * kt + kt * kt / 6.0),
            t * t * (0.5 - kt / 6.0),
        );
    }
    let f = (1.0 - (-kt).exp()) / k;
    (f, (t - f) / k)
}

/// Particle `index` of `emitter` with `seed` at `transform`, `age` seconds into its `lifetime`.
pub(crate) fn evaluate(
    emitter: &ParticleEmitter,
    transform: &Mat4,
    seed: u32,
    index: u32,
    age: f32,
    lifetime: f32,
) -> Expected {
    let random = |stream| particle_random(seed, index, stream);
    let (u1, u2) = (random(Stream::DirectionA), random(Stream::DirectionB));
    let (u3, u4, u5) = (
        random(Stream::PositionA),
        random(Stream::PositionB),
        random(Stream::PositionC),
    );
    let (axis, cos_half) = match emitter.shape {
        Shape::Point | Shape::Sphere { .. } => (Vec3::Y, -1.0),
        Shape::Cone {
            axis,
            half_angle_degrees,
            ..
        }
        | Shape::Box {
            axis,
            half_angle_degrees,
            ..
        } => (
            Vec3::from(axis).normalize_or(Vec3::Y),
            half_angle_degrees.to_radians().cos(),
        ),
    };
    let direction = cone_direction(axis, cos_half, u1, u2);
    let position = match emitter.shape {
        Shape::Point => Vec3::ZERO,
        Shape::Sphere { radius } => direction * radius * u3.powf(1.0 / 3.0),
        Shape::Cone { radius, .. } => {
            let r = radius * u3.sqrt();
            let angle = 2.0 * PI * u4;
            basis_around(axis) * Vec3::new(r * angle.cos(), r * angle.sin(), 0.0)
        }
        Shape::Box { half_extents, .. } => {
            (Vec3::new(u3, u4, u5) * 2.0 - Vec3::ONE) * Vec3::from(half_extents)
        }
    };
    let speed = emitter.speed.lerp(random(Stream::Speed));
    let born_position = transform.transform_point3(position);
    let born_velocity = rotation_of(transform) * (direction * speed);
    let gravity = Vec3::from(emitter.gravity);
    let (f, h) = drag_terms(emitter.drag, age);
    let t = (age / lifetime.max(1e-6)).clamp(0.0, 1.0);
    let rotation = &emitter.rotation;
    Expected {
        position: born_position + born_velocity * f + gravity * h,
        velocity: born_velocity * (-emitter.drag * age).exp() + gravity * f,
        size: emitter.size.sample(t) * emitter.size_scale.lerp(random(Stream::Size)),
        opacity: emitter.opacity.sample(t),
        color: emitter.color.sample(t),
        angle: rotation.initial.min.to_radians()
            + (rotation.initial.max.to_radians() - rotation.initial.min.to_radians())
                * random(Stream::Angle)
            + (rotation.speed.min.to_radians()
                + (rotation.speed.max.to_radians() - rotation.speed.min.to_radians())
                    * random(Stream::Spin))
                * age,
    }
}
