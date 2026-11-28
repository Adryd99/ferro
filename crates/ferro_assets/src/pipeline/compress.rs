//! BC7 and BC5 block compression on the CPU with `block_compression` (pure Rust, ADR-0033).
//! Blocks are independent, so the image is split into bands of block rows compressed on
//! several threads: the thread count never changes the bytes. [`decompress_level`] decodes a
//! level back to RGBA8, to look at it (import previews, ADR-0133; tests).

use block_compression::decode::decompress_blocks_as_rgba8;
use block_compression::encode::compress_rgba8;
use block_compression::{BC7Settings, CompressionVariant};
use thiserror::Error;

use crate::raster::Rgba8Image;
use crate::texture::{TextureData, TextureError, TextureFormat};

/// The block-compressed formats the pipeline writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BcFormat {
    /// BC7 with sRGB color (albedo, emissive).
    Bc7Srgb,
    /// BC7 with linear data (ORM).
    Bc7Linear,
    /// BC5: the red and green channels (normal map X and Y).
    Bc5,
}

impl BcFormat {
    /// The texture format of this block format.
    pub fn texture_format(self) -> TextureFormat {
        match self {
            Self::Bc7Srgb => TextureFormat::Bc7RgbaUnormSrgb,
            Self::Bc7Linear => TextureFormat::Bc7RgbaUnorm,
            Self::Bc5 => TextureFormat::Bc5RgUnorm,
        }
    }
}

/// Compresses a mip chain (level 0 first, each level half the previous one) into a texture.
/// BC7 uses the `opaque_basic` preset when every alpha of level 0 is 255, `alpha_basic`
/// otherwise. `threads` is a performance hint (at least 1 is used).
pub fn compress_levels(levels: &[Rgba8Image], format: BcFormat, threads: usize) -> TextureData {
    let opaque = levels
        .first()
        .is_none_or(|level| level.pixels().iter().skip(3).step_by(4).all(|&a| a == 255));
    let variant = match format {
        BcFormat::Bc5 => CompressionVariant::BC5,
        BcFormat::Bc7Srgb | BcFormat::Bc7Linear if opaque => {
            CompressionVariant::BC7(BC7Settings::opaque_basic())
        }
        BcFormat::Bc7Srgb | BcFormat::Bc7Linear => {
            CompressionVariant::BC7(BC7Settings::alpha_basic())
        }
    };
    let (width, height) = levels
        .first()
        .map_or((1, 1), |level| (level.width(), level.height()));
    TextureData {
        width,
        height,
        layers: 1,
        cube: false,
        format: format.texture_format(),
        mips: levels
            .iter()
            .map(|level| compress_level(level, variant, threads.max(1)))
            .collect(),
    }
}

/// One level: padded to whole blocks by repeating the last row and column, then compressed in
/// bands of block rows.
fn compress_level(level: &Rgba8Image, variant: CompressionVariant, threads: usize) -> Vec<u8> {
    let (width, height) = (level.width(), level.height());
    let (padded_width, padded_height) = (width.next_multiple_of(4), height.next_multiple_of(4));
    let padded = pad_to(level, padded_width, padded_height);
    let stride = padded_width as usize * 4;
    let block_rows = padded_height as usize / 4;
    let row_bytes = variant.blocks_byte_size(padded_width, 4);
    let mut out = vec![0u8; row_bytes * block_rows];
    let rows_per_band = block_rows.div_ceil(threads.min(block_rows).max(1));
    std::thread::scope(|scope| {
        for (band, output) in out.chunks_mut(rows_per_band * row_bytes).enumerate() {
            let rows = output.len() / row_bytes;
            let start = band * rows_per_band * 4 * stride;
            let input = &padded[start..start + rows * 4 * stride];
            scope.spawn(move || {
                compress_rgba8(
                    variant,
                    input,
                    output,
                    padded_width,
                    rows as u32 * 4,
                    stride as u32,
                );
            });
        }
    });
    out
}

/// Why [`decompress_level`] cannot unpack a level.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecompressError {
    /// The texture breaks its invariants (dimensions, mip count, level sizes).
    #[error("invalid texture: {0}")]
    Invalid(#[from] TextureError),
    /// The texture has no such mip level.
    #[error("mip level {level} does not exist: the texture has {levels} levels")]
    Level {
        /// The level asked for.
        level: usize,
        /// Levels of the texture.
        levels: usize,
    },
    /// Float formats (HDR) have no 8-bit form.
    #[error("{format:?} holds float data, which is not unpacked to 8 bits")]
    Float {
        /// The texture's format.
        format: TextureFormat,
    },
}

