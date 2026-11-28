//! Render targets of one output size, shared by captures and window frames (ADR-0024,
//! ADR-0028): the multisampled HDR scene targets with their resolve, the single-sample depth
//! prepass, the half-resolution SSAO targets (ADR-0103), the bloom chain (ADR-0104) and the
//! capture output with the buffer it is read back through (rows padded to 256 bytes).

use crate::error::RenderError;
use crate::indirect::IndirectKey;
use crate::pipeline::{
    AO_FORMAT, CAPTURE_FORMAT, DEPTH_FORMAT, HDR_FORMAT, Layouts, MSAA_SAMPLES, NORMALS_FORMAT,
};
use crate::readback::{padded_bytes_per_row, unpad_rows};

/// Most levels of the bloom chain (ADR-0104).
pub(crate) const MAX_BLOOM_LEVELS: u32 = 6;

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

/// Bytes of a `width` x `height` texture of `format` with `samples` samples.
fn texture_bytes(width: u32, height: u32, format: wgpu::TextureFormat, samples: u32) -> u64 {
    let texel = u64::from(format.block_copy_size(None).unwrap_or(4));
    u64::from(width) * u64::from(height) * texel * u64::from(samples)
}

/// Half of `size`, rounded up: the SSAO and bloom resolution.
pub(crate) fn half_size((width, height): (u32, u32)) -> (u32, u32) {
    (width.div_ceil(2).max(1), height.div_ceil(2).max(1))
}

/// Levels of the bloom chain of a `size` output: one per halving of the half resolution, at
/// most [`MAX_BLOOM_LEVELS`].
pub(crate) fn bloom_levels(size: (u32, u32)) -> u32 {
    let (width, height) = half_size(size);
    let full_chain = 32 - width.max(height).leading_zeros();
    full_chain.min(MAX_BLOOM_LEVELS)
}

/// Description of one target texture.
struct TextureSpec<'a> {
    label: &'a str,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    samples: u32,
    mips: u32,
    usage: wgpu::TextureUsages,
}

fn texture(device: &wgpu::Device, spec: &TextureSpec<'_>) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(spec.label),
        size: extent(spec.size.0, spec.size.1),
        mip_level_count: spec.mips,
        sample_count: spec.samples,
        dimension: wgpu::TextureDimension::D2,
        format: spec.format,
        usage: spec.usage,
        view_formats: &[],
    })
}

