//! Reading and writing RON content files with actionable errors (design §5, principle 6).
//!
//! Every crate that reads a content format (`*.ron`) goes through [`from_ron`], so all
//! formats accept the same RON dialect and report errors the same way: file, line, column,
//! field, what was expected and what was found.

use ron::extensions::Extensions;
use ron::ser::PrettyConfig;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::diagnostic::Diagnostic;

/// RON options shared by every content format: `IMPLICIT_SOME` lets optional fields be
/// written as plain values (`prefab: "prefabs/bot.ron"` instead of `Some("...")`).
pub(crate) fn options() -> ron::Options {
    ron::Options::default().with_default_extension(Extensions::IMPLICIT_SOME)
}

/// The RON dialect of content files ([`from_ron`], [`RonSlice`](crate::RonSlice)), for code
/// that drives a `ron::Deserializer` itself.
pub fn ron_options() -> ron::Options {
    options()
}

/// Parses `text` (the content of `file`, used only for error reporting) into `T`.
///
/// Content structs should use `#[serde(deny_unknown_fields)]`, so that typos in field names
/// become errors that list the valid names.
pub fn from_ron<T: DeserializeOwned>(text: &str, file: &str) -> Result<T, Diagnostic> {
    options()
        .from_str(text)
        .map_err(|err| spanned_to_diagnostic(&err, file))
}

/// Serializes `value` as pretty RON, with struct names (`Scene(...)`) as in the design's
/// examples and four-space indentation.
pub fn to_ron<T: Serialize>(value: &T) -> Result<String, Diagnostic> {
    // ron defaults to CRLF on Windows; content files are LF everywhere (CLAUDE.md).
    let config = PrettyConfig::new()
        .struct_names(true)
        .indentor("    ")
        .new_line("\n");
    options()
        .to_string_pretty(value, config)
        .map_err(|err| Diagnostic::error(format!("cannot write RON: {err}")))
}

pub(crate) fn spanned_to_diagnostic(err: &ron::error::SpannedError, file: &str) -> Diagnostic {
    use ron::error::Error;

    let line = u32::try_from(err.span.start.line).unwrap_or(u32::MAX);
    let column = u32::try_from(err.span.start.col).unwrap_or(u32::MAX);
    let mut diagnostic = Diagnostic::error(err.code.to_string())
        .in_file(file)
        .at(line, column);
    match &err.code {
        Error::NoSuchStructField {
            expected,
            found,
            outer,
        } => {
            diagnostic = diagnostic
                .field(field_path(outer.as_deref(), found))
                .expected(format!("one of {}", quoted_list(expected)))
                .found(format!("`{found}`"));
        }
        Error::NoSuchEnumVariant {
            expected,
            found,
            outer,
        } => {
            let name = outer.as_deref().unwrap_or("value");
            diagnostic = diagnostic
                .field(name.to_owned())
                .expected(format!("one of {}", quoted_list(expected)))
                .found(format!("`{found}`"));
        }
        Error::MissingStructField { field, outer } => {
            diagnostic = diagnostic
                .field(field_path(outer.as_deref(), field))
                .expected(format!("field `{field}`"))
                .found("nothing".to_owned());
        }
        Error::DuplicateStructField { field, outer } => {
            diagnostic = diagnostic
                .field(field_path(outer.as_deref(), field))
                .expected("each field at most once".to_owned())
                .found(format!("`{field}` twice"));
        }
        Error::InvalidValueForType { expected, found } => {
            diagnostic = diagnostic.expected(expected.clone()).found(found.clone());
        }
        _ => {}
    }
    diagnostic
}

fn field_path(outer: Option<&str>, field: &str) -> String {
    match outer {
        Some(outer) => format!("{outer}.{field}"),
        None => field.to_owned(),
    }
}

fn quoted_list(names: &[&str]) -> String {
    if names.is_empty() {
        return "(none)".to_owned();
    }
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::{from_ron, to_ron};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Health {
        max: u32,
        regen: Option<f32>,
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum Peek {
        Wide,
        Jiggle,
    }

    #[test]
    fn parses_with_implicit_some() {
        let h: Health = from_ron("Health(max: 150, regen: 2.5)", "a.ron").expect("valid");
        assert_eq!(
            h,
            Health {
                max: 150,
                regen: Some(2.5)
            }
        );
        let h: Health = from_ron("(max: 100)", "a.ron").expect("struct name is optional");
        assert_eq!(h.regen, None);
    }

    #[test]
    fn unknown_field_lists_the_valid_ones_with_position() {
        let err = from_ron::<Health>("Health(\n  max: 1,\n  regne: 2.0,\n)", "prefabs/bot.ron")
            .expect_err("typo must fail");
        assert_eq!(err.file.as_deref(), Some("prefabs/bot.ron"));
        assert_eq!(err.line, Some(3));
        assert_eq!(err.field.as_deref(), Some("Health.regne"));
        assert_eq!(err.expected.as_deref(), Some("one of `max`, `regen`"));
        assert_eq!(err.found.as_deref(), Some("`regne`"));
    }

    #[test]
    fn missing_field_and_bad_variant_are_explained() {
        let err = from_ron::<Health>("(regen: 1.0)", "a.ron").expect_err("missing max");
        assert_eq!(err.expected.as_deref(), Some("field `max`"));
        let err = from_ron::<Peek>("Wdie", "a.ron").expect_err("bad variant");
        assert_eq!(err.expected.as_deref(), Some("one of `Wide`, `Jiggle`"));
        assert_eq!(err.found.as_deref(), Some("`Wdie`"));
    }

    #[test]
    fn round_trips_through_pretty_ron() {
        let h = Health {
            max: 150,
            regen: Some(1.5),
        };
        let text = to_ron(&h).expect("serialize");
        assert!(
            text.starts_with("Health("),
            "struct names are written: {text}"
        );
        assert_eq!(from_ron::<Health>(&text, "a.ron").expect("parse back"), h);
    }
}
