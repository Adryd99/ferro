//! The app: a world plus its schedule, advanced one fixed tick at a time (ADR-0013).

use std::time::{Duration, Instant};

use ferro_core::{DebugLines, Diagnostic, SimTime, Tick, TickRate, WorldRng};
use ferro_ecs::{CommandReport, Resource, Snapshot, SnapshotError, World};
use thiserror::Error;

use crate::builder::{AppBuilder, RestoreFn};
use crate::fixed_step::FixedStep;
use crate::hooks::GameHooks;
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

/// Why a snapshot cannot become the state of an app ([`App::restore`]).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RestoreError {
    /// The snapshot itself cannot be restored (unknown component, invalid value, ...).
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    /// The snapshot lacks a resource every app has.
    #[error(
        "the snapshot has no `{resource}` resource: it was not taken from a Ferro app (`ferro \
         inspect` writes one)"
    )]
    MissingResource {
        /// `SimTime` or `WorldRng`.
        resource: &'static str,
    },
    /// The snapshot was taken at another tick rate.
    #[error(
        "the snapshot runs at {snapshot} Hz but the app at {app} Hz; restore it into an app with \
         the same tick rate"
    )]
    TickRate {
        /// Tick rate of the snapshot.
        snapshot: u64,
        /// Tick rate of the app.
        app: u64,
    },
    /// The snapshot lacks a resource that the engine's systems of this app read every tick
    /// (`LookSettings`, ADR-0140): it was written by an older build, or by an app of another
    /// game or scene.
    #[error(
        "the snapshot has no `{resource}` resource, which the engine's systems of this app read \
         every tick: it comes from an older build or from another game or scene; write a new \
         one with this build (`ferro inspect --out`, or the snapshot.json of `ferro sim`)"
    )]
    MissingEngineResource {
        /// `LookSettings`.
        resource: &'static str,
    },
    /// The app replays a recording and the snapshot's look settings turn the view differently
    /// from the recording's, which decide the replay (ADR-0051, ADR-0140).
    #[error(
        "the snapshot's look settings turn the view differently from those of the recording \
         being replayed, which decide the replay (ADR-0051); resume from a snapshot of the same \
         replay (the snapshot.json of `ferro sim --input`)"
    )]
    ReplayLook {
        /// The recording's look settings, as JSON.
        recording: String,
        /// The snapshot's, as JSON.
        snapshot: String,
    },
}

impl RestoreError {
    /// The error as a diagnostic about the snapshot file `file`.
    pub fn to_diagnostic(&self, file: &str) -> Diagnostic {
        match self {
            Self::Snapshot(error) => error.to_diagnostic(file),
            Self::MissingResource { resource } => Diagnostic::error(self.to_string())
                .in_file(file)
                .field(format!("resources.{resource}"))
                .expected(format!("a `{resource}` resource"))
                .found("nothing"),
            Self::TickRate { snapshot, app } => Diagnostic::error(self.to_string())
                .in_file(file)
                .field("resources.SimTime.rate")
                .expected(format!("{app}"))
                .found(format!("{snapshot}")),
            Self::MissingEngineResource { resource } => Diagnostic::error(self.to_string())
                .in_file(file)
                .field(format!("resources.{resource}"))
                .expected(format!("a `{resource}` resource"))
                .found("nothing"),
            Self::ReplayLook {
                recording,
                snapshot,
            } => Diagnostic::error(self.to_string())
                .in_file(file)
                .field("resources.LookSettings")
                .expected(format!("{recording} (the `look` of the recording)"))
                .found(snapshot.clone()),
        }
    }
}

/// A world and the systems that advance it, one fixed tick at a time.
///
/// Build it with [`App::builder`], then call [`App::tick`] (or let `run_headless` do it).
pub struct App {
    world: World,
    schedule: Schedule,
    /// Run by [`App::restore`] after the world is restored, in order.
    restore_hooks: Vec<(String, RestoreFn)>,
    /// The game's hooks for the runners (ADR-0176).
    hooks: GameHooks,
    seed: u64,
    fixed_step: FixedStep,
    extract: bool,
    /// Schedule index of the system being run, kept if the system panics.
    running: Option<usize>,
    /// [`World::event_seq`] at the end of the last tick: the events sent before it belong to
    /// that tick, the later ones (sent between ticks) to the next.
    events_mark: u64,
}

impl App {
    /// A builder with the default configuration (128 Hz, seed 0).
    pub fn builder() -> AppBuilder {
        AppBuilder::new()
    }

