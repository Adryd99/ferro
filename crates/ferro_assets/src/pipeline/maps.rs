//! Texture maps of the pipeline (ADR-0033): mip chains for color, data and normal maps, ORM
//! packing, and the raw float maps that Blender's bake writes.

use crate::color::ColorSpace;
use crate::pipeline::compress::{BcFormat, compress_levels};
use crate::raster::{LinearImage, Rgba8Image};
use crate::texture::TextureData;

/// The flat tangent-space normal, encoded (`n * 0.5 + 0.5`).
pub const FLAT_NORMAL: [f32; 4] = [0.5, 0.5, 1.0, 1.0];

/// Every mip level of a color or data image, filtered in linear light and encoded in `space`.
pub fn color_levels(image: &LinearImage, space: ColorSpace) -> Vec<Rgba8Image> {
    let mut levels = vec![image.to_rgba8(space)];
    let mut current = image.next_mip();
    while let Some(level) = current {
        levels.push(level.to_rgba8(space));
        current = level.next_mip();
    }
    levels
}

/// Every mip level of an encoded normal map: decoded to vectors, averaged and renormalized at
/// each level, encoded again (`n * 0.5 + 0.5`, linear 8 bit, alpha 255).
pub fn normal_levels(image: &LinearImage) -> Vec<Rgba8Image> {
    let mut vectors = decode_normals(image);
    let mut levels = vec![encode_normals(&vectors)];
    while let Some(next) = vectors.next_mip() {
        vectors = next;
        renormalize(&mut vectors);
        levels.push(encode_normals(&vectors));
    }
    levels
}

/// The block-compressed texture of a mip chain.
pub fn encode(levels: &[Rgba8Image], format: BcFormat, threads: usize) -> TextureData {
    compress_levels(levels, format, threads)
}

/// Normal vectors (`2c - 1`, unit length) of an encoded normal map; zero vectors become +Z.
fn decode_normals(image: &LinearImage) -> LinearImage {
    let mut vectors = image.clone();
    for pixel in vectors.pixels_mut() {
        *pixel = [
            pixel[0] * 2.0 - 1.0,
            pixel[1] * 2.0 - 1.0,
            pixel[2] * 2.0 - 1.0,
            1.0,
        ];
    }
    renormalize(&mut vectors);
    vectors
}

fn renormalize(vectors: &mut LinearImage) {
    for pixel in vectors.pixels_mut() {
        let length = (pixel[0] * pixel[0] + pixel[1] * pixel[1] + pixel[2] * pixel[2]).sqrt();
        *pixel = if length > 1e-6 && length.is_finite() {
            [pixel[0] / length, pixel[1] / length, pixel[2] / length, 1.0]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
    }
}

fn encode_normals(vectors: &LinearImage) -> Rgba8Image {
    let mut encoded = vectors.clone();
    for pixel in encoded.pixels_mut() {
        *pixel = [
            pixel[0] * 0.5 + 0.5,
            pixel[1] * 0.5 + 0.5,
            pixel[2] * 0.5 + 0.5,
            1.0,
        ];
    }
    encoded.to_rgba8(ColorSpace::Linear)
}

/// Moves an encoded normal map toward the flat normal: `normalize(lerp(+Z, n, strength))`, so
/// X and Y shrink by `strength` before renormalizing, even for normals with no Z (ADR-0033).
pub fn attenuate_normals(image: &mut LinearImage, strength: f32) {
    for pixel in image.pixels_mut() {
        let x = (pixel[0] * 2.0 - 1.0) * strength;
        let y = (pixel[1] * 2.0 - 1.0) * strength;
        let z = 1.0 - strength + (pixel[2] * 2.0 - 1.0) * strength;
        let length = (x * x + y * y + z * z).sqrt();
        let [x, y, z] = if length > 1e-6 {
            [x / length, y / length, z / length]
        } else {
            [0.0, 0.0, 1.0]
        };
        *pixel = [x * 0.5 + 0.5, y * 0.5 + 0.5, z * 0.5 + 0.5, 1.0];
    }
}

/// Applies a glTF `normalTexture.scale` to an encoded normal map:
/// `normalize((2c - 1) * (scale, scale, 1))`, as glTF 2.0 defines it. 1 changes nothing.
pub fn scale_normals(image: &mut LinearImage, scale: f32) {
    if scale == 1.0 {
        return;
    }
    for pixel in image.pixels_mut() {
        let x = (pixel[0] * 2.0 - 1.0) * scale;
        let y = (pixel[1] * 2.0 - 1.0) * scale;
        let z = pixel[2] * 2.0 - 1.0;
        let length = (x * x + y * y + z * z).sqrt();
        let [x, y, z] = if length > 1e-6 && length.is_finite() {
            [x / length, y / length, z / length]
        } else {
            [0.0, 0.0, 1.0]
        };
        *pixel = [x * 0.5 + 0.5, y * 0.5 + 0.5, z * 0.5 + 0.5, 1.0];
    }
}

/// Applies a glTF `occlusionTexture.strength` to an occlusion map (red channel):
/// `1 + strength * (ao - 1)`, as glTF 2.0 defines it. 1 changes nothing.
pub fn apply_occlusion_strength(image: &mut LinearImage, strength: f32) {
    if strength == 1.0 {
        return;
    }
    for pixel in image.pixels_mut() {
        pixel[0] = 1.0 + strength * (pixel[0] - 1.0);
    }
}

/// Converts a DirectX normal map (+Y down the image) to the OpenGL convention.
pub fn flip_green(image: &mut LinearImage) {
    for pixel in image.pixels_mut() {
        pixel[1] = 1.0 - pixel[1];
    }
}

/// Inputs of an ORM map, each already at the output size; absent inputs are 1.
#[derive(Debug, Clone, Copy, Default)]
pub struct OrmSources<'a> {
    /// Baked ambient occlusion (red channel).
    pub baked_ao: Option<&'a LinearImage>,
    /// The source's occlusion texture (red channel).
    pub occlusion: Option<&'a LinearImage>,
    /// Roughness (green) and metallic (blue), as in glTF's metallic-roughness texture.
    pub metallic_roughness: Option<&'a LinearImage>,
    /// Roughness alone (red channel), for material sets with separate maps.
    pub roughness: Option<&'a LinearImage>,
    /// Metallic alone (red channel), for material sets with separate maps.
    pub metallic: Option<&'a LinearImage>,
}

