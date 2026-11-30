//! The app builder: registrations, resources, configuration, systems and startup functions,
//! with every setup error collected and reported by [`AppBuilder::build`] (ADR-0013).

use std::collections::BTreeSet;
use std::fmt;

use ferro_core::{SimTime, TickRate, WorldRng};
use ferro_ecs::{
    CommandError, Component, Despawned, EcsError, Event, Registry, Resource, Spawned, World,
};
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::app::App;
use crate::fixed_step::FixedStep;
use crate::hooks::GameHooks;
use crate::phase::{Phase, UnknownPhase};
use crate::schedule::{APPLY_COMMANDS, BoxedSystem, Schedule, SystemInfo, is_valid_name};

/// A function run once by [`AppBuilder::build`], before tick 0, to create the initial state.
type StartupFn = Box<dyn FnOnce(&mut World) -> Result<(), EcsError> + Send>;

/// A function run by [`App::restore`] after the world is restored: it rebuilds state the
/// snapshot does not hold (a physics backend, caches) from the restored components.
pub(crate) type RestoreFn = Box<dyn FnMut(&mut World) + Send>;

/// One problem found while building an app.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum SetupError {
    /// A component, resource or event could not be registered (e.g. two types, one name).
    #[error("registration failed: {0}")]
    Registration(EcsError),
    /// A system name breaks the naming rule.
    #[error("invalid system name `{name}`: use letters, digits and `_`, not starting with a digit")]
    InvalidSystemName {
        /// The rejected name.
        name: String,
    },
    /// Two systems share a name.
    #[error("system name `{name}` is used twice; system names must be unique")]
    DuplicateSystem {
        /// The repeated name.
        name: String,
    },
    /// A system uses the name of the built-in step of the `Commands` phase.
    #[error(
        "system name `{name}` is reserved for the built-in step of the Commands phase; choose \
         another name"
    )]
    ReservedSystemName {
        /// The reserved name (`apply_commands`).
        name: String,
    },
    /// A system was added to the reserved `Commands` phase.
    #[error(
        "system `{name}` cannot run in the Commands phase, which only applies the command \
         buffer; add it to PostUpdate (before the commands) or Extract (after, rendering only)"
    )]
    ReservedPhase {
        /// The system.
        name: String,
    },
    /// A restore hook name breaks the naming rule.
    #[error(
        "invalid restore hook name `{name}`: use letters, digits and `_`, not starting with a \
         digit"
    )]
    InvalidRestoreName {
        /// The rejected name.
        name: String,
    },
    /// Two restore hooks share a name.
    #[error("restore hook name `{name}` is used twice; restore hook names must be unique")]
    DuplicateRestore {
        /// The repeated name.
        name: String,
    },
    /// A subsystem's list names its system's phase with a name that is not a phase.
    #[error("system `{name}`: {error}")]
    UnknownPhase {
        /// The system.
        name: String,
        /// The phase name it gave.
        error: UnknownPhase,
    },
    /// The maximum number of catch-up ticks per frame is zero.
    #[error("max catch-up ticks must be at least 1, found 0")]
    InvalidCatchUp,
    /// A startup function returned an error.
    #[error("startup `{name}` failed: {error}")]
    Startup {
        /// Name given to the startup function.
        name: String,
        /// What it reported.
        error: EcsError,
    },
    /// A command recorded by a startup function could not be applied.
    #[error("startup `{name}`: {error}")]
    StartupCommand {
        /// Name given to the startup function.
        name: String,
        /// The failed command.
        error: CommandError,
    },
}

/// Why [`AppBuilder::build`] failed: every setup error, in the order they were found.
#[derive(Debug, Clone, PartialEq, Error)]
pub struct BuildError {
    /// The problems, at least one.
    pub errors: Vec<SetupError>,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "app setup failed: ")?;
        for (i, error) in self.errors.iter().enumerate() {
            if i > 0 {
                write!(f, "; ")?;
            }
            write!(f, "{error}")?;
        }
        Ok(())
    }
}

/// Collects the configuration of an [`App`]; create it with [`App::builder`].
///
/// Every method returns `&mut Self` so that calls chain and scene setup functions can take
/// `&mut AppBuilder`; errors are kept and reported all together by [`AppBuilder::build`].
pub struct AppBuilder {
    world: World,
    systems: Vec<(SystemInfo, BoxedSystem)>,
    startup: Vec<(String, StartupFn)>,
    restore: Vec<(String, RestoreFn)>,
    hooks: GameHooks,
    tick_rate: TickRate,
    seed: u64,
    max_catch_up: u32,
    errors: Vec<SetupError>,
}

