//! CPU images: 8-bit RGBA and linear-light float RGBA, box-filter resampling, mip chains and
//! conversion to [`TextureData`] (ADR-0030: mips are filtered in linear space).

use half::f16;
use thiserror::Error;

use crate::color::ColorSpace;
use crate::texture::{TextureData, TextureFormat};

/// An 8-bit RGBA image: rows top to bottom, 4 bytes per pixel. Always at least 1×1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba8Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// A linear-light RGBA image in `f32`: rows top to bottom. Always at least 1×1.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearImage {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
}

/// Whether a texture gets a full mip chain or only its base level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mips {
    /// Only level 0.
    None,
    /// Every level down to 1×1.
    Full,
}

/// Floating-point texture formats for HDR images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrFormat {
    /// 16-bit float: filterable on every GPU; values beyond ±65504 are clamped.
    Rgba16Float,
    /// 32-bit float: exact, for baking and processing.
    Rgba32Float,
}

impl HdrFormat {
    /// The texture format of this HDR format.
    pub fn texture_format(self) -> TextureFormat {
        match self {
            Self::Rgba16Float => TextureFormat::Rgba16Float,
            Self::Rgba32Float => TextureFormat::Rgba32Float,
        }
    }
}

/// Dimensions and pixel data that do not describe a valid image.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RasterError {
    /// Width or height is zero.
    #[error("image dimensions {width}x{height} must both be at least 1")]
    Empty {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
    /// The pixel buffer does not match the dimensions.
    #[error("image {width}x{height} needs {expected} pixel values, found {found}")]
    Size {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
        /// Required length.
        expected: usize,
        /// Length found.
        found: usize,
    },
}

fn check_size(width: u32, height: u32, found: usize, per_pixel: usize) -> Result<(), RasterError> {
    if width == 0 || height == 0 {
        return Err(RasterError::Empty { width, height });
    }
    let expected = width as usize * height as usize * per_pixel;
    if found != expected {
        return Err(RasterError::Size {
            width,
            height,
            expected,
            found,
        });
    }
    Ok(())
}

impl Rgba8Image {
    /// An image from `width * height * 4` bytes.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, RasterError> {
        check_size(width, height, pixels.len(), 4)?;
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// An image filled with one color.
    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Result<Self, RasterError> {
        let count = width as usize * height as usize;
        Self::new(width, height, rgba.repeat(count))
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The RGBA bytes, rows top to bottom.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Takes the RGBA bytes.
    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels
    }

    /// The image in linear light, decoding the color channels from `space`.
    pub fn to_linear(&self, space: ColorSpace) -> LinearImage {
        let pixels = self
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                [
                    space.decode(p[0]),
                    space.decode(p[1]),
                    space.decode(p[2]),
                    ColorSpace::Linear.decode(p[3]),
                ]
            })
            .collect();
        LinearImage {
            width: self.width,
            height: self.height,
            pixels,
        }
    }

    /// An RGBA8 texture in `space`; level 0 is this image byte for byte, smaller levels are
    /// filtered in linear light.
    pub fn to_texture(&self, space: ColorSpace, mips: Mips) -> TextureData {
        let mut levels = vec![self.pixels.clone()];
        if mips == Mips::Full {
            let mut current = self.to_linear(space);
            while let Some(next) = current.next_mip() {
                levels.push(next.to_rgba8(space).into_pixels());
                current = next;
            }
        }
        TextureData {
            width: self.width,
            height: self.height,
            layers: 1,
            cube: false,
            format: space.rgba8_format(),
            mips: levels,
        }
    }
}

impl LinearImage {
    /// An image from `width * height` linear RGBA pixels.
    pub fn new(width: u32, height: u32, pixels: Vec<[f32; 4]>) -> Result<Self, RasterError> {
        check_size(width, height, pixels.len(), 1)?;
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, rows top to bottom.
    pub fn pixels(&self) -> &[[f32; 4]] {
        &self.pixels
    }

    /// The pixels, for in-place processing.
    pub fn pixels_mut(&mut self) -> &mut [[f32; 4]] {
        &mut self.pixels
    }

    /// The pixel at column `x`, row `y`, if inside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[f32; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.pixels
            .get(y as usize * self.width as usize + x as usize)
            .copied()
    }

