//! Errors of the audio crate.

use ferro_core::Diagnostic;
use thiserror::Error;

use crate::backend::BackendError;

/// Why an audio operation failed.
#[derive(Debug, Error)]
pub enum AudioError {
    /// Sound definitions or audio files are invalid; every problem is listed.
    #[error("{} problem(s) in sound content, first: {}", .0.len(), first_problem(.0))]
    Content(Vec<Diagnostic>),
    /// No loaded sound has this id.
    #[error(
        "unknown sound `{0}`: no loaded definition has this id (ids are content paths of \
         definition files, e.g. `sounds/rifle_shot.ron`)"
    )]
    UnknownSound(String),
    /// A value passed to the engine is out of range.
    #[error("invalid {what}: found {found}, expected {expected}")]
    InvalidValue {
        /// What the value is (e.g. `play volume`).
        what: &'static str,
        /// What a valid value looks like.
        expected: &'static str,
        /// The value received.
        found: String,
    },
    /// The backend failed while loading.
    #[error(transparent)]
    Backend(#[from] BackendError),
}

impl AudioError {
    /// The content problems of a [`AudioError::Content`] error, empty for the other kinds.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        match self {
            Self::Content(diagnostics) => diagnostics,
            _ => &[],
        }
    }

    /// Every problem as diagnostics (e.g. for `ferro validate`): the content problems, or the
    /// error message as a single diagnostic.
    pub fn into_diagnostics(self) -> Vec<Diagnostic> {
        match self {
            Self::Content(diagnostics) => diagnostics,
            other => vec![Diagnostic::error(other.to_string())],
        }
    }
}

fn first_problem(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .first()
        .map_or_else(|| "none".to_owned(), ToString::to_string)
}

#[cfg(test)]
mod tests {
    use ferro_core::Diagnostic;

    use super::AudioError;

    #[test]
    fn content_errors_show_the_first_problem_and_keep_all() {
        let err = AudioError::Content(vec![
            Diagnostic::error("bad volume").in_file("sounds/a.ron"),
            Diagnostic::error("bad pitch").in_file("sounds/b.ron"),
        ]);
        assert_eq!(
            err.to_string(),
            "2 problem(s) in sound content, first: sounds/a.ron: error: bad volume"
        );
        assert_eq!(err.diagnostics().len(), 2);
        assert_eq!(err.into_diagnostics().len(), 2);
        let unknown = AudioError::UnknownSound("x".into());
        assert!(unknown.diagnostics().is_empty());
        let as_diagnostics = unknown.into_diagnostics();
        assert_eq!(as_diagnostics.len(), 1);
        assert!(as_diagnostics[0].message.contains("unknown sound `x`"));
    }
}
