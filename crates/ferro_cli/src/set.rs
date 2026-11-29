//! `--set [entity:]Path=value` (design §9, ADR-0099): changes a field of the loaded state for an
//! experiment, without touching the files. The rules and the messages are those of
//! `ferro_app::assign`, which the live `state.set` shares (ADR-0210).

use ferro_ecs::World;

pub use ferro_app::assign::Assignment;

use crate::output::Failure;

/// Applies the assignments in order. Without an entity, a resource name sets the resource and
/// a component name sets the field on every entity that has the component.
pub fn apply(world: &mut World, assignments: &[Assignment]) -> Result<(), Failure> {
    for assignment in assignments {
        ferro_app::assign::apply(world, assignment)
            .map_err(|error| Failure::usage(format!("--set {error}")))?;
        tracing::info!(set = %assignment, "field set");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ferro_ecs::{Component, Name, World};
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    use super::{Assignment, apply};

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
    struct Brain {
        reaction_ms: u32,
    }

    fn world() -> World {
        let mut world = World::new();
        world.register::<Brain>().expect("register");
        world
            .spawn((Name::new("bot_1"), Brain { reaction_ms: 250 }))
            .expect("spawn");
        world
    }

    fn assignment(text: &str) -> Assignment {
        text.parse().expect("a valid assignment")
    }

    #[test]
    fn assignments_apply_in_order_and_errors_name_the_option() {
        let mut world = world();
        apply(
            &mut world,
            &[
                assignment("Brain.reaction_ms=100"),
                assignment("bot_1:Brain.reaction_ms=180"),
            ],
        )
        .expect("valid assignments");
        let bot = world.find_by_name("bot_1").expect("bot");
        assert_eq!(world.get::<Brain>(bot).map(|b| b.reaction_ms), Some(180));
        let failure = apply(&mut world, &[assignment("bot_3:Brain.reaction_ms=1")])
            .expect_err("unknown entity");
        assert_eq!(failure.kind, "usage");
        assert_eq!(
            failure.message,
            "--set `bot_3:Brain.reaction_ms=1`: no entity is called `bot_3`; did you mean \
             `bot_1`? entities: bot_1"
        );
    }
}