    /// Assembles a built app (called by [`AppBuilder::build`]); the events of the startup
    /// functions belong to tick 0.
    pub(crate) fn new(
        world: World,
        schedule: Schedule,
        restore_hooks: Vec<(String, RestoreFn)>,
        hooks: GameHooks,
        seed: u64,
        fixed_step: FixedStep,
    ) -> Self {
        Self {
            world,
            schedule,
            restore_hooks,
            hooks,
            seed,
            fixed_step,
            extract: false,
            running: None,
            events_mark: 0,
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

    /// Names of the restore hooks ([`AppBuilder::add_restore`]), in the order they run.
    pub fn restore_hooks(&self) -> Vec<&str> {
        self.restore_hooks
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// The game's hooks for the runners ([`AppBuilder::hooks_mut`], ADR-0176).
    pub fn hooks(&self) -> &GameHooks {
        &self.hooks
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

    /// Replaces the simulated state with `snapshot` (ADR-0092, ADR-0097): the world is
    /// restored, the next tick is the snapshot's `SimTime.tick` (the state at tick N continues
    /// with tick N + 1) and the seed is the snapshot's; then the restore hooks
    /// ([`AppBuilder::add_restore`]) rebuild, in order, the state the snapshot does not hold
    /// (the engine's subsystems register one for the physics world, ADR-0140). The snapshot
    /// must come from an app with the same registrations and tick rate; in a game's app it
    /// must also hold the `LookSettings` the input systems read every tick, and while the app
    /// replays a recording they must turn the view like the recording's (ADR-0051, ADR-0140).
    /// On error nothing changes.
    ///
    /// # Panics
    ///
    /// If a restore hook changes the simulated state (the state hash), records commands or
    /// sends events: the restored app would no longer continue like the original (its
    /// commands are discarded first). The app is then unusable.
    pub fn restore(&mut self, snapshot: &Snapshot) -> Result<(), RestoreError> {
        let time = snapshot
            .resources
            .get(SimTime::NAME)
            .ok_or(RestoreError::MissingResource {
                resource: SimTime::NAME,
            })?;
        if !snapshot.resources.contains_key(WorldRng::NAME) {
            return Err(RestoreError::MissingResource {
                resource: WorldRng::NAME,
            });
        }
        // An unreadable `SimTime` is reported by `World::restore` below.
        let rate = time.get("rate").and_then(serde_json::Value::as_u64);
        let app = u64::from(self.tick_rate().hz());
        if let Some(rate) = rate
            && rate != app
        {
            return Err(RestoreError::TickRate {
                snapshot: rate,
                app,
            });
        }
        crate::engine::check_snapshot(&self.world, snapshot)?;
        self.world.restore(snapshot)?;
        self.events_mark = snapshot.next_event_seq;
        self.seed = self.world.resource::<WorldRng>().seed();
        self.run_restore_hooks();
        Ok(())
    }

    /// Runs the restore hooks in order, checking after each one that the simulated state is
    /// the restored one (see [`App::restore`]).
    fn run_restore_hooks(&mut self) {
        if self.restore_hooks.is_empty() {
            return;
        }
        // The event counter is part of the hash, so an event sent by a hook changes it too.
        let restored = self.world.state_hash().ok();
        for (name, hook) in &mut self.restore_hooks {
            hook(&mut self.world);
            let commands = self.world.commands().len();
            if commands > 0 {
                self.world.commands().clear();
                panic!(
                    "restore hook `{name}` recorded {commands} command(s): restore hooks rebuild \
                     state outside the snapshot and must not change the simulated state \
                     (ADR-0097)"
                );
            }
            if self.world.state_hash().ok() != restored {
                panic!(
                    "restore hook `{name}` changed the simulated state (registered components \
                     or resources, or the event counter): restore hooks rebuild state outside \
                     the snapshot only (ADR-0097)"
                );
            }
        }
    }

    /// The system that was running when a tick panicked, if any.
    pub fn interrupted_system(&self) -> Option<&SystemInfo> {
        let index = self.running?;
        self.schedule.entries().get(index).map(|entry| &entry.info)
    }

    /// Runs one tick: drops the events of the previous tick (those sent since, e.g. by tools,
    /// belong to this one) and empties `DebugLines`, whose producers only append (ADR-0042),
    /// runs the phases in order (`apply_commands` in `Commands`, `Extract` only if enabled)
    /// and advances `SimTime`.
    ///
    /// # Panics
    ///
    /// If a system panics, if an `Extract` system records commands or sends events (they
    /// would change the simulated state only when rendering, ADR-0007; its commands are
    /// discarded first), or if `SimTime` was removed. The app is then unusable.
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
        self.world.clear_events_before(self.events_mark);
        if let Some(mut lines) = self.world.get_resource_mut::<DebugLines>() {
            lines.clear();
        }
        let mut commands = CommandReport::default();
        for (index, entry) in self.schedule.entries_mut().iter_mut().enumerate() {
            let extract = entry.info.phase == Phase::Extract;
            if extract && !self.extract {
                continue;
            }
            self.running = Some(index);
            let span =
                tracing::debug_span!("system", tick = tick.0, system = entry.info.name.as_str());
            let _in_system = span.enter();
            let start = profile.is_some().then(Instant::now);
            let events_before = self.world.event_seq();
            match &mut entry.run {
                Run::System(system) => system(&mut self.world),
                Run::ApplyCommands => commands = self.world.apply_commands(),
            }
            if let (Some(profile), Some(start)) = (profile.as_deref_mut(), start) {
                profile.systems[index] = Some(start.elapsed());
            }
            if extract {
                reject_state_changes(&mut self.world, &entry.info.name, events_before);
            }
        }
        self.running = None;
        self.world.resource_mut::<SimTime>().advance();
        self.events_mark = self.world.event_seq();
        if let (Some(profile), Some(started)) = (profile, started) {
            profile.total = started.elapsed();
        }
        TickReport { tick, commands }
    }
}

/// Panics if the `Extract` system `system` recorded commands or sent events (discarding the
/// commands first): `Extract` only copies data for the renderer and must never change the
/// simulated state, or a run with rendering would diverge from the same run headless
/// (ADR-0007, ADR-0013).
fn reject_state_changes(world: &mut World, system: &str, events_before: u64) {
    let commands = world.commands().len();
    let events = world.event_seq() - events_before;
    if commands == 0 && events == 0 {
        return;
    }
    world.commands().clear();
    let mut changes = Vec::new();
    if commands > 0 {
        changes.push(format!("recorded {commands} command(s)"));
    }
    if events > 0 {
        changes.push(format!("sent {events} event(s)"));
    }
    panic!(
        "Extract system `{system}` {}: Extract must not change the simulated state \
         (ADR-0007); do it in a simulation phase (Input to PostUpdate)",
        changes.join(" and ")
    );
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("world", &self.world)
            .field("systems", &self.systems())
            .field("restore_hooks", &self.restore_hooks())
            .field("seed", &self.seed)
            .field("tick_rate", &self.tick_rate())
            .field("extract", &self.extract)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ferro_core::math::Vec3;
    use ferro_core::{DebugLines, SimTime, Tick};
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
    fn events_sent_between_ticks_belong_to_the_next_tick() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_by_reader = Arc::clone(&seen);
        let mut builder = App::builder();
        builder
            .register_event::<Ping>()
            .add_startup("hello", |world| {
                world.send_event(Ping(100));
                Ok(())
            })
            .add_system(Phase::Gameplay, "reader", move |world| {
                let pings: Vec<u64> = world.events::<Ping>().iter().map(|p| p.0).collect();
                seen_by_reader.lock().expect("seen").push(pings);
            });
        let mut app = builder.build().expect("build");
        app.tick();
        app.world().send_event(Ping(200)); // a tool, between two ticks
        app.tick();
        assert_eq!(app.world().event_records().expect("records").len(), 1);
        app.tick();
        assert_eq!(
            *seen.lock().expect("seen"),
            [vec![100], vec![200], vec![]],
            "each event is seen in exactly one tick"
        );
    }

    /// Runs one tick of `app` that must panic, and returns the panic message.
    fn panicking_tick(app: &mut App) -> String {
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.tick()))
            .expect_err("the tick panics");
        payload
            .downcast_ref::<String>()
            .cloned()
            .expect("a formatted panic message")
    }

