//! Whether golden images can be compared on this machine (ADR-0008, ADR-0070).
//!
//! Goldens are canonical only on Linux + lavapipe with a pinned Mesa: any other adapter
//! renders different pixels, so its goldens are *skipped* (never reported as passed) unless
//! `FERRO_GOLDEN_FORCE=1`. The decision is a pure function of the adapter strings reported
//! by wgpu and of the llvmpipe CPU-caps override, so it is tested without a GPU.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Identity of the GPU adapter, copied from wgpu's `AdapterInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AdapterIdentity {
    /// `AdapterInfo::name`, e.g. `llvmpipe (LLVM 20.1.2, 256 bits)`.
    pub name: String,
    /// `AdapterInfo::driver`, e.g. `llvmpipe`.
    pub driver: String,
    /// `AdapterInfo::driver_info`, e.g. `Mesa 25.2.8-0ubuntu0.24.04.5 (LLVM 20.1.2)`.
    pub driver_info: String,
    /// `AdapterInfo::backend.to_str()`, e.g. `vulkan`.
    pub backend: String,
}

impl AdapterIdentity {
    /// The identity of the adapter a renderer runs on.
    pub fn of(info: &ferro_render::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
            backend: info.backend.name().to_owned(),
        }
    }
}

/// The environment golden images are canonical in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GoldenEnvironment {
    /// wgpu backend name.
    pub backend: String,
    /// Vulkan driver name.
    pub driver: String,
    /// Mesa version as printed in the driver info.
    pub mesa_version: String,
    /// LLVM version llvmpipe was built with.
    pub llvm_version: String,
    /// llvmpipe vector width (`LP_NATIVE_VECTOR_WIDTH`), shown in the adapter name.
    pub vector_bits: u32,
    /// Required value of `GALLIUM_OVERRIDE_CPU_CAPS`.
    pub cpu_caps: String,
}

impl GoldenEnvironment {
    /// The pinned environment of ADR-0008 (CI container and WSL Ubuntu 24.04). Bump it together
    /// with `MESA_VERSION` and the container digest of the CI golden job.
    pub fn canonical() -> Self {
        Self {
            backend: "vulkan".to_owned(),
            driver: "llvmpipe".to_owned(),
            mesa_version: "25.2.8-0ubuntu0.24.04.5".to_owned(),
            llvm_version: "20.1.2".to_owned(),
            vector_bits: 256,
            cpu_caps: "avx".to_owned(),
        }
    }
}

/// Whether golden comparisons run, as written in golden reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum GateDecision {
    /// Canonical environment: compare (and bless if asked).
    Run,
    /// Not canonical, but `FERRO_GOLDEN_FORCE=1`: compare anyway, never bless.
    Forced {
        /// How this environment differs from the canonical one.
        mismatches: Vec<String>,
    },
    /// Not canonical: goldens are skipped.
    Skip {
        /// How this environment differs from the canonical one.
        mismatches: Vec<String>,
    },
}

impl GateDecision {
    /// True when images should be rendered and compared.
    pub fn runs(&self) -> bool {
        !matches!(self, Self::Skip { .. })
    }

    /// True only in the canonical environment (the only one allowed to bless).
    pub fn is_canonical(&self) -> bool {
        matches!(self, Self::Run)
    }

    /// Differences from the canonical environment (empty when canonical).
    pub fn mismatches(&self) -> &[String] {
        match self {
            Self::Run => &[],
            Self::Forced { mismatches } | Self::Skip { mismatches } => mismatches,
        }
    }
}

/// Decides whether goldens run for `adapter`, given the value of `GALLIUM_OVERRIDE_CPU_CAPS`
/// and `FERRO_GOLDEN_FORCE`.
pub fn decide(
    adapter: &AdapterIdentity,
    cpu_caps: Option<&str>,
    force: bool,
    canonical: &GoldenEnvironment,
) -> GateDecision {
    let mismatches = environment_mismatches(adapter, cpu_caps, canonical);
    match (mismatches.is_empty(), force) {
        (true, _) => GateDecision::Run,
        (false, true) => GateDecision::Forced { mismatches },
        (false, false) => GateDecision::Skip { mismatches },
    }
}

