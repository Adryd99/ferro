//! Testing toolkit: scenarios, assertions, golden images and determinism checks.
//!
//! Layer 6 of the engine (ADR-0005); any crate may use it as a dev-dependency. The building
//! blocks here need no running app:
//!
//! - [`compare`]: perceptual image comparison (CIE76 ΔE) with a diff image;
//! - [`golden`]: golden-image layout, environment gate, bless and reports (ADR-0008, ADR-0070),
//!   and the manifest of `ferro golden` (ADR-0201);
//! - [`expr`]: assertion expressions over JSON component data (ADR-0071);
//! - [`scenario`]: the scenario format and the evaluation of its expectations (ADR-0072);
//! - [`determinism`]: comparison of per-tick state hashes of two runs;
//! - [`sheet`]: labeled contact sheets drawn with a built-in bitmap font;
//! - [`image_io`]: PNG reading and writing with the path in every error.
//!
//! [`runner`] runs a scenario on a game's app (`ferro_app`) with its input (a recording or a
//! script), takes its screenshots with the runtime's offscreen capture when asked, compares
//! them with their golden references and evaluates it (ADR-0160, ADR-0162, ADR-0200).
//! [`bench`] measures a scene the same way: CPU per tick and system, GPU per pass, frame
//! counters, and the comparison with a baseline of the same adapter (ADR-0203).

pub mod bench;
pub mod compare;
pub mod determinism;
pub mod expr;
pub mod golden;
pub mod image_io;
pub mod runner;
pub mod scenario;
pub mod sheet;

/// The RGBA8 image type used throughout the kit (re-exported from `image`).
pub use image::{Rgba, RgbaImage};

pub use compare::{ImageComparison, ImageTolerance, compare_images};
pub use determinism::{DeterminismReport, compare_hashes};
pub use expr::Expr;
pub use golden::{GoldenContext, GoldenId, GoldenReport, GoldenSettings, GoldenStatus};
pub use runner::{RunnerError, RunnerOptions, ScenarioResult, ScenarioRun};
pub use scenario::{RunRecord, Scenario, ScenarioReport, evaluate};
pub use sheet::{SheetCell, SheetOptions, contact_sheet};
