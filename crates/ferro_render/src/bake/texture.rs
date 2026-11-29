//! The mean values of material textures that the bake needs (ADR-0190): a surface reflects one
//! color, the mean of its albedo texture, and loses its metallic share, the mean of the blue
//! channel of its ORM texture. Decoded on the CPU with the same bits on every platform: sRGB
//! through the exact tables of `ferro_assets::color`, BC7 blocks with `block_compression`.

use block_compression::decode::decode_block_bc7;
use ferro_assets::color::srgb_to_linear;
use ferro_assets::{TextureData, TextureFormat};

use super::error::BakeError;
use super::scene::BakeMaterial;
use crate::material::MaterialDesc;

/// Edge of a BC7 block in texels.
const BLOCK_EDGE: usize = 4;
/// Bytes of one BC7 block.
const BLOCK_BYTES: usize = 16;

/// The mean linear value of the top level of the 2D texture `texture` (as [`mean_linear`]),
/// with `field` naming the texture in errors.
fn mean_of(field: &str, texture: &TextureData) -> Result<[f32; 4], BakeError> {
    let invalid = |expected: &str, found: String| BakeError::scene(field, expected, found);
    if texture.cube || texture.layers != 1 {
        return Err(invalid(
            "a 2D texture with one layer",
            format!("{} layers (cube: {})", texture.layers, texture.cube),
        ));
    }
    texture
        .validate()
        .map_err(|err| invalid("consistent pixel data", err.to_string()))?;
    let level = texture.mips.first().map(Vec::as_slice).unwrap_or_default();
    let (width, height) = (texture.width as usize, texture.height as usize);
    let mut mean = Mean::default();
    match texture.format {
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => {
            let srgb = texture.format.is_srgb();
            for texel in level.as_chunks::<4>().0 {
                mean.add(decode_rgba8(*texel, srgb));
            }
        }
        TextureFormat::Bc7RgbaUnorm | TextureFormat::Bc7RgbaUnormSrgb => {
            let srgb = texture.format.is_srgb();
            let blocks_x = width.div_ceil(BLOCK_EDGE);
            for (index, block) in level.as_chunks::<BLOCK_BYTES>().0.iter().enumerate() {
                let mut texels = [0u8; BLOCK_EDGE * BLOCK_EDGE * 4];
                decode_block_bc7(block, &mut texels, BLOCK_EDGE * 4);
                let (x0, y0) = (
                    (index % blocks_x) * BLOCK_EDGE,
                    (index / blocks_x) * BLOCK_EDGE,
                );
                // Texels of the blocks past the right and bottom edges are padding.
                for (offset, texel) in texels.as_chunks::<4>().0.iter().enumerate() {
                    let (x, y) = (x0 + offset % BLOCK_EDGE, y0 + offset / BLOCK_EDGE);
                    if x < width && y < height {
                        mean.add(decode_rgba8(*texel, srgb));
                    }
                }
            }
        }
        TextureFormat::Rgba16Float | TextureFormat::Rgba32Float => {
            let floats: Vec<f32> = if texture.format == TextureFormat::Rgba16Float {
                level
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|bytes| half::f16::from_le_bytes(*bytes).to_f32())
                    .collect()
            } else {
                level
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|bytes| f32::from_le_bytes(*bytes))
                    .collect()
            };
            if let Some(index) = floats.iter().position(|c| !c.is_finite()) {
                return Err(invalid(
                    "finite texels",
                    format!("{} in texel {}", floats[index], index / 4),
                ));
            }
            for texel in floats.as_chunks::<4>().0 {
                mean.add(*texel);
            }
        }
        TextureFormat::Bc5RgUnorm => {
            return Err(invalid(
                "a color texture (RGBA8, BC7 or float)",
                "Bc5RgUnorm, a two-channel normal map".to_owned(),
            ));
        }
    }
    Ok(mean.value())
}

