//! Golden images (design §9, ADR-0008, ADR-0070): reference layout, environment gate,
//! comparison, bless and reports; [`manifest`] is what `ferro golden` renders (ADR-0201), and
//! the screenshots of scenarios have their references under `golden/scenario-<name>/`
//! ([`scenario_scene`], ADR-0200).
//!
//! A golden test asks the [`GoldenContext`] whether this machine can compare goldens, renders
//! only if so, and asserts the report:
//!
//! ```no_run
//! # use ferro_testkit::golden::{AdapterIdentity, GoldenContext, GoldenId, GoldenSettings};
//! # use ferro_testkit::compare::ImageTolerance;
//! # fn adapter() -> AdapterIdentity { unimplemented!() }
//! # fn render() -> image::RgbaImage { unimplemented!() }
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let settings = GoldenSettings::from_env()?;
//! let golden = GoldenContext::new("content", settings, &adapter());
//! let id = GoldenId::new("style_reference", "main", 12)?;
//! let report = if golden.should_render() {
//!     golden.check(&id, &render(), &ImageTolerance::default())?
//! } else {
//!     golden.skipped(&id)? // `failed` instead when blessing or with FERRO_GOLDEN_REQUIRE=1
//! };
//! report.assert_ok();
//! # Ok(())
//! # }
//! ```

mod check;
pub mod gate;
mod layout;
pub mod manifest;

use std::path::PathBuf;

use thiserror::Error;

use crate::compare::CompareError;
use crate::image_io::ImageIoError;

pub use check::{GoldenContext, GoldenReport, GoldenStatus, GoldenSummary};
pub use gate::{AdapterIdentity, GateDecision, GoldenEnvironment};
pub use layout::{
    GOLDEN_DIR, GoldenId, OUTPUT_DIR, OutputFile, SCENARIO_PREFIX, default_output_root,
    discover_references, find_target_dir, scenario_scene, scene_name, target_dir,
};
pub use manifest::{GoldenManifest, MANIFEST_FILE, SceneCase};

/// Environment variable that makes golden checks write new references.
pub const BLESS_VAR: &str = "FERRO_GOLDEN_BLESS";
/// Environment variable that compares goldens on a non-canonical adapter.
pub const FORCE_VAR: &str = "FERRO_GOLDEN_FORCE";
/// Environment variable that turns skipped goldens into failures (CI golden job).
pub const REQUIRE_VAR: &str = "FERRO_GOLDEN_REQUIRE";
/// llvmpipe CPU-caps override required by the canonical environment.
pub const CPU_CAPS_VAR: &str = "GALLIUM_OVERRIDE_CPU_CAPS";

