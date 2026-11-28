//! The app: a world plus its schedule, advanced one fixed tick at a time (ADR-0013).

use std::time::{Duration, Instant};

use ferro_core::{SimTime, Tick, TickRate};
use ferro_ecs::{CommandReport, World};

use crate::builder::AppBuilder;
use crate::fixed_step::FixedStep;
use crate::phase::Phase;
use crate::schedule::{Run, Schedule, SystemInfo};

/// What one tick did, besides changing the world.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickReport {
    /// Index of the tick that ran (`SimTime.tick` during the tick).
    pub tick: Tick,
    /// What the `Commands` phase applied, including failed commands.
    pub commands: CommandReport,
}

/// Real time spent by one tick, per system: metrics only, never part of the world.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickProfile {
    /// Time of each schedule entry, in [`App::systems`] order (`None` if it did not run, like
    /// `Extract` systems when the app does not render).
    pub systems: Vec<Option<Duration>>,
    /// Time of the whole tick.
    pub total: Duration,
}

/// A world and the systems that advance it, one fixed tick at a time.
///
/// Build it with [`App::builder`], then call [`App::tick`] (or let `run_headless` do it).
pub struct App {
    world: World,
    schedule: Schedule,
    seed: u64,
    fixed_step: FixedStep,
    extract: bool,
    /// Schedule index of the system being run, kept if the system panics.
    running: Option<usize>,
}

impl App {
    /// A builder with the default configuration (128 Hz, seed 0).
    pub fn builder() -> AppBuilder {
        AppBuilder::new()
    }

    /// Assembles a built app (called by [`AppBuilder::build`]).
    pub(crate) fn new(world: World, schedule: Schedule, seed: u64, fixed_step: FixedStep) -> Self {
        Self {
            world,
            schedule,
            seed,
            fixed_step,
            extract: false,
            running: None,
        }
    }

    /// The world.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The world, mutably (tools and tests; systems receive it from the schedule).
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Fixed tick rate of the simulation.
    pub fn tick_rate(&self) -> TickRate {
        self.fixed_step.rate()
    }

    /// Seed of the world RNG.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Number of ticks completed so far, i.e. the index of the next tick (`SimTime.tick`).
    ///
    /// # Panics
    ///
    /// If a system removed the `SimTime` resource.
    pub fn current_tick(&self) -> Tick {
        self.world.resource::<SimTime>().tick
    }

    /// Every schedule entry in execution order, the built-in `apply_commands` included.
    pub fn systems(&self) -> Vec<SystemInfo> {
        self.schedule
            .entries()
            .iter()
            .map(|entry| entry.info.clone())
            .collect()
    }

    /// A fixed-step driver set up with the tick rate and catch-up limit of this app, for a
    /// real-time loop.
    pub fn fixed_step(&self) -> FixedStep {
        self.fixed_step.clone()
    }

    /// Whether the `Extract` phase runs (only when the app renders; off by default).
    pub fn extract(&self) -> bool {
        self.extract
    }

    /// Turns the `Extract` phase on or off.
    pub fn set_extract(&mut self, enabled: bool) {
        self.extract = enabled;
    }

    /// The system that was running when a tick panicked, if any.
    pub fn interrupted_system(&self) -> Option<&SystemInfo> {
        let index = self.running?;
        self.schedule.entries().get(index).map(|entry| &entry.info)
    }

    /// Runs one tick: clears the events, runs the phases in order (`apply_commands` in
    /// `Commands`, `Extract` only if enabled) and advances `SimTime`.
    ///
    /// # Panics
    ///
    /// If a system panics (the app is then unusable) or `SimTime` was removed.
    pub fn tick(&mut self) -> TickReport {
        self.run_tick(None)
    }

    /// Like [`App::tick`], also measuring the real time of every system into `profile`.
    ///
    /// # Panics
    ///
    /// As [`App::tick`].
    pub fn tick_profiled(&mut self, profile: &mut TickProfile) -> TickReport {
        self.run_tick(Some(profile))
    }

