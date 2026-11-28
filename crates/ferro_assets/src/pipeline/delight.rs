//! Step 4 of a model import (design §7, ADR-0033): approximate removal of the lighting painted
//! into an albedo. A heuristic: divide by the baked AO, flatten the low-frequency luminance,
//! pull the colors toward the palette. Check the result with the albedo debug view.

use crate::pipeline::config::DelightSettings;
use crate::pipeline::filter::{Edge, Plane, luminance, pull_toward_palette};
use crate::raster::LinearImage;

/// Lowest divisor of the AO division, so deep cavities do not blow up.
const MIN_AO_DIVISOR: f32 = 0.25;
/// Range of the low-frequency gain.
const GAIN_RANGE: (f32, f32) = (0.5, 2.0);

/// Delights `albedo` (linear RGB) in place. `ao` is the baked occlusion at the same size (red
/// channel), `coverage` the texels inside UV islands (statistics and blurs ignore the rest),
/// `palette` colors in Oklab.
pub fn delight(
    albedo: &mut LinearImage,
    ao: Option<&LinearImage>,
    coverage: Option<&Plane>,
    settings: &DelightSettings,
    palette: &[[f32; 3]],
) {
    let (width, height) = (albedo.width() as usize, albedo.height() as usize);
    if let Some(ao) = ao.filter(|ao| ao.pixels().len() == albedo.pixels().len()) {
        for (pixel, occlusion) in albedo.pixels_mut().iter_mut().zip(ao.pixels()) {
            let ao = occlusion[0].clamp(0.0, 1.0);
            let divisor = (1.0 + (ao - 1.0) * settings.ao).max(MIN_AO_DIVISOR);
            for channel in &mut pixel[..3] {
                *channel = (*channel / divisor).clamp(0.0, 1.0);
            }
        }
    }

    if settings.flatten > 0.0 {
        let mask = match coverage {
            Some(mask) if mask.values.len() == width * height => mask.clone(),
            _ => Plane::filled(width, height, 1.0),
        };
        let lum = Plane {
            width,
            height,
            values: albedo
                .pixels()
                .iter()
                .map(|p| luminance([p[0], p[1], p[2]]))
                .collect(),
        };
        let covered: f64 = mask.values.iter().map(|&m| f64::from(m)).sum();
        if covered > 0.0 {
            let mean = (lum
                .values
                .iter()
                .zip(&mask.values)
                .map(|(l, m)| f64::from(l * m))
                .sum::<f64>()
                / covered) as f32;
            let radius =
                ((width.max(height) as f32 * settings.flatten_radius).round() as usize).max(1);
            let low = lum.masked_blur(&mask, radius, 3, Edge::Clamp, mean);
            for (pixel, low) in albedo.pixels_mut().iter_mut().zip(&low.values) {
                let gain = libm::powf(mean / low.max(1e-4), settings.flatten)
                    .clamp(GAIN_RANGE.0, GAIN_RANGE.1);
                for channel in &mut pixel[..3] {
                    *channel = (*channel * gain).clamp(0.0, 1.0);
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

#[cfg(test)]
mod tests {
    use super::delight;
    use crate::pipeline::config::DelightSettings;
    use crate::pipeline::filter::{luminance, to_oklab};
    use crate::raster::LinearImage;

    fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [f32; 4]) -> LinearImage {
        let pixels = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| pixel(x, y))
            .collect();
        LinearImage::new(width, height, pixels).expect("valid")
    }

    fn lum(image: &LinearImage, x: u32, y: u32) -> f32 {
        let p = image.pixel(x, y).expect("inside");
        luminance([p[0], p[1], p[2]])
    }

    #[test]
    fn ao_division_brightens_cavities() {
        let mut albedo = image(4, 4, |_, _| [0.2, 0.2, 0.2, 1.0]);
        let ao = image(4, 4, |x, _| if x < 2 { [0.5; 4] } else { [1.0; 4] });
        let settings = DelightSettings {
            flatten: 0.0,
            ..DelightSettings::default()
        };
        delight(&mut albedo, Some(&ao), None, &settings, &[]);
        // Divisor 1 + (0.5 - 1) * 0.7 = 0.65.
        assert!((albedo.pixel(0, 0).expect("in")[0] - 0.2 / 0.65).abs() < 1e-6);
        assert_eq!(
            albedo.pixel(3, 3).expect("in")[0],
            0.2,
            "unoccluded texels stay"
        );
    }

    #[test]
    fn painted_gradients_are_flattened() {
        // Lighting painted as a top-to-bottom gradient over a flat color.
        let mut albedo = image(32, 32, |_, y| {
            let light = 0.4 + 0.6 * (31 - y) as f32 / 31.0;
            [0.5 * light, 0.4 * light, 0.3 * light, 1.0]
        });
        let before = lum(&albedo, 16, 0) / lum(&albedo, 16, 31);
        let settings = DelightSettings {
            flatten: 1.0,
            ..DelightSettings::default()
        };
        delight(&mut albedo, None, None, &settings, &[]);
        let after = lum(&albedo, 16, 0) / lum(&albedo, 16, 31);
        assert!(after < before * 0.8, "contrast {before} -> {after}");
        let pixel = albedo.pixel(16, 16).expect("in");
        assert!(
            (pixel[0] / pixel[2] - 0.5 / 0.3).abs() < 1e-3,
            "hue is kept"
        );
    }

    #[test]
    fn colors_move_toward_the_palette() {
        let mut albedo = image(2, 2, |_, _| [0.6, 0.3, 0.3, 0.5]);
        let palette = [to_oklab([0.8, 0.1, 0.1])];
        let settings = DelightSettings {
            flatten: 0.0,
            palette_pull: 0.5,
            ..DelightSettings::default()
        };
        delight(&mut albedo, None, None, &settings, &palette);
        let pixel = albedo.pixel(0, 0).expect("in");
        assert!(pixel[0] > 0.6 && pixel[1] < 0.3, "{pixel:?}");
        assert_eq!(pixel[3], 0.5, "alpha untouched");
    }

    #[test]
    fn delighting_is_deterministic() {
        let make = || image(16, 8, |x, y| [x as f32 / 16.0, y as f32 / 8.0, 0.5, 1.0]);
        let ao = image(16, 8, |x, _| [0.5 + x as f32 / 32.0; 4]);
        let palette = [to_oklab([0.5, 0.5, 0.5])];
        let (mut a, mut b) = (make(), make());
        delight(
            &mut a,
            Some(&ao),
            None,
            &DelightSettings::default(),
            &palette,
        );
        delight(
            &mut b,
            Some(&ao),
            None,
            &DelightSettings::default(),
            &palette,
        );
        assert_eq!(a, b);
    }
}
