//! Particle pass (ADR-0151): the compute simulation of the frame's live particles from their
//! birth (ADR-0150) and the GPU sort of the alpha-blended ones; the transparent pass draws
//! them. Without particles the pass stays empty and keeps its timestamps.

use super::{FrameContext, FrameResource, PARTICLES, PassInfo, pass_counters};
use crate::capture::PassMetrics;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "particles",
    reads: &[
        FrameResource::PrepassDepth,
        FrameResource::PrepassNormals,
        FrameResource::ShadowMap,
    ],
    writes: &[FrameResource::Particles],
};

/// One compute pass: the simulation dispatch, then the sort.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some(INFO.name),
        timestamp_writes: ctx.timer.and_then(|t| t.compute_writes(PARTICLES)),
    });
    ctx.particles.encode_simulation(
        &mut pass,
        ctx.frame_group,
        &ctx.resources.lighting_group,
        ctx.indirect_group,
    );
    pass_counters(PARTICLES, 0, 0)
}
