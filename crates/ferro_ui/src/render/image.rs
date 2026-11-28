//! HUD images: [`TextureData`] uploaded once and drawn by [`crate::Node::Image`] quads.

use ferro_assets::{TextureData, TextureFormat};
use ferro_core::AssetPath;
use wgpu::util::{DeviceExt, TextureDataOrder};

use super::UiError;
use super::quad::QuadPipeline;

/// An uploaded image: its texture and the bind group that draws it.
pub(crate) struct GpuImage {
    pub bind_group: wgpu::BindGroup,
    _texture: wgpu::Texture,
}

/// The GPU format a UI image of `format` uses, or why it cannot be drawn.
pub(crate) fn gpu_format(format: TextureFormat) -> Result<wgpu::TextureFormat, &'static str> {
    match format {
        TextureFormat::Rgba8Unorm => Ok(wgpu::TextureFormat::Rgba8Unorm),
        TextureFormat::Rgba8UnormSrgb => Ok(wgpu::TextureFormat::Rgba8UnormSrgb),
        TextureFormat::Rgba16Float => Ok(wgpu::TextureFormat::Rgba16Float),
        TextureFormat::Bc7RgbaUnorm => Ok(wgpu::TextureFormat::Bc7RgbaUnorm),
        TextureFormat::Bc7RgbaUnormSrgb => Ok(wgpu::TextureFormat::Bc7RgbaUnormSrgb),
        TextureFormat::Bc5RgUnorm => Err("BC5 holds normal maps, not colors"),
        TextureFormat::Rgba32Float => Err("32-bit float textures cannot be filtered"),
    }
}

/// Uploads `data` as the image `path`.
pub(crate) fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    quads: &QuadPipeline,
    path: &AssetPath,
    data: &TextureData,
) -> Result<GpuImage, UiError> {
    data.validate().map_err(|source| UiError::InvalidImage {
        path: path.clone(),
        source,
    })?;
    if data.layers != 1 || data.cube {
        return Err(UiError::UnsupportedImage {
            path: path.clone(),
            reason: "cube maps and texture arrays cannot be drawn by the UI",
        });
    }
    let format = gpu_format(data.format).map_err(|reason| UiError::UnsupportedImage {
        path: path.clone(),
        reason,
    })?;
    if format.is_compressed()
        && !device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    {
        return Err(UiError::UnsupportedImage {
            path: path.clone(),
            reason: "BC7 needs the TEXTURE_COMPRESSION_BC device feature; use an RGBA8 image",
        });
    }
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("ferro_ui image"),
            size: wgpu::Extent3d {
                width: data.width,
                height: data.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: data.mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        TextureDataOrder::LayerMajor,
        &data.mips.concat(),
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Ok(GpuImage {
        bind_group: quads.image_bind_group(device, &view),
        _texture: texture,
    })
}

#[cfg(test)]
mod tests {
    use ferro_assets::TextureFormat;

    use super::gpu_format;

    #[test]
    fn color_formats_map_and_data_formats_are_refused() {
        assert_eq!(
            gpu_format(TextureFormat::Rgba8UnormSrgb),
            Ok(wgpu::TextureFormat::Rgba8UnormSrgb)
        );
        assert_eq!(
            gpu_format(TextureFormat::Bc7RgbaUnormSrgb),
            Ok(wgpu::TextureFormat::Bc7RgbaUnormSrgb)
        );
        assert!(gpu_format(TextureFormat::Bc5RgUnorm).is_err());
        assert!(gpu_format(TextureFormat::Rgba32Float).is_err());
    }
}
