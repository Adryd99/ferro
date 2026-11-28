//! The error of a load: every problem found, as diagnostics.

use std::fmt;

use ferro_core::Diagnostic;

/// A content file (and what it references) could not be loaded: every problem found, sorted by
/// file, line and column (ADR-0094).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// The file that was loaded (`scenes/range_a.ron`).
    pub file: String,
    /// The problems; at least one is an error.
    pub diagnostics: Vec<Diagnostic>,
}

impl LoadError {
    /// Number of errors (not warnings).
    pub fn error_count(&self) -> usize {
        self.diagnostics.iter().filter(|d| d.is_error()).count()
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.error_count();
        let plural = if count == 1 { "" } else { "s" };
        write!(f, "cannot load `{}`: {count} error{plural}", self.file)?;
        if let Some(first) = self.diagnostics.iter().find(|d| d.is_error()) {
            write!(f, "; first: {first}")?;
        }
        Ok(())
    }
}

impl std::error::Error for LoadError {}

/// `diagnostics` sorted by file, line and column, keeping the order of discovery for ties.
pub(crate) fn sorted(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    diagnostics.sort_by(|a, b| {
        (a.file.as_deref(), a.line, a.column).cmp(&(b.file.as_deref(), b.line, b.column))
    });
    diagnostics
}
