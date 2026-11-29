//! Tonemap pass (ADR-0024, ADR-0104): the post chain from the resolved HDR image into the sRGB
//! output: exposure, bloom, tonemapper, sharpening, 3D LUT and vignette in the final view;
//! exposure and curve in the light views; raw values in the other debug views.

use super::{FrameContext, FrameResource, PassInfo, TONEMAP, pass_counters};
use crate::capture::PassMetrics;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "tonemap",
    reads: &[FrameResource::HdrImage, FrameResource::Bloom],
    writes: &[FrameResource::Output],
};

/// The image a frame ends in: a capture texture or a window's surface texture.
pub(crate) struct Output<'a> {
    pub view: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub size: (u32, u32),
    /// The tonemap pipeline writing into `format`.
    pub pipeline: &'a wgpu::RenderPipeline,
}

/// A fullscreen triangle reading the resolved image texel by texel.
pub(crate) fn encode(
    ctx: &FrameContext<'_>,
    encoder: &mut wgpu::CommandEncoder,
    output: &Output<'_>,
) -> PassMetrics {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(INFO.name),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output.view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: ctx.timer.and_then(|t| t.pass_writes(TONEMAP)),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(output.pipeline);
    pass.set_bind_group(0, ctx.frame_group, &[]);
    pass.set_bind_group(1, &ctx.targets.post_bind_group, &[]);
    pass.set_bind_group(2, ctx.lut_group, &[]);
    pass.draw(0..3, 0..1);
    pass_counters(TONEMAP, 1, 1)
}
