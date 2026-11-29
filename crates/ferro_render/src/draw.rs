//! Per-instance GPU data and the draw lists of a frame: CPU frustum culling, automatic
//! instancing (ADR-0020), back-to-front transparents, outlines and the casters of every shadow
//! cascade (ADR-0029, ADR-0101). Pure CPU code: the plan depends only on its input. The lists
//! are refilled frame after frame ([`plan_into`]), so the frame path stops allocating once they
//! have grown to the scene.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use ferro_core::math::{Mat3, Mat4, Vec3};

use crate::cascades::Cascade;
use crate::culling::{Frustum, Sphere};
use crate::handle::{MaterialHandle, MeshHandle};
use crate::material::MaterialModel;
use crate::scene::RenderInstance;

/// Per-instance vertex data (128 bytes; WGSL `InstanceInput`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct InstanceRaw {
    model: [[f32; 4]; 4],
    /// Normal matrix columns; `normal[0][3]` is the sign of the model determinant.
    normal: [[f32; 4]; 3],
    /// rgb: highlight color; w: tint amount, or the outline width in pixels in outline lists.
    highlight: [f32; 4],
}

impl InstanceRaw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
        4 => Float32x4,
        5 => Float32x4,
        6 => Float32x4,
        7 => Float32x4,
        8 => Float32x4,
        9 => Float32x4,
        10 => Float32x4,
        11 => Float32x4,
    ];

    /// Vertex buffer layout of the instance slot.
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
            highlight: [0.0; 4],
        };
        (raw, mirrored)
    }

    /// The same instance with `highlight` as its fourth attribute.
    fn with_highlight(self, highlight: [f32; 4]) -> Self {
        Self { highlight, ..self }
    }
}

/// Consecutive instances drawn with one draw call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Batch {
    pub model: MaterialModel,
    /// Mirrored instances need clockwise front faces.
    pub mirrored: bool,
    pub material: MaterialHandle,
    pub mesh: MeshHandle,
    /// Range in the frame's instance buffer.
    pub instances: Range<u32>,
}

/// Every draw list of one frame over a shared instance buffer.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct FramePlan {
    /// Instance data of all lists, list after list.
    pub instances: Vec<InstanceRaw>,
    /// Camera-visible opaque models (`StandardPbr`, `Unlit`, `Foliage`, `Emissive`), sorted by
    /// (model, mirrored, material, mesh): drawn by the depth prepass and the opaque pass.
    pub opaque: Vec<Batch>,
    /// Camera-visible `Transparent` instances, farthest first.
    pub transparent: Vec<Batch>,
    /// Camera distance of every instance of `transparent`, in their order: the particle
    /// emitters are sorted in between (ADR-0151).
    pub transparent_distances: Vec<f32>,
    /// Camera-visible opaque instances with an outline (`highlight.w` is the width in pixels).
    pub outlines: Vec<Batch>,
    /// Casters of each cascade.
    pub shadows: Vec<Vec<Batch>>,
    /// Instances the camera does not see.
    pub culled: u32,
}

impl FramePlan {
    /// Instances drawn by the camera passes (opaque and transparent).
    pub(crate) fn drawn(&self) -> u32 {
        [&self.opaque, &self.transparent]
            .into_iter()
            .flatten()
            .map(|batch| batch.instances.end - batch.instances.start)
            .sum()
    }
}

/// What the planner needs to know about every instance of the scene.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlannedInstance {
    pub model: MaterialModel,
    /// World bounding sphere.
    pub bounds: Sphere,
}

/// One instance on its way into a list: its sort key and its data.
#[derive(Debug)]
struct Entry {
    model: MaterialModel,
    mirrored: bool,
    material: MaterialHandle,
    mesh: MeshHandle,
    raw: InstanceRaw,
}

/// The working lists of [`plan_into`], kept between frames for their capacity: their content
/// never outlives a call.
#[derive(Debug, Default)]
pub(crate) struct PlanScratch {
    raws: Vec<(InstanceRaw, bool)>,
    opaque: Vec<Entry>,
    transparent: Vec<(f32, Entry)>,
    outlines: Vec<Entry>,
    casters: Vec<Entry>,
}

/// Plans the frame: `info[i]` describes `instances[i]`, `frustum` and `eye` are the camera's
/// and `cascades` the shadow cascades with their caster indices (indices into `instances`).
#[cfg(test)]
pub(crate) fn plan(
    instances: &[RenderInstance],
    info: &[PlannedInstance],
    frustum: &Frustum,
    eye: Vec3,
    cascades: &[Cascade],
) -> FramePlan {
    let mut plan = FramePlan::default();
    let mut scratch = PlanScratch::default();
    plan_into(
        &mut plan,
        &mut scratch,
        instances,
        info,
        frustum,
        eye,
        cascades,
    );
    plan
}

