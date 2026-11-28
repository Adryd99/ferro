//! How an import that failed becomes a failure of the CLI (ADR-0002, ADR-0131): problems of the
//! input are `validation` errors with their diagnostics (exit 1), Blender is a `tool` problem,
//! the file system an `io` one, and only a broken invariant of the pipeline is `internal` (3),
//! as `ImportError::is_user_error` says.

use ferro_assets::AssetError;
use ferro_assets::pipeline::ImportError;
use ferro_core::ContentError;

use crate::output::Failure;

/// The failure for `error`.
pub fn import_failure(error: ImportError) -> Failure {
    let message = format!("import failed: {error}");
    match &error {
        _ if !error.is_user_error() => Failure::internal(message),
        ImportError::Blender(_) => Failure::tool(message),
        // The file system failed (a write, or a file or folder that exists but cannot be
        // read); a missing or misspelled file is a problem of the input.
        ImportError::Work { .. }
        | ImportError::Asset(
            AssetError::Io { .. } | AssetError::Content(ContentError::Unreadable { .. }),
        ) => Failure::io(message),
        _ => Failure::validation(message, error.diagnostics()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ferro_assets::pipeline::{BlenderError, ImportError};
    use ferro_core::ContentError;

    use super::import_failure;

    #[test]
    fn user_errors_exit_with_1_and_internal_ones_with_3() {
        let source = ImportError::Source {
            source_path: "raw/a.glb".to_owned(),
            reason: "no geometry".to_owned(),
        };
        let failure = import_failure(source);
        assert_eq!((failure.kind, failure.exit as u8), ("validation", 1));
        assert_eq!(failure.diagnostics[0].file.as_deref(), Some("raw/a.glb"));
        let blender = import_failure(ImportError::Blender(BlenderError::NotFound {
            searched: vec!["PATH".to_owned()],
        }));
        assert_eq!((blender.kind, blender.exit as u8), ("tool", 1));
        assert!(
            blender.message.contains("FERRO_BLENDER"),
            "{}",
            blender.message
        );
        let work = import_failure(ImportError::Work {
            action: "write",
            path: PathBuf::from("out/import/a"),
            error: std::io::Error::other("disk full"),
        });
        assert_eq!(work.kind, "io");
        let internal = import_failure(ImportError::Internal {
            step: "lod",
            message: "empty".to_owned(),
        });
        assert_eq!((internal.kind, internal.exit as u8), ("internal", 3));
    }

    #[test]
    fn content_files_are_validation_problems_unless_the_system_fails() {
        let typo = import_failure(ImportError::from(ContentError::NotFound {
            path: "raw/props/crat.glb".to_owned(),
            suggestion: Some("raw/props/crate.glb".to_owned()),
        }));
        assert_eq!((typo.kind, typo.exit as u8), ("validation", 1));
        assert_eq!(
            typo.diagnostics[0].file.as_deref(),
            Some("raw/props/crat.glb")
        );
        assert!(
            typo.message
                .ends_with("did you mean `raw/props/crate.glb`?"),
            "{}",
            typo.message
        );
        let unreadable = import_failure(ImportError::from(ContentError::Unreadable {
            path: "raw/props".to_owned(),
            reason: "access denied".to_owned(),
        }));
        assert_eq!((unreadable.kind, unreadable.exit as u8), ("io", 1));
    }
}
