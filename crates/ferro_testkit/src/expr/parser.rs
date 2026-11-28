//! Recursive-descent parser of assertion expressions (grammar in ADR-0071).

use serde_json::Value;

use super::ParseError;
use super::lexer::{CmpOp, Token, TokenKind, tokenize};

/// One step of a path after the component name.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Step {
    /// `.name` (or the component name itself, for the first step).
    Field(String),
    /// `[n]`.
    Index(usize),
    /// `["key"]`.
    Key(String),
}

impl Step {
    /// The step as written in canonical form (`.name`, `[2]`, `["key"]`).
    pub(super) fn text(&self, first: bool) -> String {
        match self {
            Self::Field(name) if first => name.clone(),
            Self::Field(name) => format!(".{name}"),
            Self::Index(index) => format!("[{index}]"),
            Self::Key(key) => format!("[{key:?}]"),
        }
    }
}

/// A path such as `Transform.translation[1]`: the component name, then fields and indices.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Path {
    /// Each step with its 1-based column.
    pub(super) steps: Vec<(Step, usize)>,
}

impl Path {
    /// Canonical text of the first `count` steps.
    pub(super) fn prefix(&self, count: usize) -> String {
        self.steps
            .iter()
            .take(count)
            .enumerate()
            .map(|(i, (step, _))| step.text(i == 0))
            .collect()
    }

    /// Canonical text of the whole path.
    pub(super) fn text(&self) -> String {
        self.prefix(self.steps.len())
    }

    /// Column of the first character.
    pub(super) fn column(&self) -> usize {
        self.steps.first().map_or(1, |(_, column)| *column)
    }
}

/// `&&` or `||`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Logic {
    And,
    Or,
}

impl Logic {
    pub(super) fn symbol(self) -> &'static str {
        match self {
            Self::And => "&&",
            Self::Or => "||",
        }
    }
}

/// Syntax tree of an expression.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Node {
    Literal {
        value: Value,
        column: usize,
    },
    Path(Path),
    Not {
        operand: Box<Node>,
        column: usize,
    },
    Logic {
        op: Logic,
        left: Box<Node>,
        right: Box<Node>,
        column: usize,
    },
    Compare {
        op: CmpOp,
        left: Box<Node>,
        right: Box<Node>,
        column: usize,
    },
}

impl Node {
    /// Column where the sub-expression starts.
    pub(super) fn column(&self) -> usize {
        match self {
            Self::Literal { column, .. } | Self::Not { column, .. } => *column,
            Self::Path(path) => path.column(),
            Self::Logic { left, .. } | Self::Compare { left, .. } => left.column(),
        }
    }

    /// Every path in the tree, left to right.
    pub(super) fn paths<'a>(&'a self, out: &mut Vec<&'a Path>) {
        match self {
            Self::Literal { .. } => {}
            Self::Path(path) => out.push(path),
            Self::Not { operand, .. } => operand.paths(out),
            Self::Logic { left, right, .. } | Self::Compare { left, right, .. } => {
                left.paths(out);
                right.paths(out);
            }
        }
    }
}

