//! Texture upload for every [`TextureFormat`]; BC formats need the `TEXTURE_COMPRESSION_BC`
//! device feature (ADR-0023).

use ferro_assets::{TextureData, TextureError, TextureFormat};
use thiserror::Error;

/// Why a [`TextureData`] cannot be uploaded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TextureUploadError {
    /// Dimensions, mip chain or level sizes are inconsistent.
    #[error(transparent)]
    Invalid(#[from] TextureError),
    /// The format needs a device feature the adapter lacks.
    #[error(
        "format {format:?} needs the `{feature}` device feature, which adapter `{adapter}` does \
         not support; re-encode the texture as {fallback:?}"
    )]
    MissingFeature {
        /// Format of the texture.
        format: TextureFormat,
        /// wgpu feature name.
        feature: &'static str,
        /// Adapter name.
        adapter: String,
        /// Uncompressed format to use instead.
        fallback: TextureFormat,
    },
    /// A block-compressed texture whose size is not a multiple of the block size.
    #[error("{width}x{height} is not a multiple of the {block}x{block} blocks of {format:?}")]
    NotBlockAligned {
        /// Format of the texture.
        format: TextureFormat,
        /// Width of level 0.
        width: u32,
        /// Height of level 0.
        height: u32,
        /// Block edge in pixels.
        block: u32,
    },
    /// The texture exceeds the device limits.
    #[error(
        "{width}x{height} with {layers} layers exceeds the device limits ({max_side} pixels per \
         side, {max_layers} layers)"
    )]
    TooLarge {
        /// Width of level 0.
        width: u32,
        /// Height of level 0.
        height: u32,
        /// Layer count.
        layers: u32,
        /// Largest side the device accepts.
        max_side: u32,
        /// Largest layer count the device accepts.
        max_layers: u32,
    },
}

/// The wgpu format that stores `format`.
pub fn wgpu_format(format: TextureFormat) -> wgpu::TextureFormat {
    match format {
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::Rgba8UnormSrgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        TextureFormat::Bc5RgUnorm => wgpu::TextureFormat::Bc5RgUnorm,
        TextureFormat::Bc7RgbaUnorm => wgpu::TextureFormat::Bc7RgbaUnorm,
        TextureFormat::Bc7RgbaUnormSrgb => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        TextureFormat::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        TextureFormat::Rgba32Float => wgpu::TextureFormat::Rgba32Float,
    }
}

/// The uncompressed format suggested when `format` needs a missing feature.
fn uncompressed_fallback(format: TextureFormat) -> TextureFormat {
    if format.is_srgb() {
        TextureFormat::Rgba8UnormSrgb
    } else {
        TextureFormat::Rgba8Unorm
    }
}

/// Copy layout of one mip level (all layers) for `Queue::write_texture`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LevelCopy {
    /// Bytes per row of pixels or of 4x4 blocks.
    pub bytes_per_row: u32,
    /// Rows (of pixels or blocks) per layer.
    pub rows_per_image: u32,
    /// Copy extent: the level size rounded up to whole blocks, times the layers.
    pub extent: wgpu::Extent3d,
}

/// Copy layout of mip `level` of `texture`.
pub(crate) fn level_copy(texture: &TextureData, level: usize) -> LevelCopy {
    let (width, height) = texture.level_extent(level);
    let (edge, bytes) = texture.format.block();
    let blocks_x = width.div_ceil(edge);
    let blocks_y = height.div_ceil(edge);
    LevelCopy {
        bytes_per_row: blocks_x * u32::try_from(bytes).unwrap_or(u32::MAX),
        rows_per_image: blocks_y,
        extent: wgpu::Extent3d {
            width: blocks_x * edge,
            height: blocks_y * edge,
            depth_or_array_layers: texture.layers,
        },
    }
}

/// What the renderer remembers about an uploaded texture, besides the GPU objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextureInfo {
    pub label: String,
    pub format: TextureFormat,
    pub layers: u32,
    pub cube: bool,
}

