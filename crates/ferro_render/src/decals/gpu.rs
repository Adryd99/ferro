//! The decals of a frame as the GPU sees them (ADR-0153): the records the opaque pass applies,
//! the view-space boxes the light culling assigns to the clusters, and their buffers.

use bytemuck::{Pod, Zeroable};
use ferro_core::math::{Mat4, Vec4};

use super::desc::{DecalDesc, MAX_DECALS};
use super::ring::MAX_BULLET_HOLES;
use crate::culling::Sphere;
use crate::passes::light_culling::CLUSTER_COUNT;
use crate::scene::RenderScene;

/// Most decals of one frame: every static decal and a full ring of bullet holes.
pub(crate) const MAX_FRAME_DECALS: usize = MAX_DECALS + MAX_BULLET_HOLES;
/// Words of a cluster's decal record: the count, then the decal indices, newest first (WGSL
/// `DECAL_CLUSTER_STRIDE`).
pub(crate) const DECAL_CLUSTER_STRIDE: u32 = 64;
/// Most decals a cluster holds (WGSL `MAX_DECALS_PER_CLUSTER`; only the shader uses it).
#[cfg(test)]
pub(crate) const MAX_DECALS_PER_CLUSTER: u32 = DECAL_CLUSTER_STRIDE - 1;

/// GPU mirror of the WGSL `Decal` struct (96 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuDecal {
    /// Rows of the world-to-box matrix.
    box_x: [f32; 4],
    box_y: [f32; 4],
    box_z: [f32; 4],
    /// xy: atlas coordinates of the box's (-X, -Z) corner; zw: size of the rectangle.
    rect: [f32; 4],
    /// rgb: tint; a: opacity with the age fade.
    color: [f32; 4],
    /// x: roughness (-1 keeps the surface's); y: normal strength; z, w: cosines of the angles
    /// where the angle fade starts and ends.
    params: [f32; 4],
}

impl GpuDecal {
    /// The record of `decal` with `opacity` (its age fade applied); `normals` says whether the
    /// atlas of the frame has a normal map (without one no decal changes the normal).
    pub(crate) fn new(decal: &DecalDesc, opacity: f32, normals: bool) -> Self {
        let inverse = decal.transform.inverse();
        let row = |index: usize| inverse.row(index).to_array();
        let [u_min, v_min, u_max, v_max] = decal.rect;
        let [r, g, b] = decal.color;
        let fade = &decal.fade;
        let cosine = |degrees: f32| degrees.to_radians().cos();
        Self {
            box_x: row(0),
            box_y: row(1),
            box_z: row(2),
            rect: [u_min, v_min, u_max - u_min, v_max - v_min],
            color: [r, g, b, opacity],
            params: [
                decal.roughness.unwrap_or(-1.0),
                if normals { decal.normal_strength } else { 0.0 },
                cosine(fade.angle_start_degrees),
                cosine(fade.angle_end_degrees),
            ],
        }
    }
}

/// GPU mirror of the WGSL `DecalBounds` struct (64 bytes): a decal's box in view space.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuDecalBounds {
    /// xyz: center; w: 1.
    center: [f32; 4],
    /// xyz: half axes of the box; w: 0.
    half_x: [f32; 4],
    half_y: [f32; 4],
    half_z: [f32; 4],
}

impl GpuDecalBounds {
    /// The box of `decal` seen through the world-to-view matrix `view`.
    pub(crate) fn new(decal: &DecalDesc, view: &Mat4) -> Self {
        let box_to_view = *view * decal.transform;
        let half = |axis: Vec4| (axis.truncate() * 0.5).extend(0.0).to_array();
        Self {
            center: box_to_view.w_axis.truncate().extend(1.0).to_array(),
            half_x: half(box_to_view.x_axis),
            half_y: half(box_to_view.y_axis),
            half_z: half(box_to_view.z_axis),
        }
    }

    /// Center and half axes, for the CPU reference of the culling (tests).
    #[cfg(test)]
    pub(crate) fn parts(&self) -> [ferro_core::math::Vec3; 4] {
        use ferro_core::math::Vec3;
        [self.center, self.half_x, self.half_y, self.half_z].map(|v| Vec3::new(v[0], v[1], v[2]))
    }
}

