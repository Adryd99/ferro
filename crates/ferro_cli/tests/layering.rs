//! Architecture guard (ADR-0005): a Ferro crate may depend only on crates of a strictly lower
//! layer. Adding a crate means adding it to `layer_of` here and to the ADR.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// Layer of each workspace crate; games sit between the test kit and the CLI.
fn layer_of(name: &str, manifest: &Path) -> Option<u8> {
    let layer = match name {
        "ferro_core" | "ferro_macros" => 0,
        "ferro_ecs" => 1,
        "ferro_scene" => 2,
        "ferro_assets" | "ferro_physics" | "ferro_input" | "ferro_audio" => 3,
        "ferro_render" | "ferro_ui" => 4,
        "ferro_app" => 5,
        "ferro_testkit" => 6,
        "ferro_cli" => 8,
        _ if manifest.components().any(|c| c.as_os_str() == "games") => 7,
        _ => return None,
    };
    Some(layer)
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn metadata() -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
            "--manifest-path",
        ])
        .arg(workspace_root().join("Cargo.toml"))
        .output()
        .expect("cargo metadata should run");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("cargo metadata should print JSON")
}

#[test]
fn crates_depend_only_on_lower_layers() {
    let meta = metadata();
    let packages = meta["packages"]
        .as_array()
        .expect("packages should be an array");

    let mut layers = BTreeMap::new();
    for pkg in packages {
        let name = pkg["name"].as_str().expect("package name");
        let manifest = PathBuf::from(pkg["manifest_path"].as_str().expect("manifest path"));
        let layer = layer_of(name, &manifest).unwrap_or_else(|| {
            panic!("crate `{name}` has no layer: add it to layer_of and ADR-0005")
        });
        layers.insert(name.to_owned(), layer);
    }

    let mut violations = Vec::new();
    for pkg in packages {
        let name = pkg["name"].as_str().expect("package name");
        let own = layers[name];
        for dep in pkg["dependencies"].as_array().expect("dependencies") {
            if dep["path"].is_null() {
                continue; // External crate.
            }
            let dep_name = dep["name"].as_str().expect("dependency name");
            let Some(&dep_layer) = layers.get(dep_name) else {
                continue;
            };
            let dev = dep["kind"] == "dev";
            // The test kit may be a dev-dependency of anything (golden images, scenarios).
            if dev && dep_name == "ferro_testkit" {
                continue;
            }
            if dep_layer >= own {
                violations.push(format!(
                    "{name} (layer {own}) -> {dep_name} (layer {dep_layer}){}",
                    if dev { " [dev]" } else { "" }
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "layering violations:\n{}",
        violations.join("\n")
    );
}
