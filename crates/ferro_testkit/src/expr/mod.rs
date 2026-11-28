//! Assertion expressions over JSON component data (ADR-0071), as used by scenario checks
//! (`"Health.current == 0"`) and entity queries.
//!
//! ```
//! use ferro_testkit::expr::Expr;
//!
//! let check = Expr::parse("Health.current == 0 && Transform.translation.y > -1")?;
//! let bot = serde_json::json!({
//!     "Health": {"current": 0, "max": 150},
//!     "Transform": {"translation": [8.0, 0.0, 4.0]},
//! });
//! assert!(check.check(&bot)?);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! - Paths start with a component name, then `.field`, `[index]` or `["key"]`; on arrays,
//!   `.x .y .z .w` mean `[0] [1] [2] [3]`.
//! - Literals: numbers, strings in `"` or `'`, `true`, `false`, `null`.
//! - Operators, loosest first: `||`, `&&`, `!`, then `== != < <= > >=` (not chainable);
//!   parentheses group.
//! - Arrays and objects compare only with `null` (`Target.pos != null`: is it set?).
//! - Missing components, fields or indices, and steps into `null`, are errors listing what
//!   exists, never `false` ([`EvalError::is_missing`] tells them apart from type errors).

mod eval;
mod lexer;
mod parser;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use thiserror::Error;

/// A parsed assertion expression; serialized as its source text.
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    source: String,
    root: parser::Node,
}

/// Why an expression does not parse.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("column {column}: expected {expected}, found {found}")]
pub struct ParseError {
    /// 1-based column (in characters) of the problem.
    pub column: usize,
    /// What would have been valid there.
    pub expected: String,
    /// What was there instead.
    pub found: String,
}

impl ParseError {
    fn new(column: usize, expected: impl Into<String>, found: impl Into<String>) -> Self {
        Self {
            column,
            expected: expected.into(),
            found: found.into(),
        }
    }
}

/// Why an expression could not be evaluated on some data.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("column {column}: {kind}")]
pub struct EvalError {
    /// 1-based column of the sub-expression that failed.
    pub column: usize,
    /// What went wrong.
    pub kind: EvalErrorKind,
}

impl EvalError {
    /// True when a component, field or index does not exist, or a path steps into `null` (an
    /// optional value that is not set): a query can treat the entity as not matching.
    pub fn is_missing(&self) -> bool {
        matches!(
            self.kind,
            EvalErrorKind::MissingComponent { .. }
                | EvalErrorKind::MissingField { .. }
                | EvalErrorKind::IndexOutOfRange { .. }
                | EvalErrorKind::NullValue { .. }
        )
    }
}

/// The kinds of [`EvalError`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EvalErrorKind {
    /// The entity has no such component.
    #[error("no component `{component}` (components: {available})")]
    MissingComponent {
        /// The requested component.
        component: String,
        /// Components the entity has.
        available: Names,
    },
    /// An object has no such field or key.
    #[error("`{path}` has no field `{field}` (fields: {available})")]
    MissingField {
        /// Path of the object.
        path: String,
        /// The requested field.
        field: String,
        /// Fields the object has.
        available: Names,
    },
    /// An array index is past the end.
    #[error("`{path}` has {len} elements, so there is no index {index}")]
    IndexOutOfRange {
        /// Path of the array.
        path: String,
        /// The requested index.
        index: usize,
        /// Length of the array.
        len: usize,
    },
    /// A field or index was applied to `null` (an optional value that is not set).
    #[error("`{path}` is null, so it has no {step}")]
    NullValue {
        /// Path of the null value.
        path: String,
        /// The step that could not be taken.
        step: String,
    },
    /// A field or index was applied to a number, string or boolean.
    #[error("`{path}` is {found}, so it has no {step}")]
    NotAContainer {
        /// Path of the value.
        path: String,
        /// Description of the value.
        found: String,
        /// The step that could not be taken.
        step: String,
    },
    /// An array or object was compared with something other than `null`.
    #[error("`{path}` is {found}: compare one element, e.g. `{hint}`")]
    Composite {
        /// Path of the value.
        path: String,
        /// Description of the value.
        found: String,
        /// A path to an element.
        hint: String,
    },
    /// `==` or `!=` between values of different types.
    #[error("`{op}` cannot compare {left} with {right}")]
    Incomparable {
        /// The operator.
        op: &'static str,
        /// Left operand.
        left: String,
        /// Right operand.
        right: String,
    },
    /// An ordering operator with a non-number operand.
    #[error("`{op}` needs two numbers, found {left} and {right}")]
    NotNumbers {
        /// The operator.
        op: &'static str,
        /// Left operand.
        left: String,
        /// Right operand.
        right: String,
    },
    /// A logical operator with a non-boolean operand.
    #[error("`{op}` needs true or false, found {found}")]
    NotBoolean {
        /// The operator.
        op: String,
        /// The operand.
        found: String,
    },
    /// The whole expression is not a boolean.
    #[error("a check must be true or false, found {found}")]
    NotACheck {
        /// The value of the expression.
        found: String,
    },
    /// The data is not an object of components.
    #[error("the data is {found}, expected an object of components")]
    NotAnObject {
        /// Description of the data.
        found: String,
    },
}

