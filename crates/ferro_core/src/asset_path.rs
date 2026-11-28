//! Paths of assets inside a game's `content/` folder.

use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Path of an asset relative to the game's `content/` folder, with an optional `#label` that
/// selects a part of the file (e.g. `models/bot.glb#mesh0`). Always forward slashes, never
/// absolute, never escaping the content folder. Serialized as a plain string.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AssetPath {
    path: String,
    label: Option<String>,
}

/// Why a string is not a valid [`AssetPath`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AssetPathError {
    /// The path is empty (or only a label).
    #[error("asset path is empty")]
    Empty,
    /// The path uses backslashes.
    #[error("asset path `{0}` uses `\\`; use forward slashes")]
    Backslash(String),
    /// The path is absolute or has a drive letter.
    #[error("asset path `{0}` must be relative to the content folder")]
    Absolute(String),
    /// The path contains `..`, `.` or empty segments.
    #[error("asset path `{0}` must not contain `.`, `..` or empty segments")]
    BadSegment(String),
    /// The label after `#` is empty.
    #[error("asset path `{0}` has an empty `#` label")]
    EmptyLabel(String),
}

impl AssetPath {
    /// The `format` of an asset path in JSON Schemas: loaders find the asset paths of any
    /// value by it, to check that every referenced file exists (ADR-0093).
    pub const SCHEMA_FORMAT: &'static str = "ferro-asset-path";

    /// Parses and validates `text` (`dir/file.ext` or `dir/file.ext#label`).
    pub fn parse(text: &str) -> Result<Self, AssetPathError> {
        let (path, label) = match text.split_once('#') {
            Some((path, label)) => (path, Some(label)),
            None => (text, None),
        };
        if path.is_empty() {
            return Err(AssetPathError::Empty);
        }
        if path.contains('\\') {
            return Err(AssetPathError::Backslash(text.to_owned()));
        }
        if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
            return Err(AssetPathError::Absolute(text.to_owned()));
        }
        if path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(AssetPathError::BadSegment(text.to_owned()));
        }
        if label == Some("") {
            return Err(AssetPathError::EmptyLabel(text.to_owned()));
        }
        Ok(Self {
            path: path.to_owned(),
            label: label.map(str::to_owned),
        })
    }

    /// The file part, without the label.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The label after `#`, if any.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// File extension in lowercase (`glb`, `ron`, ...), if any.
    pub fn extension(&self) -> Option<String> {
        let name = self.path.rsplit('/').next()?;
        let (_, ext) = name.rsplit_once('.')?;
        Some(ext.to_ascii_lowercase())
    }

    /// The same file without the label.
    pub fn without_label(&self) -> Self {
        Self {
            path: self.path.clone(),
            label: None,
        }
    }

    /// Location on disk given the content folder.
    pub fn to_fs_path(&self, content_root: &Path) -> PathBuf {
        self.path
            .split('/')
            .fold(content_root.to_path_buf(), |acc, segment| acc.join(segment))
    }
}

impl fmt::Display for AssetPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.label {
            Some(label) => write!(f, "{}#{label}", self.path),
            None => f.write_str(&self.path),
        }
    }
}

impl TryFrom<String> for AssetPath {
    type Error = AssetPathError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<AssetPath> for String {
    fn from(path: AssetPath) -> Self {
        path.to_string()
    }
}

impl JsonSchema for AssetPath {
    fn schema_name() -> Cow<'static, str> {
        "AssetPath".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "format": AssetPath::SCHEMA_FORMAT,
            "description": "Path relative to the game's content/ folder, forward slashes, optional #label (e.g. models/bot.glb#mesh0).",
            "pattern": "^[^/\\\\#][^\\\\#]*(#[^#]+)?$"
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{AssetPath, AssetPathError};

    #[test]
    fn parses_paths_and_labels() {
        let p = AssetPath::parse("models/bot.glb#mesh0").expect("valid");
        assert_eq!(p.path(), "models/bot.glb");
        assert_eq!(p.label(), Some("mesh0"));
        assert_eq!(p.extension().as_deref(), Some("glb"));
        assert_eq!(p.to_string(), "models/bot.glb#mesh0");
        assert_eq!(p.without_label().to_string(), "models/bot.glb");
        assert_eq!(
            p.to_fs_path(Path::new("content")),
            Path::new("content").join("models").join("bot.glb")
        );
        assert_eq!(
            AssetPath::parse("hdri/clear_noon.KTX2")
                .expect("valid")
                .extension()
                .as_deref(),
            Some("ktx2")
        );
    }

    #[test]
    fn rejects_paths_outside_the_content_folder() {
        assert_eq!(AssetPath::parse(""), Err(AssetPathError::Empty));
        assert_eq!(AssetPath::parse("#x"), Err(AssetPathError::Empty));
        assert!(matches!(
            AssetPath::parse("a\\b.ron"),
            Err(AssetPathError::Backslash(_))
        ));
        assert!(matches!(
            AssetPath::parse("/abs.ron"),
            Err(AssetPathError::Absolute(_))
        ));
        assert!(matches!(
            AssetPath::parse("C:/abs.ron"),
            Err(AssetPathError::Absolute(_))
        ));
        assert!(matches!(
            AssetPath::parse("a/../b.ron"),
            Err(AssetPathError::BadSegment(_))
        ));
        assert!(matches!(
            AssetPath::parse("a//b.ron"),
            Err(AssetPathError::BadSegment(_))
        ));
        assert!(matches!(
            AssetPath::parse("a.glb#"),
            Err(AssetPathError::EmptyLabel(_))
        ));
    }

    #[test]
    fn the_schema_marks_asset_paths() {
        let schema = schemars::schema_for!(AssetPath);
        assert_eq!(schema.as_value()["format"], AssetPath::SCHEMA_FORMAT);
        assert_eq!(schema.as_value()["type"], "string");
    }

    #[test]
    fn serializes_as_a_string_and_validates_on_input() {
        let p = AssetPath::parse("prefabs/bot.ron").expect("valid");
        assert_eq!(
            serde_json::to_string(&p).expect("serialize"),
            "\"prefabs/bot.ron\""
        );
        let back: AssetPath = serde_json::from_str("\"prefabs/bot.ron\"").expect("deserialize");
        assert_eq!(back, p);
        assert!(serde_json::from_str::<AssetPath>("\"../secret\"").is_err());
    }
}