    /// The image encoded to 8 bits: color channels in `space`, alpha linear.
    pub fn to_rgba8(&self, space: ColorSpace) -> Rgba8Image {
        let pixels = self
            .pixels
            .iter()
            .flat_map(|p| {
                [
                    space.encode(p[0]),
                    space.encode(p[1]),
                    space.encode(p[2]),
                    ColorSpace::Linear.encode(p[3]),
                ]
            })
            .collect();
        Rgba8Image {
            width: self.width,
            height: self.height,
            pixels,
        }
    }

    /// The image resampled to `width` × `height`, separately per axis: shrinking uses a box
    /// filter (each output pixel averages the input area it covers, with fractional weights at
    /// the edges), enlarging interpolates linearly between pixel centers. Zero sizes are raised
    /// to 1.
    pub fn resized(&self, width: u32, height: u32) -> LinearImage {
        let (width, height) = (width.max(1), height.max(1));
        let columns = box_taps(self.width, width);
        let rows = box_taps(self.height, height);
        let (src_w, dst_w) = (self.width as usize, width as usize);

        let mut horizontal = Vec::with_capacity(dst_w * self.height as usize);
        for row in self.pixels.chunks_exact(src_w) {
            for taps in &columns {
                horizontal.push(weighted_sum(taps.iter().map(|&(x, w)| (row[x], w))));
            }
        }
        let mut pixels = Vec::with_capacity(dst_w * height as usize);
        for taps in &rows {
            for x in 0..dst_w {
                pixels.push(weighted_sum(
                    taps.iter().map(|&(y, w)| (horizontal[y * dst_w + x], w)),
                ));
            }
        }
        LinearImage {
            width,
            height,
            pixels,
        }
    }

    /// The next mip level (half size, rounded down, at least 1), or `None` at 1×1.
    pub fn next_mip(&self) -> Option<LinearImage> {
        if self.width == 1 && self.height == 1 {
            return None;
        }
        Some(self.resized((self.width / 2).max(1), (self.height / 2).max(1)))
    }

    /// True if every value is finite (no NaN, no infinity).
    pub fn is_finite(&self) -> bool {
        self.pixels.iter().flatten().all(|v| v.is_finite())
    }

    /// Makes every value finite: NaN becomes 0 and ±infinity ±[`MAX_FINITE`]. Filters average
    /// neighbors, so a single non-finite texel would otherwise spread into every coarser mip.
    pub fn sanitize(&mut self) {
        for value in self.pixels.iter_mut().flatten() {
            *value = finite(*value);
        }
    }

    /// A float texture in `format`, with level 0 from this image and smaller levels filtered
    /// from it. Non-finite values are made finite first (see [`LinearImage::sanitize`]).
    pub fn to_texture(&self, format: HdrFormat, mips: Mips) -> TextureData {
        if !self.is_finite() {
            let mut clean = self.clone();
            clean.sanitize();
            return clean.to_texture(format, mips);
        }
        let mut levels = vec![encode_float(&self.pixels, format)];
        if mips == Mips::Full {
            let mut current = self.next_mip();
            while let Some(level) = current {
                levels.push(encode_float(&level.pixels, format));
                current = level.next_mip();
            }
        }
        TextureData {
            width: self.width,
            height: self.height,
            layers: 1,
            cube: false,
            format: format.texture_format(),
            mips: levels,
        }
    }
}

/// The largest value infinities become: the largest `f16`, so it survives both float formats.
pub const MAX_FINITE: f32 = 65504.0;

/// `value` if finite; NaN becomes 0, ±infinity ±[`MAX_FINITE`].
fn finite(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else if value.is_infinite() {
        MAX_FINITE.copysign(value)
    } else {
        value
    }
}

/// For each destination index, the source indices it reads and their weights (summing to 1):
/// the covered area when shrinking, the two nearest pixel centers when enlarging.
fn box_taps(src: u32, dst: u32) -> Vec<Vec<(usize, f32)>> {
    if dst > src {
        return linear_taps(src, dst);
    }
    let scale = f64::from(src) / f64::from(dst);
    (0..dst)
        .map(|i| {
            let start = f64::from(i) * scale;
            let end = f64::from(i + 1) * scale;
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).min(src as usize);
            let mut taps: Vec<(usize, f64)> = (first..last)
                .map(|j| {
                    let lo = start.max(j as f64);
                    let hi = end.min(j as f64 + 1.0);
                    (j, hi - lo)
                })
                .filter(|&(_, w)| w > 0.0)
                .collect();
            if taps.is_empty() {
                taps.push((first.min(src as usize - 1), 1.0));
            }
            let total: f64 = taps.iter().map(|&(_, w)| w).sum();
            taps.into_iter()
                .map(|(j, w)| (j, (w / total) as f32))
                .collect()
        })
        .collect()
}