    #[test]
    fn extract_systems_cannot_record_commands() {
        let mut builder = App::builder();
        builder
            .register::<Counter>()
            .add_system(Phase::Extract, "leaky", |world| {
                world.commands().spawn(Counter(7));
            });
        let mut app = builder.build().expect("build");
        app.tick();
        app.set_extract(true);
        let message = panicking_tick(&mut app);
        assert!(
            message.starts_with("Extract system `leaky` recorded 1 command(s): Extract must not"),
            "{message}"
        );
        assert_eq!(
            app.interrupted_system().map(|s| s.name.as_str()),
            Some("leaky")
        );
        assert!(
            app.world().commands().is_empty(),
            "the commands are discarded"
        );
        assert_eq!(app.world().component_count::<Counter>(), 0);
    }

    #[test]
    fn extract_systems_cannot_send_events() {
        let mut builder = App::builder();
        builder
            .register_event::<Ping>()
            .add_system(Phase::Extract, "noisy", |world| world.send_event(Ping(1)));
        let mut app = builder.build().expect("build");
        app.set_extract(true);
        let message = panicking_tick(&mut app);
        assert!(
            message.starts_with("Extract system `noisy` sent 1 event(s)"),
            "{message}"
        );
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
    fn debug_lines_hold_the_lines_of_the_last_tick_only() {
        let mut builder = App::builder();
        builder.insert_resource(DebugLines::default()).add_system(
            Phase::Extract,
            "draw",
            |world| {
                let tick = world.resource::<SimTime>().tick.0 as f32;
                world.resource_mut::<DebugLines>().line(
                    Vec3::ZERO,
                    Vec3::new(tick, 0.0, 0.0),
                    [1.0; 4],
                );
            },
        );
        let mut app = builder.build().expect("build");
        app.set_extract(true);
        for _ in 0..5 {
            app.tick();
        }
        let lines = app.world().resource::<DebugLines>().lines().to_vec();
        assert_eq!(lines.len(), 1, "emptied at the start of every tick");
        assert_eq!(lines[0].end.x, 4.0, "the line of the last tick");
    }

    #[test]
    fn app_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<App>();
    }