#[cfg(test)]
impl GpuDecal {
    /// Every field with its byte offset, in declaration order: the layout test compares them
    /// with the members of the WGSL `Decal` struct (ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("box_x", offset_of!(Self, box_x)),
            ("box_y", offset_of!(Self, box_y)),
            ("box_z", offset_of!(Self, box_z)),
            ("rect", offset_of!(Self, rect)),
            ("color", offset_of!(Self, color)),
            ("params", offset_of!(Self, params)),
        ]
    }
}

#[cfg(test)]
impl GpuDecalBounds {
    /// Every field with its byte offset, in declaration order (WGSL `DecalBounds`).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("center", offset_of!(Self, center)),
            ("half_x", offset_of!(Self, half_x)),
            ("half_y", offset_of!(Self, half_y)),
            ("half_z", offset_of!(Self, half_z)),
        ]
    }
}

/// The decals of one frame as the GPU sees them: those shown at the frame's time whose box
/// meets the view frustum, in drawing order (the scene's static decals, then the bullet holes
/// from the oldest), with their boxes in view space for the cluster culling.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct FrameDecals {
    pub decals: Vec<GpuDecal>,
    pub bounds: Vec<GpuDecalBounds>,
}

impl FrameDecals {
    /// Replaces the lists with the decals of `scene` that `visible` accepts (by their world
    /// bounding sphere), seen through `view`; `normals` says whether the atlas has a normal
    /// map. Keeps the capacity of the lists.
    pub(crate) fn refill(
        &mut self,
        scene: &RenderScene,
        view: &Mat4,
        normals: bool,
        visible: impl Fn(&Sphere) -> bool,
    ) {
        self.decals.clear();
        self.bounds.clear();
        for decal in scene.decals.iter().chain(scene.bullet_holes.iter()) {
            let opacity = decal.opacity_at(scene.time);
            if opacity <= 0.0 || !visible(&decal.bounds()) {
                continue;
            }
            self.decals.push(GpuDecal::new(decal, opacity, normals));
            self.bounds.push(GpuDecalBounds::new(decal, view));
        }
    }

    /// Number of decals sent to the GPU.
    pub(crate) fn count(&self) -> u32 {
        u32::try_from(self.decals.len()).unwrap_or(u32::MAX)
    }
}

/// GPU buffers of the decals: fixed size (the frame budget), allocated once.
#[derive(Debug)]
pub(crate) struct DecalBuffers {
    /// [`GpuDecal`] of every decal of the frame, read by the opaque pass.
    pub decals: wgpu::Buffer,
    /// View-space boxes, read by the culling.
    pub bounds: wgpu::Buffer,
    /// The cluster records, written by the culling and read by the opaque pass (and by tests).
    pub clusters: wgpu::Buffer,
}

