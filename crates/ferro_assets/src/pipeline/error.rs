//! Why an import failed, with what to do about it.

use ferro_core::{ContentError, Diagnostic};
use thiserror::Error;

use crate::error::AssetError;
use crate::gltf_read::GltfError;
use crate::ktx::Ktx2Error;
use crate::pipeline::blender::BlenderError;

/// An import that could not complete. Messages include the cause; [`ImportError::is_user_error`]
/// separates problems with the input (exit code 1) from internal failures (exit code 3).
#[derive(Debug, Error)]
pub enum ImportError {
    /// Reading or writing a file of the content folder failed.
    #[error(transparent)]
    Asset(#[from] AssetError),
    /// The configuration or a request is invalid.
    #[error("invalid import settings: {}", summary(.0))]
    Invalid(Vec<Diagnostic>),
    /// The source cannot be imported (wrong type, outside `raw/`, no geometry, ...).
    #[error("cannot import `{source_path}`: {reason}")]
    Source {
        /// The source as given.
        source_path: String,
        /// What is wrong and how to fix it.
        reason: String,
    },
    /// A glTF file (source or intermediate) is invalid.
    #[error("glTF `{path}`: {error}")]
    Gltf {
        /// The file.
        path: String,
        /// What is wrong with it.
        error: GltfError,
    },
    /// Blender is missing or one of its steps failed.
    #[error(transparent)]
    Blender(#[from] BlenderError),
    /// A texture could not be encoded.
    #[error("texture `{path}`: {error}")]
    Ktx2 {
        /// The output path.
        path: String,
        /// What went wrong.
        error: Ktx2Error,
    },
    /// A step produced data that breaks an invariant (a bug, not a problem of the input).
    #[error("internal error in step `{step}`: {message}")]
    Internal {
        /// The pipeline step.
        step: &'static str,
        /// What went wrong.
        message: String,
    },
    /// Writing a file of the work folder failed.
    #[error("cannot {action} `{}`: {error}", .path.display())]
    Work {
        /// `write`, `read`, `create folder`, ...
        action: &'static str,
        /// The file or folder.
        path: std::path::PathBuf,
        /// The operating system error.
        error: std::io::Error,
    },
}

impl From<ContentError> for ImportError {
    /// A file of the content folder that cannot be read: an [`ImportError::Asset`].
    fn from(error: ContentError) -> Self {
        Self::Asset(AssetError::Content(error))
    }
}

fn summary(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

impl ImportError {
    /// True when the input (files, settings, missing tools) is at fault, false for internal
    /// failures.
    pub fn is_user_error(&self) -> bool {
        !matches!(self, Self::Internal { .. })
    }

    /// The error as validation diagnostics.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::Invalid(diagnostics) => diagnostics.clone(),
            Self::Asset(error) => vec![error.to_diagnostic()],
            Self::Source { source_path, .. } => {
                vec![Diagnostic::error(self.to_string()).in_file(source_path)]
            }
            Self::Gltf { path, .. } | Self::Ktx2 { path, .. } => {
                vec![Diagnostic::error(self.to_string()).in_file(path)]
            }
            _ => vec![Diagnostic::error(self.to_string())],
        }
    }

    /// An [`ImportError::Internal`] for `step`.
    pub(crate) fn internal(step: &'static str, message: impl Into<String>) -> Self {
        Self::Internal {
            step,
            message: message.into(),
        }
    }

    /// An [`ImportError::Source`] for `source`.
    pub(crate) fn source(source: impl ToString, reason: impl Into<String>) -> Self {
        Self::Source {
            source_path: source.to_string(),
            reason: reason.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Diagnostic;

    use super::ImportError;

    #[test]
    fn errors_classify_and_explain_themselves() {
        let error = ImportError::source("raw/a.obj", "only glTF is supported");
        assert!(error.is_user_error());
        assert_eq!(
            error.to_string(),
            "cannot import `raw/a.obj`: only glTF is supported"
        );
        assert_eq!(error.diagnostics()[0].file.as_deref(), Some("raw/a.obj"));
        assert!(!ImportError::internal("lod", "empty").is_user_error());
        let invalid = ImportError::Invalid(vec![
            Diagnostic::error("bad").field("a"),
            Diagnostic::error("worse").field("b"),
        ]);
        assert_eq!(invalid.diagnostics().len(), 2);
        assert!(invalid.to_string().contains("bad"), "{invalid}");
    }
}
