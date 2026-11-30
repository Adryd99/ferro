//! Assignments to the state of a world: `--set [entity:]Path=value` of the CLI (design §9,
//! ADR-0099) and `state.set` of the live protocol (ADR-0210) share them.
//!
//! - `bot_1:BotBrain.reaction_ms=180` sets the field of that entity's component
//!   (`World::set_field`);
//! - without an entity, a registered resource name sets the resource's field
//!   (`Environment.sun.intensity=3`), a component name sets the field on **every** entity that
//!   has the component, in entity order (an error if none has it);
//! - the value is JSON (`200`, `[0, 1, 0]`, `true`, `null`); a text that is not JSON is a
//!   string, so variants are written bare (`BotBrain.peek=Hold`);
//! - `:` separates the entity only before the first `.` or `[`.
//!
//! Errors list the valid fields, entities, components or resources and suggest the closest
//! name. [`apply_all`] applies several assignments as one change: all or none.

use std::fmt;
use std::str::FromStr;

use ferro_core::suggest;
use ferro_ecs::{EcsError, Entity, World};
use serde_json::Value;
use thiserror::Error;

/// One assignment, as written (`[entity:]Component.field=value` or `Resource.field=value`).
#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    /// The assignment as written, for messages.
    pub text: String,
    /// The entity before `:`, if any.
    pub entity: Option<String>,
    /// `Component.field.path` or `Resource.field.path`.
    pub path: String,
    /// The value: JSON, or the text itself as a string when it is not JSON.
    pub value: Value,
}

impl FromStr for Assignment {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let Some((target, value)) = text.split_once('=') else {
            return Err(format!(
                "`{text}` has no `=`: write `[entity:]Component.field=value` or \
                 `Resource.field=value`"
            ));
        };
        // `:` separates the entity only before the first `.` or `[` (entity names have
        // neither, map keys of the path may contain `:`).
        let head = target.find(['.', '[']).unwrap_or(target.len());
        let (entity, path) = match target[..head].split_once(':') {
            Some((entity, _)) => (Some(entity), &target[entity.len() + 1..]),
            None => (None, target),
        };
        if entity.is_some_and(str::is_empty) {
            return Err(format!("`{text}` has an empty entity name before `:`"));
        }
        if type_name(path).is_empty() {
            return Err(format!(
                "`{text}` names no component or resource before `=`: write \
                 `[entity:]Component.field=value` or `Resource.field=value`"
            ));
        }
        let value = serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.into()));
        Ok(Self {
            text: text.to_owned(),
            entity: entity.map(str::to_owned),
            path: path.to_owned(),
            value,
        })
    }
}

