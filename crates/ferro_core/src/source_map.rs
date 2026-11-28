//! Positions in RON text: where a field path such as `entities[2].overrides.BotBrain.peek` is
//! written, and which field path is written at a position (ADR-0093). Loaders use it to give a
//! line and column to problems found after parsing (a missing file, a duplicate name, an
//! unknown component) and to cut the value of a field out of a file (see
//! [`RonSlice`](crate::RonSlice)).
//!
//! The scanner is tolerant and never fails: it knows just enough RON (comments, strings, raw
//! strings, characters, numbers, structs, tuples, lists, maps, `field: value` pairs and
//! `#![...]` attributes) to follow paths; malformed input gives a partial map. `Some(x)` is
//! transparent, as with RON's `IMPLICIT_SOME`. A key segment also matches an enum variant
//! written as `Burst(shots: 3)`, so the JSON-style path `mode.Burst.shots` is found too.

use std::ops::Range;

use crate::field_path::{self, PathSegment};

/// Deepest nesting followed; deeper groups are skipped whole (RON itself stops at 128).
const MAX_DEPTH: usize = 128;

/// A 1-based line and column in a text; columns count characters, as in RON's own errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextPos {
    /// Line, from 1.
    pub line: u32,
    /// Column in characters, from 1.
    pub column: u32,
}

impl TextPos {
    /// The position `line`:`column` (both 1-based).
    pub const fn new(line: u32, column: u32) -> Self {
        Self { line, column }
    }
}

/// Converts byte offsets of a text into [`TextPos`] and back.
#[derive(Debug, Clone)]
pub struct LineIndex<'a> {
    text: &'a str,
    /// Byte offset of the first character of every line.
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    /// Indexes the lines of `text`.
    pub fn new(text: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        Self { text, starts }
    }

    /// The position of byte `offset` (clamped to the text; an offset inside a character counts
    /// as the next character).
    pub fn position(&self, offset: usize) -> TextPos {
        let offset = offset.min(self.text.len());
        let line = self.starts.partition_point(|&start| start <= offset) - 1;
        let start = self.starts[line];
        let column = self.text[start..]
            .char_indices()
            .take_while(|&(i, _)| start + i < offset)
            .count();
        TextPos {
            line: to_u32(line + 1),
            column: to_u32(column + 1),
        }
    }

    /// The byte offset of `pos`, if the text has that line and column (the column just after
    /// the last character of a line is valid).
    pub fn offset(&self, pos: TextPos) -> Option<usize> {
        let line = usize::try_from(pos.line).ok()?.checked_sub(1)?;
        let start = *self.starts.get(line)?;
        let end = self
            .starts
            .get(line + 1)
            .map_or(self.text.len(), |next| next - 1);
        let column = usize::try_from(pos.column).ok()?.checked_sub(1)?;
        let line_text = &self.text[start..end];
        match line_text.char_indices().nth(column) {
            Some((i, _)) => Some(start + i),
            None if line_text.chars().count() == column => Some(end),
            None => None,
        }
    }
}

fn to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Where a field path is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// The field name or map key, for fields and map entries (not for list elements).
    pub key: Option<TextPos>,
    /// Start of the value, if one is written.
    pub value: Option<TextPos>,
    /// Bytes of the value in the text, if one is written.
    pub value_bytes: Option<Range<usize>>,
}

impl Location {
    /// The key if there is one, otherwise the value: where a message about the field points.
    pub fn position(&self) -> Option<TextPos> {
        self.key.or(self.value)
    }
}

/// The structure of one RON document, for looking up positions and field paths.
#[derive(Debug)]
pub struct SourceMap<'a> {
    text: &'a str,
    lines: LineIndex<'a>,
    root: Option<RonNode>,
}

impl<'a> SourceMap<'a> {
    /// Scans `text`; malformed input gives a partial map, never an error.
    pub fn new(text: &'a str) -> Self {
        let tokens = tokenize(text);
        let root = Parser {
            text,
            tokens: &tokens,
            next: 0,
        }
        .root();
        Self {
            text,
            lines: LineIndex::new(text),
            root,
        }
    }