/// Linear interpolation between the source pixel centers around each destination center
/// (edges clamp).
fn linear_taps(src: u32, dst: u32) -> Vec<Vec<(usize, f32)>> {
    let scale = f64::from(src) / f64::from(dst);
    let last = src as usize - 1;
    (0..dst)
        .map(|i| {
            let center = ((f64::from(i) + 0.5) * scale - 0.5).clamp(0.0, last as f64);
            let first = center.floor() as usize;
            let second = (first + 1).min(last);
            let t = center - first as f64;
            if second == first || t == 0.0 {
                vec![(first, 1.0)]
            } else {
                vec![(first, (1.0 - t) as f32), (second, t as f32)]
            }
        })
        .collect()
}

fn weighted_sum(taps: impl Iterator<Item = ([f32; 4], f32)>) -> [f32; 4] {
    let mut sum = [0.0f32; 4];
    for (pixel, weight) in taps {
        for (total, value) in sum.iter_mut().zip(pixel) {
            *total += value * weight;
        }
    }
    sum
}

fn encode_float(pixels: &[[f32; 4]], format: HdrFormat) -> Vec<u8> {
    let clean = |v: f32| if v.is_nan() { 0.0 } else { v };
    match format {
        HdrFormat::Rgba32Float => pixels
            .iter()
            .flatten()
            .flat_map(|&v| clean(v).to_le_bytes())
            .collect(),
        HdrFormat::Rgba16Float => pixels
            .iter()
            .flatten()
            .flat_map(|&v| {
                let v = clean(v).clamp(-f32::from(f16::MAX), f32::from(f16::MAX));
                f16::from_f32(v).to_le_bytes()
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use half::f16;

    use super::{HdrFormat, LinearImage, Mips, RasterError, Rgba8Image, box_taps};
    use crate::color::ColorSpace;
    use crate::texture::{TextureData, TextureFormat};

    fn gradient(width: u32, height: u32) -> Rgba8Image {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.extend([(x * 37 % 256) as u8, (y * 53 % 256) as u8, 128, 255]);
            }
        }
        Rgba8Image::new(width, height, pixels).expect("valid image")
    }

    #[test]
    fn rejects_bad_dimensions() {
        assert_eq!(
            Rgba8Image::new(0, 4, Vec::new()),
            Err(RasterError::Empty {
                width: 0,
                height: 4
            })
        );
        assert!(matches!(
            Rgba8Image::new(2, 2, vec![0; 15]),
            Err(RasterError::Size {
                expected: 16,
                found: 15,
                ..
            })
        ));
        assert!(LinearImage::new(1, 1, vec![[0.0; 4]; 2]).is_err());
    }

    #[test]
    fn box_taps_cover_odd_sizes_with_fractional_weights() {
        let taps = box_taps(4, 2);
        assert_eq!(
            taps,
            vec![vec![(0, 0.5), (1, 0.5)], vec![(2, 0.5), (3, 0.5)]]
        );
        let taps = box_taps(5, 2);
        assert_eq!(taps[0], vec![(0, 0.4), (1, 0.4), (2, 0.2)]);
        assert_eq!(taps[1], vec![(2, 0.2), (3, 0.4), (4, 0.4)]);
        for (src, dst) in [(7, 3), (3, 1), (1, 1), (2, 5)] {
            for column in box_taps(src, dst) {
                let total: f32 = column.iter().map(|&(_, w)| w).sum();
                assert!((total - 1.0).abs() < 1e-6, "{src}->{dst}: {column:?}");
            }
        }
    }

    #[test]
    fn mips_average_in_linear_light() {
        // Black and white columns: the 1x1 mip is 50% linear light, i.e. sRGB 188, not 128.
        let mut pixels = Vec::new();
        for _ in 0..2 {
            pixels.extend([0, 0, 0, 255, 255, 255, 255, 255]);
        }
        let image = Rgba8Image::new(2, 2, pixels).expect("valid");
        let texture = image.to_texture(ColorSpace::Srgb, Mips::Full);
        assert_eq!(texture.format, TextureFormat::Rgba8UnormSrgb);
        assert_eq!(texture.mips.len(), 2);
        assert_eq!(texture.mips[1], vec![188, 188, 188, 255]);
        let data = image.to_texture(ColorSpace::Linear, Mips::Full);
        assert_eq!(data.format, TextureFormat::Rgba8Unorm);
        assert_eq!(data.mips[1], vec![128, 128, 128, 255]);
    }

    #[test]
    fn full_chain_for_non_power_of_two_sizes() {
        let image = gradient(13, 6);
        let texture = image.to_texture(ColorSpace::Srgb, Mips::Full);
        assert_eq!(texture.validate(), Ok(()));
        assert_eq!(texture.mips.len(), TextureData::full_mip_count(13, 6));
        assert_eq!(texture.mips[0], image.pixels());
        assert_eq!(texture.level_extent(3), (1, 1));
        let base_only = image.to_texture(ColorSpace::Linear, Mips::None);
        assert_eq!(base_only.mips.len(), 1);
    }

    #[test]
    fn enlarging_interpolates_between_pixel_centers() {
        let image = LinearImage::new(2, 1, vec![[0.0; 4], [1.0; 4]]).expect("valid");
        let big = image.resized(4, 3);
        let row: Vec<f32> = (0..4)
            .map(|x| big.pixel(x, 1).expect("inside")[0])
            .collect();
        assert_eq!(row, [0.0, 0.25, 0.75, 1.0]);
        assert_eq!(big.pixel(1, 0), big.pixel(1, 2), "a single row is repeated");
    }

    #[test]
    fn resizing_a_flat_image_keeps_its_value() {
        let image = Rgba8Image::filled(9, 7, [200, 10, 90, 255])
            .expect("valid")
            .to_linear(ColorSpace::Srgb);
        let small = image.resized(4, 3);
        assert_eq!((small.width(), small.height()), (4, 3));
        assert_eq!(
            small.to_rgba8(ColorSpace::Srgb).pixels(),
            [200, 10, 90, 255].repeat(12)
        );
        assert_eq!(small.pixel(3, 2).map(|p| p[3]), Some(1.0));
        assert_eq!(small.pixel(4, 0), None);
    }

    #[test]
    fn hdr_textures_encode_floats() {
        let image = LinearImage::new(
            2,
            1,
            vec![[1.5, 70000.0, -2.0, 1.0], [f32::NAN, 0.25, 0.0, 1.0]],
        )
        .expect("valid");
        let full = image.to_texture(HdrFormat::Rgba32Float, Mips::Full);
        assert_eq!(full.format, TextureFormat::Rgba32Float);
        assert_eq!(full.validate(), Ok(()));
        assert_eq!(&full.mips[0][..4], &1.5f32.to_le_bytes());
        assert_eq!(
            &full.mips[0][16..20],
            &0.0f32.to_le_bytes(),
            "NaN becomes 0"
        );

        let half = image.to_texture(HdrFormat::Rgba16Float, Mips::None);
        assert_eq!(half.format, TextureFormat::Rgba16Float);
        assert_eq!(half.validate(), Ok(()));
        let value =
            |i: usize| f16::from_le_bytes([half.mips[0][2 * i], half.mips[0][2 * i + 1]]).to_f32();
        assert_eq!(value(0), 1.5);
        assert_eq!(value(1), 65504.0, "clamped to the f16 range");
        assert_eq!(value(2), -2.0);
    }

    #[test]
    fn non_finite_texels_do_not_spread_into_the_mips() {
        let mut pixels = vec![[2.0f32, 2.0, 2.0, 1.0]; 16 * 8];
        pixels[0] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.0];
        let image = LinearImage::new(16, 8, pixels).expect("valid");
        assert!(!image.is_finite());
        let texture = image.to_texture(HdrFormat::Rgba16Float, Mips::Full);
        let texel = |level: usize| {
            let m = &texture.mips[level];
            [0, 1, 2].map(|c| f16::from_le_bytes([m[2 * c], m[2 * c + 1]]).to_f32())
        };
        assert_eq!(texel(0), [0.0, 65504.0, -65504.0]);
        // The 1x1 mip averages 128 texels: one of them is 0 in red, the others 2.
        let last = texture.mips.len() - 1;
        let red = texel(last)[0];
        assert!((red - 2.0 * 127.0 / 128.0).abs() < 1e-2, "red {red}");
        for level in 1..=last {
            assert!(texel(level).iter().all(|v| v.is_finite()), "mip {level}");
        }
        let mut clean = image.clone();
        clean.sanitize();
        assert!(clean.is_finite());
        assert_eq!(
            clean.pixel(1, 0),
            image.pixel(1, 0),
            "finite texels are kept"
        );
    }
}
