//! Game loop: fixed-tick simulation, system scheduling, windowed or headless runners.
//!
//! Layer 5 of the engine (ADR-0005), following design §4 and ADR-0013:
//!
//! - [`App::builder`] collects registrations, resources, the tick rate (default 128 Hz), the
//!   seed, systems (`fn(&mut World)` with a unique name and a [`Phase`]) and startup
//!   functions; [`AppBuilder::build`] reports every setup error at once.
//! - [`App::tick`] runs one tick: events cleared, phases in fixed order (systems in declared
//!   order), the command buffer applied in [`Phase::Commands`], [`Phase::Extract`] only when
//!   rendering, then `SimTime` advances. Nothing is inferred and everything is single-thread.
//! - [`FixedStep`] is the pure fixed-step logic of a real-time loop: accumulator, catch-up
//!   limit, interpolation factor.
//! - [`run_headless`] runs exactly N ticks at full speed and writes `run.json`,
//!   `events.jsonl`, `metrics.jsonl` and `hashes.jsonl` (design §9, ADR-0014);
//!   [`HeadlessRun`] does the same one tick at a time, for callers that act between ticks.
//! - [`BuiltinScene`]s are scenes written in code, run by `ferro sim builtin:<name>`; the
//!   engine's own demos (test material, not game code) live in the hidden `demo` module.
//!
//! ```
//! use ferro_app::{App, Phase, RunOptions, run_headless};
//! use ferro_ecs::World;
//!
//! fn gravity(world: &mut World) {
//!     let _dt = world.resource::<ferro_core::SimTime>().dt();
//! }
//!
//! let mut builder = App::builder();
//! builder.seed(7).add_system(Phase::Physics, "gravity", gravity);
//! let mut app = builder.build()?;
//! let report = run_headless(&mut app, &RunOptions { ticks: 128, ..RunOptions::default() })?;
//! assert!(report.completed);
//! assert_eq!(app.current_tick().0, 128);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod app;
mod builder;
#[doc(hidden)]
pub mod demo;
mod fixed_step;
mod headless;
pub mod output;
mod phase;
mod scene;
mod schedule;

pub use app::{App, TickProfile, TickReport};
pub use builder::{AppBuilder, BuildError, SetupError};
pub use fixed_step::{FixedStep, FrameSteps};
pub use headless::{
    HeadlessRun, IssueKind, RunIssue, RunOptions, RunReport, SystemSummary, run_headless,
};
pub use output::{EventLine, MetricsLine, OutputError, TickHash};
pub use phase::Phase;
pub use scene::{BUILTIN_PREFIX, BuiltinScene, find_builtin};
pub use schedule::{APPLY_COMMANDS, SystemInfo};
