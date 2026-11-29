//! End-to-end tests of the asset parts of `ferro validate` and of `ferro assets licenses`
//! (ADR-0131): manifests (text, structure, hashes, budgets under the current `import.ron`),
//! collision files as the physics reads them, the import configuration, the new formats of
//! `ferro schema`, and broken manifests in the credits.

mod common;
mod procedural;

use std::fs;
use std::path::{Path, PathBuf};

use common::{arg, code, diagnostic_lines, failure, ferro, json_stdout, stderr, stdout, success};
use common::{temp_dir, write};

const MANIFEST: &str = "processed/props/crate.glb.meta.ron";

/// A content folder with a small procedural prop imported by `ferro import --no-blender`.
fn imported(name: &str) -> PathBuf {
    let dir = temp_dir("ferro_validate_assets", name);
    let content = dir.join("content");
    write(
        &content,
        "raw/props/crate.glb",
        procedural::prop_glb(8, 16, 16),
    );
    let out = ferro(&[
        "import",
        "raw/props/crate.glb",
        "--profile",
        "prop",
        "--no-blender",
        "--no-preview",
        "--license",
        "CC0-1.0",
        "--author",
        "Ferro tests",
        "--source",
        "generated",
        "--content",
        arg(&content),
        "--out",
        arg(&dir.join("out")),
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    content
}

/// The diagnostic lines of a failed `ferro validate --content <content>`.
fn problems(content: &Path) -> Vec<String> {
    let error = failure(1, &["validate", "--content", arg(content)]);
    assert_eq!(error["kind"], "validation");
    diagnostic_lines(&error["diagnostics"])
}

fn replace(content: &Path, file: &str, from: &str, to: &str) {
    let path = content.join(file);
    let text = fs::read_to_string(&path).expect("read");
    assert!(text.contains(from), "{from:?} in {text}");
    fs::write(&path, text.replacen(from, to, 1)).expect("write");
}

#[test]
fn an_imported_asset_validates_with_the_warnings_of_its_budget() {
    let content = imported("valid");
    let data = success("validate", &["--content", arg(&content)]);
    assert_eq!(data["errors"], 0, "{data}");
    // 224 triangles are fewer than a prop's minimum of 500: a warning, at the GLB's entry.
    let lines = diagnostic_lines(&data["diagnostics"]);
    assert!(
        lines.iter().any(|line| line.starts_with(&format!("{MANIFEST}:"))
            && line.contains("warning: `processed/props/crate.glb`: LOD0 has 224 triangles, below the profile's minimum of 500")),
        "{lines:?}"
    );
    // Selecting the manifest alone checks the same.
    let one = success("validate", &[MANIFEST, "--content", arg(&content)]);
    assert_eq!(one["files"][0]["format"], "asset_meta");
}

#[test]
fn changed_and_missing_files_are_reported_in_the_manifest() {
    let content = imported("changed");
    fs::write(content.join("processed/props/crate_albedo.ktx2"), b"edited").expect("write");
    fs::remove_file(content.join("processed/props/crate_orm.ktx2")).expect("remove");
    write(
        &content,
        "raw/props/crate.glb",
        procedural::prop_glb(8, 12, 16),
    );
    let lines = problems(&content);
    let manifest = fs::read_to_string(content.join(MANIFEST)).expect("manifest");
    let line_of = |needle: &str| {
        manifest
            .lines()
            .position(|line| line.contains(needle))
            .map(|index| index + 1)
            .unwrap_or_else(|| panic!("{needle} in the manifest"))
    };
    let albedo = line_of("path: \"processed/props/crate_albedo.ktx2\"");
    let orm = line_of("path: \"processed/props/crate_orm.ktx2\"");
    let expected_errors = [
        format!("{MANIFEST}:{}:", albedo + 1),
        format!("{MANIFEST}:{orm}:"),
    ];
    for prefix in &expected_errors {
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with(prefix.as_str()) && line.contains(": error: ")),
            "{prefix} in {lines:?}"
        );
    }
    assert!(
        lines.iter().any(|line| line.contains("error: `processed/props/crate_albedo.ktx2` was modified after the import; run `ferro import` again (field `outputs[1].hash`")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("error: an imported file is missing")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("warning: the source changed since the import")),
        "{lines:?}"
    );
}