impl OrmSources<'_> {
    /// True if no input is present (no ORM map is needed).
    pub fn is_empty(&self) -> bool {
        self.baked_ao.is_none()
            && self.occlusion.is_none()
            && self.metallic_roughness.is_none()
            && self.roughness.is_none()
            && self.metallic.is_none()
    }
}

/// R occlusion (baked AO × source occlusion), G roughness, B metallic, A 1, at `size` × `size`.
pub fn pack_orm(size: u32, sources: &OrmSources<'_>) -> LinearImage {
    let size = size.max(1);
    let count = size as usize * size as usize;
    let channel = |image: Option<&LinearImage>, channel: usize, i: usize| {
        image
            .and_then(|image| image.pixels().get(i))
            .map_or(1.0, |pixel| pixel[channel])
    };
    let pixels = (0..count)
        .map(|i| {
            let occlusion = channel(sources.baked_ao, 0, i) * channel(sources.occlusion, 0, i);
            let roughness = match sources.roughness {
                Some(image) => channel(Some(image), 0, i),
                None => channel(sources.metallic_roughness, 1, i),
            };
            let metallic = match sources.metallic {
                Some(image) => channel(Some(image), 0, i),
                None => channel(sources.metallic_roughness, 2, i),
            };
            [occlusion, roughness, metallic, 1.0]
        })
        .collect();
    LinearImage::new(size, size, pixels).expect("size * size pixels were generated for size x size")
}