/// Layer 0 of mip `level` of `texture` as 8-bit RGBA, to look at it: RGBA8 levels are copied,
/// BC7 and BC5 blocks are decoded on the CPU (BC5 gives X and Y in red and green, blue 0 and
/// alpha 255). The bytes keep the texture's encoding: an sRGB texture gives sRGB bytes.
pub fn decompress_level(
    texture: &TextureData,
    level: usize,
) -> Result<Rgba8Image, DecompressError> {
    texture.validate()?;
    let data = texture.mips.get(level).ok_or(DecompressError::Level {
        level,
        levels: texture.mips.len(),
    })?;
    let (width, height) = texture.level_extent(level);
    // Validated: every level holds `layers` layers of exactly this size.
    let layer_size = texture
        .format
        .level_size(width, height)
        .unwrap_or(data.len())
        .min(data.len());
    let layer = &data[..layer_size];
    let variant = match texture.format {
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => {
            return image(width, height, layer.to_vec(), level);
        }
        TextureFormat::Bc7RgbaUnorm | TextureFormat::Bc7RgbaUnormSrgb => {
            CompressionVariant::BC7(BC7Settings::opaque_basic())
        }
        TextureFormat::Bc5RgUnorm => CompressionVariant::BC5,
        format @ (TextureFormat::Rgba16Float | TextureFormat::Rgba32Float) => {
            return Err(DecompressError::Float { format });
        }
    };
    // The decoders write whole 4x4 blocks: decode into a padded image, then crop.
    let (padded_width, padded_height) = (width.next_multiple_of(4), height.next_multiple_of(4));
    let mut padded = vec![0u8; padded_width as usize * padded_height as usize * 4];
    decompress_blocks_as_rgba8(variant, padded_width, padded_height, layer, &mut padded);
    let row = width as usize * 4;
    let padded_row = padded_width as usize * 4;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        pixels.extend_from_slice(&padded[y * padded_row..y * padded_row + row]);
    }
    if texture.format == TextureFormat::Bc5RgUnorm {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    image(width, height, pixels, level)
}

/// The image of a decoded level, whose size the validation guarantees.
fn image(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    level: usize,
) -> Result<Rgba8Image, DecompressError> {
    let found = pixels.len();
    Rgba8Image::new(width, height, pixels).map_err(|_| {
        DecompressError::Invalid(TextureError::LevelSize {
            level,
            expected: width as usize * height as usize * 4,
            found,
        })
    })
}