fn view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn mip_view(texture: &wgpu::Texture, mip: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("bloom level"),
        base_mip_level: mip,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

fn texture_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    entries: &[(u32, wgpu::BindingResource<'_>)],
) -> wgpu::BindGroup {
    let entries: Vec<wgpu::BindGroupEntry<'_>> = entries
        .iter()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: resource.clone(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

/// The half-resolution SSAO targets: the result in `result`, the blur's intermediate in the
/// other texture.
#[derive(Debug)]
pub(crate) struct SsaoTargets {
    /// GTAO output, then the final blurred occlusion (read by the forward passes).
    pub result_view: wgpu::TextureView,
    /// Horizontal blur output.
    pub blurred_view: wgpu::TextureView,
    /// Group 1 of the GTAO draw: the prepass.
    pub gtao_group: wgpu::BindGroup,
    /// Group 1 of the horizontal blur: reads `result`.
    pub blur_x_group: wgpu::BindGroup,
    /// Group 1 of the vertical blur: reads `blurred`.
    pub blur_y_group: wgpu::BindGroup,
}

/// The bloom chain: a half-resolution texture with one mip per level.
#[derive(Debug)]
pub(crate) struct BloomTargets {
    /// One view per mip: attachments and inputs.
    pub levels: Vec<wgpu::TextureView>,
    /// Group 1 of the prefilter: the resolved HDR image.
    pub prefilter_group: wgpu::BindGroup,
    /// Group 1 of the downsample into mip `i + 1`: reads mip `i`.
    pub down_groups: Vec<wgpu::BindGroup>,
    /// Group 1 of the upsample into mip `i`: reads mip `i + 1`.
    pub up_groups: Vec<wgpu::BindGroup>,
}

/// Scene targets of one size: multisampled HDR color and depth, the resolved HDR image, the
/// depth prepass, the SSAO and bloom targets and the tonemap bind group.
#[derive(Debug)]
pub(crate) struct SceneTargets {
    pub width: u32,
    pub height: u32,
    /// Multisampled linear HDR color.
    pub color_view: wgpu::TextureView,
    /// Multisampled reverse-Z depth.
    pub depth_view: wgpu::TextureView,
    /// Single-sample HDR color the transparent pass resolves into.
    pub resolve_view: wgpu::TextureView,
    /// Depth of the prepass, one sample (read by SSAO and decals).
    pub prepass_depth_view: wgpu::TextureView,
    /// World-space normals of the prepass, one sample.
    pub prepass_normals_view: wgpu::TextureView,
    /// The prepass textures themselves (depth, normals), read back by the tests.
    #[cfg(test)]
    pub prepass_textures: (wgpu::Texture, wgpu::Texture),
    pub ssao: SsaoTargets,
    pub bloom: BloomTargets,
    /// Group 1 of the tonemap pass: the resolved image and the bloom chain.
    pub post_bind_group: wgpu::BindGroup,
    /// Group 3 of the forward passes, for the environment and probes of `IndirectKey`.
    pub indirect: Option<(IndirectKey, wgpu::BindGroup)>,
}

impl SceneTargets {
    /// Targets of `width` x `height`; `sampler` filters the bloom chain (linear, clamped).
    pub(crate) fn new(
        device: &wgpu::Device,
        layouts: &Layouts,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
    ) -> Self {
        let size = (width, height);
        let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let sampled = attachment | wgpu::TextureUsages::TEXTURE_BINDING;
        let spec = |label, format, samples, usage| TextureSpec {
            label,
            size,
            format,
            samples,
            mips: 1,
            usage,
        };
        let color = texture(
            device,
            &spec("scene color (MSAA)", HDR_FORMAT, MSAA_SAMPLES, attachment),
        );
        let depth = texture(
            device,
            &spec("scene depth (MSAA)", DEPTH_FORMAT, MSAA_SAMPLES, attachment),
        );
        let resolve = texture(
            device,
            &spec("scene color (resolved)", HDR_FORMAT, 1, sampled),
        );
        let prepass_usage = sampled | wgpu::TextureUsages::COPY_SRC;
        let prepass_depth = texture(
            device,
            &spec("prepass depth", DEPTH_FORMAT, 1, prepass_usage),
        );
        let prepass_normals = texture(
            device,
            &spec("prepass normals", NORMALS_FORMAT, 1, prepass_usage),
        );
        let resolve_view = view(&resolve);
        let prepass_depth_view = view(&prepass_depth);
        let prepass_normals_view = view(&prepass_normals);

        let ssao = ssao_targets(
            device,
            layouts,
            size,
            &prepass_depth_view,
            &prepass_normals_view,
        );
        let bloom = bloom_targets(device, layouts, sampler, size, &resolve_view);
        let post_bind_group = texture_group(
            device,
            &layouts.post,
            "post",
            &[
                (0, wgpu::BindingResource::TextureView(&resolve_view)),
                (1, wgpu::BindingResource::TextureView(&bloom.levels[0])),
                (2, wgpu::BindingResource::Sampler(sampler)),
            ],
        );
        Self {
            width,
            height,
            color_view: view(&color),
            depth_view: view(&depth),
            resolve_view,
            prepass_depth_view,
            prepass_normals_view,
            #[cfg(test)]
            prepass_textures: (prepass_depth, prepass_normals),
            ssao,
            bloom,
            post_bind_group,
            indirect: None,
        }
    }

    /// GPU memory of these targets in bytes.
    pub(crate) fn bytes(&self) -> u64 {
        let (w, h) = (self.width, self.height);
        let (hw, hh) = half_size((w, h));
        let bloom: u64 = (0..bloom_levels((w, h)))
            .map(|mip| texture_bytes((hw >> mip).max(1), (hh >> mip).max(1), HDR_FORMAT, 1))
            .sum();
        texture_bytes(w, h, HDR_FORMAT, MSAA_SAMPLES)
            + texture_bytes(w, h, DEPTH_FORMAT, MSAA_SAMPLES)
            + texture_bytes(w, h, HDR_FORMAT, 1)
            + texture_bytes(w, h, DEPTH_FORMAT, 1)
            + texture_bytes(w, h, NORMALS_FORMAT, 1)
            + 2 * texture_bytes(hw, hh, AO_FORMAT, 1)
            + bloom
    }
}

fn ssao_targets(
    device: &wgpu::Device,
    layouts: &Layouts,
    size: (u32, u32),
    prepass_depth: &wgpu::TextureView,
    prepass_normals: &wgpu::TextureView,
) -> SsaoTargets {
    // A copy source too, so tests can read the occlusion back.
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC;
    let half = half_size(size);
    let ao = |label| {
        texture(
            device,
            &TextureSpec {
                label,
                size: half,
                format: AO_FORMAT,
                samples: 1,
                mips: 1,
                usage,
            },
        )
    };
    let result_view = view(&ao("ssao"));
    let blurred_view = view(&ao("ssao (blurred along x)"));
    let gtao_group = texture_group(
        device,
        &layouts.ssao_gtao,
        "gtao",
        &[
            (0, wgpu::BindingResource::TextureView(prepass_depth)),
            (1, wgpu::BindingResource::TextureView(prepass_normals)),
        ],
    );
    let blur = |input: &wgpu::TextureView| {
        texture_group(
            device,
            &layouts.ssao_blur,
            "ssao blur",
            &[(2, wgpu::BindingResource::TextureView(input))],
        )
    };
    SsaoTargets {
        blur_x_group: blur(&result_view),
        blur_y_group: blur(&blurred_view),
        result_view,
        blurred_view,
        gtao_group,
    }
}

fn bloom_targets(
    device: &wgpu::Device,
    layouts: &Layouts,
    sampler: &wgpu::Sampler,
    size: (u32, u32),
    resolve: &wgpu::TextureView,
) -> BloomTargets {
    let levels = bloom_levels(size);
    let chain = texture(
        device,
        &TextureSpec {
            label: "bloom",
            size: half_size(size),
            format: HDR_FORMAT,
            samples: 1,
            mips: levels,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        },
    );
    let views: Vec<wgpu::TextureView> = (0..levels).map(|mip| mip_view(&chain, mip)).collect();
    let group = |input: &wgpu::TextureView| {
        texture_group(
            device,
            &layouts.bloom,
            "bloom",
            &[
                (0, wgpu::BindingResource::TextureView(input)),
                (1, wgpu::BindingResource::Sampler(sampler)),
            ],
        )
    };
    let prefilter_group = group(resolve);
    let down_groups = views[..views.len() - 1].iter().map(group).collect();
    let up_groups = views[1..].iter().map(group).collect();
    BloomTargets {
        levels: views,
        prefilter_group,
        down_groups,
        up_groups,
    }
}

/// Offscreen output of captures: scene targets, the tonemapped RGBA8 image and the buffer it is
/// read back through.
#[derive(Debug)]
pub(crate) struct CaptureTarget {
    pub scene: SceneTargets,
    output: wgpu::Texture,
    pub output_view: wgpu::TextureView,
    pub readback: wgpu::Buffer,
    padded_bytes_per_row: u32,
}

impl CaptureTarget {
    pub(crate) fn new(
        device: &wgpu::Device,
        layouts: &Layouts,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
    ) -> Self {
        let output = texture(
            device,
            &TextureSpec {
                label: "capture output",
                size: (width, height),
                format: CAPTURE_FORMAT,
                samples: 1,
                mips: 1,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            },
        );
        let padded_bytes_per_row = padded_bytes_per_row(width);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture readback"),
            size: u64::from(padded_bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            scene: SceneTargets::new(device, layouts, sampler, width, height),
            output_view: view(&output),
            output,
            readback,
            padded_bytes_per_row,
        }
    }

    /// Size of the output image.
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.scene.width, self.scene.height)
    }

    /// GPU memory of the scene targets and the output image, in bytes.
    pub(crate) fn bytes(&self) -> u64 {
        let (w, h) = self.size();
        self.scene.bytes() + texture_bytes(w, h, CAPTURE_FORMAT, 1)
    }

    /// Records the copy of the output image into the readback buffer.
    pub(crate) fn copy_to_readback(&self, encoder: &mut wgpu::CommandEncoder) {
        let (width, height) = self.size();
        encoder.copy_texture_to_buffer(
            self.output.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            extent(width, height),
        );
    }

    /// Tight RGBA8 pixels from the mapped readback buffer, which is unmapped in every case.
    pub(crate) fn read_mapped_pixels(&self) -> Result<Vec<u8>, RenderError> {
        let (width, height) = self.size();
        let pixels = self
            .readback
            .get_mapped_range(..)
            .map(|view| unpad_rows(&view, width, height, self.padded_bytes_per_row))
            .map_err(|err| RenderError::Readback(format!("image: {err}")));
        self.readback.unmap();
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_BLOOM_LEVELS, bloom_levels, half_size, texture_bytes};
    use crate::pipeline::{DEPTH_FORMAT, HDR_FORMAT};

    #[test]
    fn texture_bytes_count_texels_and_samples() {
        assert_eq!(texture_bytes(10, 5, HDR_FORMAT, 1), 400);
        assert_eq!(texture_bytes(10, 5, DEPTH_FORMAT, 4), 800);
    }

    #[test]
    fn effects_run_at_half_resolution_with_a_bounded_bloom_chain() {
        assert_eq!(half_size((960, 540)), (480, 270));
        assert_eq!(half_size((5, 3)), (3, 2));
        assert_eq!(half_size((1, 1)), (1, 1));
        assert_eq!(bloom_levels((960, 540)), MAX_BLOOM_LEVELS);
        assert_eq!(bloom_levels((2560, 1440)), MAX_BLOOM_LEVELS);
        assert_eq!(bloom_levels((8, 8)), 3, "4, 2 and 1 texels");
        assert_eq!(bloom_levels((1, 1)), 1);
    }
}