/// A list of names shown in error messages (`a, b, c`, or `none`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names(pub Vec<String>);

impl Names {
    fn of_keys(map: &Map<String, Value>) -> Self {
        Self(map.keys().cloned().collect())
    }
}

impl fmt::Display for Names {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            f.write_str("none")
        } else {
            f.write_str(&self.0.join(", "))
        }
    }
}

impl Expr {
    /// Parses `source`.
    pub fn parse(source: &str) -> Result<Self, ParseError> {
        Ok(Self {
            source: source.to_owned(),
            root: parser::parse(source)?,
        })
    }

    /// The text the expression was parsed from.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Evaluates the expression on `data` (component name → component value).
    pub fn evaluate(&self, data: &Value) -> Result<Value, EvalError> {
        eval::eval(&self.root, data).map(Cow::into_owned)
    }

    /// Evaluates the expression and requires a boolean.
    pub fn check(&self, data: &Value) -> Result<bool, EvalError> {
        match eval::eval(&self.root, data)?.as_ref() {
            Value::Bool(value) => Ok(*value),
            other => Err(EvalError {
                column: self.root.column(),
                kind: EvalErrorKind::NotACheck {
                    found: describe(other),
                },
            }),
        }
    }

    /// Canonical text of every path, in order of first appearance, without duplicates.
    pub fn paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        self.root.paths(&mut paths);
        let mut texts: Vec<String> = Vec::new();
        for text in paths.into_iter().map(parser::Path::text) {
            if !texts.contains(&text) {
                texts.push(text);
            }
        }
        texts
    }

    /// The value of every path that exists in `data`, keyed by its text (the "actual values"
    /// of a failed check).
    pub fn path_values(&self, data: &Value) -> BTreeMap<String, Value> {
        let mut paths = Vec::new();
        self.root.paths(&mut paths);
        paths
            .into_iter()
            .filter_map(|path| {
                let value = eval::resolve(path, data).ok()?;
                Some((path.text(), value.clone()))
            })
            .collect()
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

impl FromStr for Expr {
    type Err = ParseError;

    fn from_str(source: &str) -> Result<Self, Self::Err> {
        Self::parse(source)
    }
}

impl Serialize for Expr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.source)
    }
}

impl<'de> Deserialize<'de> for Expr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let source = String::deserialize(deserializer)?;
        Self::parse(&source)
            .map_err(|err| serde::de::Error::custom(invalid_check_message(&source, &err)))
    }
}

/// The deserialization error of an invalid expression (`Scenario::parse` recognizes it to
/// add the field, what was expected and what was found).
pub(crate) fn invalid_check_message(source: &str, err: &ParseError) -> String {
    format!("invalid check `{source}`: {err}")
}

impl JsonSchema for Expr {
    fn schema_name() -> Cow<'static, str> {
        "Expr".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Assertion over the components of an entity (ADR-0071), e.g. `Health.current == 0 && Transform.translation.y > -1`."
        })
    }
}

