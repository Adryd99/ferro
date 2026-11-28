//! Actionable problem reports (design principle 6: file, line, field, what was expected).

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How serious a [`Diagnostic`] is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Must be fixed: validation fails.
    Error,
    /// Suspicious but accepted.
    Warning,
}

/// One problem found in content or input, with everything needed to fix it. This is the shape
/// of the `diagnostics` array in the CLI's JSON output (ADR-0002).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Diagnostic {
    /// Error or warning.
    pub severity: Severity,
    /// File the problem is in, relative to the project or content folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// 1-based line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// 1-based column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// Dotted path of the offending field (e.g. `entities[1].overrides.BotBrain.reaction_ms`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// What a valid value looks like.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    /// What was found instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub found: Option<String>,
    /// Human-readable explanation.
    pub message: String,
}

impl Diagnostic {
    /// A new error with only a message.
    pub fn error(message: impl Into<String>) -> Self {
        Self::new(Severity::Error, message)
    }

    /// A new warning with only a message.
    pub fn warning(message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, message)
    }

    fn new(severity: Severity, message: impl Into<String>) -> Self {
        Self {
            severity,
            file: None,
            line: None,
            column: None,
            field: None,
            expected: None,
            found: None,
            message: message.into(),
        }
    }

    /// Sets the file.
    pub fn in_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    /// Sets the 1-based line and column.
    pub fn at(mut self, line: u32, column: u32) -> Self {
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    /// Sets the offending field path.
    pub fn field(mut self, field: impl Into<String>) -> Self {
        self.field = Some(field.into());
        self
    }

    /// Sets what was expected.
    pub fn expected(mut self, expected: impl Into<String>) -> Self {
        self.expected = Some(expected.into());
        self
    }

    /// Sets what was found.
    pub fn found(mut self, found: impl Into<String>) -> Self {
        self.found = Some(found.into());
        self
    }

    /// True for errors.
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

impl fmt::Display for Diagnostic {
    /// `file:line:column: error: message (field `f`: expected X, found Y)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{file}")?;
            if let Some(line) = self.line {
                write!(f, ":{line}")?;
                if let Some(column) = self.column {
                    write!(f, ":{column}")?;
                }
            }
            write!(f, ": ")?;
        }
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(f, "{severity}: {}", self.message)?;
        let mut details = Vec::new();
        if let Some(field) = &self.field {
            details.push(format!("field `{field}`"));
        }
        if let Some(expected) = &self.expected {
            details.push(format!("expected {expected}"));
        }
        if let Some(found) = &self.found {
            details.push(format!("found {found}"));
        }
        if !details.is_empty() {
            write!(f, " ({})", details.join(", "))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Diagnostic;

    #[test]
    fn display_carries_location_and_expectation() {
        let d = Diagnostic::error("unknown component")
            .in_file("scenes/range_a.ron")
            .at(12, 5)
            .field("entities[1].components")
            .expected("a registered component name")
            .found("\"BotBrian\"");
        assert_eq!(
            d.to_string(),
            "scenes/range_a.ron:12:5: error: unknown component (field `entities[1].components`, \
             expected a registered component name, found \"BotBrian\")"
        );
        assert!(d.is_error());
        assert_eq!(Diagnostic::warning("slow").to_string(), "warning: slow");
    }

    #[test]
    fn json_omits_missing_fields() {
        let json = serde_json::to_value(Diagnostic::error("x").in_file("a.ron")).expect("json");
        assert_eq!(
            json,
            serde_json::json!({"severity": "error", "file": "a.ron", "message": "x"})
        );
    }
}
