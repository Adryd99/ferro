//! The small formatter of text bindings: `{}` and `{:.N}`, with `{{` and `}}` as literal braces.
//!
//! A format has exactly one placeholder, replaced by the bound value. Numbers print as Rust
//! prints `f64` (`{}` gives `3` or `72.5`; `{:.N}` gives N decimals, rounded from the exact
//! decimal value, ties to even); `-0` is written `0`. On text and booleans the precision
//! truncates to N characters, as in Rust. A missing value prints [`MISSING_VALUE`].

use std::fmt::Write as _;

use thiserror::Error;

use crate::value::Value;

/// Shown in place of a bound value the game did not provide.
pub const MISSING_VALUE: &str = "--";

/// Largest supported precision in `{:.N}`.
pub const MAX_PRECISION: usize = 9;

/// A parsed format string: literal text around one placeholder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    prefix: String,
    precision: Option<usize>,
    suffix: String,
}

/// Why a format string is not valid.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FormatError {
    /// The format has no placeholder, so the bound value would never show.
    #[error("format `{format}` has no placeholder; expected exactly one `{{}}` or `{{:.N}}`")]
    NoPlaceholder {
        /// The whole format string.
        format: String,
    },
    /// The format has more than one placeholder.
    #[error("format `{format}` has {count} placeholders; expected exactly one")]
    TooManyPlaceholders {
        /// The whole format string.
        format: String,
        /// How many placeholders were found.
        count: usize,
    },
    /// A placeholder other than `{}` or `{:.N}`.
    #[error(
        "format `{format}`: unsupported placeholder `{placeholder}`; expected `{{}}` or \
         `{{:.N}}` with N from 0 to 9"
    )]
    BadPlaceholder {
        /// The whole format string.
        format: String,
        /// The offending placeholder.
        placeholder: String,
    },
    /// A `{` or `}` that is neither a placeholder nor escaped.
    #[error(
        "format `{format}`: unmatched `{brace}` at byte {at}; write `{{{{` or `}}}}` for a \
         literal brace"
    )]
    UnmatchedBrace {
        /// The whole format string.
        format: String,
        /// The brace.
        brace: char,
        /// Byte offset of the brace.
        at: usize,
    },
}

impl Format {
    /// Parses `text`, which must contain exactly one placeholder.
    pub fn parse(text: &str) -> Result<Self, FormatError> {
        let mut pieces: Vec<String> = vec![String::new()];
        let mut precisions = Vec::new();
        let mut chars = text.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            match c {
                '{' if chars.peek().map(|&(_, n)| n) == Some('{') => {
                    chars.next();
                    push_char(&mut pieces, '{');
                }
                '}' if chars.peek().map(|&(_, n)| n) == Some('}') => {
                    chars.next();
                    push_char(&mut pieces, '}');
                }
                '{' => {
                    let Some(close) = text[at..].find('}').map(|i| at + i) else {
                        return Err(FormatError::UnmatchedBrace {
                            format: text.to_owned(),
                            brace: '{',
                            at,
                        });
                    };
                    let placeholder = &text[at..=close];
                    precisions.push(parse_placeholder(placeholder).ok_or_else(|| {
                        FormatError::BadPlaceholder {
                            format: text.to_owned(),
                            placeholder: placeholder.to_owned(),
                        }
                    })?);
                    pieces.push(String::new());
                    while chars.peek().is_some_and(|&(i, _)| i <= close) {
                        chars.next();
                    }
                }
                '}' => {
                    return Err(FormatError::UnmatchedBrace {
                        format: text.to_owned(),
                        brace: '}',
                        at,
                    });
                }
                _ => push_char(&mut pieces, c),
            }
        }
        match precisions.as_slice() {
            [] => Err(FormatError::NoPlaceholder {
                format: text.to_owned(),
            }),
            [precision] => {
                let suffix = pieces.pop().unwrap_or_default();
                let prefix = pieces.pop().unwrap_or_default();
                Ok(Self {
                    prefix,
                    precision: *precision,
                    suffix,
                })
            }
            many => Err(FormatError::TooManyPlaceholders {
                format: text.to_owned(),
                count: many.len(),
            }),
        }
    }

    /// The precision of the placeholder (`Some(N)` for `{:.N}`).
    pub fn precision(&self) -> Option<usize> {
        self.precision
    }

    /// Formats `value`, or [`MISSING_VALUE`] when it is `None`.
    pub fn apply(&self, value: Option<&Value>) -> String {
        let mut out = String::with_capacity(self.prefix.len() + self.suffix.len() + 8);
        out.push_str(&self.prefix);
        match value {
            None => out.push_str(MISSING_VALUE),
            Some(Value::Number(n)) => out.push_str(&format_number(*n, self.precision)),
            Some(other) => {
                let text = other.to_string();
                match self.precision {
                    Some(p) => {
                        let _ = write!(out, "{text:.p$}");
                    }
                    None => out.push_str(&text),
                }
            }
        }
        out.push_str(&self.suffix);
        out
    }
}