#[test]
fn manifest_mistakes_have_positions_and_suggestions() {
    let content = imported("typos");
    replace(&content, MANIFEST, "source_hash:", "source_hsh:");
    let lines = problems(&content);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(&format!("{MANIFEST}:3:5: error: "))
            && lines[0].contains("did you mean `source_hash`?"),
        "{lines:?}"
    );
    replace(&content, MANIFEST, "source_hsh:", "source_hash:");
    replace(
        &content,
        MANIFEST,
        "author: \"Ferro tests\"",
        "author: \"\"",
    );
    let lines = problems(&content);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with(&format!("{MANIFEST}:"))
                && line.contains("error: license field is empty (field `license.author`")),
        "{lines:?}"
    );
}

#[test]
fn budgets_follow_the_current_configuration() {
    let content = imported("budget");
    write(
        &content,
        "import.ron",
        "ImportConfig(\n    min_texture_size: 4,\n    profiles: (prop: (texture_size: 8, triangles: (min: 10, max: 100))),\n)\n",
    );
    let lines = problems(&content);
    let errors: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains(": error: "))
        .collect();
    assert_eq!(errors.len(), 4, "LOD0 and three textures: {lines:?}");
    assert!(
        errors[0].contains("error: `processed/props/crate.glb` is over the budget of profile `prop`: 224 triangles in LOD0, at most 100 (`profiles.prop.triangles.max`); run `ferro import` again"),
        "{errors:?}"
    );
    assert!(
        errors[1].contains("error: `processed/props/crate_albedo.ktx2` is over the budget of profile `prop`: 16 px, at most 8 (`profiles.prop.texture_size`)"),
        "{errors:?}"
    );
    // Imported again under this configuration, the prop fits; the configuration is now an
    // input of the import, so changing it again asks for another import.
    let out = ferro(&[
        "import",
        "raw/props/crate.glb",
        "--profile",
        "prop",
        "--no-blender",
        "--no-preview",
        "--content",
        arg(&content),
        "--out",
        arg(&content.join("../out")),
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("budget of profile prop: within budget"),
        "{}",
        stdout(&out)
    );
    assert_eq!(
        success("validate", &["--content", arg(&content)])["errors"],
        0
    );
    replace(&content, "import.ron", "texture_size: 8", "texture_size: 4");
    let lines = problems(&content);
    assert!(
        lines.iter().any(|line| line
            .contains("warning: `import.ron` changed since the import; run `ferro import` again")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("8 px, at most 4")),
        "{lines:?}"
    );

    // A broken configuration is reported in itself, and budgets are not checked.
    write(
        &content,
        "import.ron",
        "ImportConfig(\n    profiles: (props: ()),\n)\n",
    );
    let lines = problems(&content);
    let errors: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains(": error: "))
        .collect();
    assert_eq!(errors.len(), 1, "{lines:?}");
    assert!(
        errors[0].starts_with("import.ron:2:16: error: ")
            && errors[0].contains("did you mean `prop`?"),
        "{errors:?}"
    );
    // The manifest says that its budgets were not checked: on its own, nothing else would.
    let unchecked = format!(
        "{MANIFEST}: warning: the budgets of this asset are not checked: the import \
         configuration `import.ron` has problems (`ferro validate import.ron` lists them)"
    );
    assert!(lines.contains(&unchecked), "{lines:?}");
    let one = success("validate", &[MANIFEST, "--content", arg(&content)]);
    let lines = diagnostic_lines(&one["diagnostics"]);
    assert!(lines.contains(&unchecked), "{lines:?}");
}