    /// The scanned text.
    pub fn text(&self) -> &'a str {
        self.text
    }

    /// The value of the document (after any `#![...]` attributes), if the text has one.
    pub fn root(&self) -> Option<&RonNode> {
        self.root.as_ref()
    }

    /// The position of byte `offset`.
    pub fn position(&self, offset: usize) -> TextPos {
        self.lines.position(offset)
    }

    /// Where exactly `path` is written (`None` if any step of it is not written, or the path is
    /// malformed). The empty path is the whole document.
    pub fn find(&self, path: &str) -> Option<Location> {
        let segments = field_path::segments(path)?;
        let mut node = self.root.as_ref()?;
        let mut found = (None, Some(node));
        for (i, segment) in segments.iter().enumerate() {
            match step(node, segment) {
                Some(Step::Into { key, value }) => {
                    found = (key, value);
                    match value {
                        Some(value) => node = value,
                        None if i + 1 == segments.len() => {}
                        None => return None,
                    }
                }
                Some(Step::Stay) => {}
                None => return None,
            }
        }
        let (key, value) = found;
        Some(Location {
            key: key.map(|offset| self.position(offset)),
            value: value.map(|node| self.position(node.start)),
            value_bytes: value.map(|node| node.start..node.end),
        })
    }

    /// Where a message about `path` should point: the path itself if written, otherwise the
    /// nearest written field that contains it (a field left to its default points at its
    /// struct). `None` only when the text has no value at all or the path is malformed.
    pub fn locate(&self, path: &str) -> Option<TextPos> {
        let segments = field_path::segments(path)?;
        let mut node = self.root.as_ref()?;
        let mut best = node.start;
        for segment in &segments {
            match step(node, segment) {
                Some(Step::Into { key, value }) => {
                    best = key.or(value.map(|v| v.start)).unwrap_or(best);
                    match value {
                        Some(value) => node = value,
                        None => break,
                    }
                }
                Some(Step::Stay) => {}
                None => break,
            }
        }
        Some(self.position(best))
    }

    /// The path of the deepest field, map entry or element written at `pos`
    /// (`entities[0].name`), or `None` outside every field.
    pub fn path_at(&self, pos: TextPos) -> Option<String> {
        let offset = self.lines.offset(pos)?;
        self.path_at_offset(offset)
    }

    /// The path of the deepest field, map entry or element written at byte `offset`.
    pub fn path_at_offset(&self, offset: usize) -> Option<String> {
        let mut node = self.root.as_ref()?;
        let mut path = String::new();
        loop {
            match &node.shape {
                RonShape::Struct(fields) => {
                    let Some(field) = fields
                        .iter()
                        .find(|f| f.key_start <= offset && offset < f.end)
                    else {
                        break;
                    };
                    field_path::push_key(&mut path, &field.name);
                    match &field.value {
                        Some(value) if value.contains(offset) => node = value,
                        _ => break,
                    }
                }
                RonShape::Map(entries) => {
                    let Some(entry) = entries
                        .iter()
                        .find(|e| e.key.start <= offset && offset < e.end)
                    else {
                        break;
                    };
                    let Some(key) = &entry.key_text else {
                        break;
                    };
                    field_path::push_key(&mut path, key);
                    match &entry.value {
                        Some(value) if value.contains(offset) => node = value,
                        _ => break,
                    }
                }
                RonShape::List(items) | RonShape::Tuple(items) => {
                    let Some((index, item)) = items
                        .iter()
                        .enumerate()
                        .find(|(_, item)| item.contains(offset))
                    else {
                        break;
                    };
                    // `Name(x)`: a newtype struct or variant, transparent like `Some(x)`.
                    let newtype = node.name.is_some() && items.len() == 1;
                    if !newtype {
                        field_path::push_index(&mut path, index);
                    }
                    node = item;
                }
                RonShape::Leaf => break,
            }
        }
        (!path.is_empty()).then_some(path)
    }
}

/// One step along a path.
enum Step<'n> {
    /// Into a field, map entry or element: the byte offset of its key and its value.
    Into {
        key: Option<usize>,
        value: Option<&'n RonNode>,
    },
    /// The segment names the enum variant written here (`Burst(...)`): same node.
    Stay,
}

