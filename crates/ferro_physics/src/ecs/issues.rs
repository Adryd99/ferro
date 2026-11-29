//! Components and settings the physics systems could not apply: kept in the [`PhysicsWorld`]
//! resource for tools and tests, and logged as warnings when they appear or change (ADR-0042).
//! The issues a [`super::rebuild`] finds are logged by the next `physics_sync` instead
//! (ADR-0130), so that a world rebuilt again before its first tick logs only what is still wrong.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ferro_ecs::{Entity, World};

use super::ids::body_entity;
use crate::error::{PhysicsError, list};
use crate::shapes::ColliderShape;
use crate::world::PhysicsWorld;

/// A component, or the `PhysicsConfig` resource, that a physics system could not apply: until
/// it is fixed the entity has no body (or keeps the one it had), its character does not move,
/// or the world keeps its gravity. Retrying changes nothing, so the systems retry every tick and
/// the issue disappears once the values are valid.
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsIssue {
    /// The entity whose components were rejected; `None` for the `PhysicsConfig` resource.
    pub entity: Option<Entity>,
    /// The system that met the problem (`physics_sync` or `physics_characters`).
    pub system: &'static str,
    /// What the physics world reported.
    pub error: PhysicsError,
    /// The field at fault as the reflection API names it, ready for `World::set_field`
    /// (`Collider.shape.Sphere.radius`) or `World::set_resource_field`
    /// (`PhysicsConfig.gravity`); `None` when the error names no single field.
    pub field: Option<String>,
}

impl fmt::Display for PhysicsIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.system)?;
        if let Some(entity) = self.entity {
            write!(f, "entity {entity}: ")?;
        }
        match &self.error {
            PhysicsError::Invalid { problem, .. } | PhysicsError::InvalidConfig { problem } => {
                match &self.field {
                    Some(field) => write!(f, "`{field}`")?,
                    None => f.write_str(&describe(&problem.field))?,
                }
                write!(
                    f,
                    ": expected {}, found {}",
                    problem.expected, problem.found
                )
            }
            PhysicsError::CollisionFile { problems, .. } => f.write_str(&list(problems)),
            PhysicsError::TwoColliderSources { .. } => f.write_str(
                "both a `Collider` and a `CollisionFile`: keep one (the colliders of a collision \
                 file are numbered like its shapes)",
            ),
            other => write!(f, "{other}"),
        }
    }
}

/// Words for a field of a [`PhysicsWorld`] error that is no single component field.
fn describe(field: &str) -> String {
    match field {
        // The planned move of a character: its tuning or its state is not finite.
        "desired" => "the planned move (from `MovementParams` and `MoveState.velocity`)".to_owned(),
        other => format!("`{other}`"),
    }
}

/// The reflection path behind the field path of a [`PhysicsWorld`] error: the ECS gives each
/// body one collider (whose `shape` names the variant the path goes through), its pose comes
/// from the `Transform` and its velocity from `BodyVelocity`. `None` when the field is no
/// single component field.
pub(crate) fn component_field(field: &str, shape: Option<&ColliderShape>) -> Option<String> {
    if let Some(rest) = field.strip_prefix("colliders[0].shape") {
        // Enum variants are path segments (`Collider.shape.Sphere.radius`); without the shape,
        // the whole shape is the field to replace.
        return Some(match shape {
            Some(shape) => format!("Collider.shape.{}{rest}", shape.variant()),
            None => "Collider.shape".to_owned(),
        });
    }
    const PREFIXES: [(&str, &str); 4] = [
        ("colliders[0].", "Collider."),
        ("controller.", "CharacterController."),
        ("pose.", "Transform."),
        ("target.", "Transform."),
    ];
    for (prefix, component) in PREFIXES {
        if let Some(rest) = field.strip_prefix(prefix) {
            return Some(format!("{component}{rest}"));
        }
    }
    let path = match field {
        "gravity_scale" => "RigidBody.gravity_scale",
        "velocity" => "BodyVelocity.linear",
        "angular_velocity" => "BodyVelocity.angular",
        "gravity" => "PhysicsConfig.gravity",
        _ => return None,
    };
    Some(path.to_owned())
}

