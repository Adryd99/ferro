//! Opaque pass (ADR-0024, ADR-0028): the camera's opaque models into the multisampled HDR
//! target, with the projected decals of their clusters (ADR-0153), lit by the sun with its
//! shadows, the clustered lights and the indirect light occluded by the SSAO (ADR-0102,
//! ADR-0103), then the highlight outlines. The overdraw and wireframe views replace the shading
//! here.

use super::{DrawCounts, FrameContext, FrameResource, OPAQUE, PassInfo, pass_counters};
use crate::capture::PassMetrics;
use crate::pipeline::{DEPTH_CLEAR, PipelineKey};
use crate::settings::DebugView;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "opaque",
    reads: &[
        FrameResource::ShadowMap,
        FrameResource::LightClusters,
        FrameResource::DecalClusters,
        FrameResource::AmbientOcclusion,
    ],
    writes: &[FrameResource::SceneColor, FrameResource::SceneDepth],
};

/// Clears the multisampled color and depth, then one draw call per batch.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let targets = ctx.targets;
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(INFO.name),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &targets.color_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &targets.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(DEPTH_CLEAR),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: ctx.timer.and_then(|t| t.pass_writes(OPAQUE)),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_bind_group(0, ctx.frame_group, &[]);
    let plan = ctx.plan;
    let mut counts = DrawCounts::default();
    match ctx.view {
        DebugView::Wireframe => {
            // Transparent surfaces show their edges too, depth-tested like the rest.
            counts.add(ctx.draw_wireframes(&mut pass, &plan.opaque));
            counts.add(ctx.draw_wireframes(&mut pass, &plan.transparent));
        }
        DebugView::Overdraw => {
            let key = |batch: &crate::draw::Batch| PipelineKey::Overdraw {
                model: batch.model,
                mirrored: batch.mirrored,
            };
            counts.add(ctx.draw_batches(&mut pass, &plan.opaque, key, |_| true));
        }
        view => {
            pass.set_bind_group(2, &ctx.resources.lighting_group, &[]);
            pass.set_bind_group(3, ctx.indirect_group, &[]);
            let key = |batch: &crate::draw::Batch| PipelineKey::Forward {
                model: batch.model,
                mirrored: batch.mirrored,
            };
            counts.add(ctx.draw_batches(&mut pass, &plan.opaque, key, |_| true));
            if view == DebugView::Final {
                let outline = |batch: &crate::draw::Batch| PipelineKey::Outline {
                    mirrored: batch.mirrored,
                };
                counts.add(ctx.draw_batches(&mut pass, &plan.outlines, outline, |_| false));
            }
        }
    }
    pass_counters(OPAQUE, counts.draw_calls, counts.triangles)
}