/// `{}` → `Some(None)`, `{:.N}` → `Some(Some(N))`, anything else → `None`.
fn parse_placeholder(placeholder: &str) -> Option<Option<usize>> {
    let inner = placeholder.strip_prefix('{')?.strip_suffix('}')?;
    if inner.is_empty() {
        return Some(None);
    }
    let digits = inner.strip_prefix(":.")?;
    if digits.len() != 1 {
        return None;
    }
    let precision = digits.parse::<usize>().ok()?;
    (precision <= MAX_PRECISION).then_some(Some(precision))
}

fn push_char(pieces: &mut [String], c: char) {
    if let Some(last) = pieces.last_mut() {
        last.push(c);
    }
}

/// Rust's `f64` formatting, without the minus sign of values that print as zero.
fn format_number(n: f64, precision: Option<usize>) -> String {
    let mut text = match precision {
        Some(p) => format!("{n:.p$}"),
        None => format!("{n}"),
    };
    if text.starts_with('-') && text[1..].chars().all(|c| c == '0' || c == '.') {
        text.remove(0);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{Format, FormatError, MISSING_VALUE};
    use crate::value::Value;

    fn fmt(format: &str, value: impl Into<Value>) -> String {
        Format::parse(format)
            .expect("valid format")
            .apply(Some(&value.into()))
    }

    #[test]
    fn formats_numbers_like_rust() {
        assert_eq!(fmt("{}", 3.0), "3");
        assert_eq!(fmt("{}", 72.5), "72.5");
        assert_eq!(fmt("{:.0}%", 72.4), "72%");
        assert_eq!(fmt("{:.0}%", 72.6), "73%");
        assert_eq!(fmt("{:.0}", 2.5), "2", "ties to even");
        assert_eq!(
            fmt("{:.2}", 0.125),
            "0.12",
            "exact decimal of 0.125, tie to even"
        );
        assert_eq!(fmt("{:.1} s", 59.96), "60.0 s");
        assert_eq!(fmt("{:.9}", 1.0), "1.000000000");
    }

    #[test]
    fn negative_zero_prints_as_zero() {
        assert_eq!(fmt("{:.0}", -0.4), "0");
        assert_eq!(fmt("{:.2}", -0.001), "0.00");
        assert_eq!(fmt("{}", -0.0), "0");
        assert_eq!(fmt("{:.3}", -0.001), "-0.001");
        assert_eq!(fmt("{:.0}", -1.0), "-1");
    }

    #[test]
    fn text_and_bool_values() {
        assert_eq!(fmt("Player: {}", "ada"), "Player: ada");
        assert_eq!(fmt("{:.3}", "abcdef"), "abc");
        assert_eq!(fmt("{}", true), "true");
        assert_eq!(fmt("[{:.1}]", false), "[f]");
    }

    #[test]
    fn escapes_and_missing_values() {
        assert_eq!(fmt("{{{}}}", 5.0), "{5}");
        assert_eq!(fmt("}}{}{{", 5.0), "}5{");
        let format = Format::parse("{:.0} ms").expect("valid");
        assert_eq!(format.apply(None), format!("{MISSING_VALUE} ms"));
        assert_eq!(format.precision(), Some(0));
    }

    #[test]
    fn rejects_bad_formats_with_explanations() {
        assert!(matches!(
            Format::parse("ACCURACY"),
            Err(FormatError::NoPlaceholder { .. })
        ));
        assert!(matches!(
            Format::parse("{} / {}"),
            Err(FormatError::TooManyPlaceholders { count: 2, .. })
        ));
        for bad in ["{:x}", "{:.}", "{:.10}", "{0}", "{:>4}", "{key}"] {
            let err = Format::parse(bad).expect_err(bad);
            assert!(
                matches!(&err, FormatError::BadPlaceholder { placeholder, .. } if placeholder == bad),
                "{bad}: {err}"
            );
        }
        assert_eq!(
            Format::parse("a { b"),
            Err(FormatError::UnmatchedBrace {
                format: "a { b".to_owned(),
                brace: '{',
                at: 2
            })
        );
        let err = Format::parse("{} }").expect_err("lone close brace");
        assert_eq!(
            err.to_string(),
            "format `{} }`: unmatched `}` at byte 3; write `{{` or `}}` for a literal brace"
        );
        assert_eq!(
            Format::parse("x").expect_err("none").to_string(),
            "format `x` has no placeholder; expected exactly one `{}` or `{:.N}`"
        );
    }
}