/// Parses a raw map written by `bake.py`: little-endian `f32` RGBA, rows from the top.
pub fn read_raw_map(bytes: &[u8], width: u32, height: u32) -> Result<LinearImage, String> {
    let expected = width as usize * height as usize * 16;
    if bytes.len() != expected {
        return Err(format!(
            "has {} bytes, expected {expected} for {width}x{height} RGBA float texels",
            bytes.len()
        ));
    }
    let pixels = bytes
        .as_chunks::<16>()
        .0
        .iter()
        .map(|texel| {
            let value = |i: usize| {
                let v = f32::from_le_bytes([
                    texel[4 * i],
                    texel[4 * i + 1],
                    texel[4 * i + 2],
                    texel[4 * i + 3],
                ]);
                if v.is_finite() { v } else { 0.0 }
            };
            [value(0), value(1), value(2), value(3)]
        })
        .collect();
    LinearImage::new(width, height, pixels).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        FLAT_NORMAL, OrmSources, apply_occlusion_strength, attenuate_normals, color_levels,
        flip_green, normal_levels, pack_orm, read_raw_map, scale_normals,
    };
    use crate::color::ColorSpace;
    use crate::raster::LinearImage;

    fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [f32; 4]) -> LinearImage {
        let pixels = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| pixel(x, y))
            .collect();
        LinearImage::new(width, height, pixels).expect("valid")
    }

    #[test]
    fn color_chains_reach_one_texel() {
        let levels = color_levels(&image(8, 2, |_, _| [0.5, 0.5, 0.5, 1.0]), ColorSpace::Srgb);
        let sizes: Vec<(u32, u32)> = levels.iter().map(|l| (l.width(), l.height())).collect();
        assert_eq!(sizes, [(8, 2), (4, 1), (2, 1), (1, 1)]);
        assert_eq!(levels[3].pixels(), [188, 188, 188, 255]);
    }

    #[test]
    fn normal_mips_are_renormalized() {
        // Left half tilted to +X, right half to -X: the average points straight out (+Z),
        // with unit length instead of the shorter plain average.
        let tilt = 0.6f32;
        let normals = image(2, 2, |x, _| {
            let nx = if x == 0 { tilt } else { -tilt };
            [nx * 0.5 + 0.5, 0.5, 0.8 * 0.5 + 0.5, 1.0]
        });
        let levels = normal_levels(&normals);
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[1].pixels(), [128, 128, 255, 255], "unit +Z");
        assert_eq!(levels[0].pixels()[0], 204, "0.6 * 0.5 + 0.5 = 0.8");
    }

    #[test]
    fn attenuation_and_green_flip() {
        let mut normals = image(1, 1, |_, _| [0.8, 0.5, 0.9, 1.0]);
        attenuate_normals(&mut normals, 0.0);
        assert_eq!(normals.pixel(0, 0), Some(FLAT_NORMAL));
        let mut dx = image(1, 1, |_, _| [0.5, 0.2, 1.0, 1.0]);
        flip_green(&mut dx);
        assert_eq!(dx.pixel(0, 0), Some([0.5, 0.8, 1.0, 1.0]));
    }

    #[test]
    fn gltf_normal_scale_and_occlusion_strength_reach_the_texels() {
        // (0.6, 0, 0.8) scaled by 0.5: normalize(0.3, 0, 0.8).
        let tilted = [0.8, 0.5, 0.9, 1.0];
        let mut normals = image(1, 1, |_, _| tilted);
        scale_normals(&mut normals, 0.5);
        let n = normals.pixel(0, 0).expect("in");
        let length = (0.3f32 * 0.3 + 0.8 * 0.8).sqrt();
        assert!((n[0] - (0.3 / length * 0.5 + 0.5)).abs() < 1e-6, "{n:?}");
        assert!((n[2] - (0.8 / length * 0.5 + 0.5)).abs() < 1e-6, "{n:?}");
        let mut flat = image(1, 1, |_, _| tilted);
        scale_normals(&mut flat, 0.0);
        assert_eq!(flat.pixel(0, 0), Some(FLAT_NORMAL));
        let mut kept = image(1, 1, |_, _| tilted);
        scale_normals(&mut kept, 1.0);
        assert_eq!(kept.pixel(0, 0), Some(tilted), "scale 1 is exact");

        let mut ao = image(1, 1, |_, _| [0.4, 0.4, 0.4, 1.0]);
        apply_occlusion_strength(&mut ao, 0.5);
        let red = ao.pixel(0, 0).expect("in")[0];
        assert!((red - 0.7).abs() < 1e-6, "1 + 0.5 * (0.4 - 1) = {red}");
        apply_occlusion_strength(&mut ao, 0.0);
        assert_eq!(
            ao.pixel(0, 0).expect("in")[0],
            1.0,
            "strength 0: no occlusion"
        );
    }

    #[test]
    fn orm_packs_occlusion_roughness_metallic() {
        let ao = image(2, 2, |_, _| [0.5, 0.5, 0.5, 1.0]);
        let occlusion = image(2, 2, |_, _| [0.5, 0.0, 0.0, 1.0]);
        let mr = image(2, 2, |_, _| [0.0, 0.7, 0.2, 1.0]);
        let packed = pack_orm(
            2,
            &OrmSources {
                baked_ao: Some(&ao),
                occlusion: Some(&occlusion),
                metallic_roughness: Some(&mr),
                ..OrmSources::default()
            },
        );
        assert_eq!(packed.pixel(1, 1), Some([0.25, 0.7, 0.2, 1.0]));
        let roughness = image(2, 2, |_, _| [0.3, 0.0, 0.0, 1.0]);
        let separate = pack_orm(
            2,
            &OrmSources {
                roughness: Some(&roughness),
                ..OrmSources::default()
            },
        );
        assert_eq!(separate.pixel(0, 0), Some([1.0, 0.3, 1.0, 1.0]));
        assert!(OrmSources::default().is_empty());
    }

    #[test]
    fn raw_maps_parse_little_endian_floats() {
        let values = [0.25f32, 0.5, f32::NAN, 1.0];
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let map = read_raw_map(&bytes, 1, 1).expect("parse");
        assert_eq!(
            map.pixel(0, 0),
            Some([0.25, 0.5, 0.0, 1.0]),
            "NaN becomes 0"
        );
        assert!(read_raw_map(&bytes, 2, 1).is_err());
    }
}