fn step<'n>(node: &'n RonNode, segment: &PathSegment<'_>) -> Option<Step<'n>> {
    let found = match (segment, &node.shape) {
        (PathSegment::Key(key), RonShape::Struct(fields)) => fields
            .iter()
            .find(|f| f.name == key.as_ref())
            .map(|f| Step::Into {
                key: Some(f.key_start),
                value: f.value.as_ref(),
            }),
        (PathSegment::Key(key), RonShape::Map(entries)) => entries
            .iter()
            .find(|e| e.key_text.as_deref() == Some(key.as_ref()))
            .map(|e| Step::Into {
                key: Some(e.key.start),
                value: e.value.as_ref(),
            }),
        (PathSegment::Index(index), RonShape::List(items) | RonShape::Tuple(items)) => {
            items.get(*index).map(|item| Step::Into {
                key: None,
                value: Some(item),
            })
        }
        (PathSegment::Index(index), RonShape::Map(entries)) => {
            let key = index.to_string();
            entries
                .iter()
                .find(|e| e.key_text.as_deref() == Some(key.as_str()))
                .map(|e| Step::Into {
                    key: Some(e.key.start),
                    value: e.value.as_ref(),
                })
        }
        _ => None,
    };
    found.or_else(|| match segment {
        // The variant written here: `Burst(shots: 3)` stays, `Fixed(x)` goes into `x`.
        PathSegment::Key(key) if node.name.as_deref() == Some(key.as_ref()) => match &node.shape {
            RonShape::Tuple(items) if items.len() == 1 => Some(Step::Into {
                key: None,
                value: items.first(),
            }),
            _ => Some(Step::Stay),
        },
        _ => None,
    })
}

/// A value written in the text, as the scanner understood it (`Some(x)` is already `x`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RonNode {
    /// Byte offset of its first character (of the name, for `Name(...)`).
    pub start: usize,
    /// Byte offset just after it.
    pub end: usize,
    /// The identifier written before `(`: struct, tuple struct or variant name.
    pub name: Option<String>,
    /// What is inside.
    pub shape: RonShape,
}

impl RonNode {
    /// Whether byte `offset` is inside the value.
    pub fn contains(&self, offset: usize) -> bool {
        self.start <= offset && offset < self.end
    }
}

/// The parts of a [`RonNode`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RonShape {
    /// `Name(field: value, ...)` or `(field: value, ...)`: structs and struct variants.
    Struct(Vec<RonField>),
    /// `Name(a, b)`, `(a, b)` or `()`.
    Tuple(Vec<RonNode>),
    /// `[a, b]`.
    List(Vec<RonNode>),
    /// `{key: value, ...}`.
    Map(Vec<RonEntry>),
    /// Strings, numbers, characters, unit variants and anything else without parts.
    Leaf,
}

/// A `name: value` field of a struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RonField {
    /// The field name.
    pub name: String,
    /// Byte offset of the name.
    pub key_start: usize,
    /// End of the value (or of the `:` when no value is written).
    pub end: usize,
    /// The value, if one is written.
    pub value: Option<RonNode>,
}

/// A `key: value` entry of a map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RonEntry {
    /// The key as written.
    pub key: RonNode,
    /// The key as text: a string's content, an identifier or a number as written.
    pub key_text: Option<String>,
    /// End of the value (or of the key when no value is written).
    pub end: usize,
    /// The value, if one is written.
    pub value: Option<RonNode>,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Open(char),
    Close,
    Comma,
    Colon,
    Ident(String),
    /// A string literal and its content, when the escapes could be read.
    Str(Option<String>),
    Atom,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    bytes: Range<usize>,
}

/// Walks the characters of the text.
struct Scanner<'a> {
    text: &'a str,
    chars: Vec<(usize, char)>,
    next: usize,
}

