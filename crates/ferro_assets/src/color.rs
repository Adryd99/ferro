//! Color spaces of 8-bit texture data and exact, platform-independent sRGB conversions.

use std::sync::OnceLock;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::texture::TextureFormat;

/// How the color channels of 8-bit texture data are encoded; alpha is always linear.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    /// sRGB-encoded color (albedo, emissive); the GPU sampler decodes it to linear light.
    Srgb,
    /// Linear data (normal maps, occlusion/roughness/metallic, masks).
    Linear,
}

impl ColorSpace {
    /// Linear value of an 8-bit channel code in this color space.
    pub fn decode(self, code: u8) -> f32 {
        match self {
            Self::Srgb => srgb_to_linear(code),
            Self::Linear => f32::from(code) / 255.0,
        }
    }

    /// 8-bit channel code of a linear value in this color space (clamped to `[0, 1]`).
    pub fn encode(self, value: f32) -> u8 {
        match self {
            Self::Srgb => linear_to_srgb(value),
            Self::Linear => unorm8(value),
        }
    }

    /// The RGBA8 texture format that stores data in this color space.
    pub fn rgba8_format(self) -> TextureFormat {
        match self {
            Self::Srgb => TextureFormat::Rgba8UnormSrgb,
            Self::Linear => TextureFormat::Rgba8Unorm,
        }
    }
}

/// Lookup tables computed once in `f64` with `libm`, so they are bit-identical everywhere.
struct SrgbTables {
    /// Linear value of each 8-bit sRGB code.
    decode: [f32; 256],
    /// Linear values halfway (in encoded space) between consecutive codes, ascending.
    thresholds: [f32; 255],
}

fn tables() -> &'static SrgbTables {
    static TABLES: OnceLock<SrgbTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut decode = [0.0; 256];
        for (code, value) in decode.iter_mut().enumerate() {
            *value = srgb_curve(code as f64 / 255.0) as f32;
        }
        let mut thresholds = [0.0; 255];
        for (code, value) in thresholds.iter_mut().enumerate() {
            *value = srgb_curve((code as f64 + 0.5) / 255.0) as f32;
        }
        SrgbTables { decode, thresholds }
    })
}

/// The sRGB electro-optical transfer function (IEC 61966-2-1), encoded `[0, 1]` → linear.
fn srgb_curve(encoded: f64) -> f64 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        libm::pow((encoded + 0.055) / 1.055, 2.4)
    }
}

/// Linear-light value of an 8-bit sRGB code.
pub fn srgb_to_linear(code: u8) -> f32 {
    tables().decode[usize::from(code)]
}

/// The 8-bit sRGB code nearest (in encoded space) to a linear-light value; values outside
/// `[0, 1]` clamp and NaN maps to 0.
pub fn linear_to_srgb(linear: f32) -> u8 {
    let code = tables().thresholds.partition_point(|&t| t <= linear);
    u8::try_from(code).unwrap_or(u8::MAX)
}

/// The 8-bit code of a linear value: rounded to nearest, clamped to `[0, 1]`, NaN maps to 0.
pub fn unorm8(value: f32) -> u8 {
    if value.is_nan() || value <= 0.0 {
        0
    } else if value >= 1.0 {
        255
    } else {
        // In [0.5, 255.5): truncation is a floor, so this rounds half up.
        (value * 255.0 + 0.5) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::{ColorSpace, linear_to_srgb, srgb_to_linear, unorm8};

    #[test]
    fn every_code_round_trips_in_both_spaces() {
        for code in 0..=255u8 {
            for space in [ColorSpace::Srgb, ColorSpace::Linear] {
                assert_eq!(space.encode(space.decode(code)), code, "{space:?} {code}");
            }
        }
    }

    #[test]
    fn srgb_matches_the_standard_curve() {
        assert_eq!(srgb_to_linear(0), 0.0);
        assert_eq!(srgb_to_linear(255), 1.0);
        // 50% linear light is sRGB 187.5 → 188.
        assert_eq!(linear_to_srgb(0.5), 188);
        assert!((srgb_to_linear(188) - 0.5029).abs() < 1e-4);
        assert!((srgb_to_linear(10) - 10.0 / 255.0 / 12.92).abs() < 1e-7);
        assert_eq!(linear_to_srgb(-1.0), 0);
        assert_eq!(linear_to_srgb(2.0), 255);
        assert_eq!(linear_to_srgb(f32::NAN), 0);
    }

    #[test]
    fn unorm8_rounds_and_clamps() {
        assert_eq!(unorm8(0.5), 128);
        assert_eq!(unorm8(0.499 / 255.0), 0);
        assert_eq!(unorm8(1.5), 255);
        assert_eq!(unorm8(-0.1), 0);
        assert_eq!(unorm8(f32::NAN), 0);
    }
}