/// Every way `adapter` and `cpu_caps` differ from `canonical`, in a fixed order.
pub fn environment_mismatches(
    adapter: &AdapterIdentity,
    cpu_caps: Option<&str>,
    canonical: &GoldenEnvironment,
) -> Vec<String> {
    let mut mismatches = Vec::new();
    if !adapter.backend.eq_ignore_ascii_case(&canonical.backend) {
        mismatches.push(format!(
            "backend `{}`, expected `{}`",
            adapter.backend, canonical.backend
        ));
    }
    let is_driver = adapter.driver.eq_ignore_ascii_case(&canonical.driver)
        || adapter
            .name
            .to_ascii_lowercase()
            .starts_with(&canonical.driver.to_ascii_lowercase());
    if !is_driver {
        mismatches.push(format!(
            "adapter `{}` (driver `{}`) is not `{}` (lavapipe)",
            adapter.name, adapter.driver, canonical.driver
        ));
        return mismatches; // Versions of another driver say nothing useful.
    }
    match mesa_version(&adapter.driver_info) {
        Some(found) if found == canonical.mesa_version => {}
        Some(found) => mismatches.push(format!(
            "Mesa `{found}`, expected `{}`",
            canonical.mesa_version
        )),
        None => mismatches.push(format!(
            "no Mesa version in driver info `{}`, expected `Mesa {}`",
            adapter.driver_info, canonical.mesa_version
        )),
    }
    let llvm = llvm_version(&adapter.driver_info).or_else(|| llvm_version(&adapter.name));
    match llvm {
        Some(found) if found == canonical.llvm_version => {}
        Some(found) => mismatches.push(format!(
            "LLVM `{found}`, expected `{}`",
            canonical.llvm_version
        )),
        None => mismatches.push(format!(
            "no LLVM version in `{}`, expected `LLVM {}`",
            adapter.name, canonical.llvm_version
        )),
    }
    match vector_bits(&adapter.name) {
        Some(bits) if bits == canonical.vector_bits => {}
        found => mismatches.push(format!(
            "vector width {} in `{}`, expected {} bits (set LP_NATIVE_VECTOR_WIDTH={})",
            found.map_or_else(|| "unknown".to_owned(), |b| format!("{b} bits")),
            adapter.name,
            canonical.vector_bits,
            canonical.vector_bits
        )),
    }
    match cpu_caps {
        Some(caps) if caps == canonical.cpu_caps => {}
        Some(caps) => mismatches.push(format!(
            "GALLIUM_OVERRIDE_CPU_CAPS=`{caps}`, expected `{}`",
            canonical.cpu_caps
        )),
        None => mismatches.push(format!(
            "GALLIUM_OVERRIDE_CPU_CAPS is not set, expected `{}`",
            canonical.cpu_caps
        )),
    }
    mismatches
}

/// The token after `Mesa ` (e.g. `25.2.8-0ubuntu0.24.04.5`).
fn mesa_version(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once("Mesa ")?;
    rest.split_whitespace().next()
}

/// The dotted number after `LLVM ` (e.g. `20.1.2`).
fn llvm_version(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once("LLVM ")?;
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let version = &rest[..end];
    (!version.is_empty()).then_some(version)
}

