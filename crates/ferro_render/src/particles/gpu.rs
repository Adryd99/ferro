//! GPU mirrors of the particle records of `shaders/particle_data.wgsl` (ADR-0021: `#[repr(C)]`
//! with `[f32; N]` arrays, layouts checked against naga) and the conversion of an emitter of the
//! file format into its parameters.

use bytemuck::{Pod, Zeroable};
use ferro_core::math::{Mat3, Mat4, Vec3};

use super::curve::MAX_CURVE_KEYS;
use super::format::{AtlasAnimation, Blend, Lighting, ParticleEmitter, RenderMode, Shape};

/// WGSL `SHAPE_*`.
pub(crate) const SHAPE_POINT: u32 = 0;
pub(crate) const SHAPE_SPHERE: u32 = 1;
pub(crate) const SHAPE_CONE: u32 = 2;
pub(crate) const SHAPE_BOX: u32 = 3;
/// WGSL `RENDER_*`.
pub(crate) const RENDER_BILLBOARD: u32 = 0;
pub(crate) const RENDER_STRETCHED: u32 = 1;
pub(crate) const RENDER_MESH: u32 = 2;
/// WGSL `BLEND_*`.
pub(crate) const BLEND_ALPHA: u32 = 0;
pub(crate) const BLEND_ADDITIVE: u32 = 1;
/// WGSL `FLAG_*`.
pub(crate) const FLAG_LIT: u32 = 1;
pub(crate) const FLAG_COLLISION: u32 = 2;
/// WGSL `ATLAS_*`.
pub(crate) const ATLAS_STILL: u32 = 0;
pub(crate) const ATLAS_RANDOM: u32 = 1;
pub(crate) const ATLAS_OVER_LIFE: u32 = 2;
pub(crate) const ATLAS_FPS: u32 = 3;
/// Fixed step of colliding particles in seconds (WGSL `COLLISION_STEP`, 1/128 s): only the
/// shader steps, the constant test compares the two.
#[cfg(test)]
pub(crate) const COLLISION_STEP: f32 = 1.0 / 128.0;
/// Invocations of a simulation workgroup (WGSL `SIMULATE_WORKGROUP`).
pub(crate) const SIMULATE_WORKGROUP: u32 = 64;

/// GPU mirror of the WGSL `EmitterParams` (400 bytes): one emitter of an effect.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuEmitterParams {
    kinds: [u32; 4],
    shape_axis: [f32; 4],
    shape_size: [f32; 4],
    motion: [f32; 4],
    gravity: [f32; 4],
    size_angle: [f32; 4],
    spin_soft: [f32; 4],
    collision: [f32; 4],
    atlas: [u32; 4],
    size_keys: [[f32; 4]; 4],
    opacity_keys: [[f32; 4]; 4],
    color_keys: [[f32; 4]; 8],
}

/// `axis` normalized, +Y if it has no length.
fn unit_axis(axis: [f32; 3]) -> Vec3 {
    Vec3::from(axis).normalize_or(Vec3::Y)
}

/// Up to [`MAX_CURVE_KEYS`] scalar keys, two per vec4.
fn pack_keys(keys: &[(f32, f32)]) -> [[f32; 4]; 4] {
    let mut packed = [[0.0; 4]; 4];
    for (index, &(t, value)) in keys.iter().take(MAX_CURVE_KEYS).enumerate() {
        let slot = &mut packed[index / 2];
        let offset = (index % 2) * 2;
        slot[offset] = t;
        slot[offset + 1] = value;
    }
    packed
}

/// The number of keys of a curve as the byte the shader reads.
fn key_count<T>(keys: &[T]) -> u32 {
    u32::try_from(keys.len().min(MAX_CURVE_KEYS)).unwrap_or(0)
}

