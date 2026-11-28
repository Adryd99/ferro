//! The error of asset loading: what failed, on which asset, and what to do about it.

use std::io;
use std::path::PathBuf;

use ferro_core::{ContentError, Diagnostic};
use thiserror::Error;

use crate::decode::DecodeError;
use crate::gltf_read::GltfError;
use crate::ktx::Ktx2Error;
use crate::model::SelectError;

/// Why an asset could not be read or loaded. Messages include the inner cause, so callers
/// print them with `{}`; the inner errors stay available as fields.
#[derive(Debug, Error)]
pub enum AssetError {
    /// The file cannot be read from the content folder: missing (with a "did you mean"), with
    /// another letter case on disk, a folder, not UTF-8 or unreadable (ADR-0093, ADR-0132).
    #[error(transparent)]
    Content(#[from] ContentError),
    /// Writing into the content folder failed ([`write_content`](crate::write_content)).
    #[error("cannot {action} `{}`: {error}", .file.display())]
    Io {
        /// `write` or `create folder`.
        action: &'static str,
        /// File or folder involved.
        file: PathBuf,
        /// The operating system error.
        error: io::Error,
    },
    /// The file type is not one this loader handles.
    #[error("asset `{path}` has unsupported type `{found}`; expected {expected}")]
    UnsupportedType {
        /// The asset path.
        path: String,
        /// Extension found (empty if none).
        found: String,
        /// The supported extensions.
        expected: &'static str,
    },
    /// A `#label` was given to a loader that only loads whole files.
    #[error("asset `{path}` has a `#{label}` label, but {what} are loaded whole; remove it")]
    UnexpectedLabel {
        /// The asset path.
        path: String,
        /// The label found.
        label: String,
        /// Kind of asset (`textures`, `glTF models`).
        what: &'static str,
    },
    /// The glTF file is invalid, uses unsupported features, or references a file that cannot
    /// be read (missing, or outside the content folder).
    #[error("glTF `{path}`: {error}")]
    Gltf {
        /// The asset path.
        path: String,
        /// What is wrong with it.
        error: GltfError,
    },
    /// The `#label` does not select a mesh of the file.
    #[error("`{path}`: {error}")]
    Select {
        /// The asset path, label included.
        path: String,
        /// Why the selection failed.
        error: SelectError,
    },
    /// A PNG, JPEG, HDR or EXR image could not be decoded.
    #[error("image `{path}`: {error}")]
    Image {
        /// The asset path.
        path: String,
        /// The decoding error.
        error: DecodeError,
    },
    /// A KTX2 texture could not be read or written.
    #[error("KTX2 `{path}`: {error}")]
    Ktx2 {
        /// The asset path.
        path: String,
        /// What is wrong with it.
        error: Ktx2Error,
    },
    /// Data could not be serialized for writing.
    #[error("cannot serialize `{path}`: {message}")]
    Serialize {
        /// The asset path being written.
        path: String,
        /// The serializer's explanation.
        message: String,
    },
}

impl AssetError {
    /// The asset path this error is about, when it has one.
    pub fn asset(&self) -> Option<&str> {
        match self {
            Self::Content(error) => Some(error.path()),
            Self::UnsupportedType { path, .. }
            | Self::UnexpectedLabel { path, .. }
            | Self::Gltf { path, .. }
            | Self::Select { path, .. }
            | Self::Image { path, .. }
            | Self::Ktx2 { path, .. }
            | Self::Serialize { path, .. } => Some(path),
            Self::Io { .. } => None,
        }
    }

    /// The error as a validation [`Diagnostic`] (broken references are validation errors,
    /// design §5).
    pub fn to_diagnostic(&self) -> Diagnostic {
        if let Self::Content(error) = self {
            return error.to_diagnostic();
        }
        let diagnostic = Diagnostic::error(self.to_string());
        let diagnostic = match self.asset() {
            Some(path) => diagnostic.in_file(path),
            None => diagnostic,
        };
        match self {
            Self::UnsupportedType {
                found, expected, ..
            } => diagnostic
                .expected((*expected).to_owned())
                .found(format!("`{found}`")),
            _ => diagnostic,
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::ContentError;

    use super::AssetError;

    #[test]
    fn content_errors_keep_the_rules_of_the_content_folder() {
        let error = AssetError::from(ContentError::WrongCase {
            path: "models/bot.glb".to_owned(),
            actual: "Models/Bot.glb".to_owned(),
        });
        let text = error.to_string();
        assert!(
            text.contains("differs in letter case from `Models/Bot.glb`"),
            "{text}"
        );
        assert_eq!(error.asset(), Some("models/bot.glb"));
        let diagnostic = error.to_diagnostic();
        assert_eq!(diagnostic.file.as_deref(), Some("models/bot.glb"));
        assert_eq!(diagnostic.expected.as_deref(), Some("`Models/Bot.glb`"));
        assert_eq!(diagnostic.found.as_deref(), Some("`models/bot.glb`"));

        let missing = AssetError::from(ContentError::NotFound {
            path: "textures/wal.png".to_owned(),
            suggestion: Some("textures/wall.png".to_owned()),
        });
        assert!(
            missing
                .to_string()
                .ends_with("did you mean `textures/wall.png`?"),
            "{missing}"
        );
        assert_eq!(
            missing.to_diagnostic().expected.as_deref(),
            Some("an existing file, e.g. `textures/wall.png`")
        );
    }
}
