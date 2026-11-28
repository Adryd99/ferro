//! RON values written inside a larger content file (ADR-0093): a component value in a scene,
//! an override in a prefab instance. They are parsed on their own, typed by the component they
//! belong to, and every diagnostic points into the whole file: file, line, column and the full
//! field path (`entities[1].components.Health.max`).

use std::ops::Range;

use ron::error::{Error as RonError, SpannedError};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::content::{options, spanned_to_diagnostic};
use crate::diagnostic::Diagnostic;
use crate::field_path;
use crate::source_map::{LineIndex, SourceMap, TextPos};
use crate::suggest::suggest;

/// A RON value inside a content file: the file's name and whole text, the bytes of the value
/// and the field path where it is written. [`RonSlice::document`] is the whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RonSlice<'a> {
    file: &'a str,
    text: &'a str,
    range: Range<usize>,
    path: String,
}

impl<'a> RonSlice<'a> {
    /// The whole text of `file` (field path empty).
    pub fn document(file: &'a str, text: &'a str) -> Self {
        Self {
            file,
            text,
            range: 0..text.len(),
            path: String::new(),
        }
    }

    /// The value written at bytes `range` of `text`, at field `path` of the file. `None` if the
    /// range is out of the text or does not fall on character boundaries.
    pub fn new(
        file: &'a str,
        text: &'a str,
        range: Range<usize>,
        path: impl Into<String>,
    ) -> Option<Self> {
        text.get(range.clone())?;
        Some(Self {
            file,
            text,
            range,
            path: path.into(),
        })
    }

    /// The value `value`, which must be a part of `text` itself (not a copy: for example a
    /// `ron::value::RawValue` borrowed from it), at field `path`. `None` if it is not.
    pub fn within(
        file: &'a str,
        text: &'a str,
        value: &'a str,
        path: impl Into<String>,
    ) -> Option<Self> {
        let start = (value.as_ptr() as usize).checked_sub(text.as_ptr() as usize)?;
        let end = start.checked_add(value.len())?;
        Self::new(file, text, start..end, path)
    }