/// The linear RGBA of an 8-bit texel; `srgb` decodes the color channels from sRGB.
fn decode_rgba8([r, g, b, a]: [u8; 4], srgb: bool) -> [f32; 4] {
    let color = |code: u8| {
        if srgb {
            srgb_to_linear(code)
        } else {
            f32::from(code) / 255.0
        }
    };
    [color(r), color(g), color(b), f32::from(a) / 255.0]
}

/// Running sums of a texture's texels, in `f64` and in a fixed order (row by row, or block by
/// block for BC7).
#[derive(Debug, Default)]
struct Mean {
    /// Color times alpha.
    covered: [f64; 3],
    /// Color alone.
    plain: [f64; 3],
    /// Alpha, clamped to 0..1.
    alpha: f64,
    /// Texels added.
    texels: u64,
}

impl Mean {
    fn add(&mut self, [r, g, b, a]: [f32; 4]) {
        let alpha = f64::from(a.clamp(0.0, 1.0));
        for ((covered, plain), channel) in
            self.covered.iter_mut().zip(&mut self.plain).zip([r, g, b])
        {
            *covered += alpha * f64::from(channel);
            *plain += f64::from(channel);
        }
        self.alpha += alpha;
        self.texels += 1;
    }

    /// The color weighted by alpha (the plain mean where alpha is 0 everywhere), then the
    /// mean alpha.
    fn value(&self) -> [f32; 4] {
        let texels = self.texels.max(1) as f64;
        let [r, g, b] = if self.alpha > 0.0 {
            self.covered.map(|c| c / self.alpha)
        } else {
            self.plain.map(|c| c / texels)
        };
        [r, g, b, self.alpha / texels].map(|c| c as f32)
    }
}

/// The mean linear value of the top level of `texture`, a 2D texture with one layer, for
/// [`BakeMaterial::from_material`]: red, green and blue weighted by alpha (the color of the
/// covered texels, the plain mean for an opaque texture), then the mean alpha. Reads RGBA8, BC7
/// and float textures, decoding sRGB formats to linear light; a two-channel BC5 normal map has
/// no color and is an error, like a malformed texture (field `texture`).
pub fn mean_linear(texture: &TextureData) -> Result<[f32; 4], BakeError> {
    mean_of("texture", texture)
}

