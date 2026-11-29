//! Shadow pass (ADR-0029): the casters of every cascade into its layer of the sun's shadow
//! map, depth only, one render pass per cascade.

use bytemuck::{Pod, Zeroable};

use super::{DrawCounts, FrameContext, FrameResource, PassInfo, SHADOW, pass_counters};
use crate::capture::PassMetrics;
use crate::draw::Batch;
use crate::pipeline::{DEPTH_CLEAR, DEPTH_FORMAT, Layouts, PipelineKey};
use crate::settings::MAX_CASCADES;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "shadow",
    reads: &[],
    writes: &[FrameResource::ShadowMap],
};

/// GPU mirror of the WGSL `ShadowPass` struct (16 bytes): the cascade a render pass draws.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct ShadowPassUniform {
    cascade: [u32; 4],
}

#[cfg(test)]
impl ShadowPassUniform {
    /// Every field with its byte offset (layout test, ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        vec![("cascade", std::mem::offset_of!(Self, cascade))]
    }
}

/// Distance between the cascade uniforms in their buffer: WebGPU's uniform offset alignment.
const UNIFORM_STRIDE: u64 = 256;

/// The pipeline drawing `batch` into a cascade.
pub(crate) fn pipeline(batch: &Batch) -> PipelineKey {
    PipelineKey::Shadow {
        alpha_tested: batch.model.is_alpha_tested(),
        mirrored: batch.mirrored,
    }
}

/// The shadow map: a `Depth32Float` 2D array with one layer per cascade.
#[derive(Debug)]
pub(crate) struct ShadowMap {
    /// Every layer, sampled by the forward passes.
    pub array_view: wgpu::TextureView,
    /// One view per layer, the render attachments of the shadow pass.
    layer_views: Vec<wgpu::TextureView>,
    /// Side in texels.
    pub resolution: u32,
}

impl ShadowMap {
    /// A map of `layers` layers of `resolution` x `resolution` texels.
    pub(crate) fn new(device: &wgpu::Device, resolution: u32, layers: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow map"),
            size: wgpu::Extent3d {
                width: resolution,
                height: resolution,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let array_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow map"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layer_views = (0..layers)
            .map(|layer| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("shadow cascade"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        Self {
            array_view,
            layer_views,
            resolution,
        }
    }

    /// Number of layers.
    pub(crate) fn layers(&self) -> u32 {
        u32::try_from(self.layer_views.len()).unwrap_or(u32::MAX)
    }

    /// GPU memory of the map in bytes.
    pub(crate) fn bytes(&self) -> u64 {
        let texels = u64::from(self.resolution) * u64::from(self.resolution);
        texels * 4 * u64::from(self.layers())
    }
}

/// The cascade bind groups of the shadow pass (group 2), one per cascade, over a buffer that
/// holds the cascade indices.
#[derive(Debug)]
pub(crate) struct CascadeGroups {
    groups: Vec<wgpu::BindGroup>,
}

impl CascadeGroups {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, layouts: &Layouts) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow cascades"),
            size: UNIFORM_STRIDE * u64::from(MAX_CASCADES),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let groups = (0..MAX_CASCADES)
            .map(|cascade| {
                let uniform = ShadowPassUniform {
                    cascade: [cascade, 0, 0, 0],
                };
                let offset = UNIFORM_STRIDE * u64::from(cascade);
                queue.write_buffer(&buffer, offset, bytemuck::bytes_of(&uniform));
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("shadow cascade"),
                    layout: &layouts.shadow_pass,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &buffer,
                            offset,
                            size: wgpu::BufferSize::new(size_of::<ShadowPassUniform>() as u64),
                        }),
                    }],
                })
            })
            .collect();
        Self { groups }
    }
}

/// Clears each cascade's layer and draws its casters. Without cascades a single empty pass
/// keeps the pass in the metrics and its timestamps written.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let shadow = &ctx.resources.shadow_map;
    let cascades = ctx.plan.shadows.len();
    let passes = cascades.max(1);
    let mut counts = DrawCounts::default();
    for index in 0..passes {
        let layer = index.min(shadow.layer_views.len().saturating_sub(1));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow cascade"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &shadow.layer_views[layer],
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(DEPTH_CLEAR),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: ctx
                .timer
                .and_then(|t| t.part_writes(SHADOW, index == 0, index + 1 == passes)),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let (Some(batches), Some(group)) = (
            ctx.plan.shadows.get(index),
            ctx.resources.cascade_groups.groups.get(index),
        ) else {
            continue;
        };
        pass.set_bind_group(0, ctx.frame_group, &[]);
        pass.set_bind_group(2, group, &[]);
        let drawn = ctx.draw_batches(&mut pass, batches, pipeline, |batch| {
            batch.model.is_alpha_tested()
        });
        counts.add(drawn);
    }
    pass_counters(SHADOW, counts.draw_calls, counts.triangles)
}

#[cfg(test)]
mod tests {
    use super::{ShadowPassUniform, UNIFORM_STRIDE};

    #[test]
    fn cascade_uniforms_fit_their_stride() {
        assert_eq!(size_of::<ShadowPassUniform>(), 16);
        assert!(
            UNIFORM_STRIDE >= wgpu::Limits::default().min_uniform_buffer_offset_alignment as u64
        );
    }
}