/// The RGBA bytes of `level` extended to `width` × `height` with its last column and row.
fn pad_to(level: &Rgba8Image, width: u32, height: u32) -> Vec<u8> {
    let (src_width, src_height) = (level.width() as usize, level.height() as usize);
    if (src_width, src_height) == (width as usize, height as usize) {
        return level.pixels().to_vec();
    }
    let pixels = level.pixels();
    let mut out = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height as usize {
        let row = y.min(src_height - 1) * src_width * 4;
        for x in 0..width as usize {
            let at = row + x.min(src_width - 1) * 4;
            out.extend_from_slice(&pixels[at..at + 4]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use block_compression::decode::decompress_blocks_as_rgba8;
    use block_compression::{BC7Settings, CompressionVariant};

    use super::{BcFormat, DecompressError, compress_levels, decompress_level, pad_to};
    use crate::color::ColorSpace;
    use crate::raster::{Mips, Rgba8Image};
    use crate::texture::{TextureData, TextureFormat};

    fn gradient(width: u32, height: u32, alpha: bool) -> Rgba8Image {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let a = if alpha {
                    (x * 255 / width.max(1)) as u8
                } else {
                    255
                };
                pixels.extend([(x * 9) as u8, (y * 7) as u8, ((x + y) * 3) as u8, a]);
            }
        }
        Rgba8Image::new(width, height, pixels).expect("valid")
    }

    fn levels(image: &Rgba8Image, space: ColorSpace) -> Vec<Rgba8Image> {
        let texture = image.to_texture(space, Mips::Full);
        (0..texture.mips.len())
            .map(|level| {
                let (w, h) = texture.level_extent(level);
                Rgba8Image::new(w, h, texture.mips[level].clone()).expect("level")
            })
            .collect()
    }

    #[test]
    fn full_chains_compress_to_valid_textures() {
        for (format, expected) in [
            (BcFormat::Bc7Srgb, TextureFormat::Bc7RgbaUnormSrgb),
            (BcFormat::Bc7Linear, TextureFormat::Bc7RgbaUnorm),
            (BcFormat::Bc5, TextureFormat::Bc5RgUnorm),
        ] {
            let chain = levels(&gradient(32, 16, false), ColorSpace::Linear);
            let texture = compress_levels(&chain, format, 3);
            assert_eq!(texture.format, expected);
            assert_eq!(texture.mips.len(), 6, "32x16 down to 1x1");
            assert_eq!(texture.validate(), Ok(()), "{format:?}");
            assert_eq!(texture.mips[5].len(), 16, "1x1 is one padded block");
        }
    }

    #[test]
    fn thread_count_does_not_change_the_bytes() {
        let chain = levels(&gradient(64, 40, true), ColorSpace::Srgb);
        let one = compress_levels(&chain, BcFormat::Bc7Srgb, 1);
        for threads in [2, 3, 7, 64] {
            assert_eq!(compress_levels(&chain, BcFormat::Bc7Srgb, threads), one);
        }
    }

    #[test]
    fn compressed_blocks_decode_close_to_the_source() {
        let image = gradient(16, 16, false);
        let texture = compress_levels(std::slice::from_ref(&image), BcFormat::Bc7Linear, 2);
        let mut decoded = vec![0u8; 16 * 16 * 4];
        decompress_blocks_as_rgba8(
            CompressionVariant::BC7(BC7Settings::opaque_basic()),
            16,
            16,
            &texture.mips[0],
            &mut decoded,
        );
        let worst = decoded
            .iter()
            .zip(image.pixels())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(worst <= 12, "BC7 error {worst}");

        let bc5 = compress_levels(std::slice::from_ref(&image), BcFormat::Bc5, 1);
        let mut decoded = vec![0u8; 16 * 16 * 4];
        decompress_blocks_as_rgba8(CompressionVariant::BC5, 16, 16, &bc5.mips[0], &mut decoded);
        let worst = decoded
            .as_chunks::<4>()
            .0
            .iter()
            .zip(image.pixels().as_chunks::<4>().0)
            .map(|(a, b)| a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])))
            .max()
            .unwrap_or(0);
        assert!(worst <= 8, "BC5 error {worst}");
    }

    #[test]
    fn levels_decompress_to_rgba8_at_any_size() {
        // 6x6 is not a whole number of blocks; its mips are 3x3 and 1x1.
        let image = gradient(6, 6, false);
        let chain = levels(&image, ColorSpace::Srgb);
        let texture = compress_levels(&chain, BcFormat::Bc7Srgb, 2);
        let level0 = decompress_level(&texture, 0).expect("level 0");
        assert_eq!((level0.width(), level0.height()), (6, 6));
        let worst = level0
            .pixels()
            .iter()
            .zip(image.pixels())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(worst <= 12, "BC7 error {worst}");
        for (level, size) in [(1, 3), (2, 1)] {
            let decoded = decompress_level(&texture, level).expect("level");
            assert_eq!((decoded.width(), decoded.height()), (size, size));
        }
        assert_eq!(
            decompress_level(&texture, 3),
            Err(DecompressError::Level {
                level: 3,
                levels: 3
            })
        );

        // BC5: X and Y in red and green, no blue, opaque.
        let bc5 = compress_levels(std::slice::from_ref(&image), BcFormat::Bc5, 1);
        let decoded = decompress_level(&bc5, 0).expect("bc5");
        for (pixel, source) in decoded
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(image.pixels().as_chunks::<4>().0)
        {
            assert!(pixel[0].abs_diff(source[0]) <= 8 && pixel[1].abs_diff(source[1]) <= 8);
            assert_eq!((pixel[2], pixel[3]), (0, 255));
        }
    }

    #[test]
    fn uncompressed_levels_are_copied_and_float_data_is_refused() {
        let image = gradient(4, 2, true);
        let texture = image.to_texture(ColorSpace::Linear, Mips::None);
        assert_eq!(
            decompress_level(&texture, 0).expect("copy").pixels(),
            image.pixels()
        );
        let hdr = TextureData {
            format: TextureFormat::Rgba16Float,
            mips: vec![vec![0; 4 * 2 * 8]],
            ..texture.clone()
        };
        assert_eq!(
            decompress_level(&hdr, 0),
            Err(DecompressError::Float {
                format: TextureFormat::Rgba16Float
            })
        );
        let broken = TextureData {
            mips: vec![vec![0; 3]],
            ..texture
        };
        assert!(matches!(
            decompress_level(&broken, 0),
            Err(DecompressError::Invalid(_))
        ));
    }

    #[test]
    fn padding_repeats_the_edges() {
        let image = Rgba8Image::new(1, 2, vec![1, 2, 3, 4, 5, 6, 7, 8]).expect("valid");
        let padded = pad_to(&image, 4, 4);
        assert_eq!(&padded[..16], [1, 2, 3, 4].repeat(4).as_slice());
        assert_eq!(&padded[48..], [5, 6, 7, 8].repeat(4).as_slice());
    }
}
