//! The command buffer: structural changes recorded during a tick and applied in submission
//! order by the `Commands` phase (ADR-0010).

use std::cell::RefMut;
use std::fmt;

use crate::bundle::{Bundle, Sealed, describe};
use crate::component::Component;
use crate::entity::Entity;
use crate::error::EcsError;
use crate::world::World;

/// A bundle stored in the buffer, with its type erased.
trait DynBundle: Send + Sync {
    fn check(&self, world: &World, entity: Option<Entity>) -> Result<(), EcsError>;
    fn insert_into(self: Box<Self>, world: &mut World, entity: Entity);
    fn describe(&self) -> String;
}

impl<B: Bundle> DynBundle for B {
    fn check(&self, world: &World, entity: Option<Entity>) -> Result<(), EcsError> {
        Bundle::check(self, world, entity)
    }

    fn insert_into(self: Box<Self>, world: &mut World, entity: Entity) {
        Bundle::insert_into(*self, world, entity, Sealed::new());
    }

    fn describe(&self) -> String {
        describe::<B>()
    }
}

/// One deferred change.
enum Command {
    Spawn(Box<dyn DynBundle>),
    Insert(Entity, Box<dyn DynBundle>),
    Despawn(Entity),
    Remove {
        entity: Entity,
        component: &'static str,
        remove: fn(&mut World, Entity) -> bool,
    },
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(bundle) => write!(f, "spawn {}", bundle.describe()),
            Self::Insert(entity, bundle) => write!(f, "insert {} on {entity}", bundle.describe()),
            Self::Despawn(entity) => write!(f, "despawn {entity}"),
            Self::Remove {
                entity, component, ..
            } => write!(f, "remove {component} from {entity}"),
        }
    }
}

/// Structural changes recorded by systems; get it with [`World::commands`].
#[derive(Default)]
pub struct CommandBuffer {
    commands: Vec<Command>,
}

impl CommandBuffer {
    /// Spawns an entity with the components of `bundle` (find it later by name or in the
    /// [`CommandReport`]).
    pub fn spawn<B: Bundle>(&mut self, bundle: B) {
        self.commands.push(Command::Spawn(Box::new(bundle)));
    }

    /// Inserts (or replaces) the components of `bundle` on `entity`.
    pub fn insert<B: Bundle>(&mut self, entity: Entity, bundle: B) {
        self.commands
            .push(Command::Insert(entity, Box::new(bundle)));
    }

    /// Despawns `entity`.
    pub fn despawn(&mut self, entity: Entity) {
        self.commands.push(Command::Despawn(entity));
    }

    /// Removes the `C` component of `entity` (no error if it has none).
    pub fn remove<C: Component>(&mut self, entity: Entity) {
        self.commands.push(Command::Remove {
            entity,
            component: C::NAME,
            remove: |world, entity| world.remove::<C>(entity).is_some(),
        });
    }

    /// Number of recorded commands.
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// True if no command is recorded.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Discards every recorded command without applying it (e.g. commands recorded where
    /// they are not allowed, such as the `Extract` phase).
    pub fn clear(&mut self) {
        self.commands.clear();
    }
}

impl fmt::Debug for CommandBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.commands.iter().map(ToString::to_string))
            .finish()
    }
}

/// A command that could not be applied; the others were applied anyway.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("command #{index} ({command}) failed: {error}")]
pub struct CommandError {
    /// Position of the command in submission order (0-based) within this application.
    pub index: usize,
    /// What the command was (`insert (Health) on 4v0`).
    pub command: String,
    /// Why it failed.
    pub error: EcsError,
}

/// What [`World::apply_commands`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandReport {
    /// Number of commands applied successfully.
    pub applied: usize,
    /// Entities created, in order.
    pub spawned: Vec<Entity>,
    /// Entities destroyed, in order.
    pub despawned: Vec<Entity>,
    /// Commands that failed, in order.
    pub errors: Vec<CommandError>,
}

