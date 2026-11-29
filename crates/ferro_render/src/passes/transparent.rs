//! Transparent pass (ADR-0101): the camera's `Transparent` instances, farthest first, blended
//! over the opaque scene and the sky; the last multisampled pass, so it resolves the HDR color
//! (ADR-0028). Soft particles join it in M8.

use super::{FrameContext, FrameResource, PassInfo, TRANSPARENT, pass_counters};
use crate::capture::PassMetrics;
use crate::draw::Batch;
use crate::pipeline::PipelineKey;
use crate::settings::DebugView;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "transparent",
    reads: &[
        FrameResource::SceneColor,
        FrameResource::SceneDepth,
        FrameResource::ShadowMap,
        FrameResource::LightClusters,
    ],
    writes: &[FrameResource::HdrImage],
};

/// Depth-tested without depth writes; the multisampled targets are discarded after the resolve.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let targets = ctx.targets;
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(INFO.name),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &targets.color_view,
            depth_slice: None,
            resolve_target: Some(&targets.resolve_view),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Discard,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &targets.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Discard,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: ctx.timer.and_then(|t| t.pass_writes(TRANSPARENT)),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    let batches = &ctx.plan.transparent;
    // The wireframe view drew them in the opaque pass.
    if batches.is_empty() || ctx.view == DebugView::Wireframe {
        return pass_counters(TRANSPARENT, 0, 0);
    }
    pass.set_bind_group(0, ctx.frame_group, &[]);
    pass.set_bind_group(2, &ctx.resources.lighting_group, &[]);
    pass.set_bind_group(3, ctx.indirect_group, &[]);
    let overdraw = ctx.view == DebugView::Overdraw;
    let key = |batch: &Batch| {
        let (model, mirrored) = (batch.model, batch.mirrored);
        if overdraw {
            PipelineKey::Overdraw { model, mirrored }
        } else {
            PipelineKey::Forward { model, mirrored }
        }
    };
    let counts = ctx.draw_batches(&mut pass, batches, key, |_| true);
    pass_counters(TRANSPARENT, counts.draw_calls, counts.triangles)
}