/// The `N` of `N bits` in an llvmpipe adapter name.
fn vector_bits(name: &str) -> Option<u32> {
    let (before, _) = name.split_once(" bits")?;
    let digits = before.rsplit(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{AdapterIdentity, GateDecision, GoldenEnvironment, decide};

    fn lavapipe() -> AdapterIdentity {
        AdapterIdentity {
            name: "llvmpipe (LLVM 20.1.2, 256 bits)".to_owned(),
            driver: "llvmpipe".to_owned(),
            driver_info: "Mesa 25.2.8-0ubuntu0.24.04.5 (LLVM 20.1.2)".to_owned(),
            backend: "vulkan".to_owned(),
        }
    }

    fn gate(adapter: &AdapterIdentity, caps: Option<&str>, force: bool) -> GateDecision {
        decide(adapter, caps, force, &GoldenEnvironment::canonical())
    }

    #[test]
    fn canonical_lavapipe_runs() {
        let decision = gate(&lavapipe(), Some("avx"), false);
        assert_eq!(decision, GateDecision::Run);
        assert!(decision.runs() && decision.is_canonical());
        assert!(decision.mismatches().is_empty());
    }

    #[test]
    fn a_real_gpu_is_skipped_with_the_reason() {
        let gpu = AdapterIdentity {
            name: "NVIDIA GeForce RTX 4090".to_owned(),
            driver: "NVIDIA".to_owned(),
            driver_info: "581.57".to_owned(),
            backend: "vulkan".to_owned(),
        };
        let decision = gate(&gpu, None, false);
        assert!(!decision.runs());
        assert_eq!(
            decision.mismatches(),
            ["adapter `NVIDIA GeForce RTX 4090` (driver `NVIDIA`) is not `llvmpipe` (lavapipe)"]
        );
        let warp = AdapterIdentity {
            name: "Microsoft Basic Render Driver".to_owned(),
            driver: String::new(),
            driver_info: String::new(),
            backend: "dx12".to_owned(),
        };
        let mismatches = gate(&warp, None, false).mismatches().to_vec();
        assert_eq!(mismatches.len(), 2);
        assert_eq!(mismatches[0], "backend `dx12`, expected `vulkan`");
    }

    #[test]
    fn wrong_versions_or_settings_are_each_reported() {
        let mut old = lavapipe();
        old.name = "llvmpipe (LLVM 19.1.1, 128 bits)".to_owned();
        old.driver_info = "Mesa 24.2.8-1ubuntu1~24.04.1 (LLVM 19.1.1)".to_owned();
        let decision = gate(&old, Some("avx2"), false);
        assert_eq!(
            decision.mismatches(),
            [
                "Mesa `24.2.8-1ubuntu1~24.04.1`, expected `25.2.8-0ubuntu0.24.04.5`",
                "LLVM `19.1.1`, expected `20.1.2`",
                "vector width 128 bits in `llvmpipe (LLVM 19.1.1, 128 bits)`, expected 256 bits \
                 (set LP_NATIVE_VECTOR_WIDTH=256)",
                "GALLIUM_OVERRIDE_CPU_CAPS=`avx2`, expected `avx`",
            ]
        );
        let missing_caps = gate(&lavapipe(), None, false);
        assert_eq!(
            missing_caps.mismatches(),
            ["GALLIUM_OVERRIDE_CPU_CAPS is not set, expected `avx`"]
        );
        let mut gl = lavapipe();
        gl.backend = "gl".to_owned();
        gl.driver = String::new();
        gl.driver_info = "4.5 (Core Profile) Mesa 25.2.8-0ubuntu0.24.04.5".to_owned();
        assert_eq!(
            gate(&gl, Some("avx"), false).mismatches(),
            ["backend `gl`, expected `vulkan`"]
        );
    }

    #[test]
    fn force_runs_but_is_not_canonical() {
        let mut old = lavapipe();
        old.driver_info = "Mesa 25.0.7 (LLVM 20.1.2)".to_owned();
        let decision = gate(&old, Some("avx"), true);
        assert!(decision.runs());
        assert!(!decision.is_canonical());
        assert!(matches!(decision, GateDecision::Forced { .. }));
        assert_eq!(gate(&lavapipe(), Some("avx"), true), GateDecision::Run);
    }

    #[test]
    fn decisions_serialize_with_a_tag() {
        let json = serde_json::to_value(gate(&lavapipe(), None, false)).expect("json");
        assert_eq!(json["decision"], "skip");
        assert_eq!(json["mismatches"].as_array().map(Vec::len), Some(1));
        let run = serde_json::to_value(GateDecision::Run).expect("json");
        assert_eq!(run, serde_json::json!({"decision": "run"}));
    }
}
