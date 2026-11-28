//! Decoding PNG, JPEG, Radiance HDR and OpenEXR files (with the `image` crate) into images and
//! textures.

use std::fmt;

use image::{DynamicImage, ImageFormat};
use thiserror::Error;

use crate::color::ColorSpace;
use crate::raster::{HdrFormat, LinearImage, Mips, Rgba8Image};
use crate::texture::TextureData;

/// Image file formats read through the `image` crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ImageFileFormat {
    /// Portable Network Graphics (8 or 16 bit).
    Png,
    /// JPEG.
    Jpeg,
    /// Radiance RGBE (`.hdr`), linear float.
    Hdr,
    /// OpenEXR, linear float.
    Exr,
}

impl ImageFileFormat {
    /// The format of a file extension (`png`, `jpg`, `jpeg`, `hdr`, `exr`), any case.
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "hdr" => Some(Self::Hdr),
            "exr" => Some(Self::Exr),
            _ => None,
        }
    }

    /// The format of a MIME type (`image/png`, `image/jpeg`).
    pub fn from_mime_type(mime_type: &str) -> Option<Self> {
        match mime_type {
            "image/png" => Some(Self::Png),
            "image/jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }

    /// The format recognized from the first bytes of the data.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        match image::guess_format(bytes).ok()? {
            ImageFormat::Png => Some(Self::Png),
            ImageFormat::Jpeg => Some(Self::Jpeg),
            ImageFormat::Hdr => Some(Self::Hdr),
            ImageFormat::OpenExr => Some(Self::Exr),
            _ => None,
        }
    }

    /// True for the floating-point formats (HDR, EXR), which are linear by definition.
    pub fn is_float(self) -> bool {
        matches!(self, Self::Hdr | Self::Exr)
    }

    fn image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Hdr => ImageFormat::Hdr,
            Self::Exr => ImageFormat::OpenExr,
        }
    }
}

impl fmt::Display for ImageFileFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Hdr => "Radiance HDR",
            Self::Exr => "OpenEXR",
        })
    }
}

/// Why image data could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecodeError {
    /// The decoder rejected the data.
    #[error("cannot decode {format} data: {message}")]
    Invalid {
        /// The format the data was decoded as.
        format: ImageFileFormat,
        /// The decoder's explanation.
        message: String,
    },
    /// A float (HDR/EXR) image was given where 8-bit data is required.
    #[error("{0} images are floating point; load them as HDR textures, not 8-bit images")]
    NotEightBit(ImageFileFormat),
    /// The image has no pixels.
    #[error("image has zero width or height")]
    Empty,
}

fn decode(bytes: &[u8], format: ImageFileFormat) -> Result<DynamicImage, DecodeError> {
    let image =
        image::load_from_memory_with_format(bytes, format.image_format()).map_err(|error| {
            DecodeError::Invalid {
                format,
                message: error.to_string(),
            }
        })?;
    if image.width() == 0 || image.height() == 0 {
        return Err(DecodeError::Empty);
    }
    Ok(image)
}

/// Decodes PNG or JPEG data of any bit depth and channel count to RGBA8 (16-bit channels are
/// rounded, gray is replicated, missing alpha is opaque).
pub fn decode_rgba8(bytes: &[u8], format: ImageFileFormat) -> Result<Rgba8Image, DecodeError> {
    if format.is_float() {
        return Err(DecodeError::NotEightBit(format));
    }
    let rgba = decode(bytes, format)?.into_rgba8();
    let (width, height) = rgba.dimensions();
    Rgba8Image::new(width, height, rgba.into_raw()).map_err(|_| DecodeError::Empty)
}

/// Decodes any supported format to linear light: 8-bit color channels are decoded from
/// `space`, HDR and EXR data is already linear (`space` is ignored) and made finite (NaN 0,
/// infinities ±[`MAX_FINITE`](crate::raster::MAX_FINITE)) before anything filters it.
pub fn decode_linear(
    bytes: &[u8],
    format: ImageFileFormat,
    space: ColorSpace,
) -> Result<LinearImage, DecodeError> {
    if !format.is_float() {
        return Ok(decode_rgba8(bytes, format)?.to_linear(space));
    }
    let rgba = decode(bytes, format)?.into_rgba32f();
    let (width, height) = rgba.dimensions();
    let pixels = rgba.into_raw().as_chunks::<4>().0.to_vec();
    let mut image = LinearImage::new(width, height, pixels).map_err(|_| DecodeError::Empty)?;
    image.sanitize();
    Ok(image)
}

