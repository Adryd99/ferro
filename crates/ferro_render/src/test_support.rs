//! Helpers of the unit tests that need a GPU. The integration tests (`tests/gpu.rs`) follow the
//! same rules (ADR-0023): without an adapter a test reports `skipped` and passes, unless
//! `FERRO_GPU_REQUIRE=1`.

use std::fmt::Display;
use std::io::Write;

use crate::gpu::{AdapterRequest, Gpu};

/// A device on the adapter chosen by the environment, or `None` once the skip is reported.
pub(crate) fn gpu() -> Option<Gpu> {
    match Gpu::new(&AdapterRequest::from_env()) {
        Ok(gpu) => Some(gpu),
        Err(err) if err.is_no_adapter() => {
            skip(&err);
            None
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    }
}

/// Reports a test that cannot run on this machine. The line goes straight to the process
/// stderr, which libtest does not capture (it does capture `println!` of passing tests); with
/// `FERRO_GPU_REQUIRE=1` the test fails instead.
fn skip(reason: &dyn Display) {
    assert!(
        !gpu_required(),
        "FERRO_GPU_REQUIRE is set, but the test cannot run: {reason}"
    );
    let test = std::thread::current()
        .name()
        .unwrap_or("a GPU test")
        .to_owned();
    // A failed write to stderr has nowhere else to go.
    let _ = writeln!(std::io::stderr(), "skipped {test}: {reason}");
}

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures; `0`, `false`, empty or unset
/// keeps them; anything else is a mistake worth failing on.
fn gpu_required() -> bool {
    match std::env::var("FERRO_GPU_REQUIRE") {
        Err(std::env::VarError::NotPresent) => false,
        Ok(value) => match value.trim() {
            "1" | "true" => true,
            "" | "0" | "false" => false,
            other => {
                panic!("FERRO_GPU_REQUIRE must be 1, true, 0, false or empty, found `{other}`")
            }
        },
        Err(err) => panic!("FERRO_GPU_REQUIRE: {err}"),
    }
}
