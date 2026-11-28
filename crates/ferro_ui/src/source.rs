//! Positions in the RON text of a screen: the line and column of a field path, and the field
//! path at a line and column. They give every screen diagnostic a file position and a field
//! (design principle 6), also for problems found after parsing.
//!
//! The scanner is tolerant and never fails: it knows just enough RON (comments, strings, raw
//! strings, characters, groups, lists, maps and `field: value` pairs) to follow a path such as
//! `nodes[3].style.outline.opacity`. `Some(x)` is transparent, as with RON's `IMPLICIT_SOME`.
//! Columns count characters from 1, like the positions in RON's own errors.

use std::fmt::Write as _;
use std::ops::Range;

/// Deepest nesting followed; deeper groups are skipped whole (RON itself stops at 128).
const MAX_DEPTH: usize = 128;

/// A 1-based line and column; columns count characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Pos {
    /// Line, from 1.
    pub(crate) line: u32,
    /// Column in characters, from 1.
    pub(crate) column: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open(char),
    Close,
    Comma,
    Colon,
    Ident,
    Atom,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    start: Pos,
    end: Pos,
    bytes: Range<usize>,
}

/// A value of the RON text with its extent (`end` is the position just after it).
#[derive(Debug)]
struct Node {
    start: Pos,
    end: Pos,
    shape: Shape,
}

#[derive(Debug)]
enum Shape {
    /// `Name(field: value, ...)` or `(field: value, ...)`: structs and struct variants.
    Struct(Vec<Field>),
    /// `[a, b]`: elements addressed by index.
    List(Vec<Node>),
    /// `Name(a, b)` or `(a, b)`: not addressable in field paths, kept to unwrap `Some(x)`.
    Tuple(Vec<Node>),
    /// Maps, strings, numbers, unit variants: nothing addressable inside.
    Leaf,
}

#[derive(Debug)]
struct Field {
    name: String,
    start: Pos,
    end: Pos,
    value: Option<Node>,
}

impl Node {
    fn contains(&self, pos: Pos) -> bool {
        self.start <= pos && pos < self.end
    }

    /// The only item of a one-item tuple, taken out.
    fn take_single_item(&mut self) -> Option<Node> {
        match &mut self.shape {
            Shape::Tuple(items) if items.len() == 1 => items.pop(),
            _ => None,
        }
    }
}

/// The structure of one RON document, for looking up positions and field paths.
pub(crate) struct SourceMap<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    root: Option<Node>,
}

impl<'a> SourceMap<'a> {
    /// Scans `text`; malformed input gives a partial map, never an error.
    pub(crate) fn new(text: &'a str) -> Self {
        let tokens = tokenize(text);
        let root = Parser {
            text,
            tokens: &tokens,
            next: 0,
        }
        .root();
        Self { text, tokens, root }
    }

    /// Where the field at `path` (e.g. `nodes[2].max`) is written: its name, or for a field
    /// left to its default the nearest enclosing value that is written.
    pub(crate) fn locate(&self, path: &str) -> Option<Pos> {
        let mut node = self.root.as_ref()?;
        let mut best = node.start;
        for segment in segments(path) {
            match (segment, &node.shape) {
                (Segment::Field(name), Shape::Struct(fields)) => {
                    let Some(field) = fields.iter().find(|f| f.name == name) else {
                        break;
                    };
                    best = field.start;
                    match &field.value {
                        Some(value) => node = value,
                        None => break,
                    }
                }
                (Segment::Index(index), Shape::List(items)) => {
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    best = item.start;
                    node = item;
                }
                _ => break,
            }
        }
        Some(best)
    }

    /// The path of the deepest field or list element written at `pos`, e.g. `nodes[0].text`.
    pub(crate) fn path_at(&self, pos: Pos) -> Option<String> {
        let mut node = self.root.as_ref()?;
        let mut path = String::new();
        loop {
            match &node.shape {
                Shape::Struct(fields) => {
                    let Some(field) = fields.iter().find(|f| f.start <= pos && pos < f.end) else {
                        break;
                    };
                    if !path.is_empty() {
                        path.push('.');
                    }
                    path.push_str(&field.name);
                    match &field.value {
                        Some(value) if value.contains(pos) => node = value,
                        _ => break,
                    }
                }
                Shape::List(items) => {
                    let Some((index, item)) = items
                        .iter()
                        .enumerate()
                        .find(|(_, item)| item.contains(pos))
                    else {
                        break;
                    };
                    let _ = write!(path, "[{index}]");
                    node = item;
                }
                Shape::Tuple(_) | Shape::Leaf => break,
            }
        }
        (!path.is_empty()).then_some(path)
    }

