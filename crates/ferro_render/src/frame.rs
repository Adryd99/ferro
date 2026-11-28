//! Per-frame GPU data: the frame uniform, per-instance data and the instance batches
//! (automatic instancing, ADR-0020).

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use ferro_core::math::{Mat3, Mat4};

use crate::handle::{MaterialHandle, MeshHandle};
use crate::material::MaterialModel;
use crate::scene::{RenderInstance, RenderScene};
use crate::settings::RenderSettings;

/// GPU mirror of the WGSL `Frame` struct (288 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    camera_position: [f32; 4],
    sun_direction: [f32; 4],
    sun_color: [f32; 4],
    ambient: [f32; 4],
    sky_zenith: [f32; 4],
    sky_horizon: [f32; 4],
    sky_ground: [f32; 4],
    viewport: [f32; 4],
    post: [f32; 4],
    options: [u32; 4],
}

/// `rgb` extended with a zero fourth component.
fn rgb0([r, g, b]: [f32; 3]) -> [f32; 4] {
    [r, g, b, 0.0]
}

impl FrameUniform {
    /// Uniform data for drawing `scene` into a `width` x `height` target.
    pub(crate) fn new(
        scene: &RenderScene,
        settings: &RenderSettings,
        width: u32,
        height: u32,
    ) -> Self {
        let (w, h) = (width as f32, height as f32);
        let view_proj = scene.camera.view_projection(w / h);
        let to_sun = scene.sun.to_sun();
        let ambient = scene.ambient.color.map(|c| c * scene.ambient.intensity);
        let [zenith, horizon, ground] = scene.sky.radiances();
        let eye = scene.camera.transform.translation;
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            camera_position: [eye.x, eye.y, eye.z, 1.0],
            sun_direction: [to_sun.x, to_sun.y, to_sun.z, scene.sun.intensity],
            sun_color: rgb0(scene.sun.color),
            ambient: rgb0(ambient),
            sky_zenith: rgb0(zenith),
            sky_horizon: rgb0(horizon),
            sky_ground: rgb0(ground),
            viewport: [w, h, 1.0 / w, 1.0 / h],
            post: [settings.exposure_scale(), 0.0, 0.0, 0.0],
            options: [
                settings.debug_view.shader_value(),
                settings.tonemapper.shader_value(),
                0,
                0,
            ],
        }
    }
}

#[cfg(test)]
impl FrameUniform {
    /// Every field with its byte offset, in declaration order: the layout test compares them
    /// with the members of the WGSL `Frame` struct (ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("view_proj", offset_of!(Self, view_proj)),
            ("inv_view_proj", offset_of!(Self, inv_view_proj)),
            ("camera_position", offset_of!(Self, camera_position)),
            ("sun_direction", offset_of!(Self, sun_direction)),
            ("sun_color", offset_of!(Self, sun_color)),
            ("ambient", offset_of!(Self, ambient)),
            ("sky_zenith", offset_of!(Self, sky_zenith)),
            ("sky_horizon", offset_of!(Self, sky_horizon)),
            ("sky_ground", offset_of!(Self, sky_ground)),
            ("viewport", offset_of!(Self, viewport)),
            ("post", offset_of!(Self, post)),
            ("options", offset_of!(Self, options)),
        ]
    }
}

/// Per-instance vertex data (112 bytes; WGSL `InstanceInput`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct InstanceRaw {
    model: [[f32; 4]; 4],
    /// Normal matrix columns; `normal[0][3]` is the sign of the model determinant.
    normal: [[f32; 4]; 3],
}

