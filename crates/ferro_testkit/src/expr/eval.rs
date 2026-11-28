//! Evaluation of a parsed expression against JSON component data (semantics in ADR-0071).

use std::borrow::Cow;
use std::cmp::Ordering;

use serde_json::{Number, Value};

use super::lexer::CmpOp;
use super::parser::{Logic, Node, Path, Step};
use super::{EvalError, EvalErrorKind, Names, describe};

/// Evaluates `node`; `data` maps component names to component values.
pub(super) fn eval<'a>(node: &Node, data: &'a Value) -> Result<Cow<'a, Value>, EvalError> {
    match node {
        Node::Literal { value, .. } => Ok(Cow::Owned(value.clone())),
        Node::Path(path) => resolve(path, data).map(Cow::Borrowed),
        Node::Not { operand, .. } => {
            let value = truth(operand, data, "!")?;
            Ok(Cow::Owned(Value::Bool(!value)))
        }
        Node::Logic {
            op, left, right, ..
        } => {
            let left = truth(left, data, op.symbol())?;
            // Short-circuit: the right side is not evaluated (nor checked) when decided.
            let value = match (op, left) {
                (Logic::And, false) => false,
                (Logic::Or, true) => true,
                _ => truth(right, data, op.symbol())?,
            };
            Ok(Cow::Owned(Value::Bool(value)))
        }
        Node::Compare {
            op,
            left,
            right,
            column,
        } => {
            let l = eval(left, data)?;
            let r = eval(right, data)?;
            // `== null` and `!= null` tell whether an optional value is set, whatever its
            // type; any other comparison of an array or an object is an error.
            let null_test = op.is_equality() && (l.is_null() || r.is_null());
            if !null_test {
                for (node, value) in [(left, &l), (right, &r)] {
                    composite_check(node, value)?;
                }
            }
            compare(*op, &l, &r)
                .map(|holds| Cow::Owned(Value::Bool(holds)))
                .map_err(|kind| EvalError {
                    column: *column,
                    kind,
                })
        }
    }
}

/// Evaluates `node` and requires a boolean (the operand of `op`).
fn truth(node: &Node, data: &Value, op: &str) -> Result<bool, EvalError> {
    match eval(node, data)?.as_ref() {
        Value::Bool(value) => Ok(*value),
        other => Err(EvalError {
            column: node.column(),
            kind: EvalErrorKind::NotBoolean {
                op: op.to_owned(),
                found: describe(other),
            },
        }),
    }
}

/// Arrays and objects (only paths produce them) compare only with `null`: point at an element.
fn composite_check(node: &Node, value: &Value) -> Result<(), EvalError> {
    let Node::Path(path) = node else {
        return Ok(());
    };
    let element = match value {
        Value::Array(_) => "[0]",
        Value::Object(_) => ".<field>",
        _ => return Ok(()),
    };
    let text = path.text();
    Err(EvalError {
        column: node.column(),
        kind: EvalErrorKind::Composite {
            hint: format!("{text}{element}"),
            path: text,
            found: describe(value),
        },
    })
}

fn compare(op: CmpOp, left: &Value, right: &Value) -> Result<bool, EvalErrorKind> {
    let ordering = match (left, right) {
        (Value::Number(a), Value::Number(b)) => compare_numbers(a, b),
        _ if op.is_equality() => {
            let equal = match (left, right) {
                (Value::Null, Value::Null) => true,
                (Value::Null, _) | (_, Value::Null) => false,
                (Value::Bool(a), Value::Bool(b)) => a == b,
                (Value::String(a), Value::String(b)) => a == b,
                _ => {
                    return Err(EvalErrorKind::Incomparable {
                        op: op.symbol(),
                        left: describe(left),
                        right: describe(right),
                    });
                }
            };
            return Ok(equal == (op == CmpOp::Eq));
        }
        _ => {
            return Err(EvalErrorKind::NotNumbers {
                op: op.symbol(),
                left: describe(left),
                right: describe(right),
            });
        }
    };
    Ok(match op {
        CmpOp::Eq => ordering.is_eq(),
        CmpOp::Ne => ordering.is_ne(),
        CmpOp::Lt => ordering.is_lt(),
        CmpOp::Le => ordering.is_le(),
        CmpOp::Gt => ordering.is_gt(),
        CmpOp::Ge => ordering.is_ge(),
    })
}

