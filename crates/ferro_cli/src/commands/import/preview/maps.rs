//! The texture cells of the preview (ADR-0133): the largest mip level of a KTX2 that fits the
//! cell, decoded on the CPU, with the Z of normal maps rebuilt as the shader does.

use ferro_assets::TextureData;
use ferro_assets::pipeline::{TextureRole, decompress_level};
use ferro_testkit::RgbaImage;

/// The image of a texture's cell: the first mip level no larger than `max_side` (the pipeline's
/// mips are filtered in linear light, ADR-0030), enlarged by a whole factor with square texels
/// when it is smaller than the cell. Normal maps get their Z in blue, and every role but the
/// albedo is opaque (an albedo's alpha is the material's cutout or blend).
pub fn map_image(
    texture: &TextureData,
    role: TextureRole,
    max_side: u32,
) -> Result<RgbaImage, String> {
    let image = level_image(texture, role, max_side)?;
    let factor = (max_side / image.width().max(image.height()).max(1)).max(1);
    if factor == 1 {
        return Ok(image);
    }
    Ok(RgbaImage::from_fn(
        image.width() * factor,
        image.height() * factor,
        |x, y| *image.get_pixel(x / factor, y / factor),
    ))
}

/// The decoded level of [`map_image`], at its own size.
fn level_image(
    texture: &TextureData,
    role: TextureRole,
    max_side: u32,
) -> Result<RgbaImage, String> {
    let level = (0..texture.mips.len())
        .find(|&level| {
            let (width, height) = texture.level_extent(level);
            width.max(height) <= max_side
        })
        .unwrap_or(texture.mips.len().saturating_sub(1));
    let decoded = decompress_level(texture, level).map_err(|error| error.to_string())?;
    let (width, height) = (decoded.width(), decoded.height());
    let mut pixels = decoded.into_pixels();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        match role {
            TextureRole::Albedo => {}
            TextureRole::Normal => {
                let x = f32::from(pixel[0]) / 127.5 - 1.0;
                let y = f32::from(pixel[1]) / 127.5 - 1.0;
                let z = (1.0 - x * x - y * y).max(0.0).sqrt();
                pixel[2] = ((z * 0.5 + 0.5) * 255.0).round() as u8;
                pixel[3] = 255;
            }
            _ => pixel[3] = 255,
        }
    }
    RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| format!("a decoded {width}x{height} level has the wrong size"))
}

/// The label of a texture's cell: its role and size (`orm 512 px`), after the material when
/// the model has several (`m1 orm 512 px`, `none` for primitives without material).
pub fn map_label(
    material: Option<usize>,
    several: bool,
    role: TextureRole,
    texture: &TextureData,
) -> String {
    let size = texture.width.max(texture.height);
    match (several, material) {
        (false, _) => format!("{role} {size} px"),
        (true, Some(index)) => format!("m{index} {role} {size} px"),
        (true, None) => format!("none {role} {size} px"),
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::pipeline::{BcFormat, TextureRole, compress_levels};
    use ferro_assets::{ColorSpace, Mips, Rgba8Image};

    use super::{map_image, map_label};

    fn texture(size: u32, rgba: [u8; 4], format: BcFormat) -> ferro_assets::TextureData {
        let image = Rgba8Image::filled(size, size, rgba).expect("valid");
        let chain = image.to_texture(ColorSpace::Linear, Mips::Full);
        let levels: Vec<Rgba8Image> = (0..chain.mips.len())
            .map(|level| {
                let (w, h) = chain.level_extent(level);
                Rgba8Image::new(w, h, chain.mips[level].clone()).expect("level")
            })
            .collect();
        compress_levels(&levels, format, 1)
    }

    #[test]
    fn the_largest_level_that_fits_is_shown() {
        let orm = texture(64, [255, 200, 0, 255], BcFormat::Bc7Linear);
        let cell = map_image(&orm, TextureRole::Orm, 40).expect("decoded");
        assert_eq!(cell.dimensions(), (32, 32));
        let pixel = cell.get_pixel(16, 16).0;
        assert!(
            pixel[0] > 245 && pixel[1].abs_diff(200) < 6 && pixel[2] < 6,
            "{pixel:?}"
        );
        // A small map is enlarged by a whole factor, texel by texel.
        let large = map_image(&orm, TextureRole::Orm, 200).expect("decoded");
        assert_eq!(large.dimensions(), (192, 192), "64 px three times");
        assert_eq!(large.get_pixel(0, 0), large.get_pixel(2, 2));
    }

    #[test]
    fn normal_maps_get_their_z_back() {
        // A flat normal: X and Y at the middle of the range, Z up.
        let normal = texture(8, [128, 128, 0, 0], BcFormat::Bc5);
        let cell = map_image(&normal, TextureRole::Normal, 8).expect("decoded");
        let pixel = cell.get_pixel(3, 3).0;
        assert!(
            pixel[0].abs_diff(128) <= 2 && pixel[1].abs_diff(128) <= 2,
            "{pixel:?}"
        );
        assert!(pixel[2] >= 253 && pixel[3] == 255, "{pixel:?}");
    }

    #[test]
    fn labels_name_the_role_the_size_and_the_material_when_needed() {
        let albedo = texture(16, [9; 4], BcFormat::Bc7Srgb);
        assert_eq!(
            map_label(Some(0), false, TextureRole::Albedo, &albedo),
            "albedo 16 px"
        );
        assert_eq!(
            map_label(Some(2), true, TextureRole::Orm, &albedo),
            "m2 orm 16 px"
        );
        assert_eq!(
            map_label(None, true, TextureRole::Normal, &albedo),
            "none normal 16 px"
        );
    }
}
