//! Positions of struct fields in RON text, so that errors found after parsing (an unknown key,
//! a duplicate binding) can still name the line they come from (design principle 6).

/// Where every `name:` struct field of a RON text is, in document order, and which struct it
/// belongs to. Comments, strings and character literals are skipped, so a field name inside
/// them does not count.
#[derive(Debug, Clone, Default)]
pub(crate) struct FieldIndex {
    fields: Vec<Field>,
}

#[derive(Debug, Clone)]
struct Field {
    name: String,
    line: u32,
    column: u32,
    /// The innermost `(`, `[` or `{` group the field is written in: fields of the same struct
    /// share it, whatever their order.
    group: usize,
}

/// A cursor over the characters of the text that tracks the 1-based line and column.
struct Cursor {
    chars: Vec<char>,
    pos: usize,
    line: u32,
    column: u32,
}

impl Cursor {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek(0)?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(c)
    }

    /// Skips a `// ...` comment up to the end of the line.
    fn skip_line_comment(&mut self) {
        while let Some(c) = self.peek(0) {
            if c == '\n' {
                break;
            }
            self.bump();
        }
    }

    /// Skips a `/* ... */` comment, which may nest.
    fn skip_block_comment(&mut self) {
        self.bump();
        self.bump();
        let mut depth = 1usize;
        while depth > 0 {
            match (self.peek(0), self.peek(1)) {
                (Some('/'), Some('*')) => {
                    depth += 1;
                    self.bump();
                    self.bump();
                }
                (Some('*'), Some('/')) => {
                    depth -= 1;
                    self.bump();
                    self.bump();
                }
                (Some(_), _) => {
                    self.bump();
                }
                (None, _) => break,
            }
        }
    }

    /// Skips a `"..."` string (or a `'.'` character) with backslash escapes.
    fn skip_quoted(&mut self, quote: char) {
        self.bump();
        while let Some(c) = self.bump() {
            match c {
                '\\' => {
                    self.bump();
                }
                c if c == quote => break,
                _ => {}
            }
        }
    }

    /// If a raw string `r"..."` or `r#"..."#` starts here, skips it and returns true.
    fn skip_raw_string(&mut self) -> bool {
        let mut hashes = 0;
        while self.peek(1 + hashes) == Some('#') {
            hashes += 1;
        }
        if self.peek(1 + hashes) != Some('"') {
            return false;
        }
        for _ in 0..hashes + 2 {
            self.bump();
        }
        while let Some(c) = self.bump() {
            if c == '"' && (0..hashes).all(|i| self.peek(i) == Some('#')) {
                for _ in 0..hashes {
                    self.bump();
                }
                break;
            }
        }
        true
    }

    /// True when the next character that is not whitespace is a single `:`.
    fn followed_by_colon(&self) -> bool {
        let mut ahead = 0;
        while self.peek(ahead).is_some_and(char::is_whitespace) {
            ahead += 1;
        }
        self.peek(ahead) == Some(':') && self.peek(ahead + 1) != Some(':')
    }
}

impl FieldIndex {
    /// Finds every struct field in `text`.
    pub(crate) fn scan(text: &str) -> Self {
        let mut cursor = Cursor {
            chars: text.chars().collect(),
            pos: 0,
            line: 1,
            column: 1,
        };
        let mut fields = Vec::new();
        // Open groups, innermost last; 0 is the document itself.
        let mut groups = vec![0_usize];
        let mut groups_seen = 0_usize;
        while let Some(c) = cursor.peek(0) {
            match c {
                '/' if cursor.peek(1) == Some('/') => cursor.skip_line_comment(),
                '/' if cursor.peek(1) == Some('*') => cursor.skip_block_comment(),
                '"' | '\'' => cursor.skip_quoted(c),
                'r' if cursor.skip_raw_string() => {}
                '(' | '[' | '{' => {
                    groups_seen += 1;
                    groups.push(groups_seen);
                    cursor.bump();
                }
                ')' | ']' | '}' => {
                    if groups.len() > 1 {
                        groups.pop();
                    }
                    cursor.bump();
                }
                c if c.is_ascii_alphabetic() || c == '_' => {
                    let (line, column) = (cursor.line, cursor.column);
                    let mut name = String::new();
                    while let Some(c) = cursor.peek(0) {
                        if !(c.is_ascii_alphanumeric() || c == '_') {
                            break;
                        }
                        name.push(c);
                        cursor.bump();
                    }
                    if cursor.followed_by_colon() {
                        let group = groups.last().copied().unwrap_or(0);
                        fields.push(Field {
                            name,
                            line,
                            column,
                            group,
                        });
                    }
                }
                c if c.is_ascii_digit() => {
                    // Numbers (`1e5`, `0x1F`) are not identifiers.
                    while cursor
                        .peek(0)
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
                    {
                        cursor.bump();
                    }
                }
                _ => {
                    cursor.bump();
                }
            }
        }
        Self { fields }
    }

