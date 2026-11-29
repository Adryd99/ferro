//! A value of the trainer's content that the game cannot use, with the field it is in.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A value that breaks a rule of the trainer: the field as the reflection API names it
/// (`Difficulty.accuracy`, ready for `set_field`), what was expected and what was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// The field, `Component.field` (or a description of what is missing).
    pub field: String,
    /// What the rule expects.
    pub expected: String,
    /// What the content has.
    pub found: String,
}

impl Problem {
    /// A problem at `field`.
    pub fn new(
        field: impl Into<String>,
        expected: impl Into<String>,
        found: impl fmt::Display,
    ) -> Self {
        Self {
            field: field.into(),
            expected: expected.into(),
            found: found.to_string(),
        }
    }

    /// The same problem under `prefix` (`angle_tight` gives `angle_tight: Angle.wide_m`).
    pub fn within(mut self, prefix: &str) -> Self {
        self.field = format!("{prefix}: {}", self.field);
        self
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}`: expected {}, found {}",
            self.field, self.expected, self.found
        )
    }
}

/// A problem unless `value` is finite and greater than 0.
pub(crate) fn positive(field: &str, value: f32) -> Option<Problem> {
    (!(value.is_finite() && value > 0.0)).then(|| Problem::new(field, "a finite number > 0", value))
}

/// A problem unless the range `(min, max)` has `min <= max`.
pub(crate) fn ordered(field: &str, range: [u32; 2]) -> Option<Problem> {
    (range[0] > range[1]).then(|| {
        Problem::new(
            field,
            "a range (min, max) with min <= max",
            format!("({}, {})", range[0], range[1]),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{Problem, ordered, positive};

    #[test]
    fn problems_name_their_field() {
        let problem = Problem::new("Difficulty.accuracy", "a number in [0, 1]", 1.5);
        assert_eq!(
            problem.to_string(),
            "`Difficulty.accuracy`: expected a number in [0, 1], found 1.5"
        );
        assert_eq!(
            problem.within("session/difficulty").field,
            "session/difficulty: Difficulty.accuracy"
        );
        assert!(positive("A.x", f32::NAN).is_some());
        assert!(positive("A.x", 0.0).is_some());
        assert!(positive("A.x", 0.1).is_none());
        assert!(ordered("A.r", [2, 1]).is_some());
        assert!(ordered("A.r", [1, 1]).is_none());
    }
}