impl World {
    /// The command buffer, to record changes while queries are alive.
    ///
    /// # Panics
    ///
    /// If another guard of the command buffer is still alive.
    pub fn commands(&self) -> RefMut<'_, CommandBuffer> {
        self.commands.try_borrow_mut().unwrap_or_else(|_| {
            panic!("the command buffer is already borrowed: drop the other World::commands guard")
        })
    }

    /// Applies the recorded commands in submission order and empties the buffer. A failing
    /// command (dead entity, duplicate name) is skipped and reported; the rest still apply.
    pub fn apply_commands(&mut self) -> CommandReport {
        let commands = std::mem::take(&mut self.commands.get_mut().commands);
        let mut report = CommandReport::default();
        for (index, command) in commands.into_iter().enumerate() {
            let description = command.to_string();
            match self.apply(command, &mut report) {
                Ok(()) => report.applied += 1,
                Err(error) => report.errors.push(CommandError {
                    index,
                    command: description,
                    error,
                }),
            }
        }
        report
    }

    fn apply(&mut self, command: Command, report: &mut CommandReport) -> Result<(), EcsError> {
        match command {
            Command::Spawn(bundle) => {
                bundle.check(self, None)?;
                let entity = self.entities.alloc();
                bundle.insert_into(self, entity);
                self.notify_spawned(entity);
                report.spawned.push(entity);
            }
            Command::Insert(entity, bundle) => {
                self.ensure_alive(entity)?;
                bundle.check(self, Some(entity))?;
                bundle.insert_into(self, entity);
            }
            Command::Despawn(entity) => {
                if !self.despawn(entity) {
                    return Err(EcsError::NoSuchEntity(entity));
                }
                report.despawned.push(entity);
            }
            Command::Remove { entity, remove, .. } => {
                self.ensure_alive(entity)?;
                remove(self, entity);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::Entity;
    use crate::error::EcsError;
    use crate::name::Name;
    use crate::test_util::{Health, Position, Velocity};
    use crate::world::World;

    #[test]
    fn commands_apply_in_submission_order() {
        let mut world = World::new();
        let a = world.spawn(Health::new(1)).expect("spawn");
        {
            let mut commands = world.commands();
            commands.insert(a, Health::new(2));
            commands.spawn((Name::new("fresh"), Position::new(1.0, 2.0)));
            commands.insert(a, Health::new(3));
            commands.despawn(a);
            commands.spawn(Velocity::new(0.0, 1.0));
            assert_eq!(commands.len(), 5);
        }
        let report = world.apply_commands();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.applied, 5);
        // `a` was despawned after the spawn of "fresh", so its slot is reused last.
        let fresh = world.find_by_name("fresh").expect("spawned");
        assert_eq!(report.spawned, [fresh, Entity::from_raw(0, 1)]);
        assert_eq!(report.despawned, [a]);
        assert_eq!(fresh, Entity::from_raw(1, 0));
        assert!(!world.is_alive(a));
        assert!(world.commands().is_empty(), "the buffer is emptied");
        assert!(world.apply_commands().spawned.is_empty());
    }

    #[test]
    fn failing_commands_are_reported_and_skipped() {
        let mut world = World::new();
        let named = world.spawn(Name::new("taken")).expect("spawn");
        let gone = world.spawn(Health::new(1)).expect("spawn");
        world.despawn(gone);
        {
            let mut commands = world.commands();
            commands.insert(gone, Health::new(5));
            commands.spawn((Name::new("taken"), Health::new(1)));
            commands.remove::<Health>(named);
            commands.despawn(gone);
            commands.spawn(Health::new(9));
        }
        let report = world.apply_commands();
        assert_eq!(report.applied, 2);
        let failures: Vec<(usize, &str)> = report
            .errors
            .iter()
            .map(|e| (e.index, e.command.as_str()))
            .collect();
        assert_eq!(
            failures,
            [
                (0, "insert (Health) on 1v0"),
                (1, "spawn (Name, Health)"),
                (3, "despawn 1v0")
            ]
        );
        assert_eq!(report.errors[0].error, EcsError::NoSuchEntity(gone));
        assert_eq!(
            report.errors[1].to_string(),
            "command #1 (spawn (Name, Health)) failed: name `taken` is already used by entity \
             0v0; entity names must be unique"
        );
        assert_eq!(world.component_count::<Health>(), 1, "only the last spawn");
    }

    #[test]
    fn cleared_commands_are_never_applied() {
        let mut world = World::new();
        world.commands().spawn(Health::new(1));
        world.commands().clear();
        assert!(world.commands().is_empty());
        assert_eq!(world.apply_commands().applied, 0);
        assert_eq!(world.entity_count(), 0);
    }

    #[test]
    fn commands_can_be_recorded_while_queries_are_alive() {
        let mut world = World::new();
        for i in 0..4 {
            world.spawn(Health::new(i)).expect("spawn");
        }
        {
            let mut query = world.query::<&Health>();
            let mut commands = world.commands();
            for (entity, health) in &mut query {
                if health.current % 2 == 1 {
                    commands.despawn(entity);
                } else {
                    commands.insert(entity, Velocity::new(0.0, 0.0));
                }
            }
        }
        let report = world.apply_commands();
        assert_eq!(report.despawned.len(), 2);
        assert_eq!(world.component_count::<Velocity>(), 2);
        assert_eq!(world.entity_count(), 2);
    }
}