    /// The 1-based line and column of the `occurrence`-th (0-based) field called `name`.
    pub(crate) fn find(&self, name: &str, occurrence: usize) -> Option<(u32, u32)> {
        self.nth(name, occurrence)
            .map(|field| (field.line, field.column))
    }

    /// The position of the field `name` written in the same struct as the `occurrence`-th
    /// field called `anchor` (fields can come in any order), or of the anchor itself when that
    /// struct does not write `name`. Optional fields are located through a required one.
    pub(crate) fn find_sibling(
        &self,
        name: &str,
        anchor: &str,
        occurrence: usize,
    ) -> Option<(u32, u32)> {
        let anchor = self.nth(anchor, occurrence)?;
        let field = self
            .fields
            .iter()
            .find(|field| field.group == anchor.group && field.name == name)
            .unwrap_or(anchor);
        Some((field.line, field.column))
    }

    /// The last field that starts at or before `line`:`column`, with its occurrence index among
    /// the fields of the same name: the field a parse error at that position is most likely in.
    pub(crate) fn field_before(&self, line: u32, column: u32) -> Option<(&str, usize)> {
        let index = self
            .fields
            .iter()
            .rposition(|field| (field.line, field.column) <= (line, column))?;
        let field = &self.fields[index];
        let occurrence = self.fields[..index]
            .iter()
            .filter(|other| other.name == field.name)
            .count();
        Some((field.name.as_str(), occurrence))
    }

    fn nth(&self, name: &str, occurrence: usize) -> Option<&Field> {
        self.fields
            .iter()
            .filter(|field| field.name == name)
            .nth(occurrence)
    }
}

#[cfg(test)]
mod tests {
    use super::FieldIndex;

    #[test]
    fn finds_fields_in_document_order() {
        let text = "Bindings(\n    actions: [\n        (name: \"Fire\", kind: Button),\n        (name: \"Jump\",\n         kind: Button),\n    ],\n)";
        let index = FieldIndex::scan(text);
        assert_eq!(index.find("actions", 0), Some((2, 5)));
        assert_eq!(index.find("name", 0), Some((3, 10)));
        assert_eq!(index.find("name", 1), Some((4, 10)));
        assert_eq!(index.find("kind", 1), Some((5, 10)));
        assert_eq!(index.find("name", 2), None);
        assert_eq!(
            index.find("Bindings", 0),
            None,
            "a struct name is not a field"
        );
    }

    #[test]
    fn skips_comments_strings_and_numbers() {
        let text = r##"// name: in a line comment
/* name: in a /* nested */ block comment */
(a: "name: in a string \" name:", b: r#"name: raw "# , c: 'n', d: 1e5, name: 2)"##;
        let index = FieldIndex::scan(text);
        assert_eq!(index.find("name", 0), Some((3, 72)));
        assert_eq!(index.find("name", 1), None);
        for field in ["a", "b", "c", "d"] {
            assert!(index.find(field, 0).is_some(), "field `{field}`");
        }
        assert_eq!(index.find("e5", 0), None);
    }

    #[test]
    fn siblings_belong_to_the_same_struct() {
        let text = "[\n    (action: \"A\", input: X, scale: None),\n    (scale: 2.0, action: \"B\", input: Key(\"W\")),\n    (action: \"C\", input: Y),\n]";
        let index = FieldIndex::scan(text);
        assert_eq!(
            index.find_sibling("scale", "action", 0),
            Some((2, 29)),
            "an explicit `scale: None` is still the field of its own binding"
        );
        assert_eq!(
            index.find_sibling("scale", "action", 1),
            Some((3, 6)),
            "fields in any order"
        );
        assert_eq!(
            index.find_sibling("scale", "action", 2),
            Some((4, 6)),
            "no `scale`: the anchor itself"
        );
        assert_eq!(index.find_sibling("scale", "action", 3), None);
        let nested = FieldIndex::scan(
            "(tick: 1, presses: [(action: \"F\", mouse: (1.0, 0.0))], mouse: (2.0, 0.0))",
        );
        assert_eq!(
            nested.find_sibling("mouse", "tick", 0),
            Some((1, 56)),
            "a nested struct's field is not a sibling"
        );
    }

    #[test]
    fn the_field_before_a_position() {
        let text = "(\n    a: 1,\n    b: [(a: 2), (a: Bad)],\n)";
        let index = FieldIndex::scan(text);
        assert_eq!(index.field_before(3, 25), Some(("a", 2)));
        assert_eq!(index.field_before(2, 9), Some(("a", 0)));
        assert_eq!(index.field_before(1, 1), None);
    }
}