#[test]
fn collision_files_are_checked_as_the_physics_reads_them() {
    let content = imported("collision");
    write(
        &content,
        "processed/props/flat.collision.ron",
        "CollisionAsset(\n    shapes: [\n        ConvexHull(points: [(0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0)]),\n        TriMesh(vertices: [(0, 0, 0), (1, 0, 0), (0, 0, 1)], indices: [(0, 1, 5)]),\n    ],\n)\n",
    );
    write(
        &content,
        "processed/props/typo.collision.ron",
        "CollisionAsset(shapes: [ConvexHul(points: [])])\n",
    );
    let lines = problems(&content);
    let collision: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains(".collision.ron:"))
        .collect();
    assert_eq!(collision.len(), 3, "{lines:?}");
    assert!(
        collision[0].starts_with("processed/props/flat.collision.ron:3:20: error: shape 0 (`ConvexHull`) cannot be a collider (field `shapes[0].points`, expected at least 4 points, not all on one plane, found 4 points without volume)"),
        "{collision:?}"
    );
    assert!(
        collision[1].starts_with("processed/props/flat.collision.ron:4:")
            && collision[1].contains("field `shapes[1].indices[0]`"),
        "{collision:?}"
    );
    assert!(
        collision[2].starts_with("processed/props/typo.collision.ron:1:25: error: ")
            && collision[2].contains("did you mean `ConvexHull`?"),
        "{collision:?}"
    );
}

#[test]
fn the_asset_formats_have_schemas() {
    for (name, property) in [
        ("asset_meta", "outputs"),
        ("collision", "shapes"),
        ("import_config", "profiles"),
    ] {
        let data = success("schema", &[name]);
        assert_eq!(data["kind"], "format");
        assert!(
            data["schema"]["properties"][property].is_object(),
            "{name}: {}",
            data["schema"]
        );
    }
    let listing = success("schema", &[]);
    let names: Vec<&str> = listing["types"]
        .as_array()
        .expect("types")
        .iter()
        .map(|t| t["name"].as_str().expect("name"))
        .collect();
    assert!(
        names.contains(&"asset_meta") && names.contains(&"import_config"),
        "{names:?}"
    );
}

#[test]
fn broken_manifests_make_the_credits_incomplete() {
    let content = imported("licenses");
    let out = ferro(&["assets", "licenses", "--content", arg(&content)]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("raw/props/crate.glb  CC0-1.0  Ferro tests  generated"),
        "{text}"
    );
    assert!(
        text.contains("credits:\n  CC0-1.0\n    raw/props/crate.glb: Ferro tests (generated)"),
        "{text}"
    );

    write(
        &content,
        "processed/props/old.glb.meta.ron",
        "AssetMeta(source: 42)\n",
    );
    let out = ferro(&["assets", "licenses", "--content", arg(&content), "--json"]);
    assert_eq!(code(&out), Some(1));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["command"], "assets licenses");
    assert_eq!(doc["error"]["kind"], "validation");
    assert_eq!(
        doc["data"]["count"], 1,
        "the readable manifests are still listed"
    );
    let lines = diagnostic_lines(&doc["error"]["diagnostics"]);
    assert!(
        lines[0].starts_with("processed/props/old.glb.meta.ron:1:19: error: "),
        "{lines:?}"
    );
    // Human output: the list on stdout, the problems and the failure on stderr.
    let out = ferro(&["assets", "licenses", "--content", arg(&content)]);
    assert_eq!(code(&out), Some(1));
    assert!(stdout(&out).contains("credits:"), "{}", stdout(&out));
    assert!(
        stderr(&out).contains("error: the list of licenses is incomplete: 1 manifest problem"),
        "{}",
        stderr(&out)
    );

    // An empty content folder has no imported assets.
    let empty = temp_dir("ferro_validate_assets", "no_assets");
    fs::create_dir_all(&empty).expect("folder");
    let out = ferro(&["assets", "licenses", "--content", arg(&empty)]);
    assert_eq!(code(&out), Some(0));
    assert!(
        stdout(&out).starts_with("no imported assets: no *.meta.ron under "),
        "{}",
        stdout(&out)
    );
}