/// Decodes an image file into a texture: PNG and JPEG become RGBA8 in `space`, HDR and EXR
/// become `hdr` floats.
pub fn decode_texture(
    bytes: &[u8],
    format: ImageFileFormat,
    space: ColorSpace,
    hdr: HdrFormat,
    mips: Mips,
) -> Result<TextureData, DecodeError> {
    if format.is_float() {
        Ok(decode_linear(bytes, format, space)?.to_texture(hdr, mips))
    } else {
        Ok(decode_rgba8(bytes, format)?.to_texture(space, mips))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use image::codecs::hdr::HdrEncoder;
    use image::codecs::openexr::OpenExrEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder as _, Rgb};

    use super::{DecodeError, ImageFileFormat, decode_linear, decode_rgba8, decode_texture};
    use crate::color::ColorSpace;
    use crate::raster::{HdrFormat, Mips};
    use crate::texture::TextureFormat;

    /// PNG bytes of an RGBA8 image (test input generator).
    pub(crate) fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive)
            .write_image(rgba, width, height, ExtendedColorType::Rgba8)
            .expect("encode png");
        out
    }

    fn pattern(width: u32, height: u32) -> Vec<u8> {
        (0..width * height)
            .flat_map(|i| [(i * 13) as u8, (i * 29) as u8, (i * 7) as u8, 255 - i as u8])
            .collect()
    }

    #[test]
    fn png_decodes_losslessly_and_builds_mips() {
        let rgba = pattern(6, 5);
        let bytes = png(6, 5, &rgba);
        assert_eq!(ImageFileFormat::sniff(&bytes), Some(ImageFileFormat::Png));
        let image = decode_rgba8(&bytes, ImageFileFormat::Png).expect("decode");
        assert_eq!((image.width(), image.height()), (6, 5));
        assert_eq!(image.pixels(), rgba.as_slice());
        let texture = decode_texture(
            &bytes,
            ImageFileFormat::Png,
            ColorSpace::Srgb,
            HdrFormat::Rgba16Float,
            Mips::Full,
        )
        .expect("texture");
        assert_eq!(texture.format, TextureFormat::Rgba8UnormSrgb);
        assert_eq!(texture.mips.len(), 3);
        assert_eq!(texture.validate(), Ok(()));
    }

    #[test]
    fn rgb_and_gray_pngs_become_opaque_rgba() {
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&[10, 20, 30, 40, 50, 60], 2, 1, ExtendedColorType::Rgb8)
            .expect("encode");
        let image = decode_rgba8(&out, ImageFileFormat::Png).expect("decode");
        assert_eq!(image.pixels(), [10, 20, 30, 255, 40, 50, 60, 255]);

        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&[77], 1, 1, ExtendedColorType::L8)
            .expect("encode");
        let image = decode_rgba8(&out, ImageFileFormat::Png).expect("decode");
        assert_eq!(image.pixels(), [77, 77, 77, 255]);
    }

    #[test]
    fn jpeg_decodes_to_rgba8() {
        let rgb: Vec<u8> = (0..16 * 16).flat_map(|_| [200, 100, 50]).collect();
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
            .write_image(&rgb, 16, 16, ExtendedColorType::Rgb8)
            .expect("encode jpeg");
        assert_eq!(ImageFileFormat::sniff(&out), Some(ImageFileFormat::Jpeg));
        let image = decode_rgba8(&out, ImageFileFormat::Jpeg).expect("decode");
        assert_eq!((image.width(), image.height()), (16, 16));
        let first = &image.pixels()[..4];
        assert!(
            first[0].abs_diff(200) <= 3 && first[1].abs_diff(100) <= 3,
            "{first:?}"
        );
        assert_eq!(first[3], 255);
    }

    #[test]
    fn hdr_and_exr_decode_to_linear_floats() {
        let pixels = [Rgb([0.5f32, 2.0, 8.0]), Rgb([0.0, 0.25, 1.0])];
        let mut hdr = Vec::new();
        HdrEncoder::new(&mut hdr)
            .encode(&pixels, 2, 1)
            .expect("encode hdr");
        assert_eq!(ImageFileFormat::sniff(&hdr), Some(ImageFileFormat::Hdr));
        let image = decode_linear(&hdr, ImageFileFormat::Hdr, ColorSpace::Srgb).expect("decode");
        // RGBE keeps 8 bits of mantissa per channel: powers of two survive exactly.
        assert_eq!(image.pixel(0, 0), Some([0.5, 2.0, 8.0, 1.0]));
        assert_eq!(image.pixel(1, 0), Some([0.0, 0.25, 1.0, 1.0]));

        let rgba: Vec<f32> = vec![1.5, 20.0, 0.125, 1.0, 3.0, 0.0, 100.0, 0.5];
        let bytes: Vec<u8> = rgba.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut exr = Cursor::new(Vec::new());
        OpenExrEncoder::new(&mut exr)
            .write_image(&bytes, 2, 1, ExtendedColorType::Rgba32F)
            .expect("encode exr");
        let exr = exr.into_inner();
        assert_eq!(ImageFileFormat::sniff(&exr), Some(ImageFileFormat::Exr));
        let image = decode_linear(&exr, ImageFileFormat::Exr, ColorSpace::Srgb).expect("decode");
        assert_eq!(image.pixel(0, 0), Some([1.5, 20.0, 0.125, 1.0]));
        assert_eq!(image.pixel(1, 0), Some([3.0, 0.0, 100.0, 0.5]));

        let texture = decode_texture(
            &exr,
            ImageFileFormat::Exr,
            ColorSpace::Srgb,
            HdrFormat::Rgba32Float,
            Mips::Full,
        )
        .expect("texture");
        assert_eq!(texture.format, TextureFormat::Rgba32Float);
        assert_eq!(texture.mips.len(), 2);
        // The 1x1 mip averages the two pixels in linear light.
        let red = f32::from_le_bytes(texture.mips[1][..4].try_into().expect("4 bytes"));
        assert_eq!(red, 2.25);
    }

    #[test]
    fn errors_name_the_format() {
        let error = decode_rgba8(b"not a png", ImageFileFormat::Png).expect_err("garbage");
        assert!(matches!(
            error,
            DecodeError::Invalid {
                format: ImageFileFormat::Png,
                ..
            }
        ));
        assert!(
            error.to_string().starts_with("cannot decode PNG data"),
            "{error}"
        );
        assert_eq!(
            decode_rgba8(b"", ImageFileFormat::Exr),
            Err(DecodeError::NotEightBit(ImageFileFormat::Exr))
        );
        assert_eq!(
            ImageFileFormat::from_extension("JPG"),
            Some(ImageFileFormat::Jpeg)
        );
        assert_eq!(ImageFileFormat::from_mime_type("image/webp"), None);
    }
}