impl fmt::Display for Assignment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Why an assignment cannot be applied to a world.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{assignment}`: {message}")]
pub struct AssignError {
    /// The assignment as written.
    pub assignment: String,
    /// What kind of problem it is.
    pub kind: AssignErrorKind,
    /// What is wrong and what is valid instead.
    pub message: String,
}

/// The kinds of [`AssignError`]: the live `state.set` answers an entity that does not exist
/// as `not_found`, like `state.inspect` (ADR-0210).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignErrorKind {
    /// No entity has the name before `:`.
    UnknownEntity,
    /// The type, the field or the value is wrong, or no entity has the component.
    Invalid,
}

/// The component or resource name at the start of `path`.
fn type_name(path: &str) -> &str {
    let end = path.find(['.', '[']).unwrap_or(path.len());
    &path[..end]
}

/// Applies `assignment` to `world`; the entities it changed (none for a resource).
///
/// # Errors
///
/// An unknown entity, type or field, a value of the wrong type, or a component nobody has.
pub fn apply(world: &mut World, assignment: &Assignment) -> Result<Vec<Entity>, AssignError> {
    let targets = targets(world, assignment)?;
    set(world, assignment, &targets)?;
    Ok(match targets {
        Targets::Resource => Vec::new(),
        Targets::Entities(entities) => entities,
    })
}

/// Applies `assignments` in order as one change, all or none: if one fails, the values the
/// earlier ones replaced are put back and the error names the one that failed. Returns the
/// entities each assignment changed (none for a resource).
///
/// # Errors
///
/// The first assignment that cannot be applied ([`apply`]); the world is then as it was.
pub fn apply_all(
    world: &mut World,
    assignments: &[Assignment],
) -> Result<Vec<Vec<Entity>>, AssignError> {
    let mut previous: Vec<Previous> = Vec::new();
    let mut changed = Vec::with_capacity(assignments.len());
    for assignment in assignments {
        let outcome = targets(world, assignment).and_then(|targets| {
            previous.extend(Previous::read(world, assignment, &targets));
            set(world, assignment, &targets).map(|()| targets)
        });
        match outcome {
            Ok(Targets::Resource) => changed.push(Vec::new()),
            Ok(Targets::Entities(entities)) => changed.push(entities),
            Err(error) => {
                for value in previous.into_iter().rev() {
                    value.put_back(world);
                }
                return Err(error);
            }
        }
    }
    Ok(changed)
}

/// What an assignment changes.
enum Targets {
    /// The resource named by the path.
    Resource,
    /// These entities' component named by the path.
    Entities(Vec<Entity>),
}

/// Finds what `assignment` changes, or why it changes nothing.
fn targets(world: &World, assignment: &Assignment) -> Result<Targets, AssignError> {
    let error = |kind: AssignErrorKind, message: String| AssignError {
        assignment: assignment.text.clone(),
        kind,
        message,
    };
    let fail = |message: String| error(AssignErrorKind::Invalid, message);
    if let Some(name) = &assignment.entity {
        let entity = find_entity(world, name)
            .map_err(|message| error(AssignErrorKind::UnknownEntity, message))?;
        return Ok(Targets::Entities(vec![entity]));
    }
    let name = type_name(&assignment.path);
    if world.registry().resource_names().contains(&name) {
        return Ok(Targets::Resource);
    }
    if !world.registry().contains(name) {
        return Err(fail(unknown_type(world, name)));
    }
    let entities: Vec<Entity> = world
        .entities()
        .filter(|&entity| world.has_component(entity, name).unwrap_or(false))
        .collect();
    if entities.is_empty() {
        return Err(fail(format!(
            "no entity has a `{name}` component; name one with `entity:{}`",
            assignment.path
        )));
    }
    Ok(Targets::Entities(entities))
}

/// Sets the field of `assignment` on `targets`.
fn set(world: &mut World, assignment: &Assignment, targets: &Targets) -> Result<(), AssignError> {
    let fail = |error: &EcsError| AssignError {
        assignment: assignment.text.clone(),
        kind: AssignErrorKind::Invalid,
        message: explain(error),
    };
    match targets {
        Targets::Resource => world
            .set_resource_field(&assignment.path, assignment.value.clone())
            .map_err(|error| fail(&error)),
        Targets::Entities(entities) => {
            for &entity in entities {
                world
                    .set_field(entity, &assignment.path, assignment.value.clone())
                    .map_err(|error| fail(&error))?;
            }
            Ok(())
        }
    }
}

/// A value an assignment is about to replace, to put back if a later one fails.
enum Previous {
    /// A component of an entity.
    Component {
        entity: Entity,
        component: String,
        value: Value,
    },
    /// A resource.
    Resource { name: String, value: Value },
}

impl Previous {
    /// The values `assignment` replaces on `targets` (what cannot be read is not changed).
    fn read(world: &World, assignment: &Assignment, targets: &Targets) -> Vec<Self> {
        let name = type_name(&assignment.path);
        match targets {
            Targets::Resource => world
                .resource_json(name)
                .map(|value| Self::Resource {
                    name: name.to_owned(),
                    value,
                })
                .into_iter()
                .collect(),
            Targets::Entities(entities) => entities
                .iter()
                .filter_map(|&entity| {
                    let value = world.get_json(entity, name).ok()?;
                    Some(Self::Component {
                        entity,
                        component: name.to_owned(),
                        value,
                    })
                })
                .collect(),
        }
    }

    /// Puts the value back. It was read from the same world a moment before, so it fits.
    fn put_back(self, world: &mut World) {
        let restored = match self {
            Self::Component {
                entity,
                component,
                value,
            } => world.insert_json(entity, &component, value),
            Self::Resource { name, value } => world.insert_resource_json(&name, value),
        };
        if let Err(error) = restored {
            tracing::error!("cannot put back a value replaced by an assignment: {error}");
        }
    }
}

/// The message of `error`, with the closest name for an unknown field or type.
fn explain(error: &EcsError) -> String {
    let close = match error {
        EcsError::NoSuchField {
            field, available, ..
        } => {
            let last = field.rsplit(['.', '[']).next().unwrap_or(field);
            suggest(last, available.iter().map(String::as_str))
        }
        EcsError::Unknown { name, known, .. } => suggest(name, known.iter().map(String::as_str)),
        _ => None,
    };
    match close {
        Some(close) => format!("{error}; did you mean `{close}`?"),
        None => error.to_string(),
    }
}

/// The entity called `name`, or a message with the closest name and the entity names.
fn find_entity(world: &World, name: &str) -> Result<Entity, String> {
    world.find_by_name(name).ok_or_else(|| {
        let names: Vec<&str> = world.entities().filter_map(|e| world.name_of(e)).collect();
        let hint = suggest(name, names.iter().copied())
            .map(|close| format!("did you mean `{close}`? "))
            .unwrap_or_default();
        format!(
            "no entity is called `{name}`; {hint}entities: {}",
            names.join(", ")
        )
    })
}

/// The message for a name that is neither a registered component nor a resource.
fn unknown_type(world: &World, name: &str) -> String {
    let registry = world.registry();
    let components = registry.names();
    let resources = registry.resource_names();
    let hint = suggest(name, components.iter().chain(&resources).copied())
        .map(|close| format!("did you mean `{close}`? "))
        .unwrap_or_default();
    format!(
        "`{name}` is neither a component nor a resource; {hint}components: {}; resources: {}",
        components.join(", "),
        resources.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use ferro_ecs::{Component, Name, Resource, World};
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::{AssignErrorKind, Assignment, apply, apply_all};

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
    struct Brain {
        reaction_ms: u32,
        peek: Peek,
    }

    #[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
    enum Peek {
        Wide,
        Hold,
    }

    #[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
    struct Sun {
        intensity: f32,
    }

    fn assignment(text: &str) -> Assignment {
        text.parse().expect("a valid assignment")
    }

    fn world() -> World {
        let mut world = World::new();
        world.register::<Brain>().expect("register");
        world.register_resource::<Sun>().expect("register");
        world.insert_resource(Sun { intensity: 6.0 });
        let brain = Brain {
            reaction_ms: 250,
            peek: Peek::Wide,
        };
        world
            .spawn((Name::new("bot_1"), brain.clone()))
            .expect("spawn");
        world.spawn((Name::new("bot_2"), brain)).expect("spawn");
        world.spawn(Name::new("floor")).expect("spawn");
        world
    }

    fn brain(world: &World, name: &str) -> Brain {
        let entity = world.find_by_name(name).expect("entity");
        world.get::<Brain>(entity).expect("brain").clone()
    }

    #[test]
    fn assignments_split_entity_path_and_value() {
        let set = assignment("bot_1:Brain.reaction_ms=180");
        assert_eq!(set.entity.as_deref(), Some("bot_1"));
        assert_eq!(set.path, "Brain.reaction_ms");
        assert_eq!(set.value, json!(180));
        let bare = assignment("Brain.peek=Hold");
        assert_eq!(bare.entity, None);
        assert_eq!(bare.value, json!("Hold"), "a bare word is a string");
        assert_eq!(assignment("A.b=[1, 2]").value, json!([1, 2]));
        assert_eq!(assignment("A.b=\"x=y\"").value, json!("x=y"));
        let keyed = assignment("Rng.streams[\"a:b\"]=1");
        assert_eq!(
            (keyed.entity, keyed.path.as_str()),
            (None, "Rng.streams[\"a:b\"]")
        );
        assert_eq!(
            assignment("bot_1/head:A.b=1").entity.as_deref(),
            Some("bot_1/head")
        );
        for bad in ["Brain.reaction_ms", ":A.b=1", "=1", "bot_1:=1"] {
            assert!(bad.parse::<Assignment>().is_err(), "{bad}");
        }
    }

    #[test]
    fn fields_of_entities_resources_and_every_holder_change() {
        let mut world = world();
        let bot_1 = world.find_by_name("bot_1").expect("bot");
        let bot_2 = world.find_by_name("bot_2").expect("bot");
        assert_eq!(
            apply(&mut world, &assignment("bot_1:Brain.reaction_ms=180")),
            Ok(vec![bot_1])
        );
        assert_eq!(
            apply(&mut world, &assignment("Brain.peek=Hold")),
            Ok(vec![bot_1, bot_2]),
            "every holder, in entity order"
        );
        assert_eq!(
            apply(&mut world, &assignment("Sun.intensity=2.5")),
            Ok(Vec::new())
        );
        assert_eq!(
            brain(&world, "bot_1"),
            Brain {
                reaction_ms: 180,
                peek: Peek::Hold
            }
        );
        assert_eq!(brain(&world, "bot_2").peek, Peek::Hold, "every holder");
        assert_eq!(brain(&world, "bot_2").reaction_ms, 250);
        assert_eq!(world.resource::<Sun>().intensity, 2.5);
    }

    #[test]
    fn errors_name_the_assignment_and_what_is_valid() {
        let error = |text: &str| {
            let mut world = world();
            apply(&mut world, &assignment(text)).expect_err("invalid")
        };
        let message = |text: &str| error(text).message;
        assert_eq!(
            message("bot_3:Brain.reaction_ms=1"),
            "no entity is called `bot_3`; did you mean `bot_1`? entities: bot_1, bot_2, floor"
        );
        assert_eq!(
            error("bot_3:Brain.reaction_ms=1").kind,
            AssignErrorKind::UnknownEntity
        );
        for invalid in [
            "bot_1:Brain.reaction=1",
            "Brian.peek=Hold",
            "floor:Brain.peek=Hold",
        ] {
            assert_eq!(error(invalid).kind, AssignErrorKind::Invalid, "{invalid}");
        }
        assert_eq!(
            message("bot_1:Brain.reaction=1"),
            "`Brain` has no field `reaction`; available: `peek`, `reaction_ms`"
        );
        assert_eq!(
            message("bot_1:Brain.peak=Hold"),
            "`Brain` has no field `peak`; available: `peek`, `reaction_ms`; did you mean `peek`?"
        );
        assert!(message("Brian.peek=Hold").contains("did you mean `Brain`?"));
        assert!(message("bot_1:Brain.reaction_ms=\"fast\"").contains("invalid value"));
        assert!(message("floor:Brain.peek=Hold").contains("has no `Brain` component"));
        let mut world = world();
        world.despawn(world.find_by_name("bot_1").expect("bot"));
        world.despawn(world.find_by_name("bot_2").expect("bot"));
        let error = apply(&mut world, &assignment("Brain.peek=Hold")).expect_err("none");
        assert!(error.message.contains("no entity has a `Brain` component"));
        assert_eq!(
            error.to_string(),
            "`Brain.peek=Hold`: no entity has a `Brain` component; name one with \
             `entity:Brain.peek`"
        );
    }

    #[test]
    fn several_assignments_apply_all_or_none() {
        let mut world = world();
        let before = world.snapshot().expect("snapshot");
        let error = apply_all(
            &mut world,
            &[
                assignment("Sun.intensity=1"),
                assignment("Brain.reaction_ms=90"),
                assignment("bot_2:Brain.peek=Hold"),
                assignment("bot_1:Brain.peak=Hold"),
            ],
        )
        .expect_err("the last one is wrong");
        assert_eq!(error.assignment, "bot_1:Brain.peak=Hold");
        assert_eq!(
            world.snapshot().expect("snapshot"),
            before,
            "the earlier assignments were put back"
        );
        let changed = apply_all(
            &mut world,
            &[
                assignment("Brain.reaction_ms=90"),
                assignment("bot_2:Brain.reaction_ms=120"),
                assignment("Sun.intensity=1"),
            ],
        )
        .expect("valid");
        assert_eq!(changed.len(), 3);
        assert_eq!((changed[0].len(), changed[1].len()), (2, 1));
        assert!(changed[2].is_empty());
        assert_eq!(brain(&world, "bot_1").reaction_ms, 90);
        assert_eq!(brain(&world, "bot_2").reaction_ms, 120, "in order");
        assert_eq!(world.resource::<Sun>().intensity, 1.0);
    }
}
