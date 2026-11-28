//! Field paths: where a value sits inside a content file or a JSON value, written as
//! `entities[2].overrides.BotBrain.peek` (ADR-0093). The same text appears in the `field` of a
//! [`Diagnostic`](crate::Diagnostic), in snapshot diffs and in `--set` arguments.
//!
//! A path is a sequence of keys (struct fields or map keys) and list indices. A key that is an
//! identifier (`[A-Za-z_][A-Za-z0-9_]*`) follows a `.`; any other key is written as a quoted
//! string in brackets (`streams["bot ai"]`), with JSON escapes. An index is `[n]`; `.n` is
//! accepted as an index too when parsing (`translation.1`), as `World::set_field` does.

use std::borrow::Cow;
use std::fmt::Write as _;

/// One step of a field path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PathSegment<'a> {
    /// A struct field or a map key.
    Key(Cow<'a, str>),
    /// A list (or tuple) element.
    Index(usize),
}

/// Whether `text` can be written after a `.` in a path: `[A-Za-z_][A-Za-z0-9_]*`.
pub fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `path` followed by the key `key`: `a.b`, `b` (empty `path`) or `a["b c"]`.
pub fn join_key(path: &str, key: &str) -> String {
    let mut out = path.to_owned();
    push_key(&mut out, key);
    out
}

/// `path` followed by the index `index`: `a[3]`.
pub fn join_index(path: &str, index: usize) -> String {
    let mut out = path.to_owned();
    push_index(&mut out, index);
    out
}

/// `path` followed by `relative` (itself a path): `a.b` + `c[1]` is `a.b.c[1]`.
pub fn join(path: &str, relative: &str) -> String {
    match (path.is_empty(), relative.is_empty()) {
        (_, true) => path.to_owned(),
        (true, false) => relative.to_owned(),
        (false, false) if relative.starts_with('[') => format!("{path}{relative}"),
        (false, false) => format!("{path}.{relative}"),
    }
}

/// Appends the key `key` to `path`.
pub fn push_key(path: &mut String, key: &str) {
    if is_identifier(key) {
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(key);
    } else {
        path.push('[');
        push_quoted(path, key);
        path.push(']');
    }
}

/// Appends the index `index` to `path`.
pub fn push_index(path: &mut String, index: usize) {
    let _ = write!(path, "[{index}]");
}