    fn run_tick(&mut self, mut profile: Option<&mut TickProfile>) -> TickReport {
        let started = profile.is_some().then(Instant::now);
        if let Some(profile) = profile.as_deref_mut() {
            profile.systems.clear();
            profile.systems.resize(self.schedule.len(), None);
        }
        let tick = self.current_tick();
        // Log lines written during the tick carry its index; with `debug` also the system
        // (one span per system costs about a microsecond, so it is off by default).
        let tick_span = tracing::info_span!("tick", tick = tick.0);
        let _in_tick = tick_span.enter();
        self.world.clear_events();
        let mut commands = CommandReport::default();
        for (index, entry) in self.schedule.entries_mut().iter_mut().enumerate() {
            if entry.info.phase == Phase::Extract && !self.extract {
                continue;
            }
            self.running = Some(index);
            let span =
                tracing::debug_span!("system", tick = tick.0, system = entry.info.name.as_str());
            let _in_system = span.enter();
            let start = profile.is_some().then(Instant::now);
            match &mut entry.run {
                Run::System(system) => system(&mut self.world),
                Run::ApplyCommands => commands = self.world.apply_commands(),
            }
            if let (Some(profile), Some(start)) = (profile.as_deref_mut(), start) {
                profile.systems[index] = Some(start.elapsed());
            }
        }
        self.running = None;
        self.world.resource_mut::<SimTime>().advance();
        if let (Some(profile), Some(started)) = (profile, started) {
            profile.total = started.elapsed();
        }
        TickReport { tick, commands }
    }
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("world", &self.world)
            .field("systems", &self.systems())
            .field("seed", &self.seed)
            .field("tick_rate", &self.tick_rate())
            .field("extract", &self.extract)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ferro_core::{SimTime, Tick};
    use ferro_ecs::{Component, Event, Name, Spawned, World};
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};

    use super::{App, TickProfile};
    use crate::phase::Phase;

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
    struct Counter(u32);

    #[derive(Event, Serialize, JsonSchema, Clone, Debug, PartialEq)]
    struct Ping(u64);

    type Log = Arc<Mutex<Vec<String>>>;

    /// A system that appends `label@tick` to the log.
    fn logger(log: &Log, label: &'static str) -> impl FnMut(&mut World) + Send + 'static {
        let log = Arc::clone(log);
        move |world: &mut World| {
            let tick = world.resource::<SimTime>().tick.0;
            log.lock().expect("log").push(format!("{label}@{tick}"));
        }
    }

    #[test]
    fn phases_run_in_order_then_declaration_order() {
        let log = Log::default();
        let mut builder = App::builder();
        builder
            .add_system(Phase::PostUpdate, "post", logger(&log, "post"))
            .add_system(Phase::Gameplay, "g1", logger(&log, "g1"))
            .add_system(Phase::Input, "input", logger(&log, "input"))
            .add_system(Phase::Gameplay, "g2", logger(&log, "g2"))
            .add_system(Phase::Physics, "physics", logger(&log, "physics"))
            .add_system(Phase::PreUpdate, "pre", logger(&log, "pre"))
            .add_system(Phase::Extract, "extract", logger(&log, "extract"));
        let mut app = builder.build().expect("build");
        let names: Vec<String> = app.systems().into_iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            [
                "input",
                "pre",
                "g1",
                "g2",
                "physics",
                "post",
                "apply_commands",
                "extract"
            ]
        );

        let report = app.tick();
        assert_eq!(report.tick, Tick(0));
        app.set_extract(true);
        assert_eq!(app.tick().tick, Tick(1));
        assert_eq!(
            app.current_tick(),
            Tick(2),
            "SimTime advances after each tick"
        );
        assert_eq!(
            log.lock().expect("log").as_slice(),
            [
                "input@0",
                "pre@0",
                "g1@0",
                "g2@0",
                "physics@0",
                "post@0", // no extract
                "input@1",
                "pre@1",
                "g1@1",
                "g2@1",
                "physics@1",
                "post@1",
                "extract@1"
            ]
        );
    }

    #[test]
    fn events_live_from_their_send_until_the_next_tick_starts() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_by_reader = Arc::clone(&seen);
        let mut builder = App::builder();
        builder
            .register_event::<Ping>()
            .add_system(Phase::PreUpdate, "early_reader", |world| {
                assert!(world.events::<Ping>().is_empty(), "cleared at tick start");
            })
            .add_system(Phase::Gameplay, "sender", |world| {
                let tick = world.resource::<SimTime>().tick.0;
                world.send_event(Ping(tick));
            })
            .add_system(Phase::PostUpdate, "reader", move |world| {
                let pings: Vec<u64> = world.events::<Ping>().iter().map(|p| p.0).collect();
                seen_by_reader.lock().expect("seen").push(pings);
            });
        let mut app = builder.build().expect("build");
        app.tick();
        // Still readable after the tick (event log, tools)...
        assert_eq!(app.world().events::<Ping>().len(), 1);
        app.tick();
        assert_eq!(*seen.lock().expect("seen"), [vec![0], vec![1]]);
        let records = app.world().event_records().expect("records");
        assert_eq!(records.len(), 1, "...but only the events of the last tick");
        assert_eq!(records[0].kind, "Ping");
    }

    #[test]
    fn commands_apply_in_the_commands_phase_and_send_lifecycle_events() {
        let spawned_seen_by_extract = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&spawned_seen_by_extract);
        let mut builder = App::builder();
        builder
            .register::<Counter>()
            .add_system(Phase::Gameplay, "spawner", |world| {
                let tick = world.resource::<SimTime>().tick.0;
                if tick == 0 {
                    world.commands().spawn((Name::new("made"), Counter(0)));
                }
            })
            .add_system(Phase::PostUpdate, "not_yet", |world| {
                let tick = world.resource::<SimTime>().tick.0;
                let count = world.query::<&Counter>().count();
                assert_eq!(count, usize::from(tick > 0), "spawned only by Commands");
            })
            .add_system(Phase::Extract, "extract", move |world| {
                *counter.lock().expect("counter") += world.events::<Spawned>().len();
            });
        let mut app = builder.build().expect("build");
        app.set_extract(true);
        let report = app.tick();
        assert_eq!(report.commands.spawned.len(), 1);
        assert!(report.commands.errors.is_empty());
        app.tick();
        assert_eq!(*spawned_seen_by_extract.lock().expect("counter"), 1);
        let made = app.world().find_by_name("made").expect("spawned");
        assert_eq!(app.world().get::<Counter>(made).map(|c| c.0), Some(0));
    }

    #[test]
    fn failed_commands_are_reported_not_fatal() {
        let mut builder = App::builder();
        builder.add_system(Phase::Gameplay, "bad", |world| {
            world.commands().despawn(ferro_ecs::Entity::from_raw(99, 0));
        });
        let mut app = builder.build().expect("build");
        let report = app.tick();
        assert_eq!(report.commands.errors.len(), 1);
        assert_eq!(report.commands.errors[0].command, "despawn 99v0");
        assert_eq!(app.tick().tick, Tick(1), "the app keeps running");
    }

    #[test]
    fn profiling_times_every_system_that_ran() {
        let mut builder = App::builder();
        builder
            .add_system(Phase::Gameplay, "work", |world| {
                world
                    .resource_mut::<ferro_core::WorldRng>()
                    .stream("work")
                    .next_u64();
            })
            .add_system(Phase::Extract, "draw", |_| {});
        let mut app = builder.build().expect("build");
        let mut profile = TickProfile::default();
        app.tick_profiled(&mut profile);
        assert_eq!(profile.systems.len(), 3, "work, apply_commands, draw");
        assert!(profile.systems[0].is_some() && profile.systems[1].is_some());
        assert!(profile.systems[2].is_none(), "Extract did not run");
        let sum: std::time::Duration = profile.systems.iter().flatten().sum();
        assert!(profile.total >= sum);
    }

    #[test]
    fn a_panicking_system_is_identified() {
        let mut builder = App::builder();
        builder
            .add_system(Phase::Gameplay, "fine", |_| {})
            .add_system(Phase::PostUpdate, "broken", |world| {
                if world.resource::<SimTime>().tick.0 == 1 {
                    panic!("broken on purpose");
                }
            });
        let mut app = builder.build().expect("build");
        app.tick();
        assert!(app.interrupted_system().is_none());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.tick()));
        assert!(result.is_err());
        let system = app.interrupted_system().expect("the panicking system");
        assert_eq!(
            (system.phase, system.name.as_str()),
            (Phase::PostUpdate, "broken")
        );
        assert_eq!(app.current_tick(), Tick(1), "the tick did not complete");
    }

    #[test]
    fn app_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<App>();
    }
}