/// A golden check that could not be carried out (as opposed to one that failed).
#[derive(Debug, Error)]
pub enum GoldenError {
    /// A scene or camera name cannot be used as a file name.
    #[error("invalid {what} name `{name}`: use only letters, digits, `_` and `-`")]
    InvalidName {
        /// `scene` or `camera`.
        what: &'static str,
        /// The rejected name.
        name: String,
    },
    /// A file in the golden folder is not named `<camera>_<tick>.png`.
    #[error("golden reference `{}` is not named `<camera>_<tick>.png`", path.display())]
    BadReferenceName {
        /// The misnamed file.
        path: PathBuf,
    },
    /// A PNG lies directly in the golden folder instead of a scene folder.
    #[error(
        "golden reference `{}` is not in a scene folder: references go in \
         `golden/<scene>/<camera>_<tick>.png`",
        path.display()
    )]
    MisplacedReference {
        /// The misplaced file.
        path: PathBuf,
    },
    /// A `FERRO_GOLDEN_*` variable has a value that is neither on nor off.
    #[error("{name}=`{value}` is not valid: use 1 (or true) to enable, 0 (or false) to disable")]
    InvalidEnv {
        /// Variable name.
        name: &'static str,
        /// Its value.
        value: String,
    },
    /// A folder could not be listed or a stale output not removed.
    #[error("cannot access `{}`", path.display())]
    Io {
        /// The folder or file.
        path: PathBuf,
        /// I/O error.
        #[source]
        source: std::io::Error,
    },
    /// An image could not be read or written.
    #[error(transparent)]
    Image(#[from] ImageIoError),
    /// The report could not be written.
    #[error("cannot write golden report `{}`", path.display())]
    Report {
        /// The report file.
        path: PathBuf,
        /// Serialization or I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The tolerance is out of range.
    #[error(transparent)]
    Tolerance(#[from] CompareError),
}

/// How golden checks behave; read once per test from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenSettings {
    /// Where renders, diffs and reports go (`target/golden-output`).
    pub output_root: PathBuf,
    /// `FERRO_GOLDEN_BLESS=1`: write new references (canonical environment only).
    pub bless: bool,
    /// `FERRO_GOLDEN_FORCE=1`: compare on a non-canonical adapter.
    pub force: bool,
    /// `FERRO_GOLDEN_REQUIRE=1`: a skipped golden is a failure.
    pub require: bool,
    /// Value of `GALLIUM_OVERRIDE_CPU_CAPS`, checked by the gate.
    pub cpu_caps: Option<String>,
}

impl GoldenSettings {
    /// Plain comparison into `output_root`: no bless, no force, skips allowed.
    pub fn new(output_root: impl Into<PathBuf>) -> Self {
        Self {
            output_root: output_root.into(),
            bless: false,
            force: false,
            require: false,
            cpu_caps: None,
        }
    }

    /// Reads the `FERRO_GOLDEN_*` variables and `GALLIUM_OVERRIDE_CPU_CAPS`; outputs go to
    /// [`default_output_root`].
    pub fn from_env() -> Result<Self, GoldenError> {
        Self::from_vars(default_output_root(), |name| std::env::var(name).ok())
    }

    /// Like [`Self::from_env`] with variables from `var` (testable without touching the
    /// process environment).
    pub fn from_vars(
        output_root: impl Into<PathBuf>,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, GoldenError> {
        let flag = |name: &'static str| parse_flag(name, var(name));
        Ok(Self {
            output_root: output_root.into(),
            bless: flag(BLESS_VAR)?,
            force: flag(FORCE_VAR)?,
            require: flag(REQUIRE_VAR)?,
            cpu_caps: var(CPU_CAPS_VAR).filter(|caps| !caps.trim().is_empty()),
        })
    }

    /// The gate decision for `adapter` against the canonical environment.
    pub fn gate(&self, adapter: &AdapterIdentity) -> GateDecision {
        gate::decide(
            adapter,
            self.cpu_caps.as_deref(),
            self.force,
            &GoldenEnvironment::canonical(),
        )
    }
}

fn parse_flag(name: &'static str, value: Option<String>) -> Result<bool, GoldenError> {
    let Some(value) = value else {
        return Ok(false);
    };
    match value.trim() {
        "" | "0" => Ok(false),
        "1" => Ok(true),
        v if v.eq_ignore_ascii_case("false") => Ok(false),
        v if v.eq_ignore_ascii_case("true") => Ok(true),
        _ => Err(GoldenError::InvalidEnv { name, value }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{GoldenError, GoldenSettings};

    fn settings(vars: &[(&str, &str)]) -> Result<GoldenSettings, GoldenError> {
        let vars: BTreeMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        GoldenSettings::from_vars("out", |name| vars.get(name).cloned())
    }

    #[test]
    fn flags_default_to_off() {
        let s = settings(&[]).expect("valid");
        assert_eq!(s, GoldenSettings::new("out"));
    }

    #[test]
    fn flags_are_read_strictly() {
        let s = settings(&[
            ("FERRO_GOLDEN_BLESS", "1"),
            ("FERRO_GOLDEN_FORCE", "true"),
            ("FERRO_GOLDEN_REQUIRE", "0"),
            ("GALLIUM_OVERRIDE_CPU_CAPS", "avx"),
        ])
        .expect("valid");
        assert!(s.bless && s.force && !s.require);
        assert_eq!(s.cpu_caps.as_deref(), Some("avx"));
        assert!(
            !settings(&[("FERRO_GOLDEN_BLESS", "")])
                .expect("empty")
                .bless
        );
        let err = settings(&[("FERRO_GOLDEN_BLESS", "yes")]).expect_err("invalid");
        assert_eq!(
            err.to_string(),
            "FERRO_GOLDEN_BLESS=`yes` is not valid: use 1 (or true) to enable, 0 (or false) to \
             disable"
        );
    }
}
