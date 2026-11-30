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
//! - A [`Game`] (name, content folder, setup) builds apps from its scene files
//!   ([`Game::scene_app`]: the scene is loaded and checked by `ferro_scene` first, its seed
//!   applied unless `--seed` is given, its entities spawned at startup); the engine's content
//!   types and the `propagate_transforms` system come before the game's setup (ADR-0097).
//! - [`App::restore`] continues from a snapshot with the same per-tick hashes as the original
//!   run; [`ContentWatcher`] and [`ReloadPlan`] are hot reload (ADR-0098).
//! - [`engine`] wires physics, input and audio into every game's app (ADR-0140): their types
//!   and systems in a documented order, the input-to-physics bridge, the input source and the
//!   audio backend of [`EngineOptions`] ([`Game::scene_app_with`]), and [`event_lines`], the
//!   event log of a tick with its sound lines.
//! - [`gameplay`] is the engine gameplay the games share: sub-tick hitscan shots tested against
//!   the hitboxes where the screen showed them, with a pose history and the `Shot` event
//!   (ADR-0009, ADR-0120), and the eye of the FPS controller (ADR-0121).
//! - [`render`] draws the world: the extract to the renderer's scene (camera, meshes,
//!   materials, interpolation, GPU cache and its invalidation, ADR-0110; local lights, the
//!   procedural sky and the sky image, the style's look and the highlights, ADR-0113) and the
//!   offscreen captures of `ferro render`, `ferro shot` and `ferro sheet` (ADR-0111).
//! - [`session`] is a game played in a window, without the window (ADR-0112): live input with
//!   sub-tick event times, the fixed step with pauses, the HUD and the menus, the player's
//!   settings, recording, the run files ([`RunRecorder`]) and hot reload, all driven by the
//!   caller's clock; `window` (feature `window`) opens the winit window of `ferro run`
//!   around it.
//! - [`live`] is the live protocol of a session (ADR-0210): JSON-RPC 2.0 on `127.0.0.1` with a
//!   per-run token in `live.json`, served by the session between two ticks; [`assign`] is the
//!   `--set` syntax that its `state.set` shares with the CLI.
//! - [`hooks`] are what a game gives the runners besides its systems (ADR-0176): its live
//!   settings, its HUD values, the end of its sessions with the files to write, and what its
//!   start menu chooses; the game's setup registers them on the builder.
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
pub mod assign;
mod builder;
#[doc(hidden)]
pub mod demo;
pub mod engine;
mod fixed_step;
mod game;
pub mod gameplay;
mod headless;
pub mod hooks;
mod issue;
pub mod live;
pub mod output;
mod phase;
mod recorder;
pub mod render;
mod scene;
mod schedule;
pub mod session;
mod watch;
#[cfg(feature = "window")]
pub mod window;

pub use app::{App, RestoreError, TickProfile, TickReport};
pub use builder::{AppBuilder, BuildError, SetupError};
pub use engine::{AudioOutput, EngineError, EngineInput, EngineOptions, Replay, event_lines};
pub use fixed_step::{FixedStep, FrameSteps};
pub use game::{Game, PROPAGATE_TRANSFORMS, SceneApp, SceneAppError, SceneId, add_scene_content};
pub use headless::{
    HeadlessRun, IssueKind, RunIssue, RunOptions, RunReport, SystemSummary, run_headless,
};
pub use hooks::{GameFile, GameHooks, GameOutputError, LiveSettings, OutputReason};
pub use output::{EventLine, FrameLine, MetricsEntry, MetricsLine, OutputError, TickHash};
pub use phase::{Phase, UnknownPhase};
pub use recorder::RunRecorder;
pub use scene::{BUILTIN_PREFIX, BuiltinScene, find_builtin};
pub use schedule::{APPLY_COMMANDS, SystemInfo};
pub use watch::{ContentWatcher, ReloadPlan, WatchError};
