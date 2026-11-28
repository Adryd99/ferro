//! Errors of the ECS, with the context needed to fix them (design principle 6).
//!
//! Borrow conflicts are not errors but bugs in the order of borrows: they panic (ADR-0010).

use ferro_core::Diagnostic;
use thiserror::Error;

use crate::entity::Entity;

/// What can go wrong when changing or reading the world by type or by name.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EcsError {
    /// The entity was never spawned or has been despawned.
    #[error("entity {0} does not exist (never spawned or already despawned)")]
    NoSuchEntity(Entity),
    /// An entity name breaks the naming rule (see [`crate::Name`]).
    #[error(
        "invalid entity name `{name}`: {reason}; names are segments of 1 to {} ASCII letters, \
         digits and `_`, not starting with a digit, joined by `/` (at most {} characters)",
        crate::name::MAX_NAME_SEGMENT_LEN,
        crate::name::MAX_NAME_LEN
    )]
    InvalidName {
        /// The rejected name.
        name: String,
        /// What is wrong with it (`character ' ' at position 4 is not allowed`).
        reason: String,
    },
    /// Another entity already has this name.
    #[error("name `{name}` is already used by entity {owner}; entity names must be unique")]
    DuplicateName {
        /// The requested name.
        name: String,
        /// The entity that has it.
        owner: Entity,
    },
    /// A component, resource or event type has an unusable name.
    #[error(
        "invalid {kind} name `{name}`: use letters, digits and `_`, not starting with a digit \
         (names appear in paths like `Health.current`)"
    )]
    InvalidTypeName {
        /// `component`, `resource` or `event`.
        kind: &'static str,
        /// The rejected name.
        name: String,
    },
    /// Two different types were registered under the same name.
    #[error(
        "{kind} name `{name}` is used by both `{first}` and `{second}`; rename one with \
         #[{kind}(name = \"...\")]"
    )]
    DuplicateTypeName {
        /// `component`, `resource` or `event`.
        kind: &'static str,
        /// The shared name.
        name: String,
        /// Rust type registered first.
        first: &'static str,
        /// Rust type registered second.
        second: &'static str,
    },
    /// No registered type has this name.
    #[error("unknown {kind} `{name}`; registered: {}", list(.known))]
    Unknown {
        /// `component`, `resource` or `event`.
        kind: &'static str,
        /// The name that was asked for.
        name: String,
        /// Registered names, sorted.
        known: Vec<String>,
    },
    /// The entity exists but lacks the component.
    #[error("entity {entity} has no `{component}` component")]
    MissingComponent {
        /// The entity.
        entity: Entity,
        /// Component name.
        component: String,
    },
    /// The resource is not in the world.
    #[error("resource `{resource}` is not in the world")]
    MissingResource {
        /// Resource name.
        resource: String,
    },
    /// A field path does not exist in the value of a component or resource.
    #[error("`{component}` has no field `{field}`; available: {}", list(.available))]
    NoSuchField {
        /// Component or resource name.
        component: String,
        /// Path of the missing field inside the value (`translation[3]`).
        field: String,
        /// Fields (or indices) that exist at that level.
        available: Vec<String>,
    },
    /// A JSON value does not deserialize into the type.
    #[error("invalid value for `{}`: {message}", dotted(.component, .field.as_deref()))]
    InvalidValue {
        /// Component, resource or event name.
        component: String,
        /// Path of the offending field inside the value, if not the whole value.
        field: Option<String>,
        /// What serde reported (`invalid type: string "x", expected u32`).
        message: String,
    },
    /// A value could not be converted to JSON.
    #[error("cannot serialize `{name}` to JSON: {message}")]
    Serialize {
        /// Component, resource or event name.
        name: String,
        /// What serde reported.
        message: String,
    },
    /// A field path is malformed.
    #[error("invalid field path `{path}`: {reason}")]
    InvalidPath {
        /// The path as given.
        path: String,
        /// What is wrong with it.
        reason: String,
    },
}