/// A texture on the GPU, with the view used for sampling.
#[derive(Debug)]
pub(crate) struct GpuTexture {
    pub info: TextureInfo,
    pub view: wgpu::TextureView,
}

/// Checks `data` against the device and uploads all its mip levels and layers.
pub(crate) fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    adapter: &str,
    label: &str,
    data: &TextureData,
) -> Result<GpuTexture, TextureUploadError> {
    check(data, device.features(), &device.limits(), adapter)?;
    let format = wgpu_format(data.format);
    let mip_level_count = u32::try_from(data.mips.len()).unwrap_or(u32::MAX);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: data.width,
            height: data.height,
            depth_or_array_layers: data.layers,
        },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, bytes) in data.mips.iter().enumerate() {
        let copy = level_copy(data, level);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: u32::try_from(level).unwrap_or(u32::MAX),
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(copy.bytes_per_row),
                rows_per_image: Some(copy.rows_per_image),
            },
            copy.extent,
        );
    }
    let dimension = if data.cube {
        wgpu::TextureViewDimension::Cube
    } else if data.layers > 1 {
        wgpu::TextureViewDimension::D2Array
    } else {
        wgpu::TextureViewDimension::D2
    };
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some(label),
        dimension: Some(dimension),
        ..Default::default()
    });
    Ok(GpuTexture {
        info: TextureInfo {
            label: label.to_owned(),
            format: data.format,
            layers: data.layers,
            cube: data.cube,
        },
        view,
    })
}

/// Everything that would make wgpu reject the texture, as actionable errors.
fn check(
    data: &TextureData,
    features: wgpu::Features,
    limits: &wgpu::Limits,
    adapter: &str,
) -> Result<(), TextureUploadError> {
    data.validate()?;
    let format = wgpu_format(data.format);
    if !features.contains(format.required_features()) {
        return Err(TextureUploadError::MissingFeature {
            format: data.format,
            feature: "TEXTURE_COMPRESSION_BC",
            adapter: adapter.to_owned(),
            fallback: uncompressed_fallback(data.format),
        });
    }
    let (block, _) = data.format.block();
    if !data.width.is_multiple_of(block) || !data.height.is_multiple_of(block) {
        return Err(TextureUploadError::NotBlockAligned {
            format: data.format,
            width: data.width,
            height: data.height,
            block,
        });
    }
    let max_side = limits.max_texture_dimension_2d;
    let max_layers = limits.max_texture_array_layers;
    if data.width > max_side || data.height > max_side || data.layers > max_layers {
        return Err(TextureUploadError::TooLarge {
            width: data.width,
            height: data.height,
            layers: data.layers,
            max_side,
            max_layers,
        });
    }
    Ok(())
}