/// [`plan`] into `plan`, replacing what it held: its lists and those of `scratch` keep their
/// capacity, so a frame like the previous one allocates nothing.
pub(crate) fn plan_into(
    plan: &mut FramePlan,
    scratch: &mut PlanScratch,
    instances: &[RenderInstance],
    info: &[PlannedInstance],
    frustum: &Frustum,
    eye: Vec3,
    cascades: &[Cascade],
) {
    plan.instances.clear();
    plan.culled = 0;
    let PlanScratch {
        raws,
        opaque,
        transparent,
        outlines,
        casters,
    } = scratch;
    raws.clear();
    raws.extend(
        instances
            .iter()
            .map(|instance| InstanceRaw::new(&instance.transform)),
    );
    let entry = |index: usize, highlight: [f32; 4]| {
        let (raw, mirrored) = raws[index];
        Entry {
            model: info[index].model,
            mirrored,
            material: instances[index].material,
            mesh: instances[index].mesh,
            raw: raw.with_highlight(highlight),
        }
    };

    opaque.clear();
    transparent.clear();
    outlines.clear();
    for (index, instance) in instances.iter().enumerate() {
        if !frustum.intersects(&info[index].bounds) {
            plan.culled += 1;
            continue;
        }
        // Without a highlight the attribute is zero: no tint, no outline.
        let tint = instance.highlight.map_or([0.0; 4], |h| {
            let [r, g, b] = h.color;
            [r, g, b, h.tint]
        });
        if info[index].model.is_transparent() {
            // No outline: the hull would be drawn in the opaque pass, before the glass is in
            // the depth buffer, and fill the whole silhouette (ADR-0101).
            let distance = info[index].bounds.center.distance(eye);
            transparent.push((distance, entry(index, tint)));
            continue;
        }
        opaque.push(entry(index, tint));
        if let Some(highlight) = instance.highlight.filter(|h| h.outline_px > 0.0) {
            let [r, g, b] = highlight.color;
            outlines.push(entry(index, [r, g, b, highlight.outline_px]));
        }
    }

    // Opaque: by pipeline, material and mesh, so equal keys become one instanced draw.
    opaque.sort_by_key(|e| (e.model, e.mirrored, e.material, e.mesh));
    push_batches(
        &mut plan.instances,
        &mut plan.opaque,
        opaque.drain(..),
        |_| true,
    );
    // Transparent: farthest first; a stable sort keeps the scene order on ties.
    transparent.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    plan.transparent_distances.clear();
    plan.transparent_distances
        .extend(transparent.iter().map(|(distance, _)| *distance));
    push_batches(
        &mut plan.instances,
        &mut plan.transparent,
        transparent.drain(..).map(|(_, e)| e),
        |_| true,
    );
    // Outlines: the outline pipeline ignores the material.
    outlines.sort_by_key(|e| (e.mirrored, e.mesh, e.material));
    push_batches(
        &mut plan.instances,
        &mut plan.outlines,
        outlines.drain(..),
        |_| false,
    );

    // Casters: the shadow pass only tells alpha-tested models from the others, and only they
    // need their material. Each cascade refills the list it had in the previous frame.
    plan.shadows.truncate(cascades.len());
    plan.shadows.resize_with(cascades.len(), Vec::new);
    for (cascade, batches) in cascades.iter().zip(&mut plan.shadows) {
        casters.clear();
        casters.extend(
            cascade
                .casters
                .iter()
                .filter(|&&index| !info[index].model.is_transparent())
                .map(|&index| {
                    let mut caster = entry(index, [0.0; 4]);
                    if !caster.model.is_alpha_tested() {
                        caster.model = MaterialModel::StandardPbr;
                    }
                    caster
                }),
        );
        casters.sort_by_key(|e| {
            let alpha = e.model.is_alpha_tested();
            (alpha, e.mirrored, alpha.then_some(e.material), e.mesh)
        });
        push_batches(&mut plan.instances, batches, casters.drain(..), |e| {
            e.model.is_alpha_tested()
        });
    }
}