impl BakeMaterial {
    /// [`BakeMaterial::from_material`] with the means of the textures of `material`, given as
    /// CPU data: `albedo` is its albedo texture and `orm` its occlusion, roughness and metallic
    /// texture, `None` where it has none (the renderer then uses white). Fails with the field
    /// `albedo` or `orm` when a texture cannot be read or is given for a slot the material
    /// leaves empty (or missing for one it uses).
    pub fn from_textures(
        material: &MaterialDesc,
        albedo: Option<&TextureData>,
        orm: Option<&TextureData>,
    ) -> Result<Option<Self>, BakeError> {
        let mean = |field: &str, used: bool, texture: Option<&TextureData>| match (used, texture) {
            (true, Some(texture)) => mean_of(field, texture).map(Some),
            (false, None) => Ok(None),
            (true, None) => Err(BakeError::scene(
                field,
                "the data of the material's texture",
                "no texture",
            )),
            (false, Some(texture)) => Err(BakeError::scene(
                field,
                "no texture (the material has none in this slot)",
                format!("a {}x{} texture", texture.width, texture.height),
            )),
        };
        let albedo_mean = mean("albedo", material.albedo.is_some(), albedo)?
            .map_or([1.0; 3], |[r, g, b, _]| [r, g, b]);
        let metallic_mean = mean("orm", material.orm.is_some(), orm)?.map_or(1.0, |[_, _, b, _]| b);
        Ok(Self::from_material(material, albedo_mean, metallic_mean))
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::color::srgb_to_linear;
    use ferro_assets::pipeline::{BcFormat, compress_levels};
    use ferro_assets::{Rgba8Image, TextureData, TextureFormat};

    use super::mean_linear;
    use crate::bake::scene::BakeMaterial;
    use crate::handle::TextureHandle;
    use crate::material::{MaterialDesc, MaterialModel};
    use crate::procedural;

    /// `width` x `height` texels: the left `split` columns `left`, the others `right`.
    fn halves(width: u32, height: u32, split: u32, left: [u8; 4], right: [u8; 4]) -> Rgba8Image {
        let pixels = (0..height)
            .flat_map(|_| (0..width).flat_map(move |x| if x < split { left } else { right }))
            .collect();
        Rgba8Image::new(width, height, pixels).expect("valid image")
    }

    fn texture(image: &Rgba8Image, format: TextureFormat) -> TextureData {
        TextureData {
            width: image.width(),
            height: image.height(),
            layers: 1,
            cube: false,
            format,
            mips: vec![image.pixels().to_vec()],
        }
    }

    #[track_caller]
    fn assert_mean(found: [f32; 4], expected: [f32; 4], tolerance: f32) {
        for (f, e) in found.into_iter().zip(expected) {
            assert!((f - e).abs() <= tolerance, "{found:?} vs {expected:?}");
        }
    }

    #[test]
    fn eight_bit_textures_average_in_linear_light() {
        // A quarter red (sRGB 255, 0, 0), three quarters sRGB gray 128, all opaque.
        let image = halves(8, 4, 2, [255, 0, 0, 255], [128, 128, 128, 255]);
        let gray = srgb_to_linear(128);
        let expected = [0.25 + 0.75 * gray, 0.75 * gray, 0.75 * gray, 1.0];
        let srgb = mean_linear(&texture(&image, TextureFormat::Rgba8UnormSrgb)).expect("mean");
        assert_mean(srgb, expected, 1e-6);
        // Linear data (an ORM texture) is averaged as it is.
        let linear = mean_linear(&texture(&image, TextureFormat::Rgba8Unorm)).expect("mean");
        let code = 128.0 / 255.0;
        assert_mean(
            linear,
            [0.25 + 0.75 * code, 0.75 * code, 0.75 * code, 1.0],
            1e-6,
        );
    }

    #[test]
    fn colors_are_weighted_by_alpha() {
        // Green leaves on a quarter of the texels, the rest transparent white.
        let image = halves(8, 8, 2, [0, 255, 0, 255], [255, 255, 255, 0]);
        let mean = mean_linear(&texture(&image, TextureFormat::Rgba8UnormSrgb)).expect("mean");
        assert_mean(mean, [0.0, 1.0, 0.0, 0.25], 1e-6);
        // Fully transparent: the plain mean.
        let clear = halves(4, 4, 2, [255, 0, 0, 0], [0, 0, 255, 0]);
        let mean = mean_linear(&texture(&clear, TextureFormat::Rgba8Unorm)).expect("mean");
        assert_mean(mean, [0.5, 0.0, 0.5, 0.0], 1e-6);
    }

    #[test]
    fn bc7_textures_are_decoded_without_their_padding() {
        // 6 x 5 texels: the blocks hold 8 x 8, padded with the last column and row. Columns 0
        // to 4 are dark, column 5 bright; counting the padding would make the mean brighter.
        let image = halves(6, 5, 5, [40, 60, 80, 255], [250, 240, 230, 255]);
        let exact = mean_linear(&texture(&image, TextureFormat::Rgba8UnormSrgb)).expect("mean");
        for (format, srgb) in [(BcFormat::Bc7Srgb, true), (BcFormat::Bc7Linear, false)] {
            let compressed = compress_levels(std::slice::from_ref(&image), format, 1);
            assert_eq!(compressed.format.is_srgb(), srgb);
            let mean = mean_linear(&compressed).expect("mean");
            let reference = if srgb {
                exact
            } else {
                mean_linear(&texture(&image, TextureFormat::Rgba8Unorm)).expect("mean")
            };
            // BC7 keeps two flat colors within a code or two.
            assert_mean(mean, reference, 0.01);
        }
    }

    #[test]
    fn float_textures_are_read_as_they_are() {
        let hdr = procedural::equirect(16, |d| [2.0, 0.5 + 0.5 * d.y, 0.25]);
        let mean = mean_linear(&hdr).expect("mean");
        assert_mean(mean, [2.0, 0.5, 0.25, 1.0], 0.02);
        let mut broken = hdr.clone();
        broken.mips[0][16 * 3..16 * 3 + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        let err = mean_linear(&broken).expect_err("NaN");
        assert_eq!(err.field(), Some("texture"));
        assert!(err.to_string().contains("texel 3"), "{err}");
    }

    #[test]
    fn unreadable_textures_are_errors() {
        let normal = TextureData {
            format: TextureFormat::Bc5RgUnorm,
            ..procedural::checker_texture(16, 2, [0; 3], [255; 3])
        };
        let normal = TextureData {
            mips: vec![vec![0; 16 * 16]],
            ..normal
        };
        let err = mean_linear(&normal).expect_err("a normal map");
        assert!(err.to_string().contains("Bc5RgUnorm"), "{err}");
        let mut short = procedural::checker_texture(16, 2, [0; 3], [255; 3]);
        short.mips[0].truncate(10);
        let err = mean_linear(&short).expect_err("short level");
        assert_eq!(err.field(), Some("texture"));
    }

    #[test]
    fn materials_are_made_from_their_textures() {
        let albedo = halves(8, 8, 4, [255, 255, 255, 255], [0, 0, 0, 255]);
        let albedo = texture(&albedo, TextureFormat::Rgba8UnormSrgb);
        // Metallic (blue) 1 on a quarter of the texels.
        let orm = halves(8, 8, 2, [255, 255, 255, 255], [255, 128, 0, 255]);
        let orm = texture(&orm, TextureFormat::Rgba8Unorm);
        let desc = MaterialDesc {
            albedo: Some(TextureHandle::new(0)),
            orm: Some(TextureHandle::new(1)),
            albedo_tint: [1.0, 0.5, 1.0],
            metallic_scale: 1.0,
            ..MaterialDesc::solid(MaterialModel::StandardPbr, [1.0; 3])
        };
        let material = BakeMaterial::from_textures(&desc, Some(&albedo), Some(&orm))
            .expect("readable textures")
            .expect("a reflecting material");
        // Half white: 0.5 x tint x (1 - 0.25 metallic).
        let expected = [0.375, 0.1875, 0.375];
        for (found, expected) in material.albedo.into_iter().zip(expected) {
            assert!((found - expected).abs() < 1e-6, "{:?}", material.albedo);
        }
        // Without textures: white albedo and white ORM, as in the renderer.
        let plain = MaterialDesc::solid(MaterialModel::StandardPbr, [0.5; 3]);
        assert_eq!(
            BakeMaterial::from_textures(&plain, None, None),
            Ok(BakeMaterial::from_material(&plain, [1.0; 3], 1.0))
        );
        // The data must match the slots the material uses.
        let missing = BakeMaterial::from_textures(&desc, None, Some(&orm)).expect_err("missing");
        assert_eq!(missing.field(), Some("albedo"));
        let extra = BakeMaterial::from_textures(&plain, None, Some(&orm)).expect_err("extra");
        assert_eq!(extra.field(), Some("orm"));
        let normal = TextureData {
            format: TextureFormat::Bc5RgUnorm,
            mips: vec![vec![0; 64]],
            ..albedo.clone()
        };
        let unreadable =
            BakeMaterial::from_textures(&desc, Some(&normal), Some(&orm)).expect_err("BC5");
        assert_eq!(unreadable.field(), Some("albedo"));
    }
}
