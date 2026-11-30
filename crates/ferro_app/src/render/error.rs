//! What can go wrong while extracting a frame (ADR-0110): a frame without a usable camera is an
//! [`ExtractError`]; a problem of one entity or resource is an [`ExtractIssue`] and the rest of
//! the frame is still drawn.

use ferro_core::{Diagnostic, Severity};
use serde::Serialize;
use thiserror::Error;

/// Why no frame can be extracted at all.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExtractError {
    /// No entity has a `Camera`.
    #[error(
        "the scene has no camera: add an entity with a `Camera` component, e.g. `(name: \"cam\", \
         components: {{ \"Camera\": (primary: true) }}, transform: (pos: (0, 1.6, 5)))`"
    )]
    NoCamera,
    /// The camera named on the command line does not exist.
    #[error("no entity is called `{name}`; cameras: {}", list(.cameras))]
    UnknownCamera {
        /// The name asked for.
        name: String,
        /// The camera entities of the world, in entity order.
        cameras: Vec<String>,
    },
    /// The entity named as the camera has no `Camera` component.
    #[error("entity `{name}` has no `Camera` component; cameras: {}", list(.cameras))]
    NotACamera {
        /// The entity.
        name: String,
        /// The camera entities of the world, in entity order.
        cameras: Vec<String>,
    },
    /// The camera cannot produce a valid view.
    #[error("camera `{camera}`: field `{field}`: expected {expected}, found {found}")]
    InvalidCamera {
        /// The camera entity.
        camera: String,
        /// `Component.field` of the camera entity (`Camera.fov_y_degrees`, `Transform`).
        field: String,
        /// What a valid value looks like.
        expected: String,
        /// What was found.
        found: String,
    },
}

/// `a, b` or `none`.
fn list(names: &[String]) -> String {
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// A problem of one entity or resource found while extracting a frame. An error means the
/// entity is not drawn as written (not drawn at all, not lit, not highlighted) or a resource
/// falls back to its default; a warning reports something the renderer does not do yet. A
/// frame lists those of the drawn entities in entity order, then those of the highlights and of
/// the lights in entity order, then those of the effects (emitters, shot effects, decals, the
/// decal atlas), then those of the resources (environment, sky image, probes, style).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExtractIssue {
    /// What is wrong, in the syntax of `--set`: `bot_1/head:MeshRenderer.material` for a
    /// component field, `Environment.sky_hdri` for a resource field.
    pub target: String,
    /// Error or warning.
    pub severity: Severity,
    /// What is wrong.
    pub message: String,
    /// The problems of the file the field refers to (with file, line and column), if any.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<Diagnostic>,
}

impl ExtractIssue {
    /// An error about `field` (`Component.field`) of the entity called `entity`.
    pub fn entity_error(entity: &str, field: &str, message: impl Into<String>) -> Self {
        Self {
            target: format!("{entity}:{field}"),
            severity: Severity::Error,
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }

    /// An error about `field` (`Resource.field`) of a resource: its default is used instead.
    pub fn resource_error(field: &str, message: impl Into<String>) -> Self {
        Self {
            target: field.to_owned(),
            severity: Severity::Error,
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }

    /// A warning about `field` (`Resource.field`) of a resource.
    pub fn resource_warning(field: &str, message: impl Into<String>) -> Self {
        Self {
            target: field.to_owned(),
            severity: Severity::Warning,
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }

    /// The same issue with the diagnostics of the file it refers to.
    pub fn with_diagnostics(mut self, diagnostics: Vec<Diagnostic>) -> Self {
        self.diagnostics = diagnostics;
        self
    }

    /// True for errors.
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// The issue as diagnostics: one naming the target (as its field), then those of the file.
    pub fn to_diagnostics(&self) -> Vec<Diagnostic> {
        let head = match self.severity {
            Severity::Error => Diagnostic::error(self.message.clone()),
            Severity::Warning => Diagnostic::warning(self.message.clone()),
        };
        std::iter::once(head.field(self.target.clone()))
            .chain(self.diagnostics.iter().cloned())
            .collect()
    }
}

impl std::fmt::Display for ExtractIssue {
    /// `bot_1/head:MeshRenderer.material: <message>`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.target, self.message)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Diagnostic, Severity};

    use super::{ExtractError, ExtractIssue};

    #[test]
    fn camera_errors_list_the_cameras() {
        let unknown = ExtractError::UnknownCamera {
            name: "cam_ovreview".to_owned(),
            cameras: vec!["cam_player_start".to_owned(), "cam_overview".to_owned()],
        };
        assert_eq!(
            unknown.to_string(),
            "no entity is called `cam_ovreview`; cameras: cam_player_start, cam_overview"
        );
        let not_a_camera = ExtractError::NotACamera {
            name: "floor".to_owned(),
            cameras: Vec::new(),
        };
        assert_eq!(
            not_a_camera.to_string(),
            "entity `floor` has no `Camera` component; cameras: none"
        );
        assert!(
            ExtractError::NoCamera
                .to_string()
                .contains("\"Camera\": (primary: true)")
        );
    }

    #[test]
    fn issues_become_diagnostics_naming_the_target() {
        let issue = ExtractIssue::entity_error(
            "bot_1/head",
            "MeshRenderer.material",
            "cannot load `materials/x.ron`",
        )
        .with_diagnostics(vec![
            Diagnostic::error("bad").in_file("materials/x.ron").at(2, 5),
        ]);
        assert!(issue.is_error());
        assert_eq!(
            issue.to_string(),
            "bot_1/head:MeshRenderer.material: cannot load `materials/x.ron`"
        );
        let diagnostics = issue.to_diagnostics();
        assert_eq!(diagnostics.len(), 2);
        assert_eq!(
            diagnostics[0].field.as_deref(),
            Some("bot_1/head:MeshRenderer.material")
        );
        assert_eq!(diagnostics[1].file.as_deref(), Some("materials/x.ron"));
        let warning = ExtractIssue::resource_warning("Environment.probes", "not loaded");
        assert_eq!(warning.severity, Severity::Warning);
        assert!(ExtractIssue::resource_error("Style.file", "broken").is_error());
        assert_eq!(warning.to_diagnostics()[0].severity, Severity::Warning);
        let json = serde_json::to_value(&warning).expect("json");
        assert_eq!(json["target"], "Environment.probes");
        assert!(json.get("diagnostics").is_none(), "empty lists are omitted");
    }
}