/// Short description of a JSON value for error messages (`number 150`, `an array of 3
/// elements`, ...).
pub(crate) fn describe(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => format!("boolean {b}"),
        Value::Number(n) => format!("number {n}"),
        Value::String(s) => format!("string {s:?}"),
        Value::Array(items) => match items.len() {
            1 => "an array of 1 element".to_owned(),
            n => format!("an array of {n} elements"),
        },
        Value::Object(fields) => match fields.len() {
            0 => "an empty object".to_owned(),
            _ => format!("an object with fields {}", Names::of_keys(fields)),
        },
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{EvalErrorKind, Expr};

    fn bot() -> Value {
        json!({
            "Health": {"current": 0, "max": 150, "regen": null},
            "Transform": {"translation": [8.0, 1.5, -4.0], "rotation": [0.0, 1.0, 0.0, 0.0]},
            "Name": {"value": "bot_1"},
            "BotBrain": {"peek": "Wide", "reaction_ms": 220, "alive": false},
            "Stats": {"per_target": {"bot 1": 3}},
            "Velocity": {"linear": [-0.0, 0.0, 0.0]},
            "Big": {"id": 18446744073709551615_u64},
        })
    }

    fn check(source: &str) -> bool {
        Expr::parse(source)
            .expect("valid expression")
            .check(&bot())
            .expect("evaluates")
    }

    fn eval_error(source: &str) -> String {
        Expr::parse(source)
            .expect("valid expression")
            .check(&bot())
            .expect_err("evaluation error")
            .to_string()
    }

    #[test]
    fn comparisons_on_numbers_strings_booleans_and_null() {
        assert!(check("Health.current == 0"));
        assert!(check("Health.current == 0.0"));
        assert!(check("Health.max > Health.current"));
        assert!(check("Health.max >= 150 && Health.max <= 150"));
        assert!(!check("Health.max < 150"));
        assert!(check("Health.max != 149"));
        assert!(check("Name.value == 'bot_1'"));
        assert!(check("Name.value != \"bot_2\""));
        assert!(check("BotBrain.alive == false"));
        assert!(check("Health.regen == null"));
        assert!(check("Health.max != null"));
        assert!(check("Velocity.linear.x == 0"), "-0.0 equals 0");
        assert!(
            check("Big.id == 18446744073709551615"),
            "exact big integers"
        );
        assert!(!check("Big.id == 18446744073709551614"));
        assert!(check("1e2 == 100"));
    }

    #[test]
    fn paths_index_arrays_maps_and_axis_aliases() {
        assert!(check("Transform.translation[1] == 1.5"));
        assert!(check("Transform.translation.y == 1.5"));
        assert!(check("Transform.translation.z < 0"));
        assert!(check(
            "Transform.rotation.w == 0 && Transform.rotation.y == 1"
        ));
        assert!(check("Stats.per_target['bot 1'] == 3"));
    }

    #[test]
    fn logic_short_circuits_and_negates() {
        assert!(check("!BotBrain.alive"));
        assert!(check("!Health.current == 1"));
        assert!(check("Health.current == 0 || Missing.x == 1"));
        assert!(!check("Health.current == 1 && Missing.x == 1"));
        assert!(check(
            "(Health.current == 1 || Health.max == 150) && !(BotBrain.peek == 'Jiggle')"
        ));
    }

    #[test]
    fn missing_data_is_an_error_listing_what_exists() {
        assert_eq!(
            eval_error("Helth.current == 0"),
            "column 1: no component `Helth` (components: Big, BotBrain, Health, Name, Stats, \
             Transform, Velocity)"
        );
        assert_eq!(
            eval_error("Health.curent == 0"),
            "column 8: `Health` has no field `curent` (fields: current, max, regen)"
        );
        assert_eq!(
            eval_error("Transform.translation[3] == 0"),
            "column 22: `Transform.translation` has 3 elements, so there is no index 3"
        );
        assert_eq!(
            eval_error("Health.current.x == 0"),
            "column 16: `Health.current` is number 0, so it has no field `x`"
        );
        let err = Expr::parse("Helth.x == 1")
            .expect("valid")
            .check(&bot())
            .expect_err("missing");
        assert!(err.is_missing());
        let err = Expr::parse("Health.max == 'a'")
            .expect("valid")
            .check(&bot())
            .expect_err("types");
        assert!(!err.is_missing());
    }

    #[test]
    fn stepping_into_null_is_missing_data() {
        let err = Expr::parse("Health.regen.x > 0")
            .expect("valid")
            .check(&bot())
            .expect_err("null");
        assert_eq!(
            err.to_string(),
            "column 14: `Health.regen` is null, so it has no field `x`"
        );
        assert!(err.is_missing(), "an unset optional value is missing data");
        assert_eq!(
            eval_error("Health.regen[0] == 1"),
            "column 13: `Health.regen` is null, so it has no index `[0]`"
        );
        let scalar = Expr::parse("Health.current.x == 0")
            .expect("valid")
            .check(&bot())
            .expect_err("number");
        assert!(
            !scalar.is_missing(),
            "a field of a number is a mistake in the check"
        );
    }

    #[test]
    fn arrays_and_objects_compare_with_null_only() {
        let data = json!({
            "Target": {"aim": [1.0, 2.0, 3.0], "info": {"name": "bot_1"}, "pos": null},
        });
        let check = |source: &str| Expr::parse(source).expect("valid").check(&data);
        assert_eq!(check("Target.aim != null"), Ok(true));
        assert_eq!(check("Target.aim == null"), Ok(false));
        assert_eq!(check("null != Target.info"), Ok(true));
        assert_eq!(check("Target.info == null"), Ok(false));
        assert_eq!(check("Target.pos == null"), Ok(true));
        assert_eq!(check("Target.pos == null || Target.pos.x > 0"), Ok(true));
        for source in [
            "Target.aim == Target.aim",
            "Target.info != 1",
            "Target.aim < null",
        ] {
            let err = check(source).expect_err("composite");
            assert!(
                matches!(err.kind, EvalErrorKind::Composite { .. }),
                "{source}: {err}"
            );
        }
    }

    #[test]
    fn type_errors_explain_the_operands() {
        assert_eq!(
            eval_error("Health.max == '150'"),
            "column 12: `==` cannot compare number 150 with string \"150\""
        );
        assert_eq!(
            eval_error("Name.value < 3"),
            "column 12: `<` needs two numbers, found string \"bot_1\" and number 3"
        );
        assert_eq!(
            eval_error("Transform.translation == 0"),
            "column 1: `Transform.translation` is an array of 3 elements: compare one element, \
             e.g. `Transform.translation[0]`"
        );
        assert_eq!(
            eval_error("Health.max && true"),
            "column 1: `&&` needs true or false, found number 150"
        );
        assert_eq!(
            eval_error("!Health.max"),
            "column 2: `!` needs true or false, found number 150"
        );
        assert_eq!(
            eval_error("Health.max"),
            "column 1: a check must be true or false, found number 150"
        );
        let not_object = Expr::parse("A.b == 1")
            .expect("valid")
            .check(&json!([1, 2]))
            .expect_err("not an object");
        assert!(matches!(not_object.kind, EvalErrorKind::NotAnObject { .. }));
    }

    #[test]
    fn evaluate_returns_values_and_paths_report_actual_values() {
        let expr = Expr::parse("Health.max").expect("valid");
        assert_eq!(expr.evaluate(&bot()).expect("value"), json!(150));
        let expr =
            Expr::parse("Health.current == 1 && Health.max > 1 || Helth.x == Health.current")
                .expect("valid");
        assert_eq!(expr.paths(), ["Health.current", "Health.max", "Helth.x"]);
        let values = expr.path_values(&bot());
        assert_eq!(values.len(), 2);
        assert_eq!(values["Health.current"], json!(0));
        assert_eq!(values["Health.max"], json!(150));
    }

    #[test]
    fn serializes_as_source_and_rejects_invalid_text() {
        let expr: Expr = serde_json::from_str("\"Health.current == 0\"").expect("valid");
        assert_eq!(expr.source(), "Health.current == 0");
        assert_eq!(expr.to_string(), "Health.current == 0");
        assert_eq!(
            serde_json::to_value(&expr).expect("json"),
            json!("Health.current == 0")
        );
        let err = serde_json::from_str::<Expr>("\"Health.current <\"").expect_err("invalid");
        assert!(
            err.to_string()
                .contains("invalid check `Health.current <`: column 17: expected a number"),
            "{err}"
        );
        assert!("a.b == 1".parse::<Expr>().is_ok());
    }
}
