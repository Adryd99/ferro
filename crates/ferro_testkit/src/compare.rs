//! Perceptual comparison of RGBA8 images (design §9, ADR-0070).
//!
//! Each pixel pair is converted from sRGB to CIELAB (D65) and compared with the CIE76 ΔE
//! (Euclidean distance in Lab; about 2.3 is one just noticeable difference). Alpha is handled
//! by compositing both pixels over black and over white and keeping the larger ΔE: fully
//! transparent pixels compare equal whatever their color, every visible alpha change counts.
//! A pixel *differs* when its ΔE exceeds [`ImageTolerance::max_delta_e`]; the images match when
//! the fraction of differing pixels is at most [`ImageTolerance::max_differing_ratio`].

use image::{Rgba, RgbaImage};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Brightness of the dimmed reference in the diff image.
const DIFF_DIM: f64 = 0.4;
/// Diff image color of pixels above the tolerance.
const DIFF_FAIL: Rgba<u8> = Rgba([255, 0, 0, 255]);
/// Diff image color of pixels that changed but stay within the tolerance.
const DIFF_CHANGED: Rgba<u8> = Rgba([230, 160, 0, 255]);

/// How different two images may be and still match.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ImageTolerance {
    /// Largest CIE76 ΔE at which a pixel still counts as equal (2.3 ≈ just noticeable).
    pub max_delta_e: f32,
    /// Largest fraction (0..=1) of pixels allowed above `max_delta_e` (0.0001 = 0.01 %).
    pub max_differing_ratio: f64,
}

impl ImageTolerance {
    /// Default golden tolerance (ADR-0070): ΔE 2.3, at most 0.01 % of the pixels.
    pub const DEFAULT: Self = Self {
        max_delta_e: 2.3,
        max_differing_ratio: 0.0001,
    };

    /// No tolerance: any visible change fails (fully transparent pixels still compare equal
    /// whatever their color, see the module docs).
    pub const EXACT: Self = Self {
        max_delta_e: 0.0,
        max_differing_ratio: 0.0,
    };

    /// Checks that both limits are finite and in range.
    pub fn validate(&self) -> Result<(), CompareError> {
        if !(self.max_delta_e.is_finite() && self.max_delta_e >= 0.0) {
            return Err(CompareError::InvalidTolerance(format!(
                "max_delta_e must be a finite number >= 0, found {}",
                self.max_delta_e
            )));
        }
        if !(0.0..=1.0).contains(&self.max_differing_ratio) {
            return Err(CompareError::InvalidTolerance(format!(
                "max_differing_ratio must be between 0 and 1, found {}",
                self.max_differing_ratio
            )));
        }
        Ok(())
    }
}

impl Default for ImageTolerance {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A rectangle of pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PixelRect {
    /// Left column.
    pub x: u32,
    /// Top row.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Outcome of comparing two images of the same size (serialized in golden reports).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ImageComparison {
    /// Width of both images.
    pub width: u32,
    /// Height of both images.
    pub height: u32,
    /// Pixels with any difference (ΔE > 0).
    pub changed_pixels: u64,
    /// Pixels whose ΔE exceeds the tolerance.
    pub differing_pixels: u64,
    /// `differing_pixels` divided by the number of pixels (0 for empty images).
    pub differing_ratio: f64,
    /// Largest ΔE found.
    pub max_delta_e: f32,
    /// Smallest rectangle containing every differing pixel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub differing_bounds: Option<PixelRect>,
    /// Limits the comparison was made with.
    pub tolerance: ImageTolerance,
    /// True when `differing_ratio <= tolerance.max_differing_ratio`.
    pub passed: bool,
}

/// Result of [`compare_images`]: the numbers and the diff image.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// Serializable summary.
    pub result: ImageComparison,
    /// Grayscale copy of the expected image dimmed to 40 %, with differing pixels in red and
    /// changed pixels within the tolerance in amber.
    pub diff: RgbaImage,
}

/// Why two images could not be compared.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CompareError {
    /// The images have different dimensions.
    #[error(
        "image sizes differ: expected {}x{}, actual {}x{}",
        expected[0],
        expected[1],
        actual[0],
        actual[1]
    )]
    SizeMismatch {
        /// Width and height of the expected image.
        expected: [u32; 2],
        /// Width and height of the actual image.
        actual: [u32; 2],
    },
    /// The tolerance is out of range.
    #[error("invalid tolerance: {0}")]
    InvalidTolerance(String),
}

