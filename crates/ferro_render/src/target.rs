//! Render targets: the multisampled HDR scene targets with their resolve and the single-sample
//! depth prepass, shared by captures and window frames (ADR-0024, ADR-0028), and the capture
//! output with the buffer it is read back through (rows padded to 256 bytes).

use crate::error::RenderError;
use crate::pipeline::{CAPTURE_FORMAT, DEPTH_FORMAT, HDR_FORMAT, MSAA_SAMPLES, NORMALS_FORMAT};
use crate::readback::{padded_bytes_per_row, unpad_rows};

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

fn texture(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    sample_count: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// Scene targets of one size: multisampled HDR color and depth, the resolved HDR image the
/// tonemap pass reads, and the depth prepass (depth and normals at one sample).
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
    /// Group 1 of the tonemap pass: the resolved image.
    pub post_bind_group: wgpu::BindGroup,
}

impl SceneTargets {
    pub(crate) fn new(
        device: &wgpu::Device,
        post_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
    ) -> Self {
        let size = (width, height);
        let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let sampled = attachment | wgpu::TextureUsages::TEXTURE_BINDING;
        let color = texture(
            device,
            "scene color (MSAA)",
            size,
            HDR_FORMAT,
            MSAA_SAMPLES,
            attachment,
        );
        let depth = texture(
            device,
            "scene depth (MSAA)",
            size,
            DEPTH_FORMAT,
            MSAA_SAMPLES,
            attachment,
        );
        let resolve = texture(
            device,
            "scene color (resolved)",
            size,
            HDR_FORMAT,
            1,
            sampled,
        );
        let prepass_usage = sampled | wgpu::TextureUsages::COPY_SRC;
        let prepass_depth = texture(
            device,
            "prepass depth",
            size,
            DEPTH_FORMAT,
            1,
            prepass_usage,
        );
        let prepass_normals = texture(
            device,
            "prepass normals",
            size,
            NORMALS_FORMAT,
            1,
            prepass_usage,
        );
        let resolve_view = resolve.create_view(&wgpu::TextureViewDescriptor::default());
        let post_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post"),
            layout: post_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&resolve_view),
            }],
        });
        let view =
            |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            width,
            height,
            color_view: view(&color),
            depth_view: view(&depth),
            resolve_view,
            prepass_depth_view: view(&prepass_depth),
            prepass_normals_view: view(&prepass_normals),
            #[cfg(test)]
            prepass_textures: (prepass_depth, prepass_normals),
            post_bind_group,
        }
    }

    /// GPU memory of these targets in bytes.
    pub(crate) fn bytes(&self) -> u64 {
        let (w, h) = (self.width, self.height);
        texture_bytes(w, h, HDR_FORMAT, MSAA_SAMPLES)
            + texture_bytes(w, h, DEPTH_FORMAT, MSAA_SAMPLES)
            + texture_bytes(w, h, HDR_FORMAT, 1)
            + texture_bytes(w, h, DEPTH_FORMAT, 1)
            + texture_bytes(w, h, NORMALS_FORMAT, 1)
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
        post_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
    ) -> Self {
        let output = texture(
            device,
            "capture output",
            (width, height),
            CAPTURE_FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let padded_bytes_per_row = padded_bytes_per_row(width);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("capture readback"),
            size: u64::from(padded_bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            scene: SceneTargets::new(device, post_layout, width, height),
            output_view: output.create_view(&wgpu::TextureViewDescriptor::default()),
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
    use super::texture_bytes;
    use crate::pipeline::{DEPTH_FORMAT, HDR_FORMAT};

    #[test]
    fn texture_bytes_count_texels_and_samples() {
        assert_eq!(texture_bytes(10, 5, HDR_FORMAT, 1), 400);
        assert_eq!(texture_bytes(10, 5, DEPTH_FORMAT, 4), 800);
    }
}
