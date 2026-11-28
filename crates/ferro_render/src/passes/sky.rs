//! Sky pass (ADR-0024, ADR-0102): the HDR environment or the procedural sky where no geometry
//! was drawn, sample by sample.

use super::{FrameContext, FrameResource, PassInfo, SKY, pass_counters};
use crate::capture::PassMetrics;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "sky",
    reads: &[FrameResource::SceneDepth],
    writes: &[FrameResource::SceneColor],
};

/// A fullscreen triangle on the far plane, depth-tested `Equal` against the cleared depth; color
/// and depth stay multisampled for the transparent pass.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let targets = ctx.targets;
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(INFO.name),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &targets.color_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &targets.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: ctx.timer.and_then(|t| t.pass_writes(SKY)),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(&ctx.pipelines.sky);
    pass.set_bind_group(0, ctx.frame_group, &[]);
    pass.set_bind_group(1, ctx.sky_group, &[]);
    pass.draw(0..3, 0..1);
    pass_counters(SKY, 1, 1)
}