impl AppBuilder {
    /// An empty configuration: 128 Hz, seed 0, 8 catch-up ticks, no systems. The app-owned
    /// types (`SimTime`, `WorldRng`, `Spawned`, `Despawned`) are registered right away, so
    /// [`AppBuilder::registry`] lists them before [`AppBuilder::build`] (ADR-0097).
    pub(crate) fn new() -> Self {
        let mut world = World::new();
        register_app_types(&mut world)
            .expect("the app-owned types have valid, distinct names and the registry is empty");
        Self {
            world,
            systems: Vec::new(),
            startup: Vec::new(),
            restore: Vec::new(),
            hooks: GameHooks::default(),
            tick_rate: TickRate::DEFAULT,
            seed: 0,
            max_catch_up: FixedStep::DEFAULT_MAX_CATCH_UP,
            errors: Vec::new(),
        }
    }

    /// Sets the fixed tick rate (default 128 Hz).
    pub fn tick_rate(&mut self, rate: TickRate) -> &mut Self {
        self.tick_rate = rate;
        self
    }

    /// Sets the seed of the world RNG (default 0); the last call wins, so `--seed` is applied
    /// after the scene's own seed.
    pub fn seed(&mut self, seed: u64) -> &mut Self {
        self.seed = seed;
        self
    }

    /// Sets the maximum number of ticks a real-time frame may run (default 8, at least 1).
    pub fn max_catch_up_ticks(&mut self, ticks: u32) -> &mut Self {
        self.max_catch_up = ticks;
        self
    }

    /// Registers the component `C` for reflection, snapshots and the state hash.
    pub fn register<C>(&mut self) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned + JsonSchema,
    {
        let result = self.world.register::<C>();
        self.keep(result)
    }

    /// Registers the resource `R`: it becomes part of snapshots and of the state hash.
    pub fn register_resource<R>(&mut self) -> &mut Self
    where
        R: Resource + Serialize + DeserializeOwned + JsonSchema,
    {
        let result = self.world.register_resource::<R>();
        self.keep(result)
    }

    /// Registers the event `E`: its queue exists and its events go to the event log.
    pub fn register_event<E>(&mut self) -> &mut Self
    where
        E: Event + Serialize + JsonSchema,
    {
        let result = self.world.register_event::<E>();
        self.keep(result)
    }

    /// Adds the queue of event `E` without logging it.
    pub fn add_event<E: Event>(&mut self) -> &mut Self {
        self.world.add_event::<E>();
        self
    }

    /// Runs a function that registers several types at once (such as
    /// `ferro_scene::register`); its error is reported by [`AppBuilder::build`] like any
    /// registration error.
    pub fn register_with(
        &mut self,
        register: impl FnOnce(&mut World) -> Result<(), EcsError>,
    ) -> &mut Self {
        let result = register(&mut self.world);
        self.keep(result)
    }

    /// The types registered so far, the app-owned ones included: what a scene file can name
    /// (scenes are loaded with it before the app is built, ADR-0097).
    pub fn registry(&self) -> &Registry {
        self.world.registry()
    }

    /// Inserts (or replaces) a resource. `SimTime` and `WorldRng` are set by the app from the
    /// tick rate and the seed.
    pub fn insert_resource<R: Resource>(&mut self, resource: R) -> &mut Self {
        self.world.insert_resource(resource);
        self
    }

    /// Adds a system to `phase`; inside a phase systems run in the order they are added.
    pub fn add_system(
        &mut self,
        phase: Phase,
        name: impl Into<String>,
        system: impl FnMut(&mut World) + Send + 'static,
    ) -> &mut Self {
        let info = SystemInfo {
            phase,
            name: name.into(),
        };
        self.systems.push((info, Box::new(system)));
        self
    }

