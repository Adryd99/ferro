//! The derive macros of `ferro_macros`, used the way game code uses them: through `ferro_ecs`.

use ferro_ecs::{Component, EcsError, Entity, Event, Mutable, Resource, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Health {
    current: i32,
    max: i32,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[component(name = "BotBrain")]
struct Brain {
    reaction_ms: u32,
}

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
enum Peek {
    Wide,
    Jiggle,
}

#[derive(Component, Clone, Debug)]
struct Wrapper<T: Send + Sync + 'static>(T);

#[derive(Resource, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Difficulty {
    level: u8,
}

#[derive(Resource)]
#[resource(name = "Tuning")]
struct TuningResource;

#[derive(Event, Serialize, JsonSchema, Clone, Debug)]
struct Kill {
    #[event(by)]
    by: Option<Entity>,
    #[event(entity)]
    victim: Entity,
}

#[derive(Event, Serialize, JsonSchema, Clone, Debug)]
#[event(name = "Shot")]
struct Fire(#[event(entity)] Option<Entity>);

#[derive(Event, Clone, Debug)]
enum Phase {
    Start,
}

#[test]
fn names_default_to_the_type_name_and_can_be_overridden() {
    assert_eq!(Health::NAME, "Health");
    assert_eq!(Brain::NAME, "BotBrain");
    assert_eq!(Peek::NAME, "Peek");
    assert_eq!(<Wrapper<u8> as Component>::NAME, "Wrapper");
    assert_eq!(Difficulty::NAME, "Difficulty");
    assert_eq!(TuningResource::NAME, "Tuning");
    assert_eq!(Kill::NAME, "Kill");
    assert_eq!(Fire::NAME, "Shot");
    assert_eq!(Phase::NAME, "Phase");
    fn is_mutable<C: Component<Mutability = Mutable>>() {}
    is_mutable::<Health>();
    is_mutable::<Peek>();
}

#[test]
fn derived_types_work_in_the_world_by_their_names() {
    let mut world = World::new();
    world.register::<Health>().expect("register");
    world.register::<Brain>().expect("register");
    world.register::<Peek>().expect("register");
    world.register_resource::<Difficulty>().expect("register");
    world.register_event::<Kill>().expect("register");
    world.register_event::<Fire>().expect("register");
    world.add_event::<Phase>();
    assert_eq!(
        world.registry().names(),
        ["BotBrain", "Health", "Name", "Peek"]
    );
    assert_eq!(world.registry().resource_names(), ["Difficulty"]);
    assert_eq!(world.registry().event_names(), ["Kill", "Shot"]);

    let bot = world
        .spawn((
            Health {
                current: 150,
                max: 150,
            },
            Brain { reaction_ms: 250 },
            Peek::Jiggle,
            Wrapper(7u8),
        ))
        .expect("spawn");
    assert_eq!(
        world.get_json(bot, "BotBrain").expect("json"),
        serde_json::json!({"reaction_ms": 250})
    );
    world
        .set_field(bot, "Peek", serde_json::json!("Wide"))
        .expect("enum value");
    assert_eq!(world.get::<Peek>(bot).as_deref(), Some(&Peek::Wide));

    world.insert_resource(Difficulty { level: 2 });
    world.insert_resource(TuningResource);
    assert_eq!(
        world.resource_json("Difficulty").expect("json"),
        serde_json::json!({"level": 2})
    );

    let shooter = world.spawn(()).expect("spawn");
    world.send_event(Kill {
        by: Some(shooter),
        victim: bot,
    });
    world.send_event(Fire(Some(bot)));
    world.send_event(Fire(None));
    world.send_event(Phase::Start);
    let records = world.event_records().expect("records");
    let summary: Vec<(&str, Option<Entity>, Option<Entity>)> = records
        .iter()
        .map(|record| (record.kind, record.entity, record.by))
        .collect();
    assert_eq!(
        summary,
        [
            ("Kill", Some(bot), Some(shooter)),
            ("Shot", Some(bot), None),
            ("Shot", None, None)
        ]
    );
}

/// A manual implementation with a name that cannot appear in a field path.
#[derive(Serialize, Deserialize, JsonSchema)]
struct Spaced;

impl Component for Spaced {
    const NAME: &'static str = "has space";
    type Mutability = Mutable;
}

#[test]
fn manual_impls_with_invalid_names_are_rejected_at_registration() {
    let mut world = World::new();
    assert_eq!(
        world.register::<Spaced>(),
        Err(EcsError::InvalidTypeName {
            kind: "component",
            name: "has space".to_owned(),
        })
    );
}
