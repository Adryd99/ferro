//! Game values that UI bindings read: a key → number, text or boolean lookup.

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A value a binding can show: the game decides the keys (`stats.accuracy`, `player.health`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum Value {
    /// A number (counts, percentages, times, settings).
    Number(f64),
    /// A piece of text (names, resolution strings).
    Text(String),
    /// A flag (`fx.headshot`, `player.reloading`).
    Bool(bool),
}

impl Value {
    /// The number, if this is a [`Value::Number`].
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            Self::Text(_) | Self::Bool(_) => None,
        }
    }

    /// Truthiness used by `visible` bindings: `true`, a non-zero number or non-empty text.
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Text(t) => !t.is_empty(),
        }
    }
}

impl fmt::Display for Value {
    /// Numbers as Rust prints `f64` (`3`, `72.5`), text as is, booleans as `true`/`false`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => fmt::Display::fmt(n, f),
            Self::Text(t) => fmt::Display::fmt(t, f),
            Self::Bool(b) => fmt::Display::fmt(b, f),
        }
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Self::Number(n)
    }
}

impl From<f32> for Value {
    fn from(n: f32) -> Self {
        Self::Number(f64::from(n))
    }
}

impl From<i32> for Value {
    fn from(n: i32) -> Self {
        Self::Number(f64::from(n))
    }
}

impl From<u32> for Value {
    fn from(n: u32) -> Self {
        Self::Number(f64::from(n))
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Self::Bool(b)
    }
}

impl From<&str> for Value {
    fn from(t: &str) -> Self {
        Self::Text(t.to_owned())
    }
}

impl From<String> for Value {
    fn from(t: String) -> Self {
        Self::Text(t)
    }
}

/// Where bound nodes read game values from. Implemented by the game (on its stats or settings)
/// or filled into a [`Values`] map every frame.
pub trait ValueSource {
    /// The current value of `key`, or `None` if the game does not know it.
    fn value(&self, key: &str) -> Option<Value>;

    /// The value of `key` if it is a number.
    fn number(&self, key: &str) -> Option<f64> {
        self.value(key).and_then(|v| v.as_number())
    }
}

/// A plain ordered map of values, the simplest [`ValueSource`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Values(pub BTreeMap<String, Value>);

impl Values {
    /// An empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `key` to `value`, replacing any previous value.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<Value>) -> &mut Self {
        self.0.insert(key.into(), value.into());
        self
    }

    /// Builder form of [`Values::set`].
    pub fn with(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.set(key, value);
        self
    }

    /// The value of `key`, borrowed.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }
}

impl ValueSource for Values {
    fn value(&self, key: &str) -> Option<Value> {
        self.0.get(key).cloned()
    }
}

impl ValueSource for BTreeMap<String, Value> {
    fn value(&self, key: &str) -> Option<Value> {
        self.get(key).cloned()
    }
}

/// A source with no values: every binding shows its missing placeholder.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoValues;

impl ValueSource for NoValues {
    fn value(&self, _key: &str) -> Option<Value> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{NoValues, Value, ValueSource, Values};

    #[test]
    fn values_map_is_a_source() {
        let values = Values::new()
            .with("stats.accuracy", 72.5)
            .with("player.name", "ada")
            .with("fx.hit", true);
        assert_eq!(values.value("stats.accuracy"), Some(Value::Number(72.5)));
        assert_eq!(values.number("stats.accuracy"), Some(72.5));
        assert_eq!(values.number("player.name"), None);
        assert_eq!(values.value("missing"), None);
        assert_eq!(NoValues.value("stats.accuracy"), None);
    }

    #[test]
    fn display_and_truthiness() {
        assert_eq!(Value::Number(3.0).to_string(), "3");
        assert_eq!(Value::Number(72.5).to_string(), "72.5");
        assert_eq!(Value::Bool(false).to_string(), "false");
        assert!(Value::Number(-1.0).is_truthy());
        assert!(!Value::Number(0.0).is_truthy());
        assert!(!Value::Number(f64::NAN).is_truthy());
        assert!(!Value::Text(String::new()).is_truthy());
        assert!(Value::Text("x".into()).is_truthy());
    }
}