/// Writes `text` as a JSON string literal.
fn push_quoted(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The segments of `path`, or `None` if it is malformed (`a..b`, `a[x]`, an unclosed
/// bracket). The empty path has no segments.
pub fn segments(path: &str) -> Option<Vec<PathSegment<'_>>> {
    /// What may come next.
    #[derive(PartialEq)]
    enum State {
        /// The start: a key or a bracket.
        Start,
        /// After a segment: `.`, a bracket or the end.
        Segment,
        /// After a `.`: a key.
        Dot,
    }
    let mut out = Vec::new();
    let bytes = path.as_bytes();
    let mut i = 0;
    let mut state = State::Start;
    while i < bytes.len() {
        match (bytes[i], &state) {
            (b'[', State::Start | State::Segment) => {
                let (segment, next) = bracket(path, i)?;
                out.push(segment);
                i = next;
                state = State::Segment;
            }
            (b'.', State::Segment) => {
                i += 1;
                state = State::Dot;
            }
            (_, State::Start | State::Dot) => {
                let end = path[i..]
                    .find(['.', '['])
                    .map_or(path.len(), |offset| i + offset);
                let key = &path[i..end];
                if key.is_empty() {
                    return None;
                }
                out.push(match key.parse::<usize>() {
                    Ok(index) if key.bytes().all(|b| b.is_ascii_digit()) => {
                        PathSegment::Index(index)
                    }
                    _ => PathSegment::Key(Cow::Borrowed(key)),
                });
                i = end;
                state = State::Segment;
            }
            _ => return None,
        }
    }
    (state != State::Dot).then_some(out)
}

/// The `[...]` segment starting at byte `open`, and the byte after it.
fn bracket(path: &str, open: usize) -> Option<(PathSegment<'_>, usize)> {
    let inner = &path[open + 1..];
    if let Some(quoted) = inner.strip_prefix('"') {
        let mut key = String::new();
        let mut chars = quoted.char_indices();
        while let Some((offset, c)) = chars.next() {
            match c {
                '"' => {
                    let close = open + 2 + offset + 1;
                    if path.as_bytes().get(close) != Some(&b']') {
                        return None;
                    }
                    return Some((PathSegment::Key(Cow::Owned(key)), close + 1));
                }
                '\\' => key.push(unescape(&mut chars)?),
                c => key.push(c),
            }
        }
        return None;
    }
    let close = inner.find(']')?;
    let digits = &inner[..close];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((
        PathSegment::Index(digits.parse().ok()?),
        open + 1 + close + 1,
    ))
}

/// The character of a JSON escape whose backslash was just read.
fn unescape(chars: &mut std::str::CharIndices<'_>) -> Option<char> {
    Some(match chars.next()?.1 {
        '"' => '"',
        '\\' => '\\',
        '/' => '/',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'b' => '\u{08}',
        'f' => '\u{0c}',
        'u' => {
            let hex: String = (0..4)
                .map(|_| chars.next().map(|(_, c)| c))
                .collect::<Option<_>>()?;
            char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?
        }
        _ => return None,
    })
}

/// The path made of `segments`, written with the rules of this module.
pub fn format(segments: &[PathSegment<'_>]) -> String {
    let mut out = String::new();
    for segment in segments {
        match segment {
            PathSegment::Key(key) => push_key(&mut out, key),
            PathSegment::Index(index) => push_index(&mut out, *index),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::{PathSegment, format, is_identifier, join, join_index, join_key, segments};

    fn key(name: &str) -> PathSegment<'_> {
        PathSegment::Key(Cow::Borrowed(name))
    }

    #[test]
    fn parses_keys_indices_and_quoted_keys() {
        assert_eq!(
            segments("entities[2].overrides.BotBrain.peek"),
            Some(vec![
                key("entities"),
                PathSegment::Index(2),
                key("overrides"),
                key("BotBrain"),
                key("peek"),
            ])
        );
        assert_eq!(
            segments("translation.1"),
            Some(vec![key("translation"), PathSegment::Index(1)])
        );
        assert_eq!(
            segments(r#"streams["bot ai"].state"#),
            Some(vec![key("streams"), key("bot ai"), key("state")])
        );
        assert_eq!(
            segments(r#"a["quote \" and \\ A"]"#),
            Some(vec![key("a"), key("quote \" and \\ A")])
        );
        assert_eq!(
            segments("[0][1]"),
            Some(vec![PathSegment::Index(0), PathSegment::Index(1)])
        );
        assert_eq!(segments(""), Some(vec![]));
        for bad in [
            ".a", "a.", "a..b", "a[", "a[x]", "a[1]b", "a[\"x]", "a[\"x\"", "a[]",
        ] {
            assert_eq!(segments(bad), None, "{bad:?} must be rejected");
        }
    }

    #[test]
    fn formats_identifiers_after_dots_and_other_keys_quoted() {
        assert_eq!(join_key("", "entities"), "entities");
        assert_eq!(join_key("entities[0]", "name"), "entities[0].name");
        assert_eq!(join_key("streams", "bot ai"), r#"streams["bot ai"]"#);
        assert_eq!(join_key("map", "1st"), r#"map["1st"]"#);
        assert_eq!(join_index("entities", 3), "entities[3]");
        assert_eq!(
            join("entities[1].components", "Health.max"),
            "entities[1].components.Health.max"
        );
        assert_eq!(join("list", "[2].x"), "list[2].x");
        assert_eq!(join("", "a"), "a");
        assert_eq!(join("a", ""), "a");
        let written = r#"a["x\"y"][3].b"#;
        let parsed = segments(written).expect("valid");
        assert_eq!(format(&parsed), written, "format and parse are inverse");
        assert!(is_identifier("_bot_1"));
        assert!(!is_identifier("1bot"));
        assert!(!is_identifier(""));
    }
}
