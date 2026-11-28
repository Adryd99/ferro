//! Light culling pass (ADR-0100): a compute shader assigns the visible local lights to the
//! 16 x 9 x 24 clusters of the view frustum.

use super::{FrameContext, FrameResource, LIGHT_CULLING, PassInfo, pass_counters};
use crate::capture::PassMetrics;
use crate::lights::{FrameLights, GpuLight, MAX_LIGHTS};
use crate::pipeline::Layouts;

/// Screen tiles across (WGSL `CLUSTER_X`).
pub(crate) const CLUSTER_X: u32 = 16;
/// Screen tiles down (WGSL `CLUSTER_Y`).
pub(crate) const CLUSTER_Y: u32 = 9;
/// Exponential depth slices (WGSL `CLUSTER_Z`).
pub(crate) const CLUSTER_Z: u32 = 24;
/// Words of a cluster's record: the count, then the light indices (WGSL `CLUSTER_STRIDE`).
pub(crate) const CLUSTER_STRIDE: u32 = 128;
/// Most lights a cluster holds (WGSL `MAX_LIGHTS_PER_CLUSTER`; only the shader uses it).
#[cfg(test)]
pub(crate) const MAX_LIGHTS_PER_CLUSTER: u32 = CLUSTER_STRIDE - 1;
/// Clusters of the grid.
const CLUSTER_COUNT: u32 = CLUSTER_X * CLUSTER_Y * CLUSTER_Z;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "light_culling",
    reads: &[],
    writes: &[FrameResource::LightClusters],
};

/// GPU buffers of the local lights: fixed size (the light budget), allocated once.
#[derive(Debug)]
pub(crate) struct LightBuffers {
    /// [`GpuLight`] of every visible light, read by the forward passes.
    pub lights: wgpu::Buffer,
    /// View-space bounding spheres of the visible lights, read by the culling.
    bounds: wgpu::Buffer,
    /// The cluster records, written by the culling and read by the forward passes.
    pub clusters: wgpu::Buffer,
    /// Group 1 of the culling pass.
    culling_group: wgpu::BindGroup,
}

impl LightBuffers {
    pub(crate) fn new(device: &wgpu::Device, layouts: &Layouts) -> Self {
        let storage = |label: &str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let lights = storage("lights", (MAX_LIGHTS * size_of::<GpuLight>()) as u64);
        let bounds = storage("light bounds", (MAX_LIGHTS * 16) as u64);
        let clusters = storage(
            "light clusters",
            u64::from(CLUSTER_COUNT) * u64::from(CLUSTER_STRIDE) * 4,
        );
        let culling_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("light culling"),
            layout: &layouts.culling,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: bounds.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: clusters.as_entire_binding(),
                },
            ],
        });
        Self {
            lights,
            bounds,
            clusters,
            culling_group,
        }
    }

    /// Uploads the lights of the frame (at most [`MAX_LIGHTS`], checked by the scene).
    pub(crate) fn write(&self, queue: &wgpu::Queue, frame: &FrameLights) {
        if frame.lights.is_empty() {
            return;
        }
        let count = frame.lights.len().min(MAX_LIGHTS);
        queue.write_buffer(
            &self.lights,
            0,
            bytemuck::cast_slice(&frame.lights[..count]),
        );
        queue.write_buffer(
            &self.bounds,
            0,
            bytemuck::cast_slice(&frame.view_bounds[..count]),
        );
    }
}

/// One invocation per cluster, in workgroups of a slice's 16 x 9 tiles.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some(INFO.name),
        timestamp_writes: ctx.timer.and_then(|t| t.compute_writes(LIGHT_CULLING)),
    });
    pass.set_pipeline(&ctx.pipelines.light_culling);
    pass.set_bind_group(0, ctx.frame_group, &[]);
    pass.set_bind_group(1, &ctx.resources.lights.culling_group, &[]);
    pass.dispatch_workgroups(1, 1, CLUSTER_Z);
    pass_counters(LIGHT_CULLING, 0, 0)
}

#[cfg(test)]
mod tests {
    use super::{CLUSTER_COUNT, CLUSTER_STRIDE, CLUSTER_Z, MAX_LIGHTS_PER_CLUSTER};

    #[test]
    fn the_grid_has_the_shape_of_the_design() {
        assert_eq!(CLUSTER_COUNT, 16 * 9 * 24, "design §6");
        assert_eq!(MAX_LIGHTS_PER_CLUSTER, 127);
        assert_eq!(CLUSTER_Z, 24);
        // 1.8 MB of cluster records, whatever the resolution.
        assert_eq!(u64::from(CLUSTER_COUNT * CLUSTER_STRIDE) * 4, 1_769_472);
    }
}