/// Compares `actual` against `expected` and builds the diff image.
pub fn compare_images(
    expected: &RgbaImage,
    actual: &RgbaImage,
    tolerance: &ImageTolerance,
) -> Result<Comparison, CompareError> {
    tolerance.validate()?;
    if expected.dimensions() != actual.dimensions() {
        let (ew, eh) = expected.dimensions();
        let (aw, ah) = actual.dimensions();
        return Err(CompareError::SizeMismatch {
            expected: [ew, eh],
            actual: [aw, ah],
        });
    }
    let (width, height) = expected.dimensions();
    let lut = srgb_to_linear_table();
    let threshold = f64::from(tolerance.max_delta_e);
    let mut diff = RgbaImage::new(width, height);
    let mut changed = 0_u64;
    let mut differing = 0_u64;
    let mut max_delta = 0.0_f64;
    let mut bounds = Bounds::default();
    for (x, y, out) in diff.enumerate_pixels_mut() {
        let e = expected.get_pixel(x, y).0;
        let a = actual.get_pixel(x, y).0;
        let delta = pixel_delta_e(e, a, &lut);
        *out = if delta > threshold {
            differing += 1;
            bounds.include(x, y);
            DIFF_FAIL
        } else if delta > 0.0 {
            DIFF_CHANGED
        } else {
            dimmed_gray(e)
        };
        if delta > 0.0 {
            changed += 1;
        }
        max_delta = max_delta.max(delta);
    }
    let total = u64::from(width) * u64::from(height);
    let differing_ratio = if total == 0 {
        0.0
    } else {
        differing as f64 / total as f64
    };
    let result = ImageComparison {
        width,
        height,
        changed_pixels: changed,
        differing_pixels: differing,
        differing_ratio,
        max_delta_e: max_delta as f32,
        differing_bounds: bounds.rect(),
        tolerance: *tolerance,
        passed: differing_ratio <= tolerance.max_differing_ratio,
    };
    Ok(Comparison { result, diff })
}

/// CIE76 ΔE between two RGBA8 pixels (alpha composited over black and white, see module docs).
pub fn delta_e(expected: Rgba<u8>, actual: Rgba<u8>) -> f32 {
    pixel_delta_e(expected.0, actual.0, &srgb_to_linear_table()) as f32
}

fn pixel_delta_e(e: [u8; 4], a: [u8; 4], lut: &[f64; 256]) -> f64 {
    if e == a {
        return 0.0;
    }
    let over_black = distance(lab(e, 0.0, lut), lab(a, 0.0, lut));
    if e[3] == u8::MAX && a[3] == u8::MAX {
        return over_black; // Opaque: the background does not matter.
    }
    over_black.max(distance(lab(e, 1.0, lut), lab(a, 1.0, lut)))
}

/// The sRGB decoding curve for every byte value.
fn srgb_to_linear_table() -> [f64; 256] {
    let mut table = [0.0; 256];
    for (byte, value) in table.iter_mut().enumerate() {
        let c = byte as f64 / 255.0;
        *value = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        };
    }
    table
}