/// Integers compare exactly; anything else as `f64` (`-0.0 == 0`).
fn compare_numbers(a: &Number, b: &Number) -> Ordering {
    let integer = |n: &Number| {
        n.as_i64()
            .map(i128::from)
            .or_else(|| n.as_u64().map(i128::from))
    };
    if let (Some(a), Some(b)) = (integer(a), integer(b)) {
        return a.cmp(&b);
    }
    let (a, b) = (a.as_f64().unwrap_or(0.0), b.as_f64().unwrap_or(0.0));
    // JSON numbers are never NaN, so the comparison always has an answer.
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

/// Follows `path` through `data`.
pub(super) fn resolve<'a>(path: &Path, data: &'a Value) -> Result<&'a Value, EvalError> {
    let Value::Object(components) = data else {
        return Err(EvalError {
            column: path.column(),
            kind: EvalErrorKind::NotAnObject {
                found: describe(data),
            },
        });
    };
    let mut current = data;
    for (i, (step, column)) in path.steps.iter().enumerate() {
        let error = |kind| EvalError {
            column: *column,
            kind,
        };
        current = match (step, current) {
            (Step::Field(name), _) if i == 0 => components.get(name).ok_or_else(|| {
                error(EvalErrorKind::MissingComponent {
                    component: name.clone(),
                    available: Names::of_keys(components),
                })
            })?,
            (Step::Field(name) | Step::Key(name), Value::Object(fields)) => {
                fields.get(name).ok_or_else(|| {
                    error(EvalErrorKind::MissingField {
                        path: path.prefix(i),
                        field: name.clone(),
                        available: Names::of_keys(fields),
                    })
                })?
            }
            (Step::Field(name), Value::Array(items)) if axis(name).is_some() => {
                let index = axis(name).unwrap_or_default();
                element(path, i, items, index).map_err(error)?
            }
            (Step::Index(index), Value::Array(items)) => {
                element(path, i, items, *index).map_err(error)?
            }
            // An optional value that is not set: the data is missing, not of the wrong type.
            (step, Value::Null) => {
                return Err(error(EvalErrorKind::NullValue {
                    path: path.prefix(i),
                    step: describe_step(step),
                }));
            }
            (step, other) => {
                return Err(error(EvalErrorKind::NotAContainer {
                    path: path.prefix(i),
                    found: describe(other),
                    step: describe_step(step),
                }));
            }
        };
    }
    Ok(current)
}

/// `` field `x` ``, `` index `[2]` `` or `` key `["k"]` `` for error messages.
fn describe_step(step: &Step) -> String {
    match step {
        Step::Field(name) => format!("field `{name}`"),
        Step::Index(index) => format!("index `[{index}]`"),
        Step::Key(key) => format!("key `[{key:?}]`"),
    }
}

/// `.x .y .z .w` on an array are `[0] [1] [2] [3]`.
fn axis(name: &str) -> Option<usize> {
    match name {
        "x" => Some(0),
        "y" => Some(1),
        "z" => Some(2),
        "w" => Some(3),
        _ => None,
    }
}

fn element<'a>(
    path: &Path,
    step: usize,
    items: &'a [Value],
    index: usize,
) -> Result<&'a Value, EvalErrorKind> {
    items
        .get(index)
        .ok_or_else(|| EvalErrorKind::IndexOutOfRange {
            path: path.prefix(step),
            index,
            len: items.len(),
        })
}