    /// The value written at `relative` (a field path inside this value), as its own slice.
    pub fn field(&self, relative: &str) -> Option<RonSlice<'a>> {
        let bytes = SourceMap::new(self.source()).find(relative)?.value_bytes?;
        let start = self.range.start + bytes.start;
        let end = self.range.start + bytes.end;
        Self::new(
            self.file,
            self.text,
            start..end,
            field_path::join(&self.path, relative),
        )
    }

    /// Name of the file, as diagnostics show it.
    pub fn file(&self) -> &'a str {
        self.file
    }

    /// The RON text of the value.
    pub fn source(&self) -> &'a str {
        &self.text[self.range.clone()]
    }

    /// The whole text of the file.
    pub fn document_text(&self) -> &'a str {
        self.text
    }

    /// Bytes of the value in the file.
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    /// Field path of the value in the file (empty for the whole document).
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Where the value starts in the file.
    pub fn start(&self) -> TextPos {
        LineIndex::new(self.text).position(self.range.start)
    }

    /// The position in the file of byte `offset` of the value (for example a
    /// [`RonField::key_start`](crate::RonField) of a [`SourceMap`] of [`RonSlice::source`]).
    pub fn position_of(&self, offset: usize) -> TextPos {
        LineIndex::new(self.text).position(self.range.start.saturating_add(offset))
    }

    /// Parses the value as `T`. Errors carry the file, the line and column in the file, the
    /// full field path, what was expected and found, and a "did you mean" for unknown fields
    /// and variants.
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, Diagnostic> {
        options()
            .from_str(self.source())
            .map_err(|err| self.diagnostic(&err))
    }

    /// Like [`RonSlice::parse`], for types that borrow from the text (such as
    /// `&ron::value::RawValue`, to cut values out of the file).
    pub fn parse_borrowed<T: Deserialize<'a>>(&self) -> Result<T, Diagnostic> {
        options()
            .from_str(self.source())
            .map_err(|err| self.diagnostic(&err))
    }

    /// Where `relative` (a field path inside this value) is written in the file, or the nearest
    /// written field that contains it; the start of the value if nothing matches.
    pub fn locate(&self, relative: &str) -> TextPos {
        let inner = SourceMap::new(self.source())
            .locate(relative)
            .unwrap_or(TextPos::new(1, 1));
        self.to_file(inner)
    }

    /// `diagnostic` placed at `relative` (a field path inside this value): the file, the
    /// position from [`RonSlice::locate`] and the full field path.
    pub fn place(&self, diagnostic: Diagnostic, relative: &str) -> Diagnostic {
        let pos = self.locate(relative);
        let diagnostic = diagnostic.in_file(self.file).at(pos.line, pos.column);
        let field = field_path::join(&self.path, relative);
        if field.is_empty() {
            diagnostic
        } else {
            diagnostic.field(field)
        }
    }

    /// A position inside the value turned into a position in the file.
    fn to_file(&self, inner: TextPos) -> TextPos {
        let start = self.start();
        if inner.line <= 1 {
            TextPos::new(
                start.line,
                start.column.saturating_add(inner.column.saturating_sub(1)),
            )
        } else {
            TextPos::new(start.line.saturating_add(inner.line - 1), inner.column)
        }
    }

    /// A RON error found while reading the value (its span is relative to the value) as a
    /// diagnostic about the file: file, position in the file, full field path, expected and
    /// found, and a "did you mean" for unknown fields and variants.
    pub fn diagnostic(&self, err: &SpannedError) -> Diagnostic {
        // RON's span may start on the whitespace before the offending token, which then
        // starts where the span ends: skip the whitespace.
        let lines = LineIndex::new(self.source());
        let offset_of = |pos: ron::error::Position| {
            lines.offset(TextPos::new(
                u32::try_from(pos.line).unwrap_or(u32::MAX),
                u32::try_from(pos.col).unwrap_or(u32::MAX),
            ))
        };
        let start = offset_of(err.span.start).unwrap_or(0);
        let end = offset_of(err.span.end).unwrap_or(start).max(start);
        let token = self.source()[start..end]
            .find(|c: char| !c.is_whitespace())
            .map_or(end, |skip| start + skip);
        let inner = lines.position(token);
        let pos = self.to_file(inner);
        let relative = SourceMap::new(self.source())
            .path_at_offset(token)
            .unwrap_or_default();
        let mut field = field_path::join(&self.path, &relative);
        let mut diagnostic = spanned_to_diagnostic(err, self.file).at(pos.line, pos.column);
        let hint = match &err.code {
            RonError::MissingStructField { field: missing, .. } => {
                field = field_path::join_key(&field, missing);
                None
            }
            RonError::NoSuchStructField {
                expected, found, ..
            }
            | RonError::NoSuchEnumVariant {
                expected, found, ..
            } => suggest(found, expected.iter().copied()),
            _ => None,
        };
        if let Some(hint) = hint {
            diagnostic.message = format!("{}; did you mean `{hint}`?", diagnostic.message);
        }
        if field.is_empty() {
            diagnostic
        } else {
            diagnostic.field(field)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::RonSlice;
    use crate::source_map::{SourceMap, TextPos};

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Sphere {
        radius: f32,
        offset: (f32, f32, f32),
    }

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Hitboxes {
        head: Sphere,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    enum Peek {
        Wide,
        Jiggle,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct BotBrain {
        reaction_ms: u32,
        peek: Peek,
        aim: Option<f32>,
    }

    const PREFAB: &str = r#"Prefab(
    components: {
        "Hitboxes": (head: (radius: 0.14, ofset: (0, 1.62, 0))),
        "BotBrain": (
            reaction_ms: 250,
            peek: Jigle,
        ),
        "Health": (max: 150),
    },
)
"#;

    fn component(name: &str) -> RonSlice<'static> {
        let path = format!("components.{name}");
        let bytes = SourceMap::new(PREFAB)
            .find(&path)
            .and_then(|l| l.value_bytes)
            .expect("written");
        RonSlice::new("prefabs/bot.ron", PREFAB, bytes, path).expect("valid range")
    }

    #[test]
    fn errors_point_into_the_whole_file() {
        let err = component("Hitboxes")
            .parse::<Hitboxes>()
            .expect_err("typo in a nested field");
        assert_eq!(err.file.as_deref(), Some("prefabs/bot.ron"));
        assert_eq!((err.line, err.column), (Some(3), Some(43)));
        assert_eq!(err.field.as_deref(), Some("components.Hitboxes.head.ofset"));
        assert_eq!(err.expected.as_deref(), Some("one of `radius`, `offset`"));
        assert_eq!(err.found.as_deref(), Some("`ofset`"));
        assert!(
            err.message.ends_with("did you mean `offset`?"),
            "{}",
            err.message
        );

        let err = component("BotBrain")
            .parse::<BotBrain>()
            .expect_err("typo in a variant, on a later line of the value");
        assert_eq!((err.line, err.column), (Some(6), Some(19)));
        assert_eq!(err.field.as_deref(), Some("components.BotBrain.peek"));
        assert!(
            err.message.ends_with("did you mean `Jiggle`?"),
            "{}",
            err.message
        );
    }

    #[test]
    fn missing_fields_are_named_in_the_path() {
        #[derive(Debug, Deserialize)]
        struct Needs {
            #[allow(dead_code)]
            max: u32,
            #[allow(dead_code)]
            regen: f32,
        }
        let err = component("Health")
            .parse::<Needs>()
            .expect_err("regen is missing");
        assert_eq!(
            (err.line, err.column),
            (Some(8), Some(28)),
            "the closing parenthesis"
        );
        assert_eq!(
            err.field.as_deref(),
            Some("components.Health.regen"),
            "{err:?}"
        );
        let missing = RonSlice::document("a.ron", "(reaction_ms: 1)")
            .parse::<BotBrain>()
            .expect_err("missing peek");
        assert_eq!(missing.field.as_deref(), Some("peek"));
        assert_eq!(missing.expected.as_deref(), Some("field `peek`"));
    }

    #[test]
    fn values_parse_with_implicit_some_and_integers_for_floats() {
        let text = "(entities: [(brain: (reaction_ms: 220, peek: Wide, aim: 1)) ])";
        let value = RonSlice::document("scenes/a.ron", text)
            .field("entities[0].brain")
            .expect("written");
        assert_eq!(value.path(), "entities[0].brain");
        assert_eq!(value.source(), "(reaction_ms: 220, peek: Wide, aim: 1)");
        assert_eq!(value.start(), TextPos::new(1, 21));
        assert_eq!(
            value.parse::<BotBrain>(),
            Ok(BotBrain {
                reaction_ms: 220,
                peek: Peek::Wide,
                aim: Some(1.0)
            })
        );
        assert_eq!(value.locate("peek"), TextPos::new(1, 40));
        assert_eq!(value.locate("nothing"), TextPos::new(1, 21));
        let placed = value.place(crate::Diagnostic::error("bad aim"), "aim");
        assert_eq!(placed.field.as_deref(), Some("entities[0].brain.aim"));
        assert_eq!((placed.line, placed.column), (Some(1), Some(52)));
        assert_eq!(placed.file.as_deref(), Some("scenes/a.ron"));
    }

    #[test]
    fn borrowed_raw_values_become_slices() {
        #[derive(Deserialize)]
        struct Entity<'a> {
            #[serde(borrow)]
            components: std::collections::BTreeMap<String, &'a ron::value::RawValue>,
        }
        let text = "(components: {\n  \"Brain\": (reaction_ms: 9, peek: Wde),\n})";
        let document = RonSlice::document("scenes/b.ron", text);
        let entity: Entity<'_> = document.parse_borrowed().expect("raw values");
        let raw = entity.components["Brain"].get_ron();
        let slice = RonSlice::within("scenes/b.ron", text, raw, "components.Brain")
            .expect("the raw value borrows the text");
        assert_eq!(slice.start(), TextPos::new(2, 12));
        let err = slice.parse::<BotBrain>().expect_err("bad variant");
        assert_eq!((err.line, err.column), (Some(2), Some(35)));
        assert_eq!(err.field.as_deref(), Some("components.Brain.peek"));
        assert!(
            RonSlice::within("x", text, "(copy)", "p").is_none(),
            "not part of the text"
        );
        assert!(
            RonSlice::new("x", "é", 0..1, "p").is_none(),
            "inside a character"
        );
    }

    #[test]
    fn whole_documents_report_paths_instead_of_type_names() {
        let err = RonSlice::document("a.ron", "(\n  reaction_ms: \"x\",\n)")
            .parse::<BotBrain>()
            .expect_err("wrong type");
        assert_eq!((err.line, err.column), (Some(2), Some(16)));
        assert_eq!(err.field.as_deref(), Some("reaction_ms"));
        let syntax = RonSlice::document("a.ron", "(reaction_ms: 1 peek: Wide)")
            .parse::<BotBrain>()
            .expect_err("missing comma");
        assert_eq!((syntax.line, syntax.column), (Some(1), Some(17)));
    }
}