impl InstanceRaw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        4 => Float32x4,
        5 => Float32x4,
        6 => Float32x4,
        7 => Float32x4,
        8 => Float32x4,
        9 => Float32x4,
        10 => Float32x4,
    ];

    /// Vertex buffer layout of slot 1.
    pub(crate) fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBUTES,
        }
    }

    /// Instance data of `transform`, and whether it mirrors (negative determinant).
    ///
    /// The normal matrix is the cofactor matrix of the upper 3x3 times the sign of its
    /// determinant: a positive multiple of the inverse transpose (the shader normalizes), which
    /// stays defined for singular matrices such as a zero scale.
    pub(crate) fn new(transform: &Mat4) -> (Self, bool) {
        let linear = Mat3::from_mat4(*transform);
        let (c0, c1, c2) = (linear.x_axis, linear.y_axis, linear.z_axis);
        let determinant = c0.dot(c1.cross(c2));
        let mirrored = determinant < 0.0;
        let sign = if mirrored { -1.0 } else { 1.0 };
        let cofactor = [c1.cross(c2), c2.cross(c0), c0.cross(c1)].map(|c| c * sign);
        let normal = [
            [cofactor[0].x, cofactor[0].y, cofactor[0].z, sign],
            [cofactor[1].x, cofactor[1].y, cofactor[1].z, 0.0],
            [cofactor[2].x, cofactor[2].y, cofactor[2].z, 0.0],
        ];
        let raw = Self {
            model: transform.to_cols_array_2d(),
            normal,
        };
        (raw, mirrored)
    }
}

/// Which pipeline draws a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct PipelineKey {
    pub model: MaterialModel,
    /// Mirrored instances need clockwise front faces.
    pub mirrored: bool,
}

/// Consecutive instances drawn with one draw call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Batch {
    pub pipeline: PipelineKey,
    pub material: MaterialHandle,
    pub mesh: MeshHandle,
    /// Range in the frame's instance buffer.
    pub instances: Range<u32>,
}

/// Instance data in draw order and the batches over it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct FramePlan {
    pub instances: Vec<InstanceRaw>,
    pub batches: Vec<Batch>,
}

