//! Render targets: the multisampled HDR scene targets with their resolve, shared by captures
//! and window frames (ADR-0024), and the capture output with the buffer it is read back through
//! (rows padded to 256 bytes).

use crate::error::RenderError;
use crate::pipeline::{CAPTURE_FORMAT, DEPTH_FORMAT, HDR_FORMAT, MSAA_SAMPLES};
use crate::readback::{padded_bytes_per_row, unpad_rows};

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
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

/// Scene targets of one size: multisampled HDR color and depth, and the resolved HDR image the
/// tonemap pass reads.
#[derive(Debug)]
pub(crate) struct SceneTargets {
    pub width: u32,
    pub height: u32,
    /// Multisampled linear HDR color.
    pub color_view: wgpu::TextureView,
    /// Multisampled reverse-Z depth.
    pub depth_view: wgpu::TextureView,
    /// Single-sample HDR color the sky pass resolves into.
    pub resolve_view: wgpu::TextureView,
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
            attachment | wgpu::TextureUsages::TEXTURE_BINDING,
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
        Self {
            width,
            height,
            color_view: color.create_view(&wgpu::TextureViewDescriptor::default()),
            depth_view: depth.create_view(&wgpu::TextureViewDescriptor::default()),
            resolve_view,
            post_bind_group,
        }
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
