//! HUD images: [`TextureData`] uploaded once and drawn by [`crate::Node::Image`] quads.
//!
//! Everything wgpu would reject is checked first and reported as
//! [`UiError::UnsupportedImage`]; any other error wgpu raises while creating the texture is
//! captured with an error scope and returned as [`UiError::ImageUpload`], never a panic.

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

/// The GPU format of `data` (already valid as [`TextureData`]) on a device with `features` and
/// `limits`, or why the UI cannot draw it.
pub(crate) fn check(
    data: &TextureData,
    features: wgpu::Features,
    limits: &wgpu::Limits,
) -> Result<wgpu::TextureFormat, String> {
    if data.layers != 1 || data.cube {
        return Err("cube maps and texture arrays cannot be drawn by the UI".to_owned());
    }
    let format = gpu_format(data.format).map_err(str::to_owned)?;
    let (block_w, block_h) = format.size_multiple_requirement();
    let (w, h) = (data.width, data.height);
    if w % block_w != 0 || h % block_h != 0 {
        return Err(format!(
            "{w}x{h} is not a multiple of the {block_w}x{block_h} blocks of {format:?}; pad the \
             image to {}x{}",
            w.next_multiple_of(block_w),
            h.next_multiple_of(block_h)
        ));
    }
    if format.is_compressed() && !features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC) {
        return Err(
            "BC7 needs the TEXTURE_COMPRESSION_BC device feature; use an RGBA8 image".to_owned(),
        );
    }
    let max = limits.max_texture_dimension_2d;
    if w > max || h > max {
        return Err(format!(
            "{w}x{h} is larger than the {max} pixels per side this device allows; downscale it"
        ));
    }
    Ok(format)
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
    let format = check(data, device.features(), &device.limits()).map_err(|reason| {
        UiError::UnsupportedImage {
            path: path.clone(),
            reason,
        }
    })?;
    let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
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
    let bind_group = quads.image_bind_group(device, &view);
    // Scopes pop innermost first.
    let validation_error = pollster::block_on(validation.pop());
    let memory_error = pollster::block_on(out_of_memory.pop());
    if let Some(error) = validation_error.or(memory_error) {
        return Err(UiError::ImageUpload {
            path: path.clone(),
            message: error.to_string(),
        });
    }
    Ok(GpuImage {
        bind_group,
        _texture: texture,
    })
}

#[cfg(test)]
mod tests {
    use ferro_assets::{TextureData, TextureFormat};

    use super::{check, gpu_format};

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

    /// A valid single-level image of `format` (blocks rounded up, as `TextureData` stores them).
    fn image(format: TextureFormat, width: u32, height: u32) -> TextureData {
        TextureData {
            width,
            height,
            layers: 1,
            cube: false,
            format,
            mips: vec![vec![
                0;
                format
                    .level_size(width, height)
                    .expect("test image sizes fit in usize")
            ]],
        }
    }

    #[test]
    fn block_compressed_images_need_whole_blocks() {
        let bc = wgpu::Features::TEXTURE_COMPRESSION_BC;
        let limits = wgpu::Limits::default();
        let odd = image(TextureFormat::Bc7RgbaUnormSrgb, 30, 30);
        assert_eq!(odd.validate(), Ok(()), "TextureData accepts partial blocks");
        let reason = check(&odd, bc, &limits).expect_err("30 is not a multiple of 4");
        assert!(reason.contains("pad the image to 32x32"), "{reason}");
        let whole = image(TextureFormat::Bc7RgbaUnormSrgb, 32, 28);
        assert_eq!(
            check(&whole, bc, &limits),
            Ok(wgpu::TextureFormat::Bc7RgbaUnormSrgb)
        );
        let reason = check(&whole, wgpu::Features::empty(), &limits).expect_err("no BC");
        assert!(reason.contains("TEXTURE_COMPRESSION_BC"), "{reason}");
        assert_eq!(
            check(&image(TextureFormat::Rgba8Unorm, 30, 30), bc, &limits),
            Ok(wgpu::TextureFormat::Rgba8Unorm),
            "uncompressed images have no block constraint"
        );
    }

    #[test]
    fn images_larger_than_the_device_allows_are_refused() {
        let limits = wgpu::Limits {
            max_texture_dimension_2d: 64,
            ..wgpu::Limits::default()
        };
        let none = wgpu::Features::empty();
        assert!(check(&image(TextureFormat::Rgba8UnormSrgb, 64, 64), none, &limits).is_ok());
        let reason = check(&image(TextureFormat::Rgba8UnormSrgb, 65, 1), none, &limits)
            .expect_err("too wide");
        assert!(
            reason.contains("65x1") && reason.contains("64 pixels"),
            "{reason}"
        );
        let mut cube = image(TextureFormat::Rgba8UnormSrgb, 4, 4);
        cube.layers = 6;
        cube.cube = true;
        assert!(check(&cube, none, &limits).is_err());
    }
}
