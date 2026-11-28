//! CPU-side textures: pixel data with its full mip chain, ready for GPU upload.

use thiserror::Error;

/// Largest width or height of a texture (the `max_texture_dimension_2d` of desktop GPUs).
pub const MAX_TEXTURE_EDGE: u32 = 16_384;

/// Most layers of a texture (the `max_texture_array_layers` of desktop GPUs).
pub const MAX_TEXTURE_LAYERS: u32 = 2048;

/// Pixel formats Ferro loads and uploads (BC7 for color, BC5 for normals, float for HDR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    /// 8-bit RGBA, linear.
    Rgba8Unorm,
    /// 8-bit RGBA, sRGB-encoded color.
    Rgba8UnormSrgb,
    /// BC5 two-channel block compression (normal maps: X and Y).
    Bc5RgUnorm,
    /// BC7 block compression, linear (ORM and other data maps).
    Bc7RgbaUnorm,
    /// BC7 block compression, sRGB-encoded color (albedo).
    Bc7RgbaUnormSrgb,
    /// 16-bit float RGBA (HDR).
    Rgba16Float,
    /// 32-bit float RGBA (HDR, precise).
    Rgba32Float,
}

impl TextureFormat {
    /// Block edge in pixels (1 for uncompressed formats) and bytes per block.
    pub fn block(self) -> (u32, usize) {
        match self {
            Self::Rgba8Unorm | Self::Rgba8UnormSrgb => (1, 4),
            Self::Bc5RgUnorm | Self::Bc7RgbaUnorm | Self::Bc7RgbaUnormSrgb => (4, 16),
            Self::Rgba16Float => (1, 8),
            Self::Rgba32Float => (1, 16),
        }
    }

    /// True for block-compressed formats.
    pub fn is_compressed(self) -> bool {
        self.block().0 > 1
    }

    /// True if the color channels are sRGB-encoded.
    pub fn is_srgb(self) -> bool {
        matches!(self, Self::Rgba8UnormSrgb | Self::Bc7RgbaUnormSrgb)
    }

    /// Byte size of one layer of one mip level of `width` × `height` pixels, or `None` if it
    /// does not fit in `usize` (no texture within [`MAX_TEXTURE_EDGE`] is that large).
    pub fn level_size(self, width: u32, height: u32) -> Option<usize> {
        let (edge, bytes) = self.block();
        let blocks_x = width.div_ceil(edge).max(1) as usize;
        let blocks_y = height.div_ceil(edge).max(1) as usize;
        blocks_x.checked_mul(blocks_y)?.checked_mul(bytes)
    }
}

/// A 2D texture (one layer), a cube map (six layers: +X, -X, +Y, -Y, +Z, -Z) or a 2D array.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureData {
    /// Width of mip level 0 in pixels.
    pub width: u32,
    /// Height of mip level 0 in pixels.
    pub height: u32,
    /// Number of layers (1 for a plain 2D texture, 6 for a cube map).
    pub layers: u32,
    /// True if the six layers form a cube map.
    pub cube: bool,
    /// Pixel format of every level.
    pub format: TextureFormat,
    /// Mip levels, level 0 first; each level holds all its layers back to back.
    pub mips: Vec<Vec<u8>>,
}

/// A [`TextureData`] that breaks its invariants.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TextureError {
    /// Width, height or layer count is zero or above the limits, or a cube map is not square
    /// with six layers.
    #[error(
        "invalid dimensions {width}x{height}, {layers} layers, cube={cube}; expected width and \
         height from 1 to {MAX_TEXTURE_EDGE}, 1 to {MAX_TEXTURE_LAYERS} layers, and cube maps \
         square with 6 layers"
    )]
    Dimensions {
        /// Width of level 0.
        width: u32,
        /// Height of level 0.
        height: u32,
        /// Layer count.
        layers: u32,
        /// Cube flag.
        cube: bool,
    },
    /// No mip levels, or more than the dimensions allow.
    #[error("{found} mip levels, expected between 1 and {max}")]
    MipCount {
        /// Maximum number of levels for these dimensions.
        max: usize,
        /// Levels found.
        found: usize,
    },
    /// A level does not have the byte size its dimensions and format require.
    #[error("mip level {level} has {found} bytes, expected {expected}")]
    LevelSize {
        /// Mip level index.
        level: usize,
        /// Required size in bytes.
        expected: usize,
        /// Size found.
        found: usize,
    },
}

impl TextureData {
    /// Number of mip levels of a full chain for `width` × `height`.
    pub fn full_mip_count(width: u32, height: u32) -> usize {
        (u32::BITS - width.max(height).max(1).leading_zeros()) as usize
    }

