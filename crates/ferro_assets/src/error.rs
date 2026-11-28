//! The error of asset loading: what failed, on which asset, and what to do about it.

use std::io;
use std::path::PathBuf;

use ferro_core::Diagnostic;
use thiserror::Error;

use crate::decode::DecodeError;
use crate::gltf_read::GltfError;
use crate::ktx::Ktx2Error;
use crate::model::SelectError;

/// Why an asset could not be read or loaded. Messages include the inner cause, so callers
/// print them with `{}`; the inner errors stay available as fields.
#[derive(Debug, Error)]
pub enum AssetError {
    /// The file does not exist.
    #[error(
        "asset `{path}` not found (looked for `{}`){}",
        .file.display(),
        did_you_mean(.suggestion.as_deref())
    )]
    NotFound {
        /// The asset path as requested.
        path: String,
        /// Where it was looked for.
        file: PathBuf,
        /// The asset path with the casing found on disk, if such a file exists.
        suggestion: Option<String>,
    },
    /// The path names an existing file only when case is ignored (accepted by Windows,
    /// rejected by Linux).
    #[error(
        "asset path `{path}` differs in case from the file on disk `{actual}`; asset paths are \
         case-sensitive"
    )]
    CaseMismatch {
        /// The asset path as requested.
        path: String,
        /// The same path with the casing on disk.
        actual: String,
    },
    /// An I/O operation failed.
    #[error("cannot {action} `{}`: {error}", .file.display())]
    Io {
        /// `read`, `write`, `list`, ...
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
        /// Kind of asset (`textures`, `glTF files`).
        what: &'static str,
    },
    /// A reference inside an asset cannot be turned into a valid asset path.
    #[error("`{path}` references `{reference}`, which {reason}")]
    BadReference {
        /// The asset holding the reference.
        path: String,
        /// The reference as written.
        reference: String,
        /// Why it is rejected.
        reason: String,
    },
    /// The glTF file is invalid or uses unsupported features.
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
    /// A text asset is not valid UTF-8.
    #[error("asset `{path}` is not valid UTF-8 text")]
    NotUtf8 {
        /// The asset path.
        path: String,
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

fn did_you_mean(suggestion: Option<&str>) -> String {
    suggestion
        .map(|s| format!("; did you mean `{s}`?"))
        .unwrap_or_default()
}

impl AssetError {
    /// The asset path this error is about, when it has one.
    pub fn asset(&self) -> Option<&str> {
        match self {
            Self::NotFound { path, .. }
            | Self::CaseMismatch { path, .. }
            | Self::UnsupportedType { path, .. }
            | Self::UnexpectedLabel { path, .. }
            | Self::BadReference { path, .. }
            | Self::Gltf { path, .. }
            | Self::Select { path, .. }
            | Self::Image { path, .. }
            | Self::Ktx2 { path, .. }
            | Self::NotUtf8 { path }
            | Self::Serialize { path, .. } => Some(path),
            Self::Io { .. } => None,
        }
    }

    /// The error as a validation [`Diagnostic`] (broken references are validation errors,
    /// design §5).
    pub fn to_diagnostic(&self) -> Diagnostic {
        let diagnostic = Diagnostic::error(self.to_string());
        let diagnostic = match self.asset() {
            Some(path) => diagnostic.in_file(path),
            None => diagnostic,
        };
        match self {
            Self::NotFound {
                suggestion: Some(suggestion),
                path,
                ..
            } => diagnostic
                .expected(format!("`{suggestion}`"))
                .found(format!("`{path}`")),
            Self::CaseMismatch { path, actual } => diagnostic
                .expected(format!("`{actual}`"))
                .found(format!("`{path}`")),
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
    use std::path::PathBuf;

    use super::AssetError;

    #[test]
    fn not_found_suggests_the_right_case() {
        let error = AssetError::NotFound {
            path: "models/bot.glb".to_owned(),
            file: PathBuf::from("content/models/bot.glb"),
            suggestion: Some("Models/Bot.glb".to_owned()),
        };
        let text = error.to_string();
        assert!(text.contains("did you mean `Models/Bot.glb`?"), "{text}");
        let diagnostic = error.to_diagnostic();
        assert_eq!(diagnostic.file.as_deref(), Some("models/bot.glb"));
        assert_eq!(diagnostic.expected.as_deref(), Some("`Models/Bot.glb`"));
    }
}