/// Replaces `batches` with `entries` (already sorted), whose data goes at the end of
/// `instances`: consecutive entries with the same model, mirroring and mesh share a draw call,
/// and also the same material when `by_material` says the material matters.
fn push_batches(
    instances: &mut Vec<InstanceRaw>,
    batches: &mut Vec<Batch>,
    entries: impl IntoIterator<Item = Entry>,
    by_material: impl Fn(&Entry) -> bool,
) {
    batches.clear();
    for entry in entries {
        let index = u32::try_from(instances.len()).unwrap_or(u32::MAX);
        instances.push(entry.raw);
        match batches.last_mut() {
            Some(batch)
                if batch.model == entry.model
                    && batch.mirrored == entry.mirrored
                    && batch.mesh == entry.mesh
                    && (batch.material == entry.material || !by_material(&entry)) =>
            {
                batch.instances.end = index + 1;
            }
            _ => batches.push(Batch {
                model: entry.model,
                mirrored: entry.mirrored,
                material: entry.material,
                mesh: entry.mesh,
                instances: index..index + 1,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat3, Mat4, Quat, Vec3};

    use super::{InstanceRaw, PlannedInstance, plan};
    use crate::cascades::Cascade;
    use crate::culling::{Frustum, Sphere};
    use crate::handle::{MaterialHandle, MeshHandle};
    use crate::material::MaterialModel;
    use crate::scene::{Camera, Highlight, RenderInstance};

    fn instance(mesh: u32, material: u32, x: f32) -> RenderInstance {
        RenderInstance::new(
            MeshHandle::new(mesh),
            MaterialHandle::new(material),
            Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
        )
    }

    fn info(instances: &[RenderInstance], model: MaterialModel) -> Vec<PlannedInstance> {
        instances
            .iter()
            .map(|i| PlannedInstance {
                model,
                bounds: Sphere {
                    center: i.transform.transform_point3(Vec3::ZERO),
                    radius: 0.5,
                },
            })
            .collect()
    }

    /// A frustum that sees everything near the origin, from +Z.
    fn camera() -> (Frustum, Vec3) {
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, 20.0), Vec3::ZERO);
        let frustum = Frustum::from_view_projection(&camera.view_projection(1.0));
        (frustum, camera.transform.translation)
    }

    #[test]
    fn struct_sizes_match_the_shader() {
        assert_eq!(size_of::<InstanceRaw>(), 128);
        assert_eq!(InstanceRaw::layout().array_stride, 128);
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
    fn opaque_batches_merge_equal_keys_in_a_stable_order() {
        let instances = [
            instance(0, 1, 0.0),
            instance(1, 0, 1.0),
            instance(0, 1, 2.0),
            instance(0, 0, 3.0),
            instance(1, 0, 4.0),
        ];
        let (frustum, eye) = camera();
        let plan = plan(
            &instances,
            &info(&instances, MaterialModel::Unlit),
            &frustum,
            eye,
            &[],
        );
        let batches: Vec<_> = plan
            .opaque
            .iter()
            .map(|b| (b.material.index(), b.mesh.index(), b.instances.clone()))
            .collect();
        assert_eq!(batches, vec![(0, 0, 0..1), (0, 1, 1..3), (1, 0, 3..5)]);
        // Within a batch the input order is kept: x = 1 before x = 4.
        assert_eq!(plan.instances[1].model[3][0], 1.0);
        assert_eq!(plan.instances[2].model[3][0], 4.0);
        assert_eq!((plan.instances.len(), plan.drawn(), plan.culled), (5, 5, 0));
        assert!(plan.transparent.is_empty() && plan.outlines.is_empty());
    }

    #[test]
    fn mirrored_instances_get_their_own_batch() {
        let mut mirrored = instance(0, 0, 1.0);
        mirrored.transform *= Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let instances = [instance(0, 0, 0.0), mirrored];
        let (frustum, eye) = camera();
        let plan = plan(
            &instances,
            &info(&instances, MaterialModel::StandardPbr),
            &frustum,
            eye,
            &[],
        );
        assert_eq!(plan.opaque.len(), 2);
        assert!(!plan.opaque[0].mirrored);
        assert!(plan.opaque[1].mirrored);
    }

    #[test]
    fn frustum_culling_drops_instances_out_of_view() {
        let instances = [
            instance(0, 0, 0.0),
            instance(0, 0, 500.0),
            instance(0, 0, -2.0),
        ];
        let (frustum, eye) = camera();
        let plan = plan(
            &instances,
            &info(&instances, MaterialModel::StandardPbr),
            &frustum,
            eye,
            &[],
        );
        assert_eq!((plan.drawn(), plan.culled), (2, 1));
        assert_eq!(plan.opaque.len(), 1);
        assert_eq!(plan.opaque[0].instances, 0..2);
    }

    #[test]
    fn transparents_are_sorted_back_to_front() {
        // Seen from z = 20: z = -5 is the farthest, then 0, then 5.
        let at = |material: u32, z: f32| {
            RenderInstance::new(
                MeshHandle::new(0),
                MaterialHandle::new(material),
                Mat4::from_translation(Vec3::new(0.0, 0.0, z)),
            )
        };
        let (frustum, eye) = camera();
        for instances in [
            [at(0, 0.0), at(1, 5.0), at(2, -5.0)],
            [at(1, 5.0), at(2, -5.0), at(0, 0.0)],
        ] {
            let plan = plan(
                &instances,
                &info(&instances, MaterialModel::Transparent),
                &frustum,
                eye,
                &[],
            );
            let order: Vec<u32> = plan
                .transparent
                .iter()
                .map(|b| b.material.index())
                .collect();
            assert_eq!(order, [2, 0, 1], "farthest first, whatever the input order");
            assert_eq!(plan.transparent_distances, [25.0, 20.0, 15.0]);
            assert!(plan.opaque.is_empty());
            assert_eq!(plan.drawn(), 3);
        }
    }

    #[test]
    fn highlights_fill_the_instance_data_and_the_outline_list() {
        let mut enemy = instance(0, 0, 1.0);
        enemy.highlight = Some(Highlight {
            color: [1.0, 0.0, 0.0],
            tint: 0.25,
            outline_px: 3.0,
        });
        let mut tinted = instance(0, 0, 2.0);
        tinted.highlight = Some(Highlight {
            outline_px: 0.0,
            tint: 0.5,
            ..Highlight::default()
        });
        let instances = [instance(0, 0, 0.0), enemy, tinted];
        let (frustum, eye) = camera();
        let plan = plan(
            &instances,
            &info(&instances, MaterialModel::StandardPbr),
            &frustum,
            eye,
            &[],
        );
        assert_eq!(plan.instances[0].highlight, [0.0; 4]);
        assert_eq!(plan.instances[1].highlight, [1.0, 0.0, 0.0, 0.25]);
        assert_eq!(plan.instances[2].highlight[3], 0.5);
        assert_eq!(plan.outlines.len(), 1);
        let outline = &plan.instances[plan.outlines[0].instances.start as usize];
        assert_eq!(
            outline.highlight,
            [1.0, 0.0, 0.0, 3.0],
            "the width replaces the tint"
        );
        assert_eq!(outline.model[3][0], 1.0);
    }

    #[test]
    fn transparent_instances_get_the_tint_but_no_outline() {
        let mut glass = instance(0, 0, 1.0);
        glass.highlight = Some(Highlight {
            color: [0.0, 1.0, 0.0],
            tint: 0.5,
            outline_px: 3.0,
        });
        let instances = [glass];
        let (frustum, eye) = camera();
        let plan = plan(
            &instances,
            &info(&instances, MaterialModel::Transparent),
            &frustum,
            eye,
            &[],
        );
        assert_eq!(plan.transparent.len(), 1);
        assert!(plan.outlines.is_empty(), "{:?}", plan.outlines);
        assert_eq!(plan.instances.len(), 1);
        assert_eq!(plan.instances[0].highlight, [0.0, 1.0, 0.0, 0.5]);
    }

    #[test]
    fn shadow_lists_hold_the_casters_of_each_cascade() {
        let instances = [
            instance(0, 0, 0.0),
            instance(0, 1, 1.0),
            instance(1, 2, 2.0),
            instance(0, 3, 3.0),
        ];
        let mut info = info(&instances, MaterialModel::StandardPbr);
        info[2].model = MaterialModel::Foliage;
        info[3].model = MaterialModel::Transparent;
        let cascade = |casters: Vec<usize>| Cascade {
            view_proj: Mat4::IDENTITY,
            texel: 0.1,
            depth_range: 10.0,
            sphere: Sphere {
                center: Vec3::ZERO,
                radius: 1.0,
            },
            center: Vec3::ZERO,
            split: (0.1, 1.0),
            casters,
        };
        let (frustum, eye) = camera();
        let cascades = [cascade(vec![0, 1, 2, 3]), cascade(vec![2])];
        let plan = plan(&instances, &info, &frustum, eye, &cascades);
        assert_eq!(plan.shadows.len(), 2);
        // Opaque casters of mesh 0 share a draw call across materials; the foliage keeps its
        // own; the transparent one casts nothing.
        let first: Vec<_> = plan.shadows[0]
            .iter()
            .map(|b| (b.model, b.mesh.index(), b.instances.end - b.instances.start))
            .collect();
        assert_eq!(
            first,
            [
                (MaterialModel::StandardPbr, 0, 2),
                (MaterialModel::Foliage, 1, 1)
            ]
        );
        assert_eq!(plan.shadows[1].len(), 1);
        assert_eq!(plan.shadows[1][0].model, MaterialModel::Foliage);
    }
}