    /// The source text of the token that starts at `pos`, if any.
    pub(crate) fn token_at(&self, pos: Pos) -> Option<&'a str> {
        self.tokens
            .iter()
            .find(|token| token.start == pos)
            .map(|token| &self.text[token.bytes.clone()])
    }
}

enum Segment<'p> {
    Field(&'p str),
    Index(usize),
}

/// `a.b[1][2].c` as `a`, `b`, `[1]`, `[2]`, `c`; a malformed index ends the path.
fn segments(path: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    for part in path.split('.') {
        let (name, mut rest) = part.split_at(part.find('[').unwrap_or(part.len()));
        if !name.is_empty() {
            out.push(Segment::Field(name));
        }
        while let Some(inner) = rest.strip_prefix('[') {
            let Some((index, tail)) = inner.split_once(']') else {
                return out;
            };
            let Ok(index) = index.parse() else {
                return out;
            };
            out.push(Segment::Index(index));
            rest = tail;
        }
    }
    out
}

/// Walks the characters of the text, tracking line and column.
struct Scanner<'a> {
    text: &'a str,
    chars: Vec<(usize, char)>,
    next: usize,
    pos: Pos,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            chars: text.char_indices().collect(),
            next: 0,
            pos: Pos { line: 1, column: 1 },
        }
    }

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
        if c == '\n' {
            self.pos.line = self.pos.line.saturating_add(1);
            self.pos.column = 1;
        } else {
            self.pos.column = self.pos.column.saturating_add(1);
        }
        Some(c)
    }

    fn bump_while(&mut self, keep: impl Fn(char) -> bool) {
        while self.peek(0).is_some_and(&keep) {
            self.bump();
        }
    }

    /// The quoted part of `"..."` or `'x'`, with backslash escapes; an unterminated character
    /// literal stops at the end of the line.
    fn quoted(&mut self, quote: char) {
        self.bump();
        while let Some(c) = self.bump() {
            match c {
                '\\' => {
                    self.bump();
                }
                '\n' if quote == '\'' => break,
                c if c == quote => break,
                _ => {}
            }
        }
    }

    /// Number of `#` of the raw string whose `r` is `ahead` characters away, if one starts there.
    fn raw_string_ahead(&self, ahead: usize) -> Option<usize> {
        let mut hashes = 0;
        while self.peek(ahead + 1 + hashes) == Some('#') {
            hashes += 1;
        }
        (self.peek(ahead + 1 + hashes) == Some('"')).then_some(hashes)
    }

    /// `r#"..."#` with `hashes` `#`, starting at the `r`.
    fn raw_string(&mut self, hashes: usize) {
        for _ in 0..hashes + 2 {
            self.bump();
        }
        while let Some(c) = self.bump() {
            if c == '"' && (0..hashes).all(|k| self.peek(k) == Some('#')) {
                for _ in 0..hashes {
                    self.bump();
                }
                break;
            }
        }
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
    let mut s = Scanner::new(text);
    let mut tokens = Vec::new();
    while let Some(c) = s.peek(0) {
        let (start, first_byte) = (s.pos, s.offset());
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
            '"' | '\'' => {
                s.quoted(c);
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
                s.raw_string(hashes);
                Kind::Atom
            }
            'r' if s.peek(1) == Some('#') && s.peek(2).is_some_and(is_ident_start) => {
                s.bump();
                s.bump();
                s.bump_while(is_ident_char);
                Kind::Ident
            }
            c if is_ident_start(c) => {
                s.bump_while(is_ident_char);
                Kind::Ident
            }
            _ => {
                // Numbers (`-1.5e3`, `0x1F`, `1_000`) and anything unexpected.
                s.bump();
                s.bump_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '+' | '-'));
                Kind::Atom
            }
        };
        tokens.push(Token {
            kind,
            start,
            end: s.pos,
            bytes: first_byte..s.offset(),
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
    /// The first struct at the top level (skipping attributes such as `#![enable(...)]`).
    fn root(&mut self) -> Option<Node> {
        while self.next < self.tokens.len() {
            match self.value(0) {
                Some(node) if matches!(node.shape, Shape::Struct(_)) => return Some(node),
                Some(_) => {}
                None => self.next += 1,
            }
        }
        None
    }

    fn kind(&self) -> Option<Kind> {
        self.tokens.get(self.next).map(|t| t.kind)
    }

    fn at_field(&self) -> bool {
        self.kind() == Some(Kind::Ident)
            && self.tokens.get(self.next + 1).map(|t| t.kind) == Some(Kind::Colon)
    }

    /// The value starting at the next token; `None`, consuming nothing, at a `,`, a `:` or a
    /// closing bracket.
    fn value(&mut self, depth: usize) -> Option<Node> {
        let token = self.tokens.get(self.next)?.clone();
        let leaf = Node {
            start: token.start,
            end: token.end,
            shape: Shape::Leaf,
        };
        match token.kind {
            Kind::Close | Kind::Comma | Kind::Colon => None,
            Kind::Atom => {
                self.next += 1;
                Some(leaf)
            }
            Kind::Ident => {
                self.next += 1;
                if self.kind() != Some(Kind::Open('(')) {
                    return Some(leaf);
                }
                let mut node = self.group(token.start, depth);
                if &self.text[token.bytes.clone()] == "Some"
                    && let Some(inner) = node.take_single_item()
                {
                    return Some(inner);
                }
                Some(node)
            }
            Kind::Open('(') => Some(self.group(token.start, depth)),
            Kind::Open('[') if depth < MAX_DEPTH => Some(self.list(token.start, depth)),
            Kind::Open(_) => Some(self.skip_group(token.start)),
        }
    }

    /// `(...)` at the next token: a struct if it starts with `name:`, a tuple otherwise.
    fn group(&mut self, start: Pos, depth: usize) -> Node {
        if depth >= MAX_DEPTH {
            return self.skip_group(start);
        }
        self.next += 1;
        let is_struct = self.at_field();
        let mut fields = Vec::new();
        let mut items = Vec::new();
        let end = loop {
            match self.kind() {
                None => break self.last_end(start),
                Some(Kind::Close) => break self.close(),
                Some(Kind::Comma) => self.next += 1,
                _ if is_struct && self.at_field() => {
                    let name = &self.tokens[self.next];
                    let (field_start, colon_end) = (name.start, self.tokens[self.next + 1].end);
                    let field_name = self.text[name.bytes.clone()].to_owned();
                    self.next += 2;
                    let value = self.value(depth + 1);
                    fields.push(Field {
                        name: field_name,
                        start: field_start,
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
        let shape = if is_struct {
            Shape::Struct(fields)
        } else {
            Shape::Tuple(items)
        };
        Node { start, end, shape }
    }

    /// `[...]` at the next token.
    fn list(&mut self, start: Pos, depth: usize) -> Node {
        self.next += 1;
        let mut items = Vec::new();
        let end = loop {
            match self.kind() {
                None => break self.last_end(start),
                Some(Kind::Close) => break self.close(),
                Some(Kind::Comma) => self.next += 1,
                _ => match self.value(depth + 1) {
                    Some(item) => items.push(item),
                    None => self.next += 1,
                },
            }
        };
        Node {
            start,
            end,
            shape: Shape::List(items),
        }
    }

    /// Consumes the closing bracket at the next token and returns the position after it.
    fn close(&mut self) -> Pos {
        let end = self.tokens[self.next].end;
        self.next += 1;
        end
    }

    /// Skips the bracketed group at the next token without looking inside (maps, nesting too
    /// deep to follow).
    fn skip_group(&mut self, start: Pos) -> Node {
        let mut depth = 0usize;
        while let Some(token) = self.tokens.get(self.next) {
            self.next += 1;
            match token.kind {
                Kind::Open(_) => depth += 1,
                Kind::Close => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Node {
                            start,
                            end: token.end,
                            shape: Shape::Leaf,
                        };
                    }
                }
                _ => {}
            }
        }
        Node {
            start,
            end: self.last_end(start),
            shape: Shape::Leaf,
        }
    }

    fn last_end(&self, start: Pos) -> Pos {
        self.tokens.last().map_or(start, |t| t.end)
    }
}

#[cfg(test)]
mod tests {
    use super::{Pos, SourceMap};

    fn pos(line: u32, column: u32) -> Pos {
        Pos { line, column }
    }

    const SCREEN: &str = r##"// A comment with ( brackets ] and "quotes"
Screen(
    nodes: [
        Rect(id: "a(", color: "#FFFFFF"), /* nested /* block */ comment ) */
        Text(text: Bind(key: "stats.accuracy", format: r#"{:.0}" %"#), font_size: 40),
        Crosshair(style: (outline: Some((thickness: 1, opacity: 2)))),
    ],
    menu: (items: [Slider(id: "fov", label: "Field of view", min: 130, max: 60)]),
)
"##;

    #[test]
    fn locates_fields_by_path() {
        let map = SourceMap::new(SCREEN);
        assert_eq!(map.locate("nodes"), Some(pos(3, 5)));
        assert_eq!(map.locate("nodes[0]"), Some(pos(4, 9)));
        assert_eq!(map.locate("nodes[0].color"), Some(pos(4, 24)));
        assert_eq!(map.locate("nodes[1].text.format"), Some(pos(5, 48)));
        assert_eq!(map.locate("nodes[1].font_size"), Some(pos(5, 72)));
        assert_eq!(
            map.locate("nodes[2].style.outline.opacity"),
            Some(pos(6, 56)),
            "through Some(...)"
        );
        assert_eq!(map.locate("menu.items[0].max"), Some(pos(8, 72)));
    }

    #[test]
    fn defaulted_fields_point_at_the_nearest_written_value() {
        let map = SourceMap::new(SCREEN);
        assert_eq!(map.locate("nodes[0].size"), Some(pos(4, 9)), "the node");
        assert_eq!(map.locate("nodes[9].size"), Some(pos(3, 5)), "the list");
        assert_eq!(map.locate("menu.spacing"), Some(pos(8, 5)));
        assert_eq!(SourceMap::new("not ron at all").locate("nodes"), None);
    }

    #[test]
    fn finds_the_path_at_a_position() {
        let map = SourceMap::new(SCREEN);
        assert_eq!(map.path_at(pos(4, 35)).as_deref(), Some("nodes[0].color"));
        assert_eq!(
            map.path_at(pos(5, 30)).as_deref(),
            Some("nodes[1].text.key")
        );
        assert_eq!(
            map.path_at(pos(6, 65)).as_deref(),
            Some("nodes[2].style.outline.opacity")
        );
        assert_eq!(map.path_at(pos(4, 9)).as_deref(), Some("nodes[0]"));
        assert_eq!(map.path_at(pos(1, 1)), None, "comment before the screen");
        assert_eq!(map.token_at(pos(4, 31)), Some("\"#FFFFFF\""));
        assert_eq!(map.token_at(pos(4, 35)), None, "inside a token");
    }

    #[test]
    fn tuples_and_variants_end_the_path() {
        let map = SourceMap::new(r#"Screen(nodes: [Text(text: Literal("x"), offset: (1, 2))])"#);
        assert_eq!(map.path_at(pos(1, 35)).as_deref(), Some("nodes[0].text"));
        assert_eq!(map.path_at(pos(1, 52)).as_deref(), Some("nodes[0].offset"));
    }

    #[test]
    fn malformed_and_deep_input_never_fails() {
        let deep = format!("Screen(nodes: {}", "[".repeat(100_000));
        let map = SourceMap::new(&deep);
        assert_eq!(map.locate("nodes[0][0]"), Some(pos(1, 17)));
        let unterminated = SourceMap::new("Screen(nodes: [Rect(color: \"#FFF");
        assert_eq!(unterminated.locate("nodes[0].color"), Some(pos(1, 21)));
        let attributes = SourceMap::new("#![enable(implicit_some)]\nScreen(menu: (items: []))");
        assert_eq!(attributes.locate("menu.items"), Some(pos(2, 15)));
    }
}
