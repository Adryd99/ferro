//! Feature guard (ADR-0001, ADR-0062): the headless variant (`--no-default-features`) needs no
//! system audio library. Fails as soon as any workspace crate, dev-dependencies included,
//! brings cpal into the headless graph, e.g. a dependent that keeps `ferro_audio`'s default
//! features.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// Crates that need a system audio library (ALSA on Linux) on some platform.
const DEVICE_CRATES: [&str; 2] = ["cpal", "alsa-sys"];

/// The workspace resolve for every target platform as `cargo metadata` sees it, with `extra`
/// flags. Not `--offline`: a build downloads only the crates of its own platform, and the
/// resolve of the others may need a one-time download.
fn metadata(extra: &[&str]) -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked"])
        .args(extra)
        .arg("--manifest-path")
        .arg(manifest)
        .output()
        .expect("cargo metadata should run");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("cargo metadata should print JSON")
}

/// Names of the packages in the resolved graph (every target platform).
fn resolved_names(meta: &Value) -> BTreeSet<String> {
    let nodes = meta["resolve"]["nodes"].as_array().expect("resolve nodes");
    let ids: BTreeSet<&str> = nodes
        .iter()
        .map(|node| node["id"].as_str().expect("node id"))
        .collect();
    meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .filter(|package| ids.contains(package["id"].as_str().expect("package id")))
        .map(|package| package["name"].as_str().expect("package name").to_owned())
        .collect()
}

/// Names of the packages that depend directly on `ferro_audio` in the resolved graph.
fn audio_dependents(meta: &Value) -> Vec<String> {
    let packages = meta["packages"].as_array().expect("packages");
    let name_of = |id: &str| {
        packages
            .iter()
            .find(|package| package["id"] == id)
            .and_then(|package| package["name"].as_str())
            .unwrap_or(id)
            .to_owned()
    };
    let nodes = meta["resolve"]["nodes"].as_array().expect("resolve nodes");
    nodes
        .iter()
        .filter(|node| {
            node["deps"]
                .as_array()
                .is_some_and(|deps| deps.iter().any(|dep| dep["name"] == "ferro_audio"))
        })
        .map(|node| name_of(node["id"].as_str().expect("node id")))
        .collect()
}

#[test]
fn the_headless_graph_has_no_audio_device_crates() {
    let headless = metadata(&["--no-default-features"]);
    let names = resolved_names(&headless);
    let leaked: Vec<&str> = DEVICE_CRATES
        .into_iter()
        .filter(|name| names.contains(*name))
        .collect();
    assert!(
        leaked.is_empty(),
        "the headless build pulls {leaked:?}, which need system audio libraries; crates that \
         depend on ferro_audio: {:?}. Depend on it with `default-features = false` (root \
         [workspace.dependencies]) and forward `audio-device` as a feature (ADR-0001)",
        audio_dependents(&headless)
    );
}

#[test]
fn the_windowed_graph_has_them_so_the_guard_can_fail() {
    let names = resolved_names(&metadata(&[]));
    for name in DEVICE_CRATES {
        assert!(
            names.contains(name),
            "`{name}` is missing from the default graph"
        );
    }
}