/// Sorts `instances` by (pipeline, material, mesh) with a stable sort, so the plan depends only
/// on the input, and merges runs of equal keys into batches.
pub(crate) fn plan(
    instances: &[RenderInstance],
    model_of: impl Fn(MaterialHandle) -> MaterialModel,
) -> FramePlan {
    let mut keyed: Vec<(PipelineKey, MaterialHandle, MeshHandle, InstanceRaw)> = instances
        .iter()
        .map(|instance| {
            let (raw, mirrored) = InstanceRaw::new(&instance.transform);
            let pipeline = PipelineKey {
                model: model_of(instance.material),
                mirrored,
            };
            (pipeline, instance.material, instance.mesh, raw)
        })
        .collect();
    keyed.sort_by_key(|&(pipeline, material, mesh, _)| (pipeline, material, mesh));

    let mut plan = FramePlan::default();
    for (index, (pipeline, material, mesh, raw)) in keyed.into_iter().enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        plan.instances.push(raw);
        match plan.batches.last_mut() {
            Some(batch)
                if batch.pipeline == pipeline
                    && batch.material == material
                    && batch.mesh == mesh =>
            {
                batch.instances.end = index + 1;
            }
            _ => plan.batches.push(Batch {
                pipeline,
                material,
                mesh,
                instances: index..index + 1,
            }),
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat3, Mat4, Quat, Vec3};

    use super::{FrameUniform, InstanceRaw, plan};
    use crate::handle::{MaterialHandle, MeshHandle};
    use crate::material::MaterialModel;
    use crate::scene::{RenderInstance, RenderScene};
    use crate::settings::{DebugView, RenderSettings, Tonemapper};

    fn instance(mesh: u32, material: u32, x: f32) -> RenderInstance {
        RenderInstance {
            mesh: MeshHandle::new(mesh),
            material: MaterialHandle::new(material),
            transform: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
        }
    }

    #[test]
    fn struct_sizes_match_the_shader() {
        assert_eq!(size_of::<FrameUniform>(), 288);
        assert_eq!(size_of::<InstanceRaw>(), 112);
        assert_eq!(InstanceRaw::layout().array_stride, 112);
    }

    #[test]
    fn frame_uniform_carries_camera_lights_sky_and_options() {
        let mut scene = RenderScene::default();
        scene.sky.intensity = 2.0;
        let settings = RenderSettings {
            tonemapper: Tonemapper::AcesFitted,
            exposure_ev: -1.0,
            ..RenderSettings::with_view(DebugView::Normals)
        };
        let uniform = FrameUniform::new(&scene, &settings, 320, 180);
        assert_eq!(uniform.viewport, [320.0, 180.0, 1.0 / 320.0, 1.0 / 180.0]);
        assert_eq!(uniform.options, [2, 2, 0, 0]);
        assert_eq!(uniform.post[0], 0.5);
        let [r, g, b] = scene.sky.zenith.map(|c| c * 2.0);
        assert_eq!(uniform.sky_zenith, [r, g, b, 0.0]);
        assert_eq!(uniform.sky_ground[..3], scene.sky.ground.map(|c| c * 2.0));
        let to_sun = Vec3::from_slice(&uniform.sun_direction[..3]);
        assert!((to_sun.length() - 1.0).abs() < 1e-5 && to_sun.y > 0.0);
        assert_eq!(uniform.sun_direction[3], scene.sun.intensity);
        let product = Mat4::from_cols_array_2d(&uniform.view_proj)
            * Mat4::from_cols_array_2d(&uniform.inv_view_proj);
        assert!(product.abs_diff_eq(Mat4::IDENTITY, 1e-4));
    }

    #[test]
    fn normal_matrix_is_the_inverse_transpose_up_to_scale() {
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 0.5, 3.0),
            Quat::from_rotation_y(0.7),
            Vec3::new(1.0, 2.0, 3.0),
        );
        let (raw, mirrored) = InstanceRaw::new(&transform);
        assert!(!mirrored);
        assert_eq!(raw.normal[0][3], 1.0);
        let normal = Mat3::from_cols(
            Vec3::from_slice(&raw.normal[0][..3]),
            Vec3::from_slice(&raw.normal[1][..3]),
            Vec3::from_slice(&raw.normal[2][..3]),
        );
        let expected = Mat3::from_mat4(transform).inverse().transpose();
        for n in [Vec3::X, Vec3::new(0.3, -0.8, 0.5).normalize()] {
            let a = (normal * n).normalize();
            let b = (expected * n).normalize();
            assert!(a.abs_diff_eq(b, 1e-5), "{a} vs {b}");
        }
    }

    #[test]
    fn mirrored_transforms_keep_outward_normals() {
        let transform = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        let (raw, mirrored) = InstanceRaw::new(&transform);
        assert!(mirrored);
        assert_eq!(raw.normal[0][3], -1.0);
        // The +X face moves to -X and its normal must point to -X as well.
        let normal = Mat3::from_cols(
            Vec3::from_slice(&raw.normal[0][..3]),
            Vec3::from_slice(&raw.normal[1][..3]),
            Vec3::from_slice(&raw.normal[2][..3]),
        );
        assert!(
            (normal * Vec3::X)
                .normalize()
                .abs_diff_eq(Vec3::NEG_X, 1e-6)
        );
        // A zero scale stays finite.
        let (flat, _) = InstanceRaw::new(&Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)));
        assert!(flat.normal.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn plan_batches_equal_keys_in_a_stable_order() {
        let instances = [
            instance(0, 1, 0.0),
            instance(1, 0, 1.0),
            instance(0, 1, 2.0),
            instance(0, 0, 3.0),
            instance(1, 0, 4.0),
        ];
        let plan = plan(&instances, |_| MaterialModel::Unlit);
        let batches: Vec<_> = plan
            .batches
            .iter()
            .map(|b| (b.material.index(), b.mesh.index(), b.instances.clone()))
            .collect();
        assert_eq!(batches, vec![(0, 0, 0..1), (0, 1, 1..3), (1, 0, 3..5)]);
        // Within a batch the input order is kept: x = 1 before x = 4.
        assert_eq!(plan.instances[1].model[3][0], 1.0);
        assert_eq!(plan.instances[2].model[3][0], 4.0);
        assert_eq!(plan.instances.len(), 5);
    }

    #[test]
    fn mirrored_instances_get_their_own_batch() {
        let mut mirrored = instance(0, 0, 1.0);
        mirrored.transform *= Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let plan = plan(&[instance(0, 0, 0.0), mirrored], |_| {
            MaterialModel::StandardPbr
        });
        assert_eq!(plan.batches.len(), 2);
        assert!(!plan.batches[0].pipeline.mirrored);
        assert!(plan.batches[1].pipeline.mirrored);
    }
}