/// A 1x1 RGBA8 texture of one color (defaults for unbound material slots).
pub(crate) fn solid(format: TextureFormat, rgba: [u8; 4]) -> TextureData {
    TextureData {
        width: 1,
        height: 1,
        layers: 1,
        cube: false,
        format,
        mips: vec![rgba.to_vec()],
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::{TextureData, TextureError, TextureFormat};

    use super::{TextureUploadError, check, level_copy, solid, wgpu_format};

    fn texture(format: TextureFormat, width: u32, height: u32, levels: usize) -> TextureData {
        let mut data = TextureData {
            width,
            height,
            layers: 1,
            cube: false,
            format,
            mips: Vec::new(),
        };
        for level in 0..levels {
            let (w, h) = data.level_extent(level);
            let size = format
                .level_size(w, h)
                .expect("test texture sizes fit in usize");
            data.mips.push(vec![0; size]);
        }
        data
    }

    const ALL: [TextureFormat; 7] = [
        TextureFormat::Rgba8Unorm,
        TextureFormat::Rgba8UnormSrgb,
        TextureFormat::Bc5RgUnorm,
        TextureFormat::Bc7RgbaUnorm,
        TextureFormat::Bc7RgbaUnormSrgb,
        TextureFormat::Rgba16Float,
        TextureFormat::Rgba32Float,
    ];

    #[test]
    fn formats_map_to_matching_wgpu_formats() {
        for format in ALL {
            let wgpu = wgpu_format(format);
            assert_eq!(wgpu.is_srgb(), format.is_srgb(), "{format:?}");
            assert_eq!(wgpu.is_compressed(), format.is_compressed(), "{format:?}");
            let (edge, bytes) = format.block();
            assert_eq!(wgpu.block_dimensions(), (edge, edge), "{format:?}");
            assert_eq!(
                wgpu.block_copy_size(None),
                Some(u32::try_from(bytes).expect("small")),
                "{format:?}"
            );
        }
    }

    #[test]
    fn level_copies_round_up_to_whole_blocks() {
        let bc = texture(TextureFormat::Bc7RgbaUnormSrgb, 8, 8, 4);
        let copies: Vec<_> = (0..4).map(|level| level_copy(&bc, level)).collect();
        assert_eq!(copies[0].bytes_per_row, 32);
        assert_eq!(copies[0].rows_per_image, 2);
        assert_eq!((copies[0].extent.width, copies[0].extent.height), (8, 8));
        // Levels 2x2 and 1x1 still copy one whole 4x4 block.
        for copy in &copies[2..] {
            assert_eq!((copy.bytes_per_row, copy.rows_per_image), (16, 1));
            assert_eq!((copy.extent.width, copy.extent.height), (4, 4));
        }
        let rgba = texture(TextureFormat::Rgba16Float, 5, 3, 1);
        let copy = level_copy(&rgba, 0);
        assert_eq!((copy.bytes_per_row, copy.rows_per_image), (40, 3));
        assert_eq!(copy.extent.depth_or_array_layers, 1);
    }

    #[test]
    fn missing_bc_support_suggests_an_uncompressed_format() {
        let limits = wgpu::Limits::default();
        let bc = texture(TextureFormat::Bc7RgbaUnormSrgb, 4, 4, 1);
        let err = check(&bc, wgpu::Features::empty(), &limits, "test adapter").expect_err("no BC");
        assert_eq!(
            err,
            TextureUploadError::MissingFeature {
                format: TextureFormat::Bc7RgbaUnormSrgb,
                feature: "TEXTURE_COMPRESSION_BC",
                adapter: "test adapter".to_owned(),
                fallback: TextureFormat::Rgba8UnormSrgb,
            }
        );
        assert!(
            err.to_string()
                .contains("re-encode the texture as Rgba8UnormSrgb")
        );
        assert_eq!(
            check(&bc, wgpu::Features::TEXTURE_COMPRESSION_BC, &limits, "a"),
            Ok(())
        );
        let rgba = texture(TextureFormat::Rgba32Float, 3, 3, 1);
        assert_eq!(check(&rgba, wgpu::Features::empty(), &limits, "a"), Ok(()));
    }

    #[test]
    fn size_problems_are_reported() {
        let limits = wgpu::Limits::default();
        let features = wgpu::Features::TEXTURE_COMPRESSION_BC;
        let odd = texture(TextureFormat::Bc5RgUnorm, 6, 4, 1);
        assert!(matches!(
            check(&odd, features, &limits, "a"),
            Err(TextureUploadError::NotBlockAligned { block: 4, .. })
        ));
        let huge = texture(TextureFormat::Rgba8Unorm, 16384, 1, 1);
        assert!(matches!(
            check(&huge, features, &limits, "a"),
            Err(TextureUploadError::TooLarge { max_side: 8192, .. })
        ));
        let mut broken = texture(TextureFormat::Rgba8Unorm, 2, 2, 1);
        broken.mips[0].pop();
        assert!(matches!(
            check(&broken, features, &limits, "a"),
            Err(TextureUploadError::Invalid(TextureError::LevelSize { .. }))
        ));
    }

    #[test]
    fn solid_textures_are_valid() {
        assert_eq!(
            solid(TextureFormat::Rgba8Unorm, [1, 2, 3, 4]).validate(),
            Ok(())
        );
    }
}
