//! Depth prepass (ADR-0028): depth and world-space vertex normals of the opaque models at one
//! sample, for SSAO, particles and decals. It draws only for a frame that reads it: when the
//! SSAO computes occlusion or a particle emitter fades softly or collides (ADR-0151).

use super::{FrameContext, FrameResource, PREPASS, PassInfo, pass_counters};
use crate::capture::PassMetrics;
use crate::draw::Batch;
use crate::pipeline::{DEPTH_CLEAR, PipelineKey};

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "depth_prepass",
    reads: &[],
    writes: &[FrameResource::PrepassDepth, FrameResource::PrepassNormals],
};

/// The pipeline drawing `batch` into the prepass.
pub(crate) fn pipeline(batch: &Batch) -> PipelineKey {
    PipelineKey::Prepass {
        alpha_tested: batch.model.is_alpha_tested(),
        mirrored: batch.mirrored,
    }
}

/// Whether the prepass of a frame draws: only when something reads it, the SSAO computing
/// occlusion (`ssao`, ADR-0103) or particles with a soft fade or collisions (`particles`,
/// ADR-0151).
pub(crate) fn draws(ssao: bool, particles: bool) -> bool {
    ssao || particles
}

/// Clears depth (far plane) and normals (zero, `w = 0` where nothing is drawn), then draws the
/// camera's opaque batches; without a reader this frame the pass stays empty (it keeps its
/// timestamps).
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let targets = ctx.targets;
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(INFO.name),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &targets.prepass_normals_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &targets.prepass_depth_view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(DEPTH_CLEAR),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: ctx.timer.and_then(|t| t.pass_writes(PREPASS)),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    if !ctx.prepass {
        return pass_counters(PREPASS, 0, 0);
    }
    pass.set_bind_group(0, ctx.frame_group, &[]);
    let counts = ctx.draw_batches(&mut pass, &ctx.plan.opaque, pipeline, |_| true);
    pass_counters(PREPASS, counts.draw_calls, counts.triangles)
}