impl DecalBuffers {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let storage = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | usage,
                mapped_at_creation: false,
            })
        };
        let records = MAX_FRAME_DECALS as u64;
        Self {
            decals: storage(
                "decals",
                records * size_of::<GpuDecal>() as u64,
                wgpu::BufferUsages::COPY_DST,
            ),
            bounds: storage(
                "decal bounds",
                records * size_of::<GpuDecalBounds>() as u64,
                wgpu::BufferUsages::COPY_DST,
            ),
            clusters: storage(
                "decal clusters",
                u64::from(CLUSTER_COUNT) * u64::from(DECAL_CLUSTER_STRIDE) * 4,
                wgpu::BufferUsages::COPY_SRC,
            ),
        }
    }

    /// Uploads the decals of the frame (at most [`MAX_FRAME_DECALS`], checked by the scene).
    pub(crate) fn write(&self, queue: &wgpu::Queue, frame: &FrameDecals) {
        let count = frame.decals.len().min(MAX_FRAME_DECALS);
        if count == 0 {
            return;
        }
        queue.write_buffer(
            &self.decals,
            0,
            bytemuck::cast_slice(&frame.decals[..count]),
        );
        queue.write_buffer(
            &self.bounds,
            0,
            bytemuck::cast_slice(&frame.bounds[..count]),
        );
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Vec3, Vec4};

    use super::{FrameDecals, GpuDecal, GpuDecalBounds, MAX_DECALS_PER_CLUSTER};
    use crate::decals::{DecalDesc, DecalFade, DecalRing};
    use crate::scene::RenderScene;

    #[test]
    fn records_have_the_shader_sizes() {
        assert_eq!(size_of::<GpuDecal>(), 96);
        assert_eq!(size_of::<GpuDecalBounds>(), 64);
        assert_eq!(MAX_DECALS_PER_CLUSTER, 63);
    }

    #[test]
    fn records_hold_the_inverse_box_and_the_faded_opacity() {
        let decal = DecalDesc {
            rect: [0.5, 0.25, 1.0, 0.75],
            color: [0.5, 0.25, 1.0],
            roughness: Some(0.8),
            normal_strength: 2.0,
            ..DecalDesc::on_surface(
                Vec3::new(1.0, 2.0, 3.0),
                Vec3::Z,
                Vec3::new(0.2, 0.1, 0.4),
                0.0,
            )
        };
        let record = GpuDecal::new(&decal, 0.25, true);
        // The box's center maps to the origin, a corner to (0.5, 0.5, 0.5).
        let local = |p: Vec3| {
            let h = p.extend(1.0);
            Vec3::new(
                Vec4::from_array(record.box_x).dot(h),
                Vec4::from_array(record.box_y).dot(h),
                Vec4::from_array(record.box_z).dot(h),
            )
        };
        assert!(local(Vec3::new(1.0, 2.0, 3.0)).abs_diff_eq(Vec3::ZERO, 1e-5));
        let corner = decal.transform.transform_point3(Vec3::splat(0.5));
        assert!(local(corner).abs_diff_eq(Vec3::splat(0.5), 1e-5));
        assert_eq!(record.rect, [0.5, 0.25, 0.5, 0.5]);
        assert_eq!(record.color, [0.5, 0.25, 1.0, 0.25]);
        assert_eq!(record.params[..2], [0.8, 2.0]);
        assert!((record.params[2] - 0.5).abs() < 1e-6, "cos 60°");
        assert!((record.params[3] - 80f32.to_radians().cos()).abs() < 1e-6);
        let plain = GpuDecal::new(&DecalDesc::default(), 1.0, false);
        assert_eq!(plain.params[..2], [-1.0, 0.0], "keep roughness and normal");
    }

    #[test]
    fn frame_decals_keep_the_drawing_order_and_drop_hidden_ones() {
        let at = |x: f32, start_time: f64| DecalDesc {
            start_time,
            ..DecalDesc::new(Mat4::from_translation(Vec3::new(x, 0.0, 0.0)))
        };
        let mut bullet_holes = DecalRing::new(3);
        for (x, start) in [(10.0, 1.0), (11.0, 2.0), (12.0, 9.0), (13.0, 3.0)] {
            bullet_holes.push(at(x, start));
        }
        let scene = RenderScene {
            time: 5.0,
            decals: vec![
                at(1.0, 0.0),
                at(-50.0, 0.0),
                DecalDesc {
                    fade: DecalFade::lasting(2.0, 1.0),
                    ..at(2.0, 0.0)
                },
                at(3.0, 0.0),
            ],
            bullet_holes,
            ..RenderScene::default()
        };
        let view = Mat4::from_translation(Vec3::new(0.0, 0.0, -4.0));
        let mut frame = FrameDecals::default();
        frame.refill(&scene, &view, false, |sphere| sphere.center.x > -10.0);
        // Static 1 and 3 (the second is outside, the third has faded), then the holes from the
        // oldest still in the ring (11 at 2 s, 13 at 3 s); the hole of 9 s is not there yet.
        let centers: Vec<f32> = frame.bounds.iter().map(|b| b.center[0]).collect();
        assert_eq!(centers, [1.0, 3.0, 11.0, 13.0]);
        assert_eq!(frame.count(), 4);
        assert_eq!(frame.bounds[0].center, [1.0, 0.0, -4.0, 1.0]);
        assert_eq!(frame.bounds[0].half_y, [0.0, 0.5, 0.0, 0.0]);
    }
}