/// The reflection path behind the field path of a [`PhysicsWorld`] error about a body whose
/// colliders come from a `CollisionFile` (ADR-0130): every collider has the component's material,
/// and its shape comes from the file the component names.
pub(crate) fn file_component_field(field: &str) -> Option<String> {
    let Some(rest) = field
        .strip_prefix("colliders[")
        .and_then(|rest| rest.split_once("].").map(|(_, rest)| rest))
    else {
        return component_field(field, None);
    };
    let component = ["friction", "restitution", "sensor"]
        .into_iter()
        .find(|name| rest == *name || rest.starts_with(&format!("{name}.")))
        .unwrap_or("collision");
    Some(format!("CollisionFile.{component}"))
}

/// What an issue is about: a body id, or `None` for the `PhysicsConfig` resource (listed
/// first).
pub(crate) type Subject = Option<u64>;

/// One open issue: the error and the reflection path of the field it names.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    error: PhysicsError,
    field: Option<String>,
}

impl Found {
    /// The issue for `error`, met while applying a collider of `shape` if there is one.
    pub(crate) fn new(error: PhysicsError, shape: Option<&ColliderShape>) -> Self {
        let field = match &error {
            PhysicsError::Invalid { problem, .. } | PhysicsError::InvalidConfig { problem } => {
                component_field(&problem.field, shape)
            }
            _ => None,
        };
        Self { error, field }
    }

    /// The issue for `error`, met while applying the colliders of a `CollisionFile`.
    pub(crate) fn from_file(error: PhysicsError) -> Self {
        let field = match &error {
            PhysicsError::Invalid { problem, .. } => file_component_field(&problem.field),
            PhysicsError::CollisionFile { .. } => Some("CollisionFile.collision".to_owned()),
            _ => None,
        };
        Self { error, field }
    }

    /// The issue for `error`, about the reflection path `field`.
    pub(crate) fn at(error: PhysicsError, field: &str) -> Self {
        Self {
            error,
            field: Some(field.to_owned()),
        }
    }

    fn into_issue(self, subject: Subject, system: &'static str) -> PhysicsIssue {
        PhysicsIssue {
            entity: subject.map(body_entity),
            system,
            error: self.error,
            field: self.field,
        }
    }
}

/// The open issues, by system and then by subject.
#[derive(Debug, Default)]
pub(crate) struct Issues {
    by_system: BTreeMap<&'static str, BTreeMap<Subject, Found>>,
    /// The systems whose open issues were recorded without a log line
    /// ([`Issues::record_unlogged`]): their next [`Issues::replace`] logs every issue still open.
    unlogged: BTreeSet<&'static str>,
}

impl Issues {
    /// Replaces the issues of `system` with those it `found` this tick and returns the ones that
    /// are new or changed, or all of them when the previous ones were not logged (the ones worth
    /// a log line).
    pub(crate) fn replace(
        &mut self,
        system: &'static str,
        found: BTreeMap<Subject, Found>,
    ) -> Vec<(Subject, Found)> {
        let previous = self.by_system.remove(system).unwrap_or_default();
        let logged = !self.unlogged.remove(system);
        let fresh = found
            .iter()
            .filter(|(subject, issue)| !logged || previous.get(*subject) != Some(*issue))
            .map(|(subject, issue)| (*subject, issue.clone()))
            .collect();
        if !found.is_empty() {
            self.by_system.insert(system, found);
        }
        fresh
    }

    /// Replaces the issues of `system` with those it `found`, without a log line: the next
    /// [`Issues::replace`] of `system` returns every one still open.
    pub(crate) fn record_unlogged(
        &mut self,
        system: &'static str,
        found: BTreeMap<Subject, Found>,
    ) {
        self.replace(system, found);
        self.unlogged.insert(system);
    }

    /// Every open issue: the config first, then in entity order, then by system.
    fn list(&self) -> Vec<PhysicsIssue> {
        let mut issues: Vec<(Subject, PhysicsIssue)> = self
            .by_system
            .iter()
            .flat_map(|(&system, found)| {
                found.iter().map(move |(subject, issue)| {
                    (*subject, issue.clone().into_issue(*subject, system))
                })
            })
            .collect();
        issues.sort_by(|(a, x), (b, y)| a.cmp(b).then(x.system.cmp(y.system)));
        issues.into_iter().map(|(_, issue)| issue).collect()
    }
}

impl PhysicsWorld {
    /// Components and settings the ECS systems could not apply: the `PhysicsConfig` first, then
    /// in entity order (empty when the world is used directly). Each one is also logged as a
    /// warning when it appears or changes; those found by [`super::rebuild`] are logged by the
    /// next `physics_sync` if they are still open.
    pub fn issues(&self) -> Vec<PhysicsIssue> {
        self.sync.issues.list()
    }
}

