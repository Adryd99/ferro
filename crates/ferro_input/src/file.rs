//! Reading and writing input files (bindings, recordings) with errors that name the path.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferro_core::Diagnostic;
use thiserror::Error;

/// Why an input file could not be loaded or saved.
#[derive(Debug, Error)]
pub enum FileError {
    /// The file could not be read.
    #[error("cannot read `{}`: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// The underlying I/O error.
        source: io::Error,
    },
    /// The file could not be written.
    #[error("cannot write `{}`: {source}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// The underlying I/O error.
        source: io::Error,
    },
    /// The content could not be serialized.
    #[error("cannot serialize `{}`: {diagnostic}", path.display())]
    Serialize {
        /// The file that was being written.
        path: PathBuf,
        /// What went wrong.
        diagnostic: Diagnostic,
    },
    /// The file was read, but its content is not valid.
    #[error("`{}` is not valid:\n{}", path.display(), list(diagnostics))]
    Invalid {
        /// The file.
        path: PathBuf,
        /// Every problem found, with line and field.
        diagnostics: Vec<Diagnostic>,
    },
}

fn list(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(|d| format!("  {d}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads a whole text file.
pub(crate) fn read(path: &Path) -> Result<String, FileError> {
    fs::read_to_string(path).map_err(|source| FileError::Read {
        path: path.to_owned(),
        source,
    })
}

/// `text` without a leading UTF-8 byte order mark, which some Windows editors and PowerShell
/// write: it is invisible, so line 1 should parse as the author sees it.
pub(crate) fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Writes a whole text file, creating its folder if needed.
pub(crate) fn write(path: &Path, text: &str) -> Result<(), FileError> {
    let error = |source| FileError::Write {
        path: path.to_owned(),
        source,
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(error)?;
    }
    fs::write(path, text).map_err(error)
}

/// The path as diagnostics show it: forward slashes on every platform.
pub(crate) fn label(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{FileError, label, read, without_bom, write};

    #[test]
    fn errors_name_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("missing.ron");
        let err = read(&missing).expect_err("missing file");
        assert!(matches!(err, FileError::Read { .. }));
        assert!(err.to_string().contains("missing.ron"), "{err}");

        let nested = dir.path().join("recordings").join("a.input.ron");
        write(&nested, "x").expect("creates the folder");
        assert_eq!(read(&nested).expect("read back"), "x");
        assert_eq!(label(Path::new("a\\b.ron")), "a/b.ron");
    }

    #[test]
    fn a_byte_order_mark_is_dropped() {
        assert_eq!(without_bom("\u{feff}Bindings("), "Bindings(");
        assert_eq!(without_bom("Bindings("), "Bindings(");
        assert_eq!(without_bom("x\u{feff}"), "x\u{feff}", "only at the start");
    }

    #[test]
    fn invalid_lists_every_diagnostic() {
        let err = FileError::Invalid {
            path: "input/bindings.ron".into(),
            diagnostics: vec![
                ferro_core::Diagnostic::error("first").in_file("input/bindings.ron"),
                ferro_core::Diagnostic::error("second"),
            ],
        };
        assert_eq!(
            err.to_string(),
            "`input/bindings.ron` is not valid:\n  input/bindings.ron: error: first\n  error: second"
        );
    }
}