/// Parses a whole expression.
pub(super) fn parse(source: &str) -> Result<Node, ParseError> {
    let mut parser = Parser {
        tokens: tokenize(source)?,
        pos: 0,
    };
    let node = parser.or("an expression".to_owned())?;
    let next = parser.peek();
    if next.kind == TokenKind::End {
        return Ok(node);
    }
    Err(ParseError::new(
        next.column,
        "an operator (`==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `||`) or the end of the expression",
        next.describe(),
    ))
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        // `tokenize` always ends with `End`, and `advance` never moves past it.
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let token = self.peek().clone();
        if token.kind != TokenKind::End {
            self.pos += 1;
        }
        token
    }

    /// `or = and ("||" and)*`; `expected` describes a missing operand.
    fn or(&mut self, expected: String) -> Result<Node, ParseError> {
        let mut left = self.and(expected)?;
        while self.peek().kind == TokenKind::OrOr {
            self.advance();
            let right = self.and("an expression after `||`".to_owned())?;
            left = logic(Logic::Or, left, right);
        }
        Ok(left)
    }

    /// `and = not ("&&" not)*`.
    fn and(&mut self, expected: String) -> Result<Node, ParseError> {
        let mut left = self.not(expected)?;
        while self.peek().kind == TokenKind::AndAnd {
            self.advance();
            let right = self.not("an expression after `&&`".to_owned())?;
            left = logic(Logic::And, left, right);
        }
        Ok(left)
    }

    /// `not = "!" not | comparison`.
    fn not(&mut self, expected: String) -> Result<Node, ParseError> {
        if self.peek().kind == TokenKind::Bang {
            let bang = self.advance();
            let operand = self.not("an expression after `!`".to_owned())?;
            return Ok(Node::Not {
                operand: Box::new(operand),
                column: bang.column,
            });
        }
        self.comparison(expected)
    }

    /// `comparison = primary (op primary)?` (not associative).
    fn comparison(&mut self, expected: String) -> Result<Node, ParseError> {
        let left = self.primary(expected)?;
        let TokenKind::Cmp(op) = self.peek().kind else {
            return Ok(left);
        };
        let token = self.advance();
        let operand = if op.is_equality() {
            "a value or a path"
        } else {
            "a number or a path"
        };
        let right = self.primary(format!("{operand} after `{}`", token.text))?;
        // `0 < A.x < 1`, wherever it appears: say why instead of listing valid operators.
        let next = self.peek();
        if matches!(next.kind, TokenKind::Cmp(_)) {
            return Err(ParseError::new(
                next.column,
                "`&&` or `||` between comparisons (they cannot be chained)",
                next.describe(),
            ));
        }
        Ok(Node::Compare {
            op,
            left: Box::new(left),
            right: Box::new(right),
            column: token.column,
        })
    }

    /// `primary = literal | path | "(" expr ")"`.
    fn primary(&mut self, expected: String) -> Result<Node, ParseError> {
        let token = self.advance();
        let literal = |value| {
            Ok(Node::Literal {
                value,
                column: token.column,
            })
        };
        match &token.kind {
            TokenKind::Number(number) => literal(Value::Number(number.clone())),
            TokenKind::Str(text) => literal(Value::String(text.clone())),
            TokenKind::Ident(name) => match name.as_str() {
                "true" => literal(Value::Bool(true)),
                "false" => literal(Value::Bool(false)),
                "null" => literal(Value::Null),
                _ => self.path(name.clone(), token.column),
            },
            TokenKind::LParen => {
                let inner = self.or("an expression after `(`".to_owned())?;
                let close = self.advance();
                if close.kind == TokenKind::RParen {
                    Ok(inner)
                } else {
                    Err(ParseError::new(
                        close.column,
                        format!("`)` to close the `(` at column {}", token.column),
                        close.describe(),
                    ))
                }
            }
            _ => Err(ParseError::new(token.column, expected, token.describe())),
        }
    }

    /// `path = IDENT ("." IDENT | "[" INTEGER "]" | "[" STRING "]")*`.
    fn path(&mut self, component: String, column: usize) -> Result<Node, ParseError> {
        let mut steps = vec![(Step::Field(component), column)];
        loop {
            match self.peek().kind {
                TokenKind::Dot => {
                    self.advance();
                    let name = self.advance();
                    let TokenKind::Ident(field) = name.kind else {
                        return Err(ParseError::new(
                            name.column,
                            "a field name after `.` (use `[n]` for an array index)",
                            name.describe(),
                        ));
                    };
                    steps.push((Step::Field(field), name.column));
                }
                TokenKind::LBracket => {
                    let open = self.advance();
                    let index = self.advance();
                    let step = match &index.kind {
                        TokenKind::Number(n) => n
                            .as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .map(Step::Index),
                        TokenKind::Str(key) => Some(Step::Key(key.clone())),
                        _ => None,
                    };
                    let Some(step) = step else {
                        return Err(ParseError::new(
                            index.column,
                            "an array index (an integer >= 0) or a quoted key after `[`",
                            index.describe(),
                        ));
                    };
                    let close = self.advance();
                    if close.kind != TokenKind::RBracket {
                        return Err(ParseError::new(
                            close.column,
                            format!("`]` to close the `[` at column {}", open.column),
                            close.describe(),
                        ));
                    }
                    steps.push((step, open.column));
                }
                _ => return Ok(Node::Path(Path { steps })),
            }
        }
    }
}