    /// Dimensions of mip `level`.
    pub fn level_extent(&self, level: usize) -> (u32, u32) {
        let shift = u32::try_from(level).unwrap_or(u32::MAX).min(31);
        ((self.width >> shift).max(1), (self.height >> shift).max(1))
    }

    /// Checks dimensions (within [`MAX_TEXTURE_EDGE`] and [`MAX_TEXTURE_LAYERS`]), mip count and
    /// the byte size of every level.
    pub fn validate(&self) -> Result<(), TextureError> {
        let bad_cube = self.cube && (self.layers != 6 || self.width != self.height);
        let too_large = self.width > MAX_TEXTURE_EDGE
            || self.height > MAX_TEXTURE_EDGE
            || self.layers > MAX_TEXTURE_LAYERS;
        if self.width == 0 || self.height == 0 || self.layers == 0 || bad_cube || too_large {
            return Err(TextureError::Dimensions {
                width: self.width,
                height: self.height,
                layers: self.layers,
                cube: self.cube,
            });
        }
        let max = Self::full_mip_count(self.width, self.height);
        if self.mips.is_empty() || self.mips.len() > max {
            return Err(TextureError::MipCount {
                max,
                found: self.mips.len(),
            });
        }
        for (level, data) in self.mips.iter().enumerate() {
            let (w, h) = self.level_extent(level);
            let expected = self
                .format
                .level_size(w, h)
                .and_then(|size| size.checked_mul(self.layers as usize));
            if expected != Some(data.len()) {
                return Err(TextureError::LevelSize {
                    level,
                    expected: expected.unwrap_or(usize::MAX),
                    found: data.len(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{TextureData, TextureError, TextureFormat};

    fn rgba(width: u32, height: u32, levels: usize) -> TextureData {
        let mut texture = TextureData {
            width,
            height,
            layers: 1,
            cube: false,
            format: TextureFormat::Rgba8UnormSrgb,
            mips: Vec::new(),
        };
        for level in 0..levels {
            let (w, h) = texture.level_extent(level);
            texture.mips.push(vec![0; (w * h * 4) as usize]);
        }
        texture
    }

    #[test]
    fn mip_chain_sizes() {
        assert_eq!(TextureData::full_mip_count(1, 1), 1);
        assert_eq!(TextureData::full_mip_count(256, 64), 9);
        assert_eq!(TextureData::full_mip_count(300, 1), 9);
        assert_eq!(rgba(256, 64, 9).validate(), Ok(()));
        assert_eq!(rgba(256, 64, 9).level_extent(8), (1, 1));
    }

    #[test]
    fn block_formats_round_up_to_whole_blocks() {
        assert_eq!(TextureFormat::Bc7RgbaUnormSrgb.level_size(4, 4), Some(16));
        assert_eq!(TextureFormat::Bc7RgbaUnormSrgb.level_size(5, 1), Some(32));
        assert_eq!(TextureFormat::Bc5RgUnorm.level_size(1, 1), Some(16));
        assert!(TextureFormat::Bc5RgUnorm.is_compressed());
        assert!(!TextureFormat::Rgba16Float.is_compressed());
        assert!(TextureFormat::Bc7RgbaUnormSrgb.is_srgb());
    }

    #[test]
    fn huge_dimensions_are_errors_not_overflows() {
        assert_eq!(
            TextureFormat::Rgba32Float.level_size(u32::MAX, u32::MAX),
            None,
            "does not fit in usize"
        );
        let huge = TextureData {
            width: u32::MAX,
            height: u32::MAX,
            layers: u32::MAX,
            cube: false,
            format: TextureFormat::Rgba32Float,
            mips: vec![vec![0; 16]],
        };
        let error = huge.validate().expect_err("too large");
        assert!(matches!(error, TextureError::Dimensions { .. }));
        assert!(error.to_string().contains("1 to 16384"), "{error}");
        let mut limit = rgba(16_384, 1, 1);
        assert_eq!(limit.validate(), Ok(()), "the limit itself is valid");
        limit.width = 16_385;
        assert!(limit.validate().is_err());
    }

    #[test]
    fn invalid_textures_are_rejected() {
        let mut texture = rgba(8, 8, 1);
        texture.mips[0].pop();
        assert_eq!(
            texture.validate(),
            Err(TextureError::LevelSize {
                level: 0,
                expected: 256,
                found: 255
            })
        );
        assert_eq!(
            rgba(8, 8, 5).validate(),
            Err(TextureError::MipCount { max: 4, found: 5 })
        );
        let mut cube = rgba(8, 8, 1);
        cube.cube = true;
        assert!(matches!(
            cube.validate(),
            Err(TextureError::Dimensions { .. })
        ));
    }
}
