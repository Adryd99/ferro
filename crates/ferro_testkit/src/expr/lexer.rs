//! Tokens of an assertion expression, with their 1-based columns.

use serde_json::Number;

use super::ParseError;

/// Comparison operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    /// The operator as written.
    pub(super) fn symbol(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    /// True for `==` and `!=`, which accept any pair of scalars.
    pub(super) fn is_equality(self) -> bool {
        matches!(self, Self::Eq | Self::Ne)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum TokenKind {
    Ident(String),
    Number(Number),
    Str(String),
    Dot,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Cmp(CmpOp),
    AndAnd,
    OrOr,
    Bang,
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Token {
    pub(super) kind: TokenKind,
    /// 1-based column of the first character.
    pub(super) column: usize,
    /// The source text of the token.
    pub(super) text: String,
}

impl Token {
    /// How the token is named in error messages.
    pub(super) fn describe(&self) -> String {
        match &self.kind {
            TokenKind::End => "end of input".to_owned(),
            TokenKind::Number(_) => format!("number `{}`", self.text),
            TokenKind::Str(_) => format!("string {}", self.text),
            _ => format!("`{}`", self.text),
        }
    }
}

/// Splits `source` into tokens, ending with [`TokenKind::End`].
pub(super) fn tokenize(source: &str) -> Result<Vec<Token>, ParseError> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let column = i + 1;
        let next = chars.get(i + 1).copied();
        let (kind, len) = match c {
            '.' => (TokenKind::Dot, 1),
            '[' => (TokenKind::LBracket, 1),
            ']' => (TokenKind::RBracket, 1),
            '(' => (TokenKind::LParen, 1),
            ')' => (TokenKind::RParen, 1),
            '=' if next == Some('=') => (TokenKind::Cmp(CmpOp::Eq), 2),
            '=' => {
                return Err(ParseError::new(
                    column,
                    "`==` (a single `=` is not an operator)",
                    "`=`",
                ));
            }
            '!' if next == Some('=') => (TokenKind::Cmp(CmpOp::Ne), 2),
            '!' => (TokenKind::Bang, 1),
            '<' if next == Some('=') => (TokenKind::Cmp(CmpOp::Le), 2),
            '<' => (TokenKind::Cmp(CmpOp::Lt), 1),
            '>' if next == Some('=') => (TokenKind::Cmp(CmpOp::Ge), 2),
            '>' => (TokenKind::Cmp(CmpOp::Gt), 1),
            '&' if next == Some('&') => (TokenKind::AndAnd, 2),
            '&' => return Err(ParseError::new(column, "`&&`", "`&`")),
            '|' if next == Some('|') => (TokenKind::OrOr, 2),
            '|' => return Err(ParseError::new(column, "`||`", "`|`")),
            '"' | '\'' => lex_string(&chars, i)?,
            '-' | '0'..='9' => lex_number(&chars, i)?,
            c if c.is_ascii_alphabetic() || c == '_' => {
                let len = run_length(&chars, i, |c| c.is_ascii_alphanumeric() || c == '_');
                (TokenKind::Ident(chars[i..i + len].iter().collect()), len)
            }
            other => {
                return Err(ParseError::new(
                    column,
                    "a path, a literal or an operator",
                    format!("`{other}`"),
                ));
            }
        };
        tokens.push(Token {
            kind,
            column,
            text: chars[i..i + len].iter().collect(),
        });
        i += len;
    }
    tokens.push(Token {
        kind: TokenKind::End,
        column: chars.len() + 1,
        text: String::new(),
    });
    Ok(tokens)
}

/// Number of characters from `start` that satisfy `accept`.
fn run_length(chars: &[char], start: usize, accept: impl Fn(char) -> bool) -> usize {
    chars[start..].iter().take_while(|c| accept(**c)).count()
}

/// `-?digits(.digits)?([eE][+-]?digits)?` starting at `start`.
fn lex_number(chars: &[char], start: usize) -> Result<(TokenKind, usize), ParseError> {
    let digit_at = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    let mut i = start;
    if chars[i] == '-' {
        i += 1;
        if !digit_at(i) {
            let found = chars
                .get(i)
                .map_or_else(|| "end of input".to_owned(), |c| format!("`{c}`"));
            return Err(ParseError::new(i + 1, "a digit after `-`", found));
        }
    }
    i += run_length(chars, i, |c| c.is_ascii_digit());
    let mut is_float = false;
    if chars.get(i) == Some(&'.') && digit_at(i + 1) {
        is_float = true;
        i += 1 + run_length(chars, i + 1, |c| c.is_ascii_digit());
    }
    if matches!(chars.get(i), Some('e' | 'E')) {
        let sign = usize::from(matches!(chars.get(i + 1), Some('+' | '-')));
        if digit_at(i + 1 + sign) {
            is_float = true;
            i += 1 + sign + run_length(chars, i + 1 + sign, |c| c.is_ascii_digit());
        }
    }
    let text: String = chars[start..i].iter().collect();
    let number = if is_float {
        None
    } else {
        text.parse::<i64>()
            .map(Number::from)
            .or_else(|_| text.parse::<u64>().map(Number::from))
            .ok()
    };
    let number = number
        .or_else(|| text.parse::<f64>().ok().and_then(Number::from_f64))
        .ok_or_else(|| {
            ParseError::new(
                start + 1,
                "a number in the range of f64",
                format!("`{text}`"),
            )
        })?;
    Ok((TokenKind::Number(number), i - start))
}

/// A string in `"` or `'` starting at `start`, with `\\`, `\"`, `\'`, `\n` and `\t` escapes.
fn lex_string(chars: &[char], start: usize) -> Result<(TokenKind, usize), ParseError> {
    let quote = chars[start];
    let mut value = String::new();
    let mut i = start + 1;
    loop {
        match chars.get(i) {
            None => {
                return Err(ParseError::new(
                    chars.len() + 1,
                    format!(
                        "`{quote}` to close the string started at column {}",
                        start + 1
                    ),
                    "end of input",
                ));
            }
            Some(&c) if c == quote => return Ok((TokenKind::Str(value), i + 1 - start)),
            Some('\\') => {
                let escaped = match chars.get(i + 1) {
                    Some('\\') => '\\',
                    Some('"') => '"',
                    Some('\'') => '\'',
                    Some('n') => '\n',
                    Some('t') => '\t',
                    other => {
                        let found =
                            other.map_or_else(|| "end of input".to_owned(), |c| format!("`\\{c}`"));
                        return Err(ParseError::new(
                            i + 1,
                            "one of the escapes `\\\\`, `\\\"`, `\\'`, `\\n`, `\\t`",
                            found,
                        ));
                    }
                };
                value.push(escaped);
                i += 2;
            }
            Some(&c) => {
                value.push(c);
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CmpOp, TokenKind, tokenize};

    fn kinds(source: &str) -> Vec<TokenKind> {
        tokenize(source)
            .expect("valid tokens")
            .into_iter()
            .map(|t| t.kind)
            .collect()
    }

    #[test]
    fn operators_paths_and_literals() {
        use TokenKind::*;
        assert_eq!(
            kinds("A.b[1] <= -2.5e3 && !x || y != 'q' == \"r\""),
            [
                Ident("A".into()),
                Dot,
                Ident("b".into()),
                LBracket,
                Number(1.into()),
                RBracket,
                Cmp(CmpOp::Le),
                Number(serde_json::Number::from_f64(-2500.0).expect("finite")),
                AndAnd,
                Bang,
                Ident("x".into()),
                OrOr,
                Ident("y".into()),
                Cmp(CmpOp::Ne),
                Str("q".into()),
                Cmp(CmpOp::Eq),
                Str("r".into()),
                End,
            ]
        );
        assert_eq!(kinds("1.x")[..2], [Number(1.into()), Dot]);
        assert_eq!(kinds("18446744073709551615")[0], Number(u64::MAX.into()));
    }

    #[test]
    fn columns_count_characters() {
        let tokens = tokenize("'é' == x").expect("valid");
        assert_eq!(tokens[1].column, 5);
        assert_eq!(tokens[3].column, 9); // End is one past the last character.
    }

    #[test]
    fn strings_unescape() {
        assert_eq!(
            kinds(r#""a\"b\\c\n" 'it\'s'"#)[..2],
            [
                TokenKind::Str("a\"b\\c\n".into()),
                TokenKind::Str("it's".into())
            ]
        );
    }

    #[test]
    fn lexical_errors_say_what_was_expected() {
        let err = tokenize("a = 1").expect_err("single =");
        assert_eq!(
            err.to_string(),
            "column 3: expected `==` (a single `=` is not an operator), found `=`"
        );
        assert_eq!(tokenize("a & b").expect_err("&").column, 3);
        assert_eq!(
            tokenize("a == \"open")
                .expect_err("unterminated")
                .to_string(),
            "column 11: expected `\"` to close the string started at column 6, found end of input"
        );
        assert_eq!(
            tokenize("a == -x").expect_err("minus").to_string(),
            "column 7: expected a digit after `-`, found `x`"
        );
        assert_eq!(
            tokenize("a # b").expect_err("char").to_string(),
            "column 3: expected a path, a literal or an operator, found `#`"
        );
        assert!(tokenize("'\\q'").is_err());
        assert!(tokenize("1e999").is_err());
    }
}
