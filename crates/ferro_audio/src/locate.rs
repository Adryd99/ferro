//! Best-effort positions of fields in RON text, so that problems found after parsing still point
//! at a line (design principle 6).
//!
//! Only what sound definitions need: a field name (`max_distance`, the last segment of
//! `spatial.max_distance`) and the n-th string of a list (`files[2]`). Comments and the content of
//! strings are ignored while searching.

use ferro_core::Diagnostic;

/// Sets `file` and, when the field of `diagnostic` can be found in `text`, its line and column.
pub(crate) fn place(diagnostic: Diagnostic, text: &str, file: &str) -> Diagnostic {
    let position = diagnostic
        .field
        .as_deref()
        .and_then(|field| field_position(text, field));
    let diagnostic = diagnostic.in_file(file);
    match position {
        Some((line, column)) => diagnostic.at(line, column),
        None => diagnostic,
    }
}

/// 1-based line and column of `field` (`volume`, `spatial.min_distance`, `files[1]`) in `text`.
fn field_position(text: &str, field: &str) -> Option<(u32, u32)> {
    let last = field.rsplit('.').next()?;
    let (name, index) = match last.split_once('[') {
        Some((name, rest)) => (name, Some(rest.strip_suffix(']')?.parse::<usize>().ok()?)),
        None => (last, None),
    };
    let masked = Masked::new(text);
    let key = masked.find_key(name)?;
    let offset = match index {
        Some(index) => masked.string_after(key, index)?,
        None => key,
    };
    Some(line_column(text, offset))
}

/// 1-based line and column (in characters) of a byte offset that starts a character.
fn line_column(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let column = before[line_start..].chars().count() + 1;
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(column).unwrap_or(u32::MAX),
    )
}

/// The text with comments and string contents blanked out, plus where every string starts.
struct Masked {
    code: Vec<u8>,
    strings: Vec<usize>,
}

impl Masked {
    fn new(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut code = bytes.to_vec();
        let mut strings = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            match (bytes[i], bytes.get(i + 1)) {
                (b'/', Some(b'/')) => {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        code[i] = b' ';
                        i += 1;
                    }
                }
                (b'/', Some(b'*')) => {
                    while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/'))
                    {
                        code[i] = b' ';
                        i += 1;
                    }
                    for _ in 0..2 {
                        if let Some(byte) = code.get_mut(i) {
                            *byte = b' ';
                        }
                        i += 1;
                    }
                }
                (b'"', _) => {
                    strings.push(i);
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'"' {
                        let escaped = bytes[i] == b'\\';
                        code[i] = b' ';
                        i += 1;
                        if escaped && i < bytes.len() {
                            code[i] = b' ';
                            i += 1;
                        }
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }
        Self { code, strings }
    }

    /// Offset of the first `name` written as a key (`name:`), outside comments and strings.
    fn find_key(&self, name: &str) -> Option<usize> {
        let name = name.as_bytes();
        if name.is_empty() {
            return None;
        }
        let is_ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        (0..self.code.len()).find(|&start| {
            let end = start + name.len();
            let matches = self.code.get(start..end) == Some(name);
            let bounded = start == 0 || !is_ident(self.code[start - 1]);
            let followed_by_colon = self.code[end.min(self.code.len())..]
                .iter()
                .find(|byte| !byte.is_ascii_whitespace())
                == Some(&b':');
            matches && bounded && followed_by_colon
        })
    }

    /// Offset of the `index`-th string literal after `offset`.
    fn string_after(&self, offset: usize, index: usize) -> Option<usize> {
        self.strings
            .iter()
            .copied()
            .filter(|&start| start > offset)
            .nth(index)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Diagnostic;

    use super::{field_position, place};

    const TEXT: &str = r#"// sounds/shot.ron: volume: is mentioned in this comment
SoundDef(
    files: [
        "sounds/a.wav", // "not a file"
        "sounds/b.wav",
    ],
    volume: (2.0, 1.0),
    /* spatial: ignored */ spatial: (min_distance: 0.0, max_distance: 10.0),
)
"#;

    #[test]
    fn finds_keys_outside_comments_and_strings() {
        assert_eq!(field_position(TEXT, "volume"), Some((7, 5)));
        assert_eq!(field_position(TEXT, "spatial.min_distance"), Some((8, 38)));
        assert_eq!(field_position(TEXT, "spatial"), Some((8, 28)));
        assert_eq!(field_position(TEXT, "pitch"), None);
    }

    #[test]
    fn finds_list_items_by_index() {
        assert_eq!(field_position(TEXT, "files"), Some((3, 5)));
        assert_eq!(field_position(TEXT, "files[0]"), Some((4, 9)));
        assert_eq!(field_position(TEXT, "files[1]"), Some((5, 9)));
        assert_eq!(field_position(TEXT, "files[2]"), None);
        assert_eq!(field_position(TEXT, "files[x]"), None);
    }

    #[test]
    fn columns_count_characters_and_escapes_are_skipped() {
        let text = "(files: [\"é\\\"x.wav\", \"b.wav\"], volume: (1.0, 1.0))";
        assert_eq!(field_position(text, "files[1]"), Some((1, 22)));
        assert_eq!(field_position(text, "volume"), Some((1, 32)));
    }

    #[test]
    fn place_sets_file_and_position_when_known() {
        let placed = place(
            Diagnostic::error("bad").field("volume"),
            TEXT,
            "sounds/shot.ron",
        );
        assert_eq!(placed.file.as_deref(), Some("sounds/shot.ron"));
        assert_eq!((placed.line, placed.column), (Some(7), Some(5)));
        let unplaced = place(
            Diagnostic::error("bad").field("bus"),
            TEXT,
            "sounds/shot.ron",
        );
        assert_eq!(unplaced.file.as_deref(), Some("sounds/shot.ron"));
        assert_eq!(unplaced.line, None);
    }
}