    /// Adds a system whose phase is given by its name, as the system lists of the subsystem
    /// crates give it (they do not know [`Phase`], ADR-0005); an unknown name is a setup error
    /// reported by [`AppBuilder::build`].
    pub(crate) fn add_system_in(
        &mut self,
        phase: &str,
        name: &str,
        system: fn(&mut World),
    ) -> &mut Self {
        match Phase::from_name(phase) {
            Ok(phase) => self.add_system(phase, name, system),
            Err(error) => {
                self.errors.push(SetupError::UnknownPhase {
                    name: name.to_owned(),
                    error,
                });
                self
            }
        }
    }

    /// Adds a function that creates part of the initial state; startup functions run once,
    /// in order, when the app is built (commands they record are applied right after each).
    pub fn add_startup(
        &mut self,
        name: impl Into<String>,
        startup: impl FnOnce(&mut World) -> Result<(), EcsError> + Send + 'static,
    ) -> &mut Self {
        self.startup.push((name.into(), Box::new(startup)));
        self
    }

    /// Adds a restore hook: a function that [`App::restore`] runs after the world is restored
    /// from a snapshot, before the next tick, to rebuild state the snapshot does not hold from
    /// the restored components (ADR-0097): a physics backend (`ferro_physics::ecs::rebuild`),
    /// caches. Hooks run in the order they are added and must not change the simulated state
    /// (registered components and resources, events, commands).
    pub fn add_restore(
        &mut self,
        name: impl Into<String>,
        hook: impl FnMut(&mut World) + Send + 'static,
    ) -> &mut Self {
        self.restore.push((name.into(), Box::new(hook)));
        self
    }

    /// The game's hooks for the runners (ADR-0176): its setup sets the ones it has, the app
    /// keeps them ([`App::hooks`]).
    pub fn hooks_mut(&mut self) -> &mut GameHooks {
        &mut self.hooks
    }

    /// The hooks set so far.
    pub fn hooks(&self) -> &GameHooks {
        &self.hooks
    }

    /// Builds the app: registers and inserts `SimTime` and `WorldRng`, checks the systems and
    /// the restore hooks, runs the startup functions. Fails with every problem found.
    pub fn build(self) -> Result<App, BuildError> {
        let Self {
            mut world,
            systems,
            startup,
            restore,
            hooks,
            tick_rate,
            seed,
            max_catch_up,
            mut errors,
        } = self;
        // Already registered by `new`: this only fails if the world was replaced since.
        if let Err(error) = register_app_types(&mut world) {
            errors.push(SetupError::Registration(error));
        }
        world.insert_resource(SimTime::new(tick_rate));
        world.insert_resource(WorldRng::new(seed));
        if max_catch_up == 0 {
            errors.push(SetupError::InvalidCatchUp);
        }
        check_systems(&systems, &mut errors);
        check_restore_hooks(&restore, &mut errors);
        // Startup code may rely on the registrations: skip it when those already failed.
        if errors.is_empty() {
            run_startup(&mut world, startup, &mut errors);
        }
        if !errors.is_empty() {
            return Err(BuildError { errors });
        }
        // Derived state (the physics world) from the initial components, as after a restore.
        crate::engine::rebuild_derived_state(&mut world);
        Ok(App::new(
            world,
            Schedule::new(systems),
            restore,
            hooks,
            seed,
            FixedStep::new(tick_rate, max_catch_up),
        ))
    }

    fn keep(&mut self, result: Result<(), EcsError>) -> &mut Self {
        if let Err(error) = result {
            self.errors.push(SetupError::Registration(error));
        }
        self
    }
}

impl fmt::Debug for AppBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let systems: Vec<&SystemInfo> = self.systems.iter().map(|(info, _)| info).collect();
        let startup: Vec<&str> = self.startup.iter().map(|(name, _)| name.as_str()).collect();
        let restore: Vec<&str> = self.restore.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("AppBuilder")
            .field("world", &self.world)
            .field("systems", &systems)
            .field("startup", &startup)
            .field("restore", &restore)
            .field("hooks", &self.hooks)
            .field("tick_rate", &self.tick_rate)
            .field("seed", &self.seed)
            .field("max_catch_up", &self.max_catch_up)
            .field("errors", &self.errors)
            .finish()
    }
}

/// Registers the types every app has: time, RNG and the lifecycle events.
fn register_app_types(world: &mut World) -> Result<(), EcsError> {
    world.register_resource::<SimTime>()?;
    world.register_resource::<WorldRng>()?;
    world.register_event::<Spawned>()?;
    world.register_event::<Despawned>()
}

