//! Bloom pass (ADR-0104): the dual-filter chain of the bright parts of the resolved HDR image,
//! at half resolution; the tonemap pass adds its first level to the image.

use super::{BLOOM, FrameContext, FrameResource, PassInfo, pass_counters};
use crate::capture::PassMetrics;
use crate::pipeline::EffectKey;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "bloom",
    reads: &[FrameResource::HdrImage],
    writes: &[FrameResource::Bloom],
};

/// One fullscreen draw of the chain into `target`.
struct Draw<'a> {
    key: EffectKey,
    target: &'a wgpu::TextureView,
    group: &'a wgpu::BindGroup,
    /// Upsamples add to what the level holds; the others replace it.
    load: bool,
}

/// Prefilter into mip 0, downsample into every smaller mip, then upsample every mip into the
/// one above it. Without bloom this frame a single empty pass clears mip 0 and keeps the
/// timestamps.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let bloom = &ctx.targets.bloom;
    let levels = (ctx.bloom_levels as usize).min(bloom.levels.len());
    if levels == 0 {
        let pass = begin(ctx, encoder, &bloom.levels[0], false, (true, true));
        drop(pass);
        return pass_counters(BLOOM, 0, 0);
    }
    let prefilter = std::iter::once(Draw {
        key: EffectKey::BloomPrefilter,
        target: &bloom.levels[0],
        group: &bloom.prefilter_group,
        load: false,
    });
    let down = (1..levels).map(|mip| Draw {
        key: EffectKey::BloomDown,
        target: &bloom.levels[mip],
        group: &bloom.down_groups[mip - 1],
        load: false,
    });
    let up = (0..levels - 1).rev().map(|mip| Draw {
        key: EffectKey::BloomUp,
        target: &bloom.levels[mip],
        group: &bloom.up_groups[mip],
        load: true,
    });
    // One prefilter, then a downsample and an upsample per level below the first.
    let count = 2 * levels - 1;
    for (index, draw) in prefilter.chain(down).chain(up).enumerate() {
        let timestamps = (index == 0, index + 1 == count);
        let mut pass = begin(ctx, encoder, draw.target, draw.load, timestamps);
        pass.set_pipeline(ctx.pipelines.effect(draw.key));
        pass.set_bind_group(0, ctx.frame_group, &[]);
        pass.set_bind_group(1, draw.group, &[]);
        pass.draw(0..3, 0..1);
    }
    let draws = u32::try_from(count).unwrap_or(u32::MAX);
    pass_counters(BLOOM, draws, u64::from(draws))
}

/// A render pass into `target`, loaded or cleared to black, with the pass's timestamps at its
/// beginning and end as `timestamps` says.
fn begin<'a>(
    ctx: &FrameContext<'_>,
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    load: bool,
    (first, last): (bool, bool),
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(INFO.name),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: if load {
                    wgpu::LoadOp::Load
                } else {
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: ctx.timer.and_then(|t| t.part_writes(BLOOM, first, last)),
        occlusion_query_set: None,
        multiview_mask: None,
    })
}
