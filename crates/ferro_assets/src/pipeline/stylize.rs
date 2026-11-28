//! The `--stylize` pass (design §7, ADR-0033), meant for tileable materials: less
//! high-frequency albedo detail, values compressed toward the mean and the palette, a softer
//! normal map.

use crate::pipeline::config::StylizeSettings;
use crate::pipeline::filter::{Edge, Plane, luminance, pull_toward_palette};
use crate::pipeline::maps::attenuate_normals;
use crate::raster::LinearImage;

/// Stylizes `albedo` (linear RGB) in place. `edge` is [`Edge::Wrap`] for tileable textures;
/// `coverage` limits blurs and statistics to UV islands; `palette` colors are in Oklab.
pub fn stylize_albedo(
    albedo: &mut LinearImage,
    coverage: Option<&Plane>,
    settings: &StylizeSettings,
    palette: &[[f32; 3]],
    edge: Edge,
) {
    let (width, height) = (albedo.width() as usize, albedo.height() as usize);
    let mask = match coverage {
        Some(mask) if mask.values.len() == width * height => mask.clone(),
        _ => Plane::filled(width, height, 1.0),
    };

    if settings.detail > 0.0 {
        let radius = ((width.max(height) as f32 * settings.detail_radius).round() as usize).max(1);
        let blurred: Vec<Plane> = (0..3)
            .map(|channel| {
                let plane = Plane {
                    width,
                    height,
                    values: albedo.pixels().iter().map(|p| p[channel]).collect(),
                };
                plane.masked_blur(&mask, radius, 2, edge, 0.0)
            })
            .collect();
        for (i, pixel) in albedo.pixels_mut().iter_mut().enumerate() {
            if mask.values[i] <= 0.0 {
                continue;
            }
            for (channel, plane) in blurred.iter().enumerate() {
                pixel[channel] += (plane.values[i] - pixel[channel]) * settings.detail;
            }
        }
    }

    let covered: f64 = mask.values.iter().map(|&m| f64::from(m)).sum();
    if settings.contrast < 1.0 && covered > 0.0 {
        let mean = (albedo
            .pixels()
            .iter()
            .zip(&mask.values)
            .map(|(p, m)| f64::from(luminance([p[0], p[1], p[2]]) * m))
            .sum::<f64>()
            / covered) as f32;
        for pixel in albedo.pixels_mut() {
            let lum = luminance([pixel[0], pixel[1], pixel[2]]);
            if lum > 1e-6 {
                let target = mean + (lum - mean) * settings.contrast;
                let factor = target / lum;
                for channel in &mut pixel[..3] {
                    *channel = (*channel * factor).clamp(0.0, 1.0);
                }
            }
        }
    }

    if !palette.is_empty() && settings.palette_pull > 0.0 {
        for pixel in albedo.pixels_mut() {
            let [r, g, b] = pull_toward_palette(
                [pixel[0], pixel[1], pixel[2]],
                palette,
                settings.palette_pull,
            );
            *pixel = [r, g, b, pixel[3]];
        }
    }
}

/// Softens an encoded normal map in place (X and Y scaled by `normal_strength`).
pub fn stylize_normals(normals: &mut LinearImage, settings: &StylizeSettings) {
    if settings.normal_strength < 1.0 {
        attenuate_normals(normals, settings.normal_strength);
    }
}

#[cfg(test)]
mod tests {
    use super::{stylize_albedo, stylize_normals};
    use crate::pipeline::config::StylizeSettings;
    use crate::pipeline::filter::{Edge, luminance, to_oklab};
    use crate::raster::LinearImage;

    fn checker(size: u32) -> LinearImage {
        let pixels = (0..size * size)
            .map(|i| {
                let (x, y) = (i % size, i / size);
                if (x + y) % 2 == 0 {
                    [0.8, 0.6, 0.4, 1.0]
                } else {
                    [0.2, 0.15, 0.1, 1.0]
                }
            })
            .collect();
        LinearImage::new(size, size, pixels).expect("valid")
    }

    fn spread(image: &LinearImage) -> f32 {
        let lums: Vec<f32> = image
            .pixels()
            .iter()
            .map(|p| luminance([p[0], p[1], p[2]]))
            .collect();
        let max = lums.iter().copied().fold(f32::MIN, f32::max);
        let min = lums.iter().copied().fold(f32::MAX, f32::min);
        max - min
    }

    #[test]
    fn high_frequency_detail_and_contrast_drop() {
        let original = checker(32);
        let mut stylized = original.clone();
        stylize_albedo(
            &mut stylized,
            None,
            &StylizeSettings::default(),
            &[],
            Edge::Wrap,
        );
        assert!(spread(&stylized) < 0.5 * spread(&original));
        // A checker wraps seamlessly, so wrapping keeps every texel alike in brightness.
        let corner = stylized.pixel(0, 0).expect("in");
        let center = stylized.pixel(16, 16).expect("in");
        assert!(
            (corner[0] - center[0]).abs() < 1e-5,
            "{corner:?} vs {center:?}"
        );
    }

    #[test]
    fn palette_and_normals() {
        let mut albedo = checker(8);
        let palette = [to_oklab([0.3, 0.5, 0.3])];
        let settings = StylizeSettings {
            detail: 0.0,
            contrast: 1.0,
            palette_pull: 1.0,
            ..StylizeSettings::default()
        };
        stylize_albedo(&mut albedo, None, &settings, &palette, Edge::Clamp);
        let pixel = albedo.pixel(3, 5).expect("in");
        assert!(
            (pixel[1] - 0.5).abs() < 1e-3,
            "pulled all the way: {pixel:?}"
        );

        let mut normals = LinearImage::new(1, 1, vec![[1.0, 0.5, 0.5, 1.0]]).expect("valid"); // +X
        stylize_normals(&mut normals, &StylizeSettings::default());
        let n = normals.pixel(0, 0).expect("in");
        assert!(n[0] < 1.0 && n[2] > 0.5, "tilted less: {n:?}");
    }
}