    /// State outside the snapshot, rebuilt from the components by a restore hook.
    #[derive(ferro_ecs::Resource, Debug)]
    struct Cache(u32);

    fn rebuild_cache(world: &mut World) {
        let total = world
            .query::<&Counter>()
            .iter()
            .map(|(_, counter)| counter.0)
            .sum();
        world.insert_resource(Cache(total));
    }

    /// An app with one `Counter(3)` and the restore hook `hook` called `name`.
    fn app_with_hook(name: &str, hook: impl FnMut(&mut World) + Send + 'static) -> App {
        let mut builder = App::builder();
        builder
            .register::<Counter>()
            .add_startup("spawn", |world| {
                world.spawn((Name::new("counter"), Counter(3)))?;
                Ok(())
            })
            .add_restore(name, hook);
        builder.build().expect("build")
    }

    #[test]
    fn restore_hooks_rebuild_state_outside_the_snapshot_in_order() {
        let log = Log::default();
        let seen = Arc::clone(&log);
        let mut app = app_with_hook("rebuild_cache", rebuild_cache);
        let mut builder = App::builder();
        builder
            .register::<Counter>()
            .add_restore("rebuild_cache", rebuild_cache)
            .add_restore("after", move |world: &mut World| {
                let cache = world.resource::<Cache>().0;
                seen.lock().expect("log").push(format!("after: {cache}"));
            });
        let mut ordered = builder.build().expect("build");
        assert_eq!(ordered.restore_hooks(), ["rebuild_cache", "after"]);
        assert_eq!(app.restore_hooks(), ["rebuild_cache"]);
        assert!(
            app.world().get_resource::<Cache>().is_none(),
            "hooks run only on restore"
        );

        let mut snapshot = app.world().snapshot().expect("snapshot");
        snapshot.entities[0]
            .components
            .insert("Counter".to_owned(), serde_json::json!(5));
        app.restore(&snapshot).expect("restore");
        assert_eq!(
            app.world().resource::<Cache>().0,
            5,
            "rebuilt from the snapshot"
        );
        assert_eq!(
            app.world().snapshot().expect("snapshot"),
            snapshot,
            "the simulated state is the snapshot's"
        );
        ordered.restore(&snapshot).expect("restore");
        assert_eq!(
            *log.lock().expect("log"),
            ["after: 5"],
            "after rebuild_cache"
        );

        // A failed restore runs no hook.
        let mut foreign = snapshot.clone();
        foreign.resources.remove("WorldRng");
        assert!(ordered.restore(&foreign).is_err());
        assert_eq!(log.lock().expect("log").len(), 1);
    }

    /// Runs `restore` on `app`, which must panic, and returns the panic message.
    fn panicking_restore(app: &mut App) -> String {
        let snapshot = app.world().snapshot().expect("snapshot");
        let payload =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.restore(&snapshot)))
                .expect_err("the restore panics");
        payload
            .downcast_ref::<String>()
            .cloned()
            .expect("a formatted panic message")
    }

    #[test]
    fn restore_hooks_must_not_change_the_simulated_state() {
        let mut writer = app_with_hook("bump", |world: &mut World| {
            for (_, counter) in &mut world.query::<&mut Counter>() {
                counter.0 += 1;
            }
        });
        let message = panicking_restore(&mut writer);
        assert!(
            message.starts_with("restore hook `bump` changed the simulated state"),
            "{message}"
        );

        let mut sender = app_with_hook("hello", |world: &mut World| {
            world.send_event(Spawned {
                entity: ferro_ecs::Entity::from_raw(0, 0),
            });
        });
        let message = panicking_restore(&mut sender);
        assert!(
            message.starts_with("restore hook `hello` changed the simulated state"),
            "an event moves the event counter: {message}"
        );

        let mut commander = app_with_hook("spawner", |world: &mut World| {
            world.commands().spawn(Counter(1));
        });
        let message = panicking_restore(&mut commander);
        assert!(
            message.starts_with("restore hook `spawner` recorded 1 command(s)"),
            "{message}"
        );
        assert!(
            commander.world().commands().is_empty(),
            "the commands are discarded"
        );
    }
}
