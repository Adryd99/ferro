//! Transparent pass (ADR-0101, ADR-0151): the camera's `Transparent` instances and the particle
//! emitters, farthest first in one list, blended over the opaque scene and the sky; the last
//! multisampled pass, so it resolves the HDR color (ADR-0028).

use super::{DrawCounts, FrameContext, FrameResource, PassInfo, TRANSPARENT, pass_counters};
use crate::capture::PassMetrics;
use crate::draw::Batch;
use crate::particles::TransparentItem;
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
        FrameResource::Particles,
        FrameResource::PrepassDepth,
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
    // The wireframe view drew the meshes in the opaque pass; it shows no particles.
    if ctx.transparent.is_empty() || ctx.view == DebugView::Wireframe {
        return pass_counters(TRANSPARENT, 0, 0);
    }
    pass.set_bind_group(0, ctx.frame_group, &[]);
    let overdraw = ctx.view == DebugView::Overdraw;
    let key = |batch: &Batch| {
        let (model, mirrored) = (batch.model, batch.mirrored);
        if overdraw {
            PipelineKey::Overdraw { model, mirrored }
        } else {
            PipelineKey::Forward { model, mirrored }
        }
    };
    let mut counts = DrawCounts::default();
    // Consecutive mesh draws share one call, as before particles existed; an emitter in
    // between binds its own groups 1 and 2, so the meshes after it bind theirs again.
    let mut run: Vec<Batch> = Vec::new();
    let flush = |pass: &mut wgpu::RenderPass<'_>, run: &mut Vec<Batch>| {
        if run.is_empty() {
            return DrawCounts::default();
        }
        pass.set_bind_group(2, &ctx.resources.lighting_group, &[]);
        pass.set_bind_group(3, ctx.indirect_group, &[]);
        let drawn = ctx.draw_batches(pass, run, key, |_| true);
        run.clear();
        drawn
    };
    for item in ctx.transparent {
        match item {
            TransparentItem::Meshes { batch, instances } => {
                if let Some(batch) = ctx.plan.transparent.get(*batch) {
                    run.push(Batch {
                        instances: instances.clone(),
                        ..batch.clone()
                    });
                }
            }
            TransparentItem::Emitter(index) => {
                counts.add(flush(&mut pass, &mut run));
                let (draw_calls, triangles) = ctx.particles.draw(&mut pass, *index, ctx.meshes);
                counts.add(DrawCounts {
                    draw_calls,
                    triangles,
                });
            }
        }
    }
    counts.add(flush(&mut pass, &mut run));
    pass_counters(TRANSPARENT, counts.draw_calls, counts.triangles)
}
