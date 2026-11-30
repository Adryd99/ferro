//! What the runner captures between two ticks, in the shapes the evaluation reads (ADR-0072,
//! ADR-0160): the named entities of a snapshot, the event lines of a tick and the run errors.

use ferro_app::{IssueKind, RunIssue, event_lines};
use ferro_core::Tick;
use ferro_ecs::World;
use serde_json::{Map, Value};

use crate::scenario::{EventRecord, RunError, Snapshot};

/// The state at `tick` as the evaluation reads it: every entity with a name, by name, with the
/// object of its components (`Name` is not among them, as in the ECS snapshot). Entities
/// without a name and resources are left out: expectations name entities.
pub(crate) fn named_entities(tick: u64, snapshot: &ferro_ecs::Snapshot) -> Snapshot {
    let entities = snapshot
        .entities
        .iter()
        .filter_map(|entity| {
            let name = entity.name.clone()?;
            let components: Map<String, Value> = entity
                .components
                .iter()
                .map(|(component, value)| (component.clone(), value.clone()))
                .collect();
            Some((name, Value::Object(components)))
        })
        .collect();
    Snapshot { tick, entities }
}

/// The event lines of the tick that just ran (`tick`), as `HeadlessRun` writes them to
/// `events.jsonl` (`ferro_app::event_lines`: the world's events and the sound lines, ADR-0140),
/// read back as evaluation records: `tick`, `kind`, `entity` and `by` (names), the other fields
/// of the line among the free ones.
pub(crate) fn tick_events(world: &World, tick: Tick) -> Result<Vec<EventRecord>, String> {
    let lines = event_lines(world, tick).map_err(|error| error.to_string())?;
    lines
        .into_iter()
        .map(|line| {
            serde_json::to_value(&line)
                .and_then(serde_json::from_value)
                .map_err(|error| format!("event `{}` #{}: {error}", line.kind, line.seq))
        })
        .collect()
}

/// A run issue (`run.json`) as a run error of the evaluation, its message saying what kind of
/// problem it was.
pub(crate) fn run_error(issue: &RunIssue) -> RunError {
    let message = match issue.kind {
        // `command #0 (despawn 42v0) failed: ...` already says what it is.
        IssueKind::Command | IssueKind::Unfinished => issue.message.clone(),
        IssueKind::Panic => match &issue.system {
            Some(system) => format!("system `{system}` panicked: {}", issue.message),
            None => format!("a system panicked: {}", issue.message),
        },
        IssueKind::EventLog => format!("the event log failed: {}", issue.message),
        IssueKind::Hash => format!("the state hash failed: {}", issue.message),
        // `ferro replay`'s message names the reference and both hashes (ADR-0194).
        IssueKind::Diverged { .. } => {
            format!("the state diverged from its reference: {}", issue.message)
        }
    };
    RunError {
        tick: issue.tick.map(|tick| tick.0),
        message,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ferro_app::{IssueKind, RunIssue};
    use ferro_core::Tick;
    use ferro_ecs::{AllocatorSnapshot, Entity, EntitySnapshot, Event, Name, World};
    use schemars::JsonSchema;
    use serde::Serialize;
    use serde_json::json;

    use super::{named_entities, run_error, tick_events};

    #[derive(Event, Serialize, JsonSchema, Clone, Debug)]
    struct Hit {
        #[event(entity)]
        target: Entity,
        damage: u32,
    }

    #[test]
    fn only_named_entities_are_kept_with_their_components() {
        let snapshot = ferro_ecs::Snapshot {
            allocator: AllocatorSnapshot {
                free: Vec::new(),
                slots: 2,
            },
            entities: vec![
                EntitySnapshot {
                    id: Entity::from_raw(0, 0),
                    name: Some("bot_1/head".to_owned()),
                    components: BTreeMap::from([("Health".to_owned(), json!({"max": 150}))]),
                },
                EntitySnapshot {
                    id: Entity::from_raw(1, 0),
                    name: None,
                    components: BTreeMap::from([("Health".to_owned(), json!({"max": 1}))]),
                },
            ],
            next_event_seq: 0,
            resources: BTreeMap::new(),
        };
        let state = named_entities(7, &snapshot);
        assert_eq!(state.tick, 7);
        assert_eq!(
            serde_json::to_value(&state.entities).expect("json"),
            json!({"bot_1/head": {"Health": {"max": 150}}})
        );
    }

    #[test]
    fn event_lines_become_records_with_names_and_free_fields() {
        let mut world = World::new();
        world.register_event::<Hit>().expect("register");
        let bot = world.spawn((Name::new("bot_1"),)).expect("spawn");
        world.send_event(Hit {
            target: bot,
            damage: 30,
        });
        let events = tick_events(&world, Tick(4)).expect("records");
        assert_eq!(events.len(), 1);
        let hit = &events[0];
        assert_eq!((hit.tick, hit.kind.as_str()), (4, "Hit"));
        assert_eq!(hit.entity.as_deref(), Some("bot_1"));
        assert_eq!(hit.by, None);
        let free: Vec<&str> = hit.fields.keys().map(String::as_str).collect();
        assert_eq!(free, ["data", "entity_id", "seq"]);
        assert_eq!(hit.fields["data"]["damage"], 30);
    }

    #[test]
    fn issues_say_what_kind_of_problem_they_were() {
        let issue = |kind, system: Option<&str>| RunIssue {
            tick: Some(Tick(3)),
            kind,
            system: system.map(str::to_owned),
            message: "boom".to_owned(),
        };
        let panic = run_error(&issue(IssueKind::Panic, Some("fire")));
        assert_eq!(panic.tick, Some(3));
        assert_eq!(panic.message, "system `fire` panicked: boom");
        assert_eq!(
            run_error(&issue(IssueKind::Panic, None)).message,
            "a system panicked: boom"
        );
        assert_eq!(run_error(&issue(IssueKind::Command, None)).message, "boom");
        assert_eq!(
            run_error(&issue(IssueKind::EventLog, None)).message,
            "the event log failed: boom"
        );
        assert_eq!(
            run_error(&issue(IssueKind::Hash, None)).message,
            "the state hash failed: boom"
        );
        let diverged = IssueKind::Diverged {
            expected: ferro_core::Hash64(1),
            found: ferro_core::Hash64(2),
        };
        let error = run_error(&issue(diverged, None));
        assert_eq!(error.tick, Some(3));
        assert_eq!(error.message, "the state diverged from its reference: boom");
        assert_eq!(
            run_error(&issue(IssueKind::Unfinished, None)).message,
            "boom",
            "the caller's own reason"
        );
    }
}