impl Scanner<'_> {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.next + ahead).map(|&(_, c)| c)
    }

    fn offset(&self) -> usize {
        self.chars
            .get(self.next)
            .map_or(self.text.len(), |&(offset, _)| offset)
    }

    fn bump(&mut self) -> Option<char> {
        let &(_, c) = self.chars.get(self.next)?;
        self.next += 1;
        Some(c)
    }

    fn bump_while(&mut self, keep: impl Fn(char) -> bool) {
        while self.peek(0).is_some_and(&keep) {
            self.bump();
        }
    }

    /// `"..."` or `'x'` with backslash escapes, starting at the quote; returns the content of a
    /// string when its escapes are understood.
    fn quoted(&mut self, quote: char) -> Option<String> {
        self.bump();
        let mut content = Some(String::new());
        while let Some(c) = self.bump() {
            match c {
                '\\' => {
                    let escaped = self.escape();
                    match (&mut content, escaped) {
                        (Some(text), Some(c)) => text.push(c),
                        _ => content = None,
                    }
                }
                '\n' if quote == '\'' => return None,
                c if c == quote => return content,
                c => {
                    if let Some(text) = &mut content {
                        text.push(c);
                    }
                }
            }
        }
        None
    }

    /// The character of an escape whose backslash was just read.
    fn escape(&mut self) -> Option<char> {
        Some(match self.bump()? {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            '0' => '\0',
            '\\' => '\\',
            '"' => '"',
            '\'' => '\'',
            'x' => {
                let hex: String = [self.bump()?, self.bump()?].iter().collect();
                char::from(u8::from_str_radix(&hex, 16).ok()?)
            }
            'u' if self.peek(0) == Some('{') => {
                self.bump();
                let mut hex = String::new();
                while let Some(c) = self.bump() {
                    if c == '}' {
                        break;
                    }
                    hex.push(c);
                }
                char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?
            }
            _ => return None,
        })
    }

    /// Number of `#` of the raw string whose `r` is `ahead` characters away, if one starts there.
    fn raw_string_ahead(&self, ahead: usize) -> Option<usize> {
        let mut hashes = 0;
        while self.peek(ahead + 1 + hashes) == Some('#') {
            hashes += 1;
        }
        (self.peek(ahead + 1 + hashes) == Some('"')).then_some(hashes)
    }

    /// `r#"..."#` with `hashes` `#`, starting at the `r`; returns its content.
    fn raw_string(&mut self, hashes: usize) -> Option<String> {
        for _ in 0..hashes + 2 {
            self.bump();
        }
        let start = self.offset();
        while let Some(c) = self.peek(0) {
            if c == '"' && (0..hashes).all(|k| self.peek(1 + k) == Some('#')) {
                let content = self.text[start..self.offset()].to_owned();
                for _ in 0..hashes + 1 {
                    self.bump();
                }
                return Some(content);
            }
            self.bump();
        }
        None
    }

    /// `/* ... */`, nested as in RON.
    fn block_comment(&mut self) {
        self.bump();
        self.bump();
        let mut depth = 1usize;
        while depth > 0 {
            match self.bump() {
                None => break,
                Some('/') if self.peek(0) == Some('*') => {
                    self.bump();
                    depth += 1;
                }
                Some('*') if self.peek(0) == Some('/') => {
                    self.bump();
                    depth -= 1;
                }
                Some(_) => {}
            }
        }
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut s = Scanner {
        text,
        chars: text.char_indices().collect(),
        next: 0,
    };
    let mut tokens = Vec::new();
    while let Some(c) = s.peek(0) {
        let start = s.offset();
        let kind = match c {
            c if c.is_whitespace() => {
                s.bump();
                continue;
            }
            '/' if s.peek(1) == Some('/') => {
                s.bump_while(|c| c != '\n');
                continue;
            }
            '/' if s.peek(1) == Some('*') => {
                s.block_comment();
                continue;
            }
            '(' | '[' | '{' => {
                s.bump();
                Kind::Open(c)
            }
            ')' | ']' | '}' => {
                s.bump();
                Kind::Close
            }
            ',' => {
                s.bump();
                Kind::Comma
            }
            ':' => {
                s.bump();
                Kind::Colon
            }
            '"' => Kind::Str(s.quoted('"')),
            '\'' => {
                s.quoted('\'');
                Kind::Atom
            }
            'b' if matches!(s.peek(1), Some('"' | '\'')) => {
                s.bump();
                s.quoted(s.peek(0).unwrap_or('"'));
                Kind::Atom
            }
            'b' if s.peek(1) == Some('r') && s.raw_string_ahead(1).is_some() => {
                let hashes = s.raw_string_ahead(1).unwrap_or(0);
                s.bump();
                s.raw_string(hashes);
                Kind::Atom
            }
            'r' if s.raw_string_ahead(0).is_some() => {
                let hashes = s.raw_string_ahead(0).unwrap_or(0);
                Kind::Str(s.raw_string(hashes))
            }
            'r' if s.peek(1) == Some('#') && s.peek(2).is_some_and(is_ident_start) => {
                s.bump();
                s.bump();
                let name_start = s.offset();
                s.bump_while(is_ident_char);
                Kind::Ident(text[name_start..s.offset()].to_owned())
            }
            c if is_ident_start(c) => {
                s.bump_while(is_ident_char);
                Kind::Ident(text[start..s.offset()].to_owned())
            }
            _ => {
                // Numbers (`-1.5e3`, `0x1F`, `1_000`), `#`, `!` and anything unexpected.
                s.bump();
                if c.is_ascii_digit() || matches!(c, '-' | '+' | '.') {
                    s.bump_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
                    // An exponent sign: `1e-5`.
                    while matches!(s.peek(0), Some('-' | '+'))
                        && text[start..s.offset()].ends_with(['e', 'E'])
                    {
                        s.bump();
                        s.bump_while(|c| c.is_alphanumeric() || c == '_');
                    }
                }
                Kind::Atom
            }
        };
        tokens.push(Token {
            kind,
            bytes: start..s.offset(),
        });
    }
    tokens
}

