//! Positions of struct fields in RON text: where `bloom.intensity` is written in a style file,
//! so that validation errors found after parsing point at a line (ADR-0105).
//!
//! A small scanner, not a parser: it skips comments, strings and characters, tracks bracket
//! nesting and records every `identifier:` key with the keys of the structs around it.

/// Line and column (1-based, in characters) of the key at the dotted `path` (`bloom.knee`) of
/// the top-level struct of `text`, if the text writes it.
pub(crate) fn locate(text: &str, path: &str) -> Option<(u32, u32)> {
    let wanted: Vec<&str> = path.split('.').collect();
    let mut scanner = Scanner::new(text);
    // keys[d] is the key whose value is open at nesting depth d + 1.
    let mut keys: Vec<String> = Vec::new();
    let mut depth = 0usize;
    while let Some(token) = scanner.next_token() {
        match token {
            Token::Open => depth += 1,
            Token::Close => {
                depth = depth.saturating_sub(1);
                keys.truncate(depth);
            }
            Token::Key { name, line, column } => {
                if depth == 0 {
                    continue;
                }
                keys.truncate(depth - 1);
                keys.push(name);
                if keys.len() == wanted.len() && keys.iter().zip(&wanted).all(|(a, b)| a == b) {
                    return Some((line, column));
                }
            }
        }
    }
    None
}

/// What the scanner reports.
#[derive(Debug, PartialEq, Eq)]
enum Token {
    /// `(`, `[` or `{`.
    Open,
    /// `)`, `]` or `}`.
    Close,
    /// An identifier followed by `:`.
    Key {
        name: String,
        line: u32,
        column: u32,
    },
}

struct Scanner<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    line: u32,
    column: u32,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            chars: text.chars().peekable(),
            line: 1,
            column: 1,
        }
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.chars.next()?;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(c)
    }

    fn next_token(&mut self) -> Option<Token> {
        while let Some(&c) = self.chars.peek() {
            match c {
                '(' | '[' | '{' => {
                    self.bump();
                    return Some(Token::Open);
                }
                ')' | ']' | '}' => {
                    self.bump();
                    return Some(Token::Close);
                }
                '/' => self.comment(),
                '"' => self.string(),
                '\'' => self.character(),
                c if c.is_alphabetic() || c == '_' => {
                    let (line, column) = (self.line, self.column);
                    let name = self.identifier();
                    // A raw string `r"..."` or `r#"..."#` starts like an identifier.
                    if name == "r" && matches!(self.chars.peek(), Some('"' | '#')) {
                        self.raw_string();
                        continue;
                    }
                    self.skip_blanks_and_comments();
                    if self.chars.peek() == Some(&':') {
                        self.bump();
                        return Some(Token::Key { name, line, column });
                    }
                }
                _ => {
                    self.bump();
                }
            }
        }
        None
    }

    fn identifier(&mut self) -> String {
        let mut name = String::new();
        while let Some(&c) = self.chars.peek() {
            if c.is_alphanumeric() || c == '_' {
                name.push(c);
                self.bump();
            } else {
                break;
            }
        }
        name
    }

    fn skip_blanks_and_comments(&mut self) {
        while let Some(&c) = self.chars.peek() {
            if c.is_whitespace() {
                self.bump();
            } else if c == '/' {
                let before = (self.line, self.column);
                self.comment();
                if (self.line, self.column) == before {
                    return;
                }
            } else {
                return;
            }
        }
    }

    /// Skips `// ...` or a nested `/* ... */` comment; a lone `/` is consumed.
    fn comment(&mut self) {
        self.bump();
        match self.chars.peek() {
            Some('/') => {
                while let Some(c) = self.bump() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            Some('*') => {
                self.bump();
                let mut nesting = 1;
                let mut previous = '\0';
                while let Some(c) = self.bump() {
                    match (previous, c) {
                        ('/', '*') => {
                            nesting += 1;
                            previous = '\0';
                            continue;
                        }
                        ('*', '/') => {
                            nesting -= 1;
                            if nesting == 0 {
                                break;
                            }
                            previous = '\0';
                            continue;
                        }
                        _ => {}
                    }
                    previous = c;
                }
            }
            _ => {}
        }
    }

    fn string(&mut self) {
        self.bump();
        while let Some(c) = self.bump() {
            match c {
                '\\' => {
                    self.bump();
                }
                '"' => break,
                _ => {}
            }
        }
    }

    fn raw_string(&mut self) {
        let mut hashes = 0;
        while self.chars.peek() == Some(&'#') {
            hashes += 1;
            self.bump();
        }
        if self.chars.peek() != Some(&'"') {
            return;
        }
        self.bump();
        'outer: while let Some(c) = self.bump() {
            if c == '"' {
                for _ in 0..hashes {
                    if self.chars.peek() != Some(&'#') {
                        continue 'outer;
                    }
                    self.bump();
                }
                break;
            }
        }
    }

    fn character(&mut self) {
        self.bump();
        while let Some(c) = self.bump() {
            match c {
                '\\' => {
                    self.bump();
                }
                '\'' => break,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::locate;

    const TEXT: &str = r##"// The look (a comment with bloom: in it)
Style(
    exposure_ev: 0.5, /* intensity: in a block /* nested */ comment */
    title: "knee: inside a string",
    shadows: (
        color: (0.1, 0.1, 0.2),
        intensity: 0.8,
    ),
    bloom: (intensity: 0.2,
        knee
            : 0.4),
    lut: r#"luts/a.cube"#,
    vignette: 0.1,
)
"##;

    #[test]
    fn keys_are_found_by_their_path() {
        assert_eq!(locate(TEXT, "exposure_ev"), Some((3, 5)));
        assert_eq!(locate(TEXT, "shadows.intensity"), Some((7, 9)));
        assert_eq!(locate(TEXT, "bloom.intensity"), Some((9, 13)));
        assert_eq!(locate(TEXT, "bloom.knee"), Some((10, 9)));
        assert_eq!(locate(TEXT, "vignette"), Some((13, 5)));
        assert_eq!(locate(TEXT, "lut"), Some((12, 5)));
    }

    #[test]
    fn keys_in_comments_strings_or_other_structs_do_not_match() {
        assert_eq!(
            locate(TEXT, "intensity"),
            None,
            "only nested intensities exist"
        );
        assert_eq!(locate(TEXT, "knee"), None);
        assert_eq!(locate(TEXT, "ssao.radius"), None);
        assert_eq!(locate("", "a"), None);
        assert_eq!(locate("(a: 1, b: (c: 2))", "b.c"), Some((1, 12)));
    }
}