impl GpuEmitterParams {
    /// The parameters of a validated `emitter`.
    pub(crate) fn new(emitter: &ParticleEmitter) -> Self {
        let (shape, axis, cos_half, size) = match emitter.shape {
            Shape::Point => (SHAPE_POINT, Vec3::Y, -1.0, [0.0; 3]),
            Shape::Sphere { radius } => (SHAPE_SPHERE, Vec3::Y, -1.0, [radius, 0.0, 0.0]),
            Shape::Cone {
                axis,
                half_angle_degrees,
                radius,
            } => (
                SHAPE_CONE,
                unit_axis(axis),
                half_angle_degrees.to_radians().cos(),
                [radius, 0.0, 0.0],
            ),
            Shape::Box {
                half_extents,
                axis,
                half_angle_degrees,
            } => (
                SHAPE_BOX,
                unit_axis(axis),
                half_angle_degrees.to_radians().cos(),
                half_extents,
            ),
        };
        let (render, stretch) = match emitter.render {
            RenderMode::Billboard => (RENDER_BILLBOARD, 0.0),
            RenderMode::Stretched { scale } => (RENDER_STRETCHED, scale),
            RenderMode::Mesh(_) => (RENDER_MESH, 0.0),
        };
        let blend = match emitter.blend {
            Blend::Alpha => BLEND_ALPHA,
            Blend::Additive => BLEND_ADDITIVE,
        };
        let mut flags = 0;
        if emitter.lighting == Lighting::Lit {
            flags |= FLAG_LIT;
        }
        if emitter.collision.is_some() {
            flags |= FLAG_COLLISION;
        }
        let (animation, fps) = match emitter.atlas.animation {
            AtlasAnimation::Still => (ATLAS_STILL, 0.0),
            AtlasAnimation::Random => (ATLAS_RANDOM, 0.0),
            AtlasAnimation::OverLife => (ATLAS_OVER_LIFE, 0.0),
            AtlasAnimation::Fps(fps) => (ATLAS_FPS, fps),
        };
        let collision = emitter.collision.unwrap_or_default();
        let mut color_keys = [[0.0; 4]; 8];
        for (slot, &(t, [r, g, b])) in color_keys.iter_mut().zip(&emitter.color.0) {
            *slot = [t, r, g, b];
        }
        let rotation = &emitter.rotation;
        let [gx, gy, gz] = emitter.gravity;
        Self {
            kinds: [shape, render, blend, flags],
            shape_axis: [axis.x, axis.y, axis.z, cos_half],
            shape_size: [size[0], size[1], size[2], 0.0],
            motion: [emitter.speed.min, emitter.speed.max, emitter.drag, stretch],
            gravity: [gx, gy, gz, emitter.emissive],
            size_angle: [
                emitter.size_scale.min,
                emitter.size_scale.max,
                rotation.initial.min.to_radians(),
                rotation.initial.max.to_radians(),
            ],
            spin_soft: [
                rotation.speed.min.to_radians(),
                rotation.speed.max.to_radians(),
                emitter.soft_fade,
                collision.restitution,
            ],
            collision: [collision.friction, fps, 0.0, 0.0],
            atlas: [
                emitter.atlas.columns,
                emitter.atlas.rows,
                animation,
                key_count(&emitter.size.0)
                    | key_count(&emitter.opacity.0) << 8
                    | key_count(&emitter.color.0) << 16,
            ],
            size_keys: pack_keys(&emitter.size.0),
            opacity_keys: pack_keys(&emitter.opacity.0),
            color_keys,
        }
    }
}

/// GPU mirror of the WGSL `EmitterDraw` (128 bytes): one emitter of one instance this frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuEmitterDraw {
    model: [[f32; 4]; 4],
    rotation_0: [f32; 4],
    rotation_1: [f32; 4],
    rotation_2: [f32; 4],
    info: [u32; 4],
}

impl GpuEmitterDraw {
    /// The draw of the emitter with parameters `params` and `seed` at `transform`, whose
    /// particles are `first..first + count` of the frame.
    pub(crate) fn new(transform: &Mat4, params: u32, seed: u32, first: u32, count: u32) -> Self {
        let rotation = rotation_of(transform);
        let column = |c: Vec3| [c.x, c.y, c.z, 0.0];
        Self {
            model: transform.to_cols_array_2d(),
            rotation_0: column(rotation.x_axis),
            rotation_1: column(rotation.y_axis),
            rotation_2: column(rotation.z_axis),
            info: [params, seed, first, count],
        }
    }
}

/// The orthonormal rotation of `transform`: its 3x3 part without scale or shear (Gram-Schmidt
/// of the X and Y axes), the identity for degenerate matrices.
pub(crate) fn rotation_of(transform: &Mat4) -> Mat3 {
    let x = transform.x_axis.truncate();
    let y = transform.y_axis.truncate();
    let Some(x) = x.try_normalize() else {
        return Mat3::IDENTITY;
    };
    let Some(y) = (y - x * x.dot(y)).try_normalize() else {
        return Mat3::IDENTITY;
    };
    let mut z = x.cross(y);
    // A mirroring matrix keeps its handedness for the directions too.
    if transform.z_axis.truncate().dot(z) < 0.0 {
        z = -z;
    }
    Mat3::from_cols(x, y, z)
}

/// GPU mirror of the WGSL `ParticleSlot` (16 bytes): a live particle listed by the CPU.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuParticleSlot {
    pub index: u32,
    pub draw: u32,
    pub age: f32,
    pub lifetime: f32,
}

/// GPU mirror of the WGSL `Particle` (64 bytes): a simulated particle, read back by tests.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuParticle {
    pub position_size: [f32; 4],
    pub color: [f32; 4],
    pub axis_angle: [f32; 4],
    pub info: [u32; 4],
}

/// GPU mirror of the WGSL `ParticleFrame` (16 bytes): the counts of the frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuParticleFrame {
    pub counts: [u32; 4],
}

#[cfg(test)]
mod layout {
    use std::mem::offset_of;

