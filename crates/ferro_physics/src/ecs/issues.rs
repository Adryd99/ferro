//! Components the physics systems could not apply: kept in the [`PhysicsWorld`] resource for
//! tools and tests, and logged as warnings when they appear or change (ADR-0042).

use std::collections::BTreeMap;
use std::fmt;

use ferro_ecs::{Entity, World};

use super::ids::body_entity;
use crate::error::PhysicsError;
use crate::world::PhysicsWorld;

/// A component a physics system could not apply: until it is fixed the entity has no body (or
/// keeps the one it had), or its character does not move. Retrying changes nothing, so the
/// systems retry every tick and the issue disappears once the components are valid.
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsIssue {
    /// The entity whose components were rejected.
    pub entity: Entity,
    /// The system that met the problem (`physics_sync` or `physics_characters`).
    pub system: &'static str,
    /// What the physics world reported.
    pub error: PhysicsError,
}

impl PhysicsIssue {
    /// The component field at fault, e.g. `Collider.shape.radius`, when the error names one.
    pub fn field(&self) -> Option<String> {
        match &self.error {
            PhysicsError::Invalid { problem, .. } => Some(component_field(&problem.field)),
            _ => None,
        }
    }
}

impl fmt::Display for PhysicsIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: entity {}: ", self.system, self.entity)?;
        match &self.error {
            PhysicsError::Invalid { problem, .. } => write!(
                f,
                "`{}`: expected {}, found {}",
                component_field(&problem.field),
                problem.expected,
                problem.found
            ),
            other => write!(f, "{other}"),
        }
    }
}

/// The component path behind a field path of [`PhysicsWorld`] errors (the ECS gives each body
/// one collider, its pose comes from the `Transform`, its velocity from `BodyVelocity`).
fn component_field(field: &str) -> String {
    const PREFIXES: [(&str, &str); 4] = [
        ("colliders[0].", "Collider."),
        ("controller.", "CharacterController."),
        ("pose.", "Transform."),
        ("target.", "Transform."),
    ];
    for (prefix, component) in PREFIXES {
        if let Some(rest) = field.strip_prefix(prefix) {
            return format!("{component}{rest}");
        }
    }
    match field {
        "gravity_scale" => "RigidBody.gravity_scale".to_owned(),
        "velocity" => "BodyVelocity.linear".to_owned(),
        "angular_velocity" => "BodyVelocity.angular".to_owned(),
        // The planned move of a character: its tuning or its state is not finite.
        "desired" => "MovementParams or MoveState.velocity".to_owned(),
        other => other.to_owned(),
    }
}

/// The open issues, by system and then by body id.
#[derive(Debug, Default)]
pub(crate) struct Issues {
    by_system: BTreeMap<&'static str, BTreeMap<u64, PhysicsError>>,
}

impl Issues {
    /// Replaces the issues of `system` with those it `found` this tick and returns the ones that
    /// are new or changed (the ones worth a log line).
    pub(crate) fn replace(
        &mut self,
        system: &'static str,
        found: BTreeMap<u64, PhysicsError>,
    ) -> Vec<(u64, PhysicsError)> {
        let previous = self.by_system.remove(system).unwrap_or_default();
        let fresh = found
            .iter()
            .filter(|(id, error)| previous.get(*id) != Some(*error))
            .map(|(id, error)| (*id, error.clone()))
            .collect();
        if !found.is_empty() {
            self.by_system.insert(system, found);
        }
        fresh
    }

    /// Every open issue, in entity order and then by system.
    fn list(&self) -> Vec<PhysicsIssue> {
        let mut issues: Vec<(u64, PhysicsIssue)> = self
            .by_system
            .iter()
            .flat_map(|(&system, found)| {
                found.iter().map(move |(id, error)| {
                    let issue = PhysicsIssue {
                        entity: body_entity(*id),
                        system,
                        error: error.clone(),
                    };
                    (*id, issue)
                })
            })
            .collect();
        issues.sort_by(|(a, x), (b, y)| a.cmp(b).then(x.system.cmp(y.system)));
        issues.into_iter().map(|(_, issue)| issue).collect()
    }
}

impl PhysicsWorld {
    /// Components the ECS systems could not apply, in entity order (empty when the world is used
    /// directly). Each one is also logged as a warning when it appears or changes.
    pub fn issues(&self) -> Vec<PhysicsIssue> {
        self.sync.issues.list()
    }
}

/// Logs the `fresh` issues of `system` as warnings, with the entity's name when it has one.
pub(crate) fn log_fresh(world: &World, system: &'static str, fresh: Vec<(u64, PhysicsError)>) {
    for (id, error) in fresh {
        let issue = PhysicsIssue {
            entity: body_entity(id),
            system,
            error,
        };
        let name = world.name_of(issue.entity).unwrap_or_default();
        tracing::warn!(
            system,
            entity = %issue.entity,
            name,
            "{issue}; the physics ignores this component (retrying every tick) until it is fixed"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ferro_ecs::Entity;

    use super::{Issues, PhysicsIssue, component_field};
    use crate::ecs::ids::body_id;
    use crate::error::{InvalidValue, PhysicsError};

    fn invalid(id: u64, field: &str) -> PhysicsError {
        PhysicsError::Invalid {
            id,
            problem: InvalidValue::new(field, "a finite value > 0", "-1"),
        }
    }

    #[test]
    fn issues_name_the_component_field() {
        let entity = Entity::from_raw(3, 1);
        let issue = PhysicsIssue {
            entity,
            system: "physics_sync",
            error: invalid(body_id(entity), "colliders[0].shape.radius"),
        };
        assert_eq!(issue.field().as_deref(), Some("Collider.shape.radius"));
        assert_eq!(
            issue.to_string(),
            "physics_sync: entity 3v1: `Collider.shape.radius`: expected a finite value > 0, \
             found -1"
        );
        assert_eq!(
            component_field("controller.radius"),
            "CharacterController.radius"
        );
        assert_eq!(component_field("pose.rotation"), "Transform.rotation");
        assert_eq!(component_field("gravity_scale"), "RigidBody.gravity_scale");
        let other = PhysicsIssue {
            error: PhysicsError::DuplicateId { id: 9 },
            ..issue
        };
        assert_eq!(other.field(), None);
        assert!(other.to_string().contains("already exists"));
    }

    #[test]
    fn only_new_or_changed_issues_are_fresh() {
        let mut issues = Issues::default();
        let a = body_id(Entity::from_raw(1, 0));
        let b = body_id(Entity::from_raw(2, 0));
        let found = BTreeMap::from([(a, invalid(a, "pose.translation"))]);
        assert_eq!(issues.replace("physics_sync", found.clone()).len(), 1);
        assert!(
            issues.replace("physics_sync", found).is_empty(),
            "same issue"
        );
        let changed = BTreeMap::from([
            (a, invalid(a, "pose.rotation")),
            (b, invalid(b, "gravity_scale")),
        ]);
        assert_eq!(issues.replace("physics_sync", changed).len(), 2);
        issues.replace(
            "physics_characters",
            BTreeMap::from([(a, invalid(a, "desired"))]),
        );
        let listed: Vec<_> = issues
            .list()
            .into_iter()
            .map(|i| (i.entity.index(), i.system))
            .collect();
        assert_eq!(
            listed,
            [
                (1, "physics_characters"),
                (1, "physics_sync"),
                (2, "physics_sync")
            ]
        );
        assert!(issues.replace("physics_sync", BTreeMap::new()).is_empty());
        assert_eq!(issues.list().len(), 1, "fixed issues disappear");
    }
}
