//! sRGB colors with straight alpha, written in RON as `"#RRGGBB"` or `"#RRGGBBAA"`.

use std::borrow::Cow;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// An sRGB-encoded color with straight (not premultiplied) alpha, as in CSS and in the
/// crosshair codes of shooters. Serialized as `"#RRGGBB"` (opaque) or `"#RRGGBBAA"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color {
    /// Red, sRGB-encoded.
    pub r: u8,
    /// Green, sRGB-encoded.
    pub g: u8,
    /// Blue, sRGB-encoded.
    pub b: u8,
    /// Alpha: 0 transparent, 255 opaque.
    pub a: u8,
}

/// Why a string is not a [`Color`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid color `{0}`: expected \"#RRGGBB\" or \"#RRGGBBAA\" with hexadecimal digits")]
pub struct ColorError(pub String);

impl Color {
    /// Opaque white.
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    /// Opaque black.
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    /// Fully transparent black.
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);
    /// Opaque magenta, drawn in place of images that are not registered.
    pub const MISSING: Self = Self::rgb(255, 0, 255);

    /// A color from its four channels.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// An opaque color.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }

    /// Parses `#RRGGBB` or `#RRGGBBAA` (case-insensitive).
    pub fn parse(text: &str) -> Result<Self, ColorError> {
        let error = || ColorError(text.to_owned());
        let hex = text.strip_prefix('#').ok_or_else(error)?;
        if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(error());
        }
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| error());
        let a = if hex.len() == 8 { channel(6)? } else { 255 };
        Ok(Self::rgba(channel(0)?, channel(2)?, channel(4)?, a))
    }

    /// The same color with alpha multiplied by `factor` (clamped to 0..=1).
    pub fn with_alpha_factor(self, factor: f32) -> Self {
        let alpha = (f32::from(self.a) * factor.clamp(0.0, 1.0)).round();
        Self {
            a: alpha as u8,
            ..self
        }
    }

    /// True if the color is fully transparent (drawing it changes nothing).
    pub fn is_invisible(self) -> bool {
        self.a == 0
    }

    /// The channels as linear-light floats (alpha unchanged), for sRGB render targets.
    pub fn to_linear(self) -> [f64; 4] {
        [
            srgb_to_linear(self.r),
            srgb_to_linear(self.g),
            srgb_to_linear(self.b),
            f64::from(self.a) / 255.0,
        ]
    }

    /// The channels as sRGB-encoded floats in 0..=1, for non-sRGB render targets.
    pub fn to_encoded(self) -> [f64; 4] {
        [self.r, self.g, self.b, self.a].map(|c| f64::from(c) / 255.0)
    }
}

/// The sRGB transfer function (IEC 61966-2-1), decoding one 8-bit channel.
pub fn srgb_to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The inverse sRGB transfer function, encoding a linear value to an 8-bit channel.
pub fn linear_to_srgb(linear: f64) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let c = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round() as u8
}

impl Default for Color {
    fn default() -> Self {
        Self::WHITE
    }
}

impl fmt::Display for Color {
    /// `#RRGGBB` when opaque, `#RRGGBBAA` otherwise.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)?;
        if self.a != 255 {
            write!(f, "{:02X}", self.a)?;
        }
        Ok(())
    }
}

impl TryFrom<String> for Color {
    type Error = ColorError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<Color> for String {
    fn from(color: Color) -> Self {
        color.to_string()
    }
}

impl JsonSchema for Color {
    fn schema_name() -> Cow<'static, str> {
        "Color".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "sRGB color with straight alpha: \"#RRGGBB\" or \"#RRGGBBAA\".",
            "pattern": "^#([0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, ColorError, linear_to_srgb, srgb_to_linear};

    #[test]
    fn parses_and_prints_hex() {
        assert_eq!(Color::parse("#00FF7f"), Ok(Color::rgb(0, 255, 127)));
        assert_eq!(Color::parse("#0B0F14B3"), Ok(Color::rgba(11, 15, 20, 179)));
        assert_eq!(Color::rgb(0, 255, 127).to_string(), "#00FF7F");
        assert_eq!(Color::rgba(1, 2, 3, 4).to_string(), "#01020304");
        for bad in [
            "00FF00",
            "#0F0",
            "#00FF0",
            "#GG0000",
            "#00FF00FF00",
            "",
            "#",
        ] {
            assert_eq!(Color::parse(bad), Err(ColorError(bad.to_owned())), "{bad}");
        }
    }

    #[test]
    fn alpha_factor_and_visibility() {
        assert_eq!(Color::WHITE.with_alpha_factor(0.5).a, 128);
        assert_eq!(Color::WHITE.with_alpha_factor(2.0).a, 255);
        assert!(Color::TRANSPARENT.is_invisible());
        assert!(!Color::BLACK.is_invisible());
    }

    #[test]
    fn srgb_round_trips_every_channel_value() {
        for c in 0..=255u8 {
            assert_eq!(linear_to_srgb(srgb_to_linear(c)), c);
        }
        assert_eq!(Color::rgba(255, 0, 0, 51).to_linear(), [1.0, 0.0, 0.0, 0.2]);
    }
}