fn logic(op: Logic, left: Node, right: Node) -> Node {
    let column = left.column();
    Node::Logic {
        op,
        left: Box::new(left),
        right: Box::new(right),
        column,
    }
}

#[cfg(test)]
mod tests {
    use super::{Node, parse};

    fn shape(node: &Node) -> String {
        match node {
            Node::Literal { value, .. } => value.to_string(),
            Node::Path(path) => path.text(),
            Node::Not { operand, .. } => format!("!({})", shape(operand)),
            Node::Logic {
                op, left, right, ..
            } => format!("({} {} {})", shape(left), op.symbol(), shape(right)),
            Node::Compare {
                op, left, right, ..
            } => format!("({} {} {})", shape(left), op.symbol(), shape(right)),
        }
    }

    fn parsed(source: &str) -> String {
        shape(&parse(source).expect("valid expression"))
    }

    fn error(source: &str) -> String {
        parse(source).expect_err("invalid expression").to_string()
    }

    #[test]
    fn precedence_and_grouping() {
        assert_eq!(parsed("Health.current == 0"), "(Health.current == 0)");
        assert_eq!(
            parsed("a.x > 1 || b.y < 2 && !c.z"),
            "((a.x > 1) || ((b.y < 2) && !(c.z)))"
        );
        assert_eq!(parsed("!A.x == 1"), "!((A.x == 1))");
        assert_eq!(parsed("(a.x || b.y) && c.z"), "((a.x || b.y) && c.z)");
        assert_eq!(parsed("!!flag.on"), "!(!(flag.on))");
        assert_eq!(
            parsed("T.translation[1] >= -0.5 && M.map['k'] != null"),
            "((T.translation[1] >= -0.5) && (M.map[\"k\"] != null))"
        );
        assert_eq!(parsed("true"), "true");
    }

    #[test]
    fn errors_point_at_the_column_and_say_what_was_expected() {
        assert_eq!(
            error("Health.current <"),
            "column 17: expected a number or a path after `<`, found end of input"
        );
        assert_eq!(
            error("Health.current == )"),
            "column 19: expected a value or a path after `==`, found `)`"
        );
        assert_eq!(
            error(""),
            "column 1: expected an expression, found end of input"
        );
        assert_eq!(
            error("a.x && "),
            "column 8: expected an expression after `&&`, found end of input"
        );
        assert_eq!(
            error("0 < A.x < 1"),
            "column 9: expected `&&` or `||` between comparisons (they cannot be chained), \
             found `<`"
        );
        // Chains are recognized inside logic, after `!` and inside parentheses too.
        for (source, column) in [
            ("A.x == 1 && 0 < B.y < 1", 21),
            ("!A.x == 1 == 2", 11),
            ("(0 < A.x < 1)", 10),
        ] {
            assert_eq!(
                error(source),
                format!(
                    "column {column}: expected `&&` or `||` between comparisons (they cannot \
                     be chained), found {}",
                    if source.contains("== 2") {
                        "`==`"
                    } else {
                        "`<`"
                    }
                ),
                "{source}"
            );
        }
        assert_eq!(
            error("Health.current 0"),
            "column 16: expected an operator (`==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `||`) or \
             the end of the expression, found number `0`"
        );
        assert_eq!(
            error("(a.x == 1"),
            "column 10: expected `)` to close the `(` at column 1, found end of input"
        );
        assert_eq!(
            error("T.translation.1"),
            "column 15: expected a field name after `.` (use `[n]` for an array index), found \
             number `1`"
        );
        assert_eq!(
            error("T.v[-1]"),
            "column 5: expected an array index (an integer >= 0) or a quoted key after `[`, \
             found number `-1`"
        );
        assert_eq!(
            error("T.v[0"),
            "column 6: expected `]` to close the `[` at column 4, found end of input"
        );
        assert_eq!(
            error("a == !b"),
            "column 6: expected a value or a path after `==`, found `!`"
        );
    }
}