/// Checks names (valid, not reserved, unique) and phases of the systems.
fn check_systems(systems: &[(SystemInfo, BoxedSystem)], errors: &mut Vec<SetupError>) {
    let mut seen = BTreeSet::new();
    for (info, _) in systems {
        let name = info.name.as_str();
        if !is_valid_name(name) {
            errors.push(SetupError::InvalidSystemName {
                name: name.to_owned(),
            });
        } else if name == APPLY_COMMANDS {
            errors.push(SetupError::ReservedSystemName {
                name: name.to_owned(),
            });
        } else if !seen.insert(name) {
            errors.push(SetupError::DuplicateSystem {
                name: name.to_owned(),
            });
        }
        if info.phase == Phase::Commands {
            errors.push(SetupError::ReservedPhase {
                name: name.to_owned(),
            });
        }
    }
}

/// Checks the names of the restore hooks: valid and unique.
fn check_restore_hooks(hooks: &[(String, RestoreFn)], errors: &mut Vec<SetupError>) {
    let mut seen = BTreeSet::new();
    for (name, _) in hooks {
        if !is_valid_name(name) {
            errors.push(SetupError::InvalidRestoreName { name: name.clone() });
        } else if !seen.insert(name.as_str()) {
            errors.push(SetupError::DuplicateRestore { name: name.clone() });
        }
    }
}