/// Logs the `fresh` issues of `system` as warnings, with the entity's name when it has one.
pub(crate) fn log_fresh(world: &World, system: &'static str, fresh: Vec<(Subject, Found)>) {
    for (subject, found) in fresh {
        let issue = found.into_issue(subject, system);
        match issue.entity {
            Some(entity) => {
                let name = world.name_of(entity).unwrap_or_default();
                tracing::warn!(
                    system,
                    entity = %entity,
                    name,
                    "{issue}; the physics ignores this component (retrying every tick) until it \
                     is fixed"
                );
            }
            None => tracing::warn!(
                system,
                "{issue}; the physics keeps its previous value (retrying every tick) until it \
                 is fixed"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ferro_core::math::Vec3;
    use ferro_ecs::Entity;

    use super::{Found, Issues, PhysicsIssue, component_field};
    use crate::ecs::ids::body_id;
    use crate::error::{InvalidValue, PhysicsError};
    use crate::shapes::ColliderShape;

    fn invalid(id: u64, field: &str) -> PhysicsError {
        PhysicsError::Invalid {
            id,
            problem: InvalidValue::new(field, "a finite value > 0", "-1"),
        }
    }

    fn issue(
        subject: Option<u64>,
        error: PhysicsError,
        shape: Option<&ColliderShape>,
    ) -> PhysicsIssue {
        Found::new(error, shape).into_issue(subject, "physics_sync")
    }

    #[test]
    fn issues_name_the_reflection_path_of_the_field() {
        let entity = Entity::from_raw(3, 1);
        let id = body_id(entity);
        let sphere = ColliderShape::Sphere { radius: -1.0 };
        let radius = issue(
            Some(id),
            invalid(id, "colliders[0].shape.radius"),
            Some(&sphere),
        );
        assert_eq!(radius.entity, Some(entity));
        assert_eq!(
            radius.field.as_deref(),
            Some("Collider.shape.Sphere.radius")
        );
        assert_eq!(
            radius.to_string(),
            "physics_sync: entity 3v1: `Collider.shape.Sphere.radius`: expected a finite value \
             > 0, found -1"
        );
        let hull = ColliderShape::ConvexHull { points: Vec::new() };
        assert_eq!(
            component_field("colliders[0].shape.points[2]", Some(&hull)).as_deref(),
            Some("Collider.shape.ConvexHull.points[2]")
        );
        assert_eq!(
            component_field("colliders[0].shape.radius", None).as_deref(),
            Some("Collider.shape")
        );
        for (field, path) in [
            ("colliders[0].offset.rotation", "Collider.offset.rotation"),
            ("colliders[0].friction", "Collider.friction"),
            ("controller.radius", "CharacterController.radius"),
            ("pose.rotation", "Transform.rotation"),
            ("target.translation", "Transform.translation"),
            ("gravity_scale", "RigidBody.gravity_scale"),
            ("velocity", "BodyVelocity.linear"),
            ("angular_velocity", "BodyVelocity.angular"),
            ("gravity", "PhysicsConfig.gravity"),
        ] {
            assert_eq!(
                component_field(field, None).as_deref(),
                Some(path),
                "{field}"
            );
        }
        // No single component field: no path, but words in the message.
        let planned = issue(Some(id), invalid(id, "desired"), None);
        assert_eq!(planned.field, None);
        assert!(
            planned.to_string().contains("the planned move"),
            "{planned}"
        );
        let other = issue(Some(id), PhysicsError::DuplicateId { id: 9 }, None);
        assert_eq!(other.field, None);
        assert!(other.to_string().contains("already exists"));
    }

    #[test]
    fn collision_file_errors_name_the_component() {
        for (field, path) in [
            ("colliders[3].friction", Some("CollisionFile.friction")),
            (
                "colliders[0].restitution",
                Some("CollisionFile.restitution"),
            ),
            (
                "colliders[12].shape.points",
                Some("CollisionFile.collision"),
            ),
            ("pose.rotation", Some("Transform.rotation")),
            ("gravity_scale", Some("RigidBody.gravity_scale")),
            ("desired", None),
        ] {
            assert_eq!(
                super::file_component_field(field).as_deref(),
                path,
                "{field}"
            );
        }
        let entity = Entity::from_raw(2, 0);
        let id = body_id(entity);
        let friction = Found::from_file(invalid(id, "colliders[1].friction"))
            .into_issue(Some(id), "physics_sync");
        assert_eq!(
            friction.to_string(),
            "physics_sync: entity 2v0: `CollisionFile.friction`: expected a finite value > 0, \
             found -1"
        );
        let file = PhysicsError::CollisionFile {
            id,
            path: "props/a.collision.ron".to_owned(),
            problems: vec![
                ferro_core::Diagnostic::error("broken")
                    .in_file("props/a.collision.ron")
                    .at(2, 5),
            ],
        };
        let issue = Found::from_file(file).into_issue(Some(id), "physics_sync");
        assert_eq!(issue.field.as_deref(), Some("CollisionFile.collision"));
        assert_eq!(
            issue.to_string(),
            "physics_sync: entity 2v0: props/a.collision.ron:2:5: error: broken"
        );
        let both = Found::new(PhysicsError::TwoColliderSources { id }, None)
            .into_issue(Some(id), "physics_sync");
        assert_eq!(both.field, None);
        assert!(both.to_string().contains("keep one"), "{both}");
    }

    #[test]
    fn the_config_is_an_issue_without_entity() {
        let gravity = PhysicsError::InvalidConfig {
            problem: InvalidValue::new("gravity", "three finite values", "[0.0, NaN, 0.0]"),
        };
        let config = issue(None, gravity, None);
        assert_eq!(config.entity, None);
        assert_eq!(config.field.as_deref(), Some("PhysicsConfig.gravity"));
        assert_eq!(
            config.to_string(),
            "physics_sync: `PhysicsConfig.gravity`: expected three finite values, found [0.0, \
             NaN, 0.0]"
        );
    }

    #[test]
    fn only_new_or_changed_issues_are_fresh() {
        let mut issues = Issues::default();
        let a = body_id(Entity::from_raw(1, 0));
        let b = body_id(Entity::from_raw(2, 0));
        let found = |id: u64, field: &str| (Some(id), Found::new(invalid(id, field), None));
        let first = BTreeMap::from([found(a, "pose.translation")]);
        assert_eq!(issues.replace("physics_sync", first.clone()).len(), 1);
        assert!(
            issues.replace("physics_sync", first).is_empty(),
            "same issue"
        );
        let changed = BTreeMap::from([found(a, "pose.rotation"), found(b, "gravity_scale")]);
        assert_eq!(issues.replace("physics_sync", changed).len(), 2);
        issues.replace("physics_characters", BTreeMap::from([found(a, "desired")]));
        let gravity = PhysicsError::InvalidConfig {
            problem: InvalidValue::new(
                "gravity",
                "three finite values",
                format!("{:?}", Vec3::NAN),
            ),
        };
        let mut with_config =
            BTreeMap::from([found(a, "pose.rotation"), found(b, "gravity_scale")]);
        with_config.insert(None, Found::new(gravity, None));
        assert_eq!(
            issues.replace("physics_sync", with_config).len(),
            1,
            "only the config"
        );
        let listed: Vec<_> = issues
            .list()
            .into_iter()
            .map(|i| (i.entity.map(|e| e.index()), i.system))
            .collect();
        assert_eq!(
            listed,
            [
                (None, "physics_sync"),
                (Some(1), "physics_characters"),
                (Some(1), "physics_sync"),
                (Some(2), "physics_sync")
            ]
        );
        assert!(issues.replace("physics_sync", BTreeMap::new()).is_empty());
        assert_eq!(issues.list().len(), 1, "fixed issues disappear");
    }

    #[test]
    fn issues_recorded_without_a_log_line_are_fresh_once_more() {
        let mut issues = Issues::default();
        let a = body_id(Entity::from_raw(1, 0));
        let b = body_id(Entity::from_raw(2, 0));
        let found = |id: u64| (Some(id), Found::new(invalid(id, "pose.translation"), None));
        // A rebuild records its issues: they are open, but nobody logged them yet.
        issues.record_unlogged("physics_sync", BTreeMap::from([found(a), found(b)]));
        assert_eq!(issues.list().len(), 2);
        // The next run logs every issue still open, then only the changes as usual.
        let fresh = issues.replace("physics_sync", BTreeMap::from([found(a)]));
        assert_eq!(fresh.len(), 1);
        assert!(
            issues
                .replace("physics_sync", BTreeMap::from([found(a)]))
                .is_empty()
        );
        // Issues fixed before the next run are never logged.
        issues.record_unlogged("physics_sync", BTreeMap::from([found(b)]));
        assert!(issues.replace("physics_sync", BTreeMap::new()).is_empty());
        assert!(issues.list().is_empty());
    }
}
