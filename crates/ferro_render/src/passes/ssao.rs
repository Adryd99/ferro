//! SSAO pass (ADR-0103): simplified GTAO at half resolution from the depth prepass, then a
//! separable bilateral blur. The occlusion darkens only the indirect light of the opaque pass.

use super::{FrameContext, FrameResource, PassInfo, SSAO, pass_counters};
use crate::capture::PassMetrics;
use crate::pipeline::EffectKey;

/// Inputs and outputs of the pass.
pub(crate) const INFO: PassInfo = PassInfo {
    name: "ssao",
    reads: &[FrameResource::PrepassDepth, FrameResource::PrepassNormals],
    writes: &[FrameResource::AmbientOcclusion],
};

/// One fullscreen draw of the pass into `target`.
struct Draw<'a> {
    key: EffectKey,
    target: &'a wgpu::TextureView,
    group: &'a wgpu::BindGroup,
}

/// GTAO into the result texture, blur along x into the other one, blur along y back into the
/// result. Without occlusion this frame (off, or a view that does not show it) the result is
/// cleared to 1 by a single empty pass that keeps the timestamps.
pub(crate) fn encode(ctx: &FrameContext<'_>, encoder: &mut wgpu::CommandEncoder) -> PassMetrics {
    let ssao = &ctx.targets.ssao;
    if !ctx.ssao {
        let pass = begin(ctx, encoder, &ssao.result_view, (true, true));
        drop(pass);
        return pass_counters(SSAO, 0, 0);
    }
    let draws = [
        Draw {
            key: EffectKey::Gtao,
            target: &ssao.result_view,
            group: &ssao.gtao_group,
        },
        Draw {
            key: EffectKey::SsaoBlurX,
            target: &ssao.blurred_view,
            group: &ssao.blur_x_group,
        },
        Draw {
            key: EffectKey::SsaoBlurY,
            target: &ssao.result_view,
            group: &ssao.blur_y_group,
        },
    ];
    for (index, draw) in draws.iter().enumerate() {
        let timestamps = (index == 0, index + 1 == draws.len());
        let mut pass = begin(ctx, encoder, draw.target, timestamps);
        pass.set_pipeline(ctx.pipelines.effect(draw.key));
        pass.set_bind_group(0, ctx.frame_group, &[]);
        pass.set_bind_group(1, draw.group, &[]);
        pass.draw(0..3, 0..1);
    }
    let draws = u32::try_from(draws.len()).unwrap_or(u32::MAX);
    pass_counters(SSAO, draws, u64::from(draws))
}

/// A render pass into `target`, cleared to "open, no geometry" (1, 0), with the pass's
/// timestamps at its beginning and end as `timestamps` says.
fn begin<'a>(
    ctx: &FrameContext<'_>,
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    (first, last): (bool, bool),
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(INFO.name),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 1.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: ctx.timer.and_then(|t| t.part_writes(SSAO, first, last)),
        occlusion_query_set: None,
        multiview_mask: None,
    })
}