/// CIELAB of `pixel` composited over a gray `background` (0 = black, 1 = white, linear).
fn lab(pixel: [u8; 4], background: f64, lut: &[f64; 256]) -> [f64; 3] {
    let alpha = f64::from(pixel[3]) / 255.0;
    let channel = |i: usize| lut[usize::from(pixel[i])] * alpha + background * (1.0 - alpha);
    let (r, g, b) = (channel(0), channel(1), channel(2));
    // Linear sRGB to XYZ (D65), normalized by the reference white.
    let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b;
    let z = (0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b) / 1.088_83;
    let (fx, fy, fz) = (lab_f(x), lab_f(y), lab_f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn lab_f(t: f64) -> f64 {
    const DELTA: f64 = 6.0 / 29.0;
    if t > DELTA * DELTA * DELTA {
        t.cbrt()
    } else {
        t / (3.0 * DELTA * DELTA) + 4.0 / 29.0
    }
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (dl, da, db) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (dl * dl + da * da + db * db).sqrt()
}

/// Gray level of `pixel` (Rec. 709 weights on the encoded values), dimmed for the diff image.
fn dimmed_gray(pixel: [u8; 4]) -> Rgba<u8> {
    let alpha = f64::from(pixel[3]) / 255.0;
    let luma =
        0.2126 * f64::from(pixel[0]) + 0.7152 * f64::from(pixel[1]) + 0.0722 * f64::from(pixel[2]);
    let level = (luma * alpha * DIFF_DIM).round().clamp(0.0, 255.0) as u8;
    Rgba([level, level, level, u8::MAX])
}

/// Running bounding box of differing pixels.
#[derive(Default)]
struct Bounds(Option<[u32; 4]>);

impl Bounds {
    fn include(&mut self, x: u32, y: u32) {
        self.0 = Some(match self.0 {
            None => [x, y, x, y],
            Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
        });
    }

    fn rect(&self) -> Option<PixelRect> {
        self.0.map(|[x0, y0, x1, y1]| PixelRect {
            x: x0,
            y: y0,
            width: x1 - x0 + 1,
            height: y1 - y0 + 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::{
        CompareError, DIFF_CHANGED, DIFF_FAIL, ImageTolerance, PixelRect, compare_images, delta_e,
    };

    fn solid(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(color))
    }

    #[test]
    fn delta_e_matches_reference_values() {
        // Black against white is the full lightness range.
        let d = delta_e(Rgba([0, 0, 0, 255]), Rgba([255, 255, 255, 255]));
        assert!((d - 100.0).abs() < 0.01, "{d}");
        // sRGB red is L*a*b* (53.24, 80.09, 67.20): its distance from black.
        let red = delta_e(Rgba([0, 0, 0, 255]), Rgba([255, 0, 0, 255]));
        let expected = (53.24_f32.powi(2) + 80.09_f32.powi(2) + 67.20_f32.powi(2)).sqrt();
        assert!((red - expected).abs() < 0.05, "{red} vs {expected}");
        // One step of mid gray is far below one just noticeable difference.
        let step = delta_e(Rgba([128, 128, 128, 255]), Rgba([129, 129, 129, 255]));
        assert!(step > 0.0 && step < 0.5, "{step}");
        assert_eq!(delta_e(Rgba([9, 8, 7, 255]), Rgba([9, 8, 7, 255])), 0.0);
    }

    #[test]
    fn alpha_is_compared_through_compositing() {
        // Invisible pixels are equal whatever their color.
        assert_eq!(delta_e(Rgba([255, 0, 0, 0]), Rgba([0, 255, 0, 0])), 0.0);
        // Half-transparent white over black looks like opaque mid gray, but not over white.
        let gray = delta_e(Rgba([188, 188, 188, 255]), Rgba([255, 255, 255, 128]));
        assert!(gray > 20.0, "{gray}");
        // Losing opacity is a visible change.
        let faded = delta_e(Rgba([255, 0, 0, 255]), Rgba([255, 0, 0, 128]));
        assert!(faded > 20.0, "{faded}");
    }

    #[test]
    fn identical_images_pass_with_zero_delta() {
        let image = RgbaImage::from_fn(8, 4, |x, y| Rgba([x as u8 * 30, y as u8 * 60, 90, 255]));
        let cmp = compare_images(&image, &image, &ImageTolerance::EXACT).expect("same size");
        assert!(cmp.result.passed);
        assert_eq!(cmp.result.changed_pixels, 0);
        assert_eq!(cmp.result.differing_pixels, 0);
        assert_eq!(cmp.result.max_delta_e, 0.0);
        assert_eq!(cmp.result.differing_bounds, None);
        // The diff image is a dimmed gray copy.
        let p = cmp.diff.get_pixel(7, 3).0;
        assert!(
            p[0] == p[1] && p[1] == p[2] && p[3] == 255 && p[0] < 103,
            "{p:?}"
        );
    }

    #[test]
    fn exact_fails_on_any_visible_change_only() {
        let clear_red = solid(2, 2, [255, 0, 0, 0]);
        let clear_blue = solid(2, 2, [0, 0, 255, 0]);
        let cmp =
            compare_images(&clear_red, &clear_blue, &ImageTolerance::EXACT).expect("same size");
        assert!(cmp.result.passed);
        assert_eq!(cmp.result.changed_pixels, 0);
        let gray = solid(2, 2, [100, 100, 100, 255]);
        let mut nudged = gray.clone();
        nudged.put_pixel(1, 1, Rgba([100, 100, 101, 255]));
        let cmp = compare_images(&gray, &nudged, &ImageTolerance::EXACT).expect("same size");
        assert!(!cmp.result.passed);
        assert_eq!(cmp.result.differing_pixels, 1);
    }

    #[test]
    fn small_changes_within_tolerance_pass_and_show_as_changed() {
        let expected = solid(10, 10, [100, 100, 100, 255]);
        let mut actual = expected.clone();
        actual.put_pixel(3, 4, Rgba([101, 100, 100, 255]));
        let cmp = compare_images(&expected, &actual, &ImageTolerance::DEFAULT).expect("same size");
        assert!(cmp.result.passed);
        assert_eq!(cmp.result.changed_pixels, 1);
        assert_eq!(cmp.result.differing_pixels, 0);
        assert_eq!(*cmp.diff.get_pixel(3, 4), DIFF_CHANGED);
    }

    #[test]
    fn ratio_limit_decides_and_bounds_cover_the_differences() {
        let expected = solid(100, 100, [20, 40, 60, 255]);
        let mut actual = expected.clone();
        for (x, y) in [(10, 20), (30, 5), (12, 70)] {
            actual.put_pixel(x, y, Rgba([255, 255, 255, 255]));
        }
        let tolerance = ImageTolerance {
            max_delta_e: 2.3,
            max_differing_ratio: 0.0002, // 2 of 10 000 pixels
        };
        let cmp = compare_images(&expected, &actual, &tolerance).expect("same size");
        let r = &cmp.result;
        assert!(!r.passed);
        assert_eq!(r.differing_pixels, 3);
        assert!((r.differing_ratio - 0.0003).abs() < 1e-12);
        assert!(r.max_delta_e > 50.0);
        assert_eq!(
            r.differing_bounds,
            Some(PixelRect {
                x: 10,
                y: 5,
                width: 21,
                height: 66
            })
        );
        assert_eq!(*cmp.diff.get_pixel(30, 5), DIFF_FAIL);
        let looser = ImageTolerance {
            max_differing_ratio: 0.0003,
            ..tolerance
        };
        assert!(
            compare_images(&expected, &actual, &looser)
                .expect("same size")
                .result
                .passed
        );
    }

    #[test]
    fn size_mismatch_and_bad_tolerance_are_errors() {
        let err = compare_images(
            &solid(4, 4, [0; 4]),
            &solid(4, 5, [0; 4]),
            &ImageTolerance::DEFAULT,
        )
        .expect_err("different sizes");
        assert_eq!(
            err,
            CompareError::SizeMismatch {
                expected: [4, 4],
                actual: [4, 5]
            }
        );
        assert_eq!(
            err.to_string(),
            "image sizes differ: expected 4x4, actual 4x5"
        );
        let bad = ImageTolerance {
            max_delta_e: -1.0,
            ..ImageTolerance::DEFAULT
        };
        let image = solid(1, 1, [0; 4]);
        assert!(matches!(
            compare_images(&image, &image, &bad),
            Err(CompareError::InvalidTolerance(_))
        ));
        let bad_ratio = ImageTolerance {
            max_differing_ratio: 1.5,
            ..ImageTolerance::DEFAULT
        };
        assert!(bad_ratio.validate().is_err());
    }

    #[test]
    fn empty_images_match() {
        let empty = RgbaImage::new(0, 0);
        let cmp = compare_images(&empty, &empty, &ImageTolerance::EXACT).expect("same size");
        assert!(cmp.result.passed);
        assert_eq!(cmp.result.differing_ratio, 0.0);
    }

    #[test]
    fn tolerance_and_result_serialize_for_reports() {
        let t: ImageTolerance =
            serde_json::from_str(r#"{"max_delta_e": 1.0}"#).expect("partial tolerance");
        assert_eq!(
            t.max_differing_ratio,
            ImageTolerance::DEFAULT.max_differing_ratio
        );
        assert!(serde_json::from_str::<ImageTolerance>(r#"{"max_delta": 1.0}"#).is_err());
        let image = solid(2, 2, [1, 2, 3, 255]);
        let cmp = compare_images(&image, &image, &t).expect("same size");
        let json = serde_json::to_value(&cmp.result).expect("json");
        assert_eq!(json["width"], 2);
        assert_eq!(json["differing_pixels"], 0);
        assert_eq!(json["passed"], true);
        assert!(json.get("differing_bounds").is_none());
    }
}