impl EcsError {
    /// The error as a [`Diagnostic`] with `field`, `expected` and `found` filled in where known,
    /// ready for the CLI's `diagnostics` array (ADR-0002).
    pub fn to_diagnostic(&self) -> Diagnostic {
        let diagnostic = Diagnostic::error(self.to_string());
        match self {
            Self::Unknown { name, known, .. } => diagnostic
                .expected(format!("one of {}", list(known)))
                .found(format!("`{name}`")),
            Self::NoSuchField {
                component,
                field,
                available,
            } => diagnostic
                .field(format!("{component}.{field}"))
                .expected(format!("one of {}", list(available)))
                .found(format!("`{field}`")),
            Self::InvalidValue {
                component,
                field,
                message,
            } => {
                let diagnostic = diagnostic.field(dotted(component, field.as_deref()));
                match split_serde_message(message) {
                    Some((expected, found)) => diagnostic.expected(expected).found(found),
                    None => diagnostic,
                }
            }
            Self::DuplicateName { name, owner } => diagnostic
                .field("Name")
                .expected("a name no other entity uses")
                .found(format!("`{name}`, already used by {owner}")),
            Self::InvalidName { name, .. } => diagnostic
                .field("Name")
                .expected(format!(
                    "segments of 1 to {} ASCII letters, digits and `_`, not starting with a \
                     digit, joined by `/` (at most {} characters)",
                    crate::name::MAX_NAME_SEGMENT_LEN,
                    crate::name::MAX_NAME_LEN
                ))
                .found(format!("`{name}`")),
            Self::MissingComponent { component, .. } => diagnostic.field(component.clone()),
            _ => diagnostic,
        }
    }
}

/// `component.field`, or just `component` for the whole value.
fn dotted(component: &str, field: Option<&str>) -> String {
    match field {
        Some(field) if !field.is_empty() => format!("{component}.{field}"),
        _ => component.to_owned(),
    }
}

/// `a`, `b`, `c` (or `(none)`).
fn list(items: &[String]) -> String {
    if items.is_empty() {
        return "(none)".to_owned();
    }
    items
        .iter()
        .map(|item| format!("`{item}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Splits serde's `invalid type: X, expected Y` (and similar) into `(Y, X)`.
fn split_serde_message(message: &str) -> Option<(String, String)> {
    if let Some(field) = message.strip_prefix("missing field ") {
        return Some((format!("field {field}"), "nothing".to_owned()));
    }
    let (found, expected) = message.split_once(", expected ")?;
    let found = found
        .strip_prefix("invalid type: ")
        .or_else(|| found.strip_prefix("invalid value: "))
        .unwrap_or(found);
    Some((expected.to_owned(), found.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::EcsError;
    use crate::entity::Entity;

    #[test]
    fn messages_name_the_component_the_field_and_the_expectation() {
        let err = EcsError::InvalidValue {
            component: "Health".to_owned(),
            field: Some("current".to_owned()),
            message: "invalid type: string \"x\", expected i32".to_owned(),
        };
        assert_eq!(
            err.to_string(),
            "invalid value for `Health.current`: invalid type: string \"x\", expected i32"
        );
        let diagnostic = err.to_diagnostic();
        assert_eq!(diagnostic.field.as_deref(), Some("Health.current"));
        assert_eq!(diagnostic.expected.as_deref(), Some("i32"));
        assert_eq!(diagnostic.found.as_deref(), Some("string \"x\""));

        let unknown = EcsError::Unknown {
            kind: "component",
            name: "Helth".to_owned(),
            known: vec!["Health".to_owned(), "Name".to_owned()],
        };
        assert_eq!(
            unknown.to_string(),
            "unknown component `Helth`; registered: `Health`, `Name`"
        );
        assert_eq!(
            unknown.to_diagnostic().expected.as_deref(),
            Some("one of `Health`, `Name`")
        );

        let missing = EcsError::InvalidValue {
            component: "Health".to_owned(),
            field: None,
            message: "missing field `max`".to_owned(),
        };
        let diagnostic = missing.to_diagnostic();
        assert_eq!(diagnostic.field.as_deref(), Some("Health"));
        assert_eq!(diagnostic.expected.as_deref(), Some("field `max`"));

        let duplicate = EcsError::DuplicateName {
            name: "bot_1".to_owned(),
            owner: Entity::from_raw(3, 1),
        };
        assert_eq!(
            duplicate.to_string(),
            "name `bot_1` is already used by entity 3v1; entity names must be unique"
        );
    }
}