struct Parser<'t> {
    text: &'t str,
    tokens: &'t [Token],
    next: usize,
}

impl Parser<'_> {
    /// The first value after the attributes (`#![enable(...)]`).
    fn root(&mut self) -> Option<RonNode> {
        loop {
            let token = self.tokens.get(self.next)?;
            if token.kind == Kind::Atom && &self.text[token.bytes.clone()] == "#" {
                self.next += 1;
                if self.peek_text() == Some("!") {
                    self.next += 1;
                }
                if self.kind() == Some(&Kind::Open('[')) {
                    self.skip_group();
                }
                continue;
            }
            match self.value(0) {
                Some(node) => return Some(node),
                None => self.next += 1,
            }
        }
    }

    fn kind(&self) -> Option<&Kind> {
        self.tokens.get(self.next).map(|t| &t.kind)
    }

    fn peek_text(&self) -> Option<&str> {
        self.tokens
            .get(self.next)
            .map(|t| &self.text[t.bytes.clone()])
    }

    fn at_field(&self) -> bool {
        matches!(self.kind(), Some(Kind::Ident(_)))
            && self.tokens.get(self.next + 1).map(|t| &t.kind) == Some(&Kind::Colon)
    }

    fn last_end(&self, start: usize) -> usize {
        self.tokens.last().map_or(start, |t| t.bytes.end)
    }

    /// The value starting at the next token; `None`, consuming nothing, at a `,`, a `:` or a
    /// closing bracket.
    fn value(&mut self, depth: usize) -> Option<RonNode> {
        let token = self.tokens.get(self.next)?.clone();
        let leaf = RonNode {
            start: token.bytes.start,
            end: token.bytes.end,
            name: None,
            shape: RonShape::Leaf,
        };
        match token.kind {
            Kind::Close | Kind::Comma | Kind::Colon => None,
            Kind::Atom | Kind::Str(_) => {
                self.next += 1;
                Some(leaf)
            }
            Kind::Ident(name) => {
                self.next += 1;
                if self.kind() != Some(&Kind::Open('(')) {
                    return Some(leaf);
                }
                let mut node = self.group(token.bytes.start, depth);
                if name == "Some"
                    && let RonShape::Tuple(items) = &mut node.shape
                    && items.len() == 1
                {
                    return items.pop();
                }
                node.name = Some(name);
                Some(node)
            }
            Kind::Open(_) if depth >= MAX_DEPTH => Some(self.skip_group()),
            Kind::Open('(') => Some(self.group(token.bytes.start, depth)),
            Kind::Open('[') => Some(self.list(token.bytes.start, depth)),
            Kind::Open(_) => Some(self.map(token.bytes.start, depth)),
        }
    }

    /// `(...)` at the next token: a struct if it starts with `name:`, a tuple otherwise.
    fn group(&mut self, start: usize, depth: usize) -> RonNode {
        if depth >= MAX_DEPTH {
            let mut node = self.skip_group();
            node.start = start;
            return node;
        }
        self.next += 1;
        let is_struct = self.at_field();
        let mut fields = Vec::new();
        let mut items = Vec::new();
        let end = loop {
            match self.kind() {
                None => break self.last_end(start),
                Some(Kind::Close) => break self.close(),
                Some(Kind::Comma | Kind::Colon) => self.next += 1,
                _ if is_struct && self.at_field() => {
                    let name_token = &self.tokens[self.next];
                    let key_start = name_token.bytes.start;
                    let name = match &name_token.kind {
                        Kind::Ident(name) => name.clone(),
                        _ => String::new(),
                    };
                    let colon_end = self.tokens[self.next + 1].bytes.end;
                    self.next += 2;
                    let value = self.value(depth + 1);
                    fields.push(RonField {
                        name,
                        key_start,
                        end: value.as_ref().map_or(colon_end, |v| v.end),
                        value,
                    });
                }
                _ => match self.value(depth + 1) {
                    Some(item) => items.push(item),
                    None => self.next += 1,
                },
            }
        };
        RonNode {
            start,
            end,
            name: None,
            shape: if is_struct {
                RonShape::Struct(fields)
            } else {
                RonShape::Tuple(items)
            },
        }
    }

    /// `[...]` at the next token.
    fn list(&mut self, start: usize, depth: usize) -> RonNode {
        self.next += 1;
        let mut items = Vec::new();
        let end = loop {
            match self.kind() {
                None => break self.last_end(start),
                Some(Kind::Close) => break self.close(),
                Some(Kind::Comma | Kind::Colon) => self.next += 1,
                _ => match self.value(depth + 1) {
                    Some(item) => items.push(item),
                    None => self.next += 1,
                },
            }
        };
        RonNode {
            start,
            end,
            name: None,
            shape: RonShape::List(items),
        }
    }

    /// `{...}` at the next token: `key: value` entries.
    fn map(&mut self, start: usize, depth: usize) -> RonNode {
        self.next += 1;
        let mut entries = Vec::new();
        let end = loop {
            match self.kind() {
                None => break self.last_end(start),
                Some(Kind::Close) => break self.close(),
                Some(Kind::Comma | Kind::Colon) => self.next += 1,
                _ => {
                    let key_text = match self.kind() {
                        Some(Kind::Str(content)) => content.clone(),
                        Some(Kind::Ident(name)) => Some(name.clone()),
                        Some(Kind::Atom) => self.peek_text().map(str::to_owned),
                        _ => None,
                    };
                    let Some(key) = self.value(depth + 1) else {
                        self.next += 1;
                        continue;
                    };
                    // A key that is a group (`(1, 2): x`) has no text.
                    let key_text = if matches!(key.shape, RonShape::Leaf) {
                        key_text
                    } else {
                        None
                    };
                    let mut entry_end = key.end;
                    let mut value = None;
                    if self.kind() == Some(&Kind::Colon) {
                        entry_end = self.tokens[self.next].bytes.end;
                        self.next += 1;
                        value = self.value(depth + 1);
                        if let Some(value) = &value {
                            entry_end = value.end;
                        }
                    }
                    entries.push(RonEntry {
                        key,
                        key_text,
                        end: entry_end,
                        value,
                    });
                }
            }
        };
        RonNode {
            start,
            end,
            name: None,
            shape: RonShape::Map(entries),
        }
    }

    /// Consumes the closing bracket at the next token and returns the byte after it.
    fn close(&mut self) -> usize {
        let end = self.tokens[self.next].bytes.end;
        self.next += 1;
        end
    }

    /// Skips the bracketed group at the next token without looking inside.
    fn skip_group(&mut self) -> RonNode {
        let start = self
            .tokens
            .get(self.next)
            .map_or(self.text.len(), |t| t.bytes.start);
        let mut depth = 0usize;
        while let Some(token) = self.tokens.get(self.next) {
            self.next += 1;
            match token.kind {
                Kind::Open(_) => depth += 1,
                Kind::Close => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return RonNode {
                            start,
                            end: token.bytes.end,
                            name: None,
                            shape: RonShape::Leaf,
                        };
                    }
                }
                _ => {}
            }
        }
        RonNode {
            start,
            end: self.last_end(start),
            name: None,
            shape: RonShape::Leaf,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LineIndex, SourceMap, TextPos};

    fn pos(line: u32, column: u32) -> TextPos {
        TextPos::new(line, column)
    }

    /// The scene of design §5, as written there.
    const SCENE: &str = r#"// scenes/range_a.ron
