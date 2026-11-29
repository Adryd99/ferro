//! Errors of the physics crate: content values that break a rule and misuse of the world.

use ferro_core::Diagnostic;
use thiserror::Error;

/// A content value that breaks a rule (a non-positive size, a bad mesh, ...), with the dotted
/// path of the field, what a valid value looks like and what was found (design principle 6).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{field}`: expected {expected}, found {found}")]
pub struct InvalidValue {
    /// Dotted path of the offending field, e.g. `shape.radius` or `parts[1].name`.
    pub field: String,
    /// What a valid value looks like.
    pub expected: String,
    /// What was found instead.
    pub found: String,
}

impl InvalidValue {
    /// A new problem report for `field`.
    pub fn new(
        field: impl Into<String>,
        expected: impl Into<String>,
        found: impl Into<String>,
    ) -> Self {
        Self {
            field: field.into(),
            expected: expected.into(),
            found: found.into(),
        }
    }

    /// Prefixes the field path with `parent` (`radius` inside `shape` becomes `shape.radius`).
    pub fn within(mut self, parent: &str) -> Self {
        self.field = if self.field.is_empty() {
            parent.to_owned()
        } else if self.field.starts_with('[') {
            format!("{parent}{}", self.field)
        } else {
            format!("{parent}.{}", self.field)
        };
        self
    }

    /// The same problem as a [`Diagnostic`]; the caller adds the file when it knows it.
    pub fn to_diagnostic(&self) -> Diagnostic {
        Diagnostic::error(format!("invalid `{}`", self.field))
            .field(self.field.clone())
            .expected(self.expected.clone())
            .found(self.found.clone())
    }
}

/// Collects the result of a content check into a list of diagnostics (empty when valid).
pub(crate) fn diagnostics(problems: Vec<InvalidValue>) -> Vec<Diagnostic> {
    problems.iter().map(InvalidValue::to_diagnostic).collect()
}

/// Misuse of [`crate::PhysicsWorld`] (unknown or duplicate ids, invalid content, wrong body
/// kind) and, from the ECS sync, components that cannot make a body.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum PhysicsError {
    /// A body with this id already exists.
    #[error("body {id} already exists: remove it first or use another id")]
    DuplicateId {
        /// The user id.
        id: u64,
    },
    /// No body has this id.
    #[error("no body with id {id}: add it with add_body or add_character first")]
    UnknownId {
        /// The user id.
        id: u64,
    },
    /// A collider, pose or parameter of the body is invalid.
    #[error("body {id}: {problem}")]
    Invalid {
        /// The user id.
        id: u64,
        /// What is wrong, with the field path.
        problem: InvalidValue,
    },
    /// Targets only drive kinematic bodies.
    #[error("body {id} is not kinematic: set its kind to Kinematic to drive it with targets")]
    NotKinematic {
        /// The user id.
        id: u64,
    },
    /// The body was not created as a character.
    #[error("body {id} is not a character: create it with add_character")]
    NotCharacter {
        /// The user id.
        id: u64,
    },
    /// Characters keep their kinematic body and capsule: `update_body` and `set_colliders`
    /// would break the controller.
    #[error(
        "body {id} is a character: change it with set_character_controller, set_layers or \
         set_pose, or remove it with remove_body and add it again"
    )]
    CharacterBody {
        /// The user id.
        id: u64,
    },
    /// The character's capsule collider is gone (a bug: nothing in the API removes it).
    #[error("character {id} has no capsule collider: rebuild it with set_character_controller")]
    MissingCapsule {
        /// The user id.
        id: u64,
    },
    /// The time step is zero, negative or not finite.
    #[error("time step must be finite and greater than 0 seconds, found {dt}")]
    InvalidTimeStep {
        /// The rejected step in seconds.
        dt: f32,
    },
    /// A world setting ([`crate::PhysicsConfig`]) is invalid.
    #[error("physics config: {problem}")]
    InvalidConfig {
        /// What is wrong, with the field path.
        problem: InvalidValue,
    },
    /// The collision file of a body ([`crate::CollisionFile`], ADR-0130) cannot be read, or its
    /// shapes cannot be colliders.
    #[error("body {id}: {}", list(.problems))]
    CollisionFile {
        /// The user id.
        id: u64,
        /// The file, as the component names it.
        path: String,
        /// What is wrong, each problem with its file, line, column and field.
        problems: Vec<Diagnostic>,
    },
    /// An entity has both a [`crate::Collider`] and a [`crate::CollisionFile`].
    #[error(
        "body {id} has both a `Collider` and a `CollisionFile`: keep one (the colliders of a \
         collision file are numbered like its shapes)"
    )]
    TwoColliderSources {
        /// The user id.
        id: u64,
    },
}

/// Diagnostics on one line, separated by `; `.
pub(crate) fn list(problems: &[Diagnostic]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::{InvalidValue, PhysicsError};

    #[test]
    fn field_paths_compose_and_become_diagnostics() {
        let problem = InvalidValue::new("radius", "a finite value > 0", "-1")
            .within("shape")
            .within("parts[2]");
        assert_eq!(problem.field, "parts[2].shape.radius");
        let indexed = InvalidValue::new("[3]", "x", "y").within("points");
        assert_eq!(indexed.field, "points[3]");
        let diagnostic = problem.to_diagnostic();
        assert_eq!(diagnostic.field.as_deref(), Some("parts[2].shape.radius"));
        assert_eq!(diagnostic.expected.as_deref(), Some("a finite value > 0"));
        assert_eq!(diagnostic.found.as_deref(), Some("-1"));
        assert!(diagnostic.is_error());
    }

    #[test]
    fn errors_explain_what_to_do() {
        let err = PhysicsError::Invalid {
            id: 7,
            problem: InvalidValue::new("shape.radius", "a finite value > 0", "0"),
        };
        assert_eq!(
            err.to_string(),
            "body 7: `shape.radius`: expected a finite value > 0, found 0"
        );
        assert!(
            PhysicsError::NotKinematic { id: 3 }
                .to_string()
                .contains("set its kind to Kinematic")
        );
        assert!(
            PhysicsError::CharacterBody { id: 4 }
                .to_string()
                .contains("set_character_controller")
        );
    }
}