/// Runs the startup functions in order, applying their commands after each one.
fn run_startup(world: &mut World, startup: Vec<(String, StartupFn)>, errors: &mut Vec<SetupError>) {
    for (name, function) in startup {
        if let Err(error) = function(world) {
            errors.push(SetupError::Startup {
                name: name.clone(),
                error,
            });
        }
        for error in world.apply_commands().errors {
            errors.push(SetupError::StartupCommand {
                name: name.clone(),
                error,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{SimTime, Tick, TickRate, WorldRng};
    use ferro_ecs::{Component, EcsError, Name};
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    use super::SetupError;
    use crate::app::App;
    use crate::phase::Phase;

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
    struct Score(u32);

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
    #[component(name = "Score")]
    struct OtherScore(u32);

    #[test]
    fn defaults_and_app_owned_resources() {
        let app = App::builder().build().expect("an empty app builds");
        assert_eq!(app.tick_rate(), TickRate::DEFAULT);
        assert_eq!(app.seed(), 0);
        assert_eq!(app.current_tick(), Tick(0));
        let world = app.world();
        assert_eq!(world.resource::<WorldRng>().seed(), 0);
        assert_eq!(world.resource::<SimTime>().rate, TickRate::DEFAULT);
        let resources = world.registry().resource_names();
        assert_eq!(resources, ["SimTime", "WorldRng"]);
        assert_eq!(world.registry().event_names(), ["Despawned", "Spawned"]);
        assert_eq!(app.fixed_step().max_catch_up(), 8);
    }

    #[test]
    fn configuration_is_applied_and_the_last_seed_wins() {
        let mut builder = App::builder();
        builder
            .tick_rate(TickRate::new(64).expect("rate"))
            .seed(1)
            .seed(99)
            .max_catch_up_ticks(3)
            .register::<Score>();
        let app = builder.build().expect("build");
        assert_eq!(app.tick_rate().hz(), 64);
        assert_eq!(app.seed(), 99);
        assert_eq!(app.world().resource::<WorldRng>().seed(), 99);
        assert_eq!(app.world().resource::<SimTime>().rate.hz(), 64);
        assert_eq!(app.fixed_step().max_catch_up(), 3);
        assert!(app.world().registry().contains("Score"));
    }

    #[test]
    fn every_setup_error_is_reported() {
        let mut builder = App::builder();
        builder
            .register::<Score>()
            .register::<OtherScore>()
            .max_catch_up_ticks(0)
            .add_system(Phase::Gameplay, "move", |_| {})
            .add_system(Phase::PostUpdate, "move", |_| {})
            .add_system(Phase::Input, "apply_commands", |_| {})
            .add_system(Phase::Input, "bad name", |_| {})
            .add_system(Phase::Commands, "late", |_| {});
        let error = builder.build().expect_err("setup errors");
        let kinds: Vec<String> = error
            .errors
            .iter()
            .map(|e| match e {
                SetupError::Registration(_) => "registration".to_owned(),
                SetupError::InvalidCatchUp => "catch_up".to_owned(),
                SetupError::DuplicateSystem { name } => format!("duplicate {name}"),
                SetupError::ReservedSystemName { name } => format!("reserved name {name}"),
                SetupError::InvalidSystemName { name } => format!("invalid {name}"),
                SetupError::ReservedPhase { name } => format!("reserved phase {name}"),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "registration",
                "catch_up",
                "duplicate move",
                "reserved name apply_commands",
                "invalid bad name",
                "reserved phase late"
            ]
        );
        let message = error.to_string();
        assert!(message.starts_with("app setup failed: registration failed: component name"));
        assert!(
            message.contains("; system name `move` is used twice"),
            "{message}"
        );
        assert!(
            message.contains(
                "; system name `apply_commands` is reserved for the built-in step of the \
                 Commands phase; choose another name"
            ),
            "{message}"
        );
    }

    #[test]
    fn startup_runs_once_with_the_final_seed_and_its_commands_are_applied() {
        let mut builder = App::builder();
        builder
            .register::<Score>()
            .add_startup("populate", |world| {
                let seed = world.resource::<WorldRng>().seed();
                world.spawn((Name::new("first"), Score(seed as u32)))?;
                world.commands().spawn((Name::new("deferred"), Score(2)));
                Ok(())
            })
            .seed(5);
        let app = builder.build().expect("build");
        let world = app.world();
        let first = world.find_by_name("first").expect("spawned directly");
        assert_eq!(world.get::<Score>(first).map(|s| s.0), Some(5));
        assert!(world.find_by_name("deferred").is_some(), "commands applied");
        assert!(world.commands().is_empty());
    }

    #[test]
    fn the_registry_is_complete_before_build_and_register_with_reports_errors() {
        let mut builder = App::builder();
        assert_eq!(builder.registry().resource_names(), ["SimTime", "WorldRng"]);
        assert_eq!(builder.registry().event_names(), ["Despawned", "Spawned"]);
        builder.register_with(|world| {
            world.register::<Score>()?;
            world.register::<OtherScore>()
        });
        assert!(builder.registry().contains("Score"));
        let error = builder.build().expect_err("two types named Score");
        assert!(
            matches!(
                error.errors.as_slice(),
                [SetupError::Registration(EcsError::DuplicateTypeName { .. })]
            ),
            "{error}"
        );
    }

    #[test]
    fn restore_hook_names_are_checked() {
        let mut builder = App::builder();
        builder
            .add_restore("rebuild", |_| {})
            .add_restore("rebuild", |_| {})
            .add_restore("2fast", |_| {})
            .add_system(Phase::Gameplay, "rebuild", |_| {});
        let error = builder.build().expect_err("bad restore hooks");
        assert_eq!(
            error.errors,
            [
                SetupError::DuplicateRestore {
                    name: "rebuild".to_owned()
                },
                SetupError::InvalidRestoreName {
                    name: "2fast".to_owned()
                }
            ],
            "a system may share a hook's name"
        );
        assert_eq!(
            error.errors[0].to_string(),
            "restore hook name `rebuild` is used twice; restore hook names must be unique"
        );
        let mut builder = App::builder();
        builder
            .add_restore("first", |_| {})
            .add_restore("second", |_| {});
        let app = builder.build().expect("valid hooks");
        assert_eq!(app.restore_hooks(), ["first", "second"]);
    }

    #[test]
    fn startup_errors_name_the_startup_function() {
        let mut builder = App::builder();
        builder
            .add_startup("fails", |world| {
                world.spawn(Name::new("bad name"))?;
                Ok(())
            })
            .add_startup("bad_command", |world| {
                world.spawn(Name::new("taken"))?;
                world.commands().spawn(Name::new("taken"));
                Ok(())
            });
        let error = builder.build().expect_err("startup errors");
        assert_eq!(error.errors.len(), 2, "{error}");
        assert_eq!(
            error.errors[0],
            SetupError::Startup {
                name: "fails".to_owned(),
                error: EcsError::InvalidName {
                    name: "bad name".to_owned(),
                    reason: "character ' ' at position 4 is not allowed".to_owned()
                }
            }
        );
        assert!(
            error.errors[1]
                .to_string()
                .starts_with("startup `bad_command`: command #0 (spawn (Name)) failed"),
            "{}",
            error.errors[1]
        );
    }
}