Scene(
    seed: 42,
    style: "style/default.ron",
    environment: Environment(
        sky_hdri: "hdri/clear_noon.ktx2",
        sun: Sun(direction: (-0.4, -1.0, -0.3), color: (1.0, 0.96, 0.9), intensity: 6.0),
        probes: "baked/range_a.probes",
    ),
    entities: [
        (name: "floor", prefab: "prefabs/floor_tile.ron",
         transform: (pos: (0, 0, 0), scale: (20, 1, 20))),
        (name: "bot_1", prefab: "prefabs/bot.ron",
         transform: (pos: (8, 0, 4), yaw_deg: 180),
         overrides: { "BotBrain": (reaction_ms: 220, peek: Wide) }),
        (name: "player_spawn", components: { "SpawnPoint": () },
         transform: (pos: (0, 0, -6))),
    ],
)
"#;

    /// The prefab of design §5.
    const PREFAB: &str = r#"// prefabs/bot.ron
Prefab(
    components: {
        "MeshRenderer": (mesh: "models/bot.glb#mesh0", material: "materials/bot_red.ron"),
        "Hitboxes": (head: (radius: 0.14, offset: (0, 1.62, 0)), body: (half: (0.22, 0.4, 0.15), offset: (0, 1.15, 0))),
        "Health": (max: 150),
        "BotBrain": (reaction_ms: 250, peek: Jiggle),
    },
    children: [ (name: "weapon", prefab: "prefabs/rifle.ron") ],
)
"#;

    fn located(map: &SourceMap<'_>, path: &str) -> Option<(Option<TextPos>, Option<TextPos>)> {
        map.find(path)
            .map(|location| (location.key, location.value))
    }

    #[test]
    fn finds_fields_map_keys_and_elements_of_the_design_scene() {
        let map = SourceMap::new(SCENE);
        assert_eq!(
            located(&map, "seed"),
            Some((Some(pos(3, 5)), Some(pos(3, 11))))
        );
        assert_eq!(
            located(&map, "environment.sun.intensity"),
            Some((Some(pos(7, 74)), Some(pos(7, 85))))
        );
        assert_eq!(
            located(&map, "environment.sun.direction[1]"),
            Some((None, Some(pos(7, 36))))
        );
        assert_eq!(located(&map, "entities[0]"), Some((None, Some(pos(11, 9)))));
        assert_eq!(
            located(&map, "entities[1].prefab"),
            Some((Some(pos(13, 25)), Some(pos(13, 33))))
        );
        assert_eq!(
            located(&map, "entities[1].overrides.BotBrain"),
            Some((Some(pos(15, 23)), Some(pos(15, 35))))
        );
        assert_eq!(
            located(&map, "entities[1].overrides.BotBrain.peek"),
            Some((Some(pos(15, 54)), Some(pos(15, 60))))
        );
        assert_eq!(
            located(&map, r#"entities[2].components["SpawnPoint"]"#),
            Some((Some(pos(16, 46)), Some(pos(16, 60))))
        );
        assert_eq!(map.find("entities[3]"), None);
        assert_eq!(map.find("entities[1].overrides.Health"), None);
        assert_eq!(map.find("entities..x"), None, "malformed path");
        let whole = map.find("").expect("the document");
        assert_eq!(whole.value, Some(pos(2, 1)));
    }

    #[test]
    fn value_bytes_cut_out_the_written_value() {
        let map = SourceMap::new(SCENE);
        let slice = |path: &str| {
            let bytes = map.find(path).and_then(|l| l.value_bytes).expect("written");
            &SCENE[bytes]
        };
        assert_eq!(
            slice("entities[1].overrides.BotBrain"),
            "(reaction_ms: 220, peek: Wide)"
        );
        assert_eq!(slice("entities[2].components.SpawnPoint"), "()");
        assert_eq!(slice("entities[0].transform.scale"), "(20, 1, 20)");
        assert_eq!(slice("style"), "\"style/default.ron\"");
        let prefab = SourceMap::new(PREFAB);
        let hitboxes = prefab
            .find("components.Hitboxes")
            .and_then(|l| l.value_bytes)
            .expect("written");
        assert!(PREFAB[hitboxes].starts_with("(head: (radius: 0.14"));
        assert_eq!(
            prefab
                .find("components.MeshRenderer.material")
                .map(|l| l.value),
            Some(Some(pos(4, 66)))
        );
        assert_eq!(
            prefab.find("children[0].prefab").map(|l| l.key),
            Some(Some(pos(9, 34)))
        );
    }

    #[test]
    fn locate_falls_back_to_the_nearest_written_value() {
        let map = SourceMap::new(SCENE);
        assert_eq!(map.locate("entities[1].prefab"), Some(pos(13, 25)));
        assert_eq!(
            map.locate("entities[0].transform.rotation"),
            Some(pos(12, 10)),
            "a field left out points at its struct's field"
        );
        assert_eq!(map.locate("entities[7].name"), Some(pos(10, 5)), "the list");
        assert_eq!(map.locate("nothing"), Some(pos(2, 1)), "the document");
        assert_eq!(SourceMap::new("// only a comment").locate("x"), None);
    }

    #[test]
    fn finds_the_path_at_a_position() {
        let map = SourceMap::new(SCENE);
        assert_eq!(map.path_at(pos(3, 12)).as_deref(), Some("seed"));
        assert_eq!(
            map.path_at(pos(15, 60)).as_deref(),
            Some("entities[1].overrides.BotBrain.peek")
        );
        assert_eq!(
            map.path_at(pos(15, 25)).as_deref(),
            Some("entities[1].overrides.BotBrain"),
            "inside the key"
        );
        assert_eq!(
            map.path_at(pos(7, 37)).as_deref(),
            Some("environment.sun.direction[1]")
        );
        assert_eq!(map.path_at(pos(11, 9)).as_deref(), Some("entities[0]"));
        assert_eq!(map.path_at(pos(1, 3)), None, "a comment before the scene");
        assert_eq!(map.path_at(pos(99, 1)), None, "no such line");
    }

    #[test]
    fn variants_some_and_quoted_keys() {
        let text = r#"(
            mode: Burst(shots: 3),
            sight: Some((zoom: 2.0)),
            text: Literal("x"),
            streams: {"bot ai": 1, plain: 2, 7: 3, "q\"t": 4},
        )"#;
        let map = SourceMap::new(text);
        assert_eq!(
            map.find("mode.Burst.shots").map(|l| l.key),
            Some(Some(pos(2, 25)))
        );
        assert_eq!(
            map.find("mode.shots").map(|l| l.key),
            Some(Some(pos(2, 25)))
        );
        assert_eq!(
            map.find("sight.zoom").map(|l| l.key),
            Some(Some(pos(3, 26)))
        );
        assert_eq!(map.path_at(pos(3, 33)).as_deref(), Some("sight.zoom"));
        assert_eq!(map.path_at(pos(4, 27)).as_deref(), Some("text"), "newtype");
        assert_eq!(
            map.find(r#"streams["bot ai"]"#).map(|l| l.value),
            Some(Some(pos(5, 33)))
        );
        assert_eq!(
            map.find("streams.plain").map(|l| l.value),
            Some(Some(pos(5, 43)))
        );
        assert_eq!(
            map.find("streams[7]").map(|l| l.value),
            Some(Some(pos(5, 49)))
        );
        assert_eq!(
            map.find(r#"streams["q\"t"]"#).map(|l| l.value),
            Some(Some(pos(5, 60)))
        );
        assert_eq!(
            map.path_at(pos(5, 32)).as_deref(),
            Some(r#"streams["bot ai"]"#)
        );
    }

    #[test]
    fn comments_strings_and_attributes_are_skipped() {
        let text = r##"#![enable(implicit_some)]
// a: ( comment with brackets ] and "quotes"
/* nested /* block: */ comment ) */
(a: "b: (not a field", c: r#"raw "d: x" string"#, e: 'f', g: -1.5e-3, h: [1, 2], i: b"j")"##;
        let map = SourceMap::new(text);
        for (field, column) in [
            ("a", 2),
            ("c", 24),
            ("e", 51),
            ("g", 59),
            ("h", 71),
            ("i", 82),
        ] {
            assert_eq!(
                map.find(field).and_then(|l| l.key),
                Some(pos(4, column)),
                "{field}"
            );
        }
        assert_eq!(map.find("b"), None);
        assert_eq!(map.find("d"), None);
        assert_eq!(map.find("h[1]").map(|l| l.value), Some(Some(pos(4, 78))));
    }

    #[test]
    fn malformed_and_deep_input_never_fails() {
        let deep = format!("(a: {}", "[".repeat(100_000));
        let map = SourceMap::new(&deep);
        assert_eq!(map.find("a[0][0]").map(|l| l.value), Some(Some(pos(1, 7))));
        let unterminated = SourceMap::new("(a: [(b: \"x");
        assert_eq!(
            unterminated.find("a[0].b").map(|l| l.key),
            Some(Some(pos(1, 7)))
        );
        for text in ["", ")", "(:", "{:}", "(a:", "{1}", "Some(", "r#", "'"] {
            let map = SourceMap::new(text);
            let _ = map.find("a.b[0]");
            let _ = map.path_at(pos(1, 1));
        }
    }

    #[test]
    fn line_index_counts_characters() {
        let text = "ab\nçé:x\n\nz";
        let lines = LineIndex::new(text);
        assert_eq!(lines.position(0), pos(1, 1));
        assert_eq!(lines.position(3), pos(2, 1));
        let colon = text.find(':').expect("colon");
        assert_eq!(
            lines.position(colon),
            pos(2, 3),
            "two characters, four bytes"
        );
        assert_eq!(lines.position(text.len()), pos(4, 2));
        assert_eq!(lines.offset(pos(2, 3)), Some(colon));
        assert_eq!(lines.offset(pos(3, 1)), Some(10), "an empty line");
        assert_eq!(
            lines.offset(pos(1, 3)),
            Some(2),
            "just after the last character"
        );
        assert_eq!(lines.offset(pos(1, 4)), None);
        assert_eq!(lines.offset(pos(5, 1)), None);
        assert_eq!(lines.offset(pos(0, 1)), None);
    }
}
