//! Errors of the light probe bake (ADR-0190): the offending field, what was expected and what
//! was found.

use thiserror::Error;

/// Why a bake could not run.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BakeError {
    /// A field of the [`super::BakeScene`] is out of range.
    #[error("bake scene: field `{field}`: expected {expected}, found {found}")]
    InvalidScene {
        /// Field path, e.g. `triangles[12].material`.
        field: String,
        /// What a valid value looks like.
        expected: String,
        /// What was found.
        found: String,
    },
    /// A field of the [`super::BakeSettings`] is out of range.
    #[error("bake settings: field `{field}`: expected {expected}, found {found}")]
    InvalidSettings {
        /// Field path, e.g. `counts`.
        field: String,
        /// What a valid value looks like.
        expected: String,
        /// What was found.
        found: String,
    },
    /// No probe of the grid is outside geometry, so none can fill the others (ADR-0190).
    #[error(
        "every one of the {probes} probes is inside geometry (more than 25% of its rays hit \
         back faces): move the grid bounds `min` and `max` into open space"
    )]
    AllProbesInside {
        /// Probes in the grid.
        probes: usize,
    },
}

impl BakeError {
    /// An [`BakeError::InvalidScene`] error.
    pub(crate) fn scene(
        field: impl Into<String>,
        expected: impl Into<String>,
        found: impl std::fmt::Display,
    ) -> Self {
        Self::InvalidScene {
            field: field.into(),
            expected: expected.into(),
            found: found.to_string(),
        }
    }

    /// An [`BakeError::InvalidSettings`] error.
    pub(crate) fn settings(
        field: impl Into<String>,
        expected: impl Into<String>,
        found: impl std::fmt::Display,
    ) -> Self {
        Self::InvalidSettings {
            field: field.into(),
            expected: expected.into(),
            found: found.to_string(),
        }
    }

    /// The field the error is about, if any.
    pub fn field(&self) -> Option<&str> {
        match self {
            Self::InvalidScene { field, .. } | Self::InvalidSettings { field, .. } => Some(field),
            Self::AllProbesInside { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BakeError;

    #[test]
    fn errors_name_the_field_and_the_values() {
        let err = BakeError::scene("triangles[3].material", "an index below 2", 7);
        assert_eq!(
            err.to_string(),
            "bake scene: field `triangles[3].material`: expected an index below 2, found 7"
        );
        assert_eq!(err.field(), Some("triangles[3].material"));
        let err = BakeError::settings("bounces", "at most 16", 20);
        assert!(
            err.to_string()
                .starts_with("bake settings: field `bounces`")
        );
        let err = BakeError::AllProbesInside { probes: 4 };
        assert_eq!(err.field(), None);
        assert!(err.to_string().contains("4 probes"), "{err}");
    }
}