    use super::{GpuEmitterDraw, GpuEmitterParams, GpuParticle, GpuParticleFrame, GpuParticleSlot};

    impl GpuEmitterParams {
        /// Every field with its byte offset (layout test, ADR-0021).
        pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
            vec![
                ("kinds", offset_of!(Self, kinds)),
                ("shape_axis", offset_of!(Self, shape_axis)),
                ("shape_size", offset_of!(Self, shape_size)),
                ("motion", offset_of!(Self, motion)),
                ("gravity", offset_of!(Self, gravity)),
                ("size_angle", offset_of!(Self, size_angle)),
                ("spin_soft", offset_of!(Self, spin_soft)),
                ("collision", offset_of!(Self, collision)),
                ("atlas", offset_of!(Self, atlas)),
                ("size_keys", offset_of!(Self, size_keys)),
                ("opacity_keys", offset_of!(Self, opacity_keys)),
                ("color_keys", offset_of!(Self, color_keys)),
            ]
        }
    }

    impl GpuEmitterDraw {
        /// Every field with its byte offset (layout test, ADR-0021).
        pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
            vec![
                ("model", offset_of!(Self, model)),
                ("rotation_0", offset_of!(Self, rotation_0)),
                ("rotation_1", offset_of!(Self, rotation_1)),
                ("rotation_2", offset_of!(Self, rotation_2)),
                ("info", offset_of!(Self, info)),
            ]
        }
    }

    impl GpuParticleSlot {
        /// Every field with its byte offset (layout test, ADR-0021).
        pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
            vec![
                ("index", offset_of!(Self, index)),
                ("draw", offset_of!(Self, draw)),
                ("age", offset_of!(Self, age)),
                ("lifetime", offset_of!(Self, lifetime)),
            ]
        }
    }

    impl GpuParticle {
        /// Every field with its byte offset (layout test, ADR-0021).
        pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
            vec![
                ("position_size", offset_of!(Self, position_size)),
                ("color", offset_of!(Self, color)),
                ("axis_angle", offset_of!(Self, axis_angle)),
                ("info", offset_of!(Self, info)),
            ]
        }
    }

    impl GpuParticleFrame {
        /// Every field with its byte offset (layout test, ADR-0021).
        pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
            vec![("counts", offset_of!(Self, counts))]
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Quat, Vec3};

    use super::{
        BLEND_ADDITIVE, FLAG_COLLISION, FLAG_LIT, GpuEmitterParams, RENDER_STRETCHED, SHAPE_CONE,
        rotation_of,
    };
    use crate::particles::curve::{Curve, Gradient};
    use crate::particles::format::{
        Blend, Collision, Lighting, ParticleEmitter, RenderMode, Shape,
    };

    #[test]
    fn parameters_pack_the_emitter() {
        let emitter = ParticleEmitter {
            shape: Shape::Cone {
                axis: [0.0, 0.0, -2.0],
                half_angle_degrees: 60.0,
                radius: 0.1,
            },
            render: RenderMode::Stretched { scale: 0.02 },
            blend: Blend::Additive,
            lighting: Lighting::Lit,
            collision: Some(Collision::default()),
            size: Curve(vec![(0.0, 0.1), (0.5, 0.3), (1.0, 0.0)]),
            color: Gradient(vec![(0.0, [1.0, 2.0, 3.0]), (1.0, [0.0; 3])]),
            ..ParticleEmitter::default()
        };
        let params = GpuEmitterParams::new(&emitter);
        assert_eq!(
            params.kinds,
            [
                SHAPE_CONE,
                RENDER_STRETCHED,
                BLEND_ADDITIVE,
                FLAG_LIT | FLAG_COLLISION
            ]
        );
        assert_eq!(params.shape_axis[..3], [0.0, 0.0, -1.0]);
        assert!((params.shape_axis[3] - 0.5).abs() < 1e-6, "cos 60°");
        assert_eq!(params.motion[3], 0.02);
        assert_eq!(params.size_keys[0], [0.0, 0.1, 0.5, 0.3]);
        assert_eq!(params.size_keys[1], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(params.color_keys[0], [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(params.atlas[3], 3 | 1 << 8 | 2 << 16);
        assert_eq!(size_of::<GpuEmitterParams>(), 400);
    }

    #[test]
    fn rotations_drop_scale_and_shear() {
        let rotation = Quat::from_rotation_y(0.7);
        let transform =
            Mat4::from_scale_rotation_translation(Vec3::new(2.0, 3.0, 0.5), rotation, Vec3::X);
        let found = rotation_of(&transform);
        let expected = ferro_core::math::Mat3::from_quat(rotation);
        assert!(found.abs_diff_eq(expected, 1e-5), "{found} vs {expected}");
        assert_eq!(rotation_of(&Mat4::ZERO), ferro_core::math::Mat3::IDENTITY);
        let mirrored = rotation_of(&Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0)));
        assert_eq!(mirrored.z_axis, Vec3::NEG_Z);
    }
}
