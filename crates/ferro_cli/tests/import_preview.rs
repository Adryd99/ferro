//! The contact sheet of `ferro import` (ADR-0133): written by default when a GPU adapter is
//! available (the test reports `skipped` without one, ADR-0023), a warning when no adapter
//! matches, nothing with `--no-preview`. `m7_barrel_is_imported_within_budget_with_a_preview`
//! (ignored, slow with Blender) is the M7 definition of done: the raw barrel imported as a prop,
//! within budget, validated, its preview copied next to the report for a look:
//! `FERRO_E2E_DIR=<dir> cargo test -p ferro_cli --test import_preview -- --ignored --nocapture`.

mod common;
mod procedural;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{arg, code, failure, ferro, json_stdout, stderr, stdout, success, temp_dir};
use serde_json::Value;

const LICENSE: [&str; 6] = [
    "--license",
    "CC0-1.0",
    "--author",
    "Ferro tests",
    "--source",
    "generated",
];

/// Background of the sheet (`ferro_testkit::SheetOptions::default`).
const BACKGROUND: [u8; 4] = [24, 24, 24, 255];
/// Side of a cell, padding, and the bands of the title and of a label.
const CELL: u32 = 256;
const PAD: u32 = 8;
const TITLE_BAND: u32 = 16 + 8;
const LABEL_BAND: u32 = 16 + 4;

/// A test folder with an empty content folder and the raw prop outside of it.
fn folders(name: &str, raw: &[u8]) -> (PathBuf, PathBuf, PathBuf) {
    let dir = temp_dir("ferro_import_preview", name);
    let content = dir.join("content");
    fs::create_dir_all(&content).expect("content folder");
    let download = dir.join("downloads").join("crate.glb");
    fs::create_dir_all(download.parent().expect("parent")).expect("downloads");
    fs::write(&download, raw).expect("write the model");
    (dir, content, download)
}

/// `ferro import <file> --json` with the test license, `options`, the folders of `dir` and the
/// environment variables `envs`.
fn import(file: &Path, dir: &Path, options: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
    command
        .args(["import", arg(file)])
        .args(LICENSE)
        .args(options)
        .args(["--content", arg(&dir.join("content"))])
        .args(["--out", arg(&dir.join("out")), "--json"]);
    for (name, value) in envs {
        command.env(name, value);
    }
    command.output().expect("the ferro binary should start")
}

/// The `data` of a successful import.
fn imported(out: &Output) -> Value {
    assert_eq!(code(out), Some(0), "stderr: {}", stderr(out));
    let doc = json_stdout(out);
    assert_eq!(doc["ok"], true, "{doc}");
    doc["data"].clone()
}

fn warnings(data: &Value) -> Vec<String> {
    data["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .map(|w| w.as_str().expect("a warning").to_owned())
        .collect()
}

/// Reports a GPU test that cannot run here (ADR-0023): `skipped` on the process stderr, or a
/// failure with `FERRO_GPU_REQUIRE=1`.
fn skip(test: &str, reason: &str) {
    let required =
        std::env::var("FERRO_GPU_REQUIRE").is_ok_and(|value| matches!(value.trim(), "1" | "true"));
    assert!(
        !required,
        "FERRO_GPU_REQUIRE is set, but {test} cannot run: {reason}"
    );
    let _ = writeln!(std::io::stderr(), "skipped {test}: {reason}");
}

/// The preview of an import, or `None` after reporting why the machine cannot render it. Any
/// other reason than a missing adapter fails the test.
fn preview_of(test: &str, data: &Value, content: &Path) -> Option<PathBuf> {
    if let Some(path) = data["preview"].as_str() {
        return Some(content.join(path));
    }
    let warnings = warnings(data);
    let reason = warnings
        .iter()
        .find_map(|w| w.strip_prefix("the contact sheet could not be rendered: "))
        .unwrap_or_else(|| panic!("no preview and no warning about it: {warnings:?}"));
    // A GPU in use by a game may run out of memory: rerun the test alone (CLAUDE.md).
    assert!(reason.starts_with("no GPU adapter"), "{reason}");
    skip(test, reason);
    None
}

/// The pixel at the center of the image of cell (`column`, `row`).
fn cell_center(sheet: &image::RgbaImage, column: u32, row: u32) -> [u8; 4] {
    let x = PAD + column * (CELL + PAD) + CELL / 2;
    let y = TITLE_BAND + PAD + row * (CELL + LABEL_BAND + PAD) + CELL / 2;
    sheet.get_pixel(x, y).0
}

#[test]
fn an_imported_prop_gets_a_contact_sheet() {
    let (dir, content, download) = folders("sheet", &procedural::prop_glb(24, 48, 64));
    let data = imported(&import(
        &download,
        &dir,
        &["--profile", "prop", "--no-blender", "--threads", "2"],
        &[],
    ));
    let Some(path) = preview_of("an_imported_prop_gets_a_contact_sheet", &data, &content) else {
        return;
    };
    assert_eq!(data["preview"], "processed/previews/props/crate.png");
    assert!(
        !warnings(&data).iter().any(|w| w.contains("contact sheet")),
        "{data}"
    );
    let sheet = image::open(&path).expect("a PNG").to_rgba8();
    // Six columns; three rows: the six views, the four levels of detail, the three maps.
    assert_eq!(
        sheet.dimensions(),
        (
            PAD + 6 * (CELL + PAD),
            TITLE_BAND + PAD + 3 * (CELL + LABEL_BAND + PAD)
        )
    );
    let drawn = [6, 4, 3];
    for (row, &cells) in (0_u32..).zip(&drawn) {
        for column in 0..6 {
            let center = cell_center(&sheet, column, row);
            if column < cells {
                assert_ne!(center, BACKGROUND, "cell {column} of row {row} is drawn");
            } else {
                assert_eq!(center, BACKGROUND, "cell {column} of row {row} is empty");
            }
        }
    }
    // The front view shows the lit model on the gray sky: the corner is sky, the center not.
    let sky = sheet.get_pixel(PAD + 2, TITLE_BAND + PAD + 2).0;
    assert_ne!(sky, BACKGROUND);
    assert_ne!(
        cell_center(&sheet, 0, 0),
        sky,
        "the model covers the center"
    );
    // The preview is not an output of the manifest: the content still validates.
    let validated = success("validate", &["--content", arg(&content)]);
    assert_eq!(validated["errors"], 0, "{validated}");
    // The human report of a re-import names the sheet.
    let out = ferro(&[
        "import",
        "raw/props/crate.glb",
        "--profile",
        "prop",
        "--no-blender",
        "--content",
        arg(&content),
        "--out",
        arg(&dir.join("out")),
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    assert!(
        stdout(&out).contains("\npreview: processed/previews/props/crate.png\n"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn without_a_matching_adapter_the_contact_sheet_is_a_warning() {
    let (dir, content, download) = folders("no_adapter", &procedural::prop_glb(8, 16, 16));
    let data = imported(&import(
        &download,
        &dir,
        &["--profile", "prop", "--no-blender"],
        &[("WGPU_ADAPTER_NAME", "ferro-no-such-adapter")],
    ));
    assert_eq!(data["preview"], Value::Null);
    let warnings = warnings(&data);
    let warning = warnings
        .iter()
        .find(|w| w.starts_with("the contact sheet could not be rendered: no GPU adapter"))
        .unwrap_or_else(|| panic!("{warnings:?}"));
    assert!(warning.contains("--no-preview"), "{warning}");
    assert!(content.join("processed/props/crate.glb").is_file());
    assert!(!content.join("processed/previews").exists());
}

#[test]
fn no_preview_skips_the_contact_sheet() {
    let (dir, content, download) = folders("no_preview", &procedural::prop_glb(8, 16, 16));
    let data = imported(&import(
        &download,
        &dir,
        &["--profile", "prop", "--no-blender", "--no-preview"],
        &[],
    ));
    assert_eq!(data["preview"], Value::Null);
    assert!(
        !warnings(&data).iter().any(|w| w.contains("contact sheet")),
        "{data}"
    );
    assert!(!content.join("processed/previews").exists());

    // The sheet of an earlier import would show its LODs and maps, not the new ones: an import
    // that writes none removes it, and says so.
    let sheet = content.join("processed/previews/props/crate.png");
    fs::create_dir_all(sheet.parent().expect("a parent")).expect("folders");
    fs::write(&sheet, b"an earlier sheet").expect("write");
    let data = imported(&import(
        &download,
        &dir,
        &["--profile", "prop", "--no-blender", "--no-preview"],
        &[],
    ));
    assert_eq!(data["removed"][0], "processed/previews/props/crate.png");
    assert!(!sheet.exists());

    // Only models have previews.
    let sky = dir.join("downloads").join("sky.hdr");
    fs::write(&sky, procedural::hdri(16)).expect("write");
    let mut line = vec!["import", arg(&sky), "--no-preview"];
    line.extend(LICENSE);
    line.extend(["--content", arg(&content)]);
    let error = failure(1, &line);
    assert_eq!(error["kind"], "usage");
    assert_eq!(
        error["message"],
        format!(
            "--no-preview does not apply to hdri imports (`{}`)",
            arg(&sky)
        )
    );
}

#[test]
#[ignore = "the M7 definition of done: a 67k-triangle raw model and 1024 px bakes; run by hand"]
fn m7_barrel_is_imported_within_budget_with_a_preview() {
    let dir = std::env::var_os("FERRO_E2E_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp_dir("ferro_import_preview", "m7_barrel"));
    let _ = fs::remove_dir_all(&dir);
    let content = dir.join("content");
    fs::create_dir_all(&content).expect("content folder");
    let download = dir.join("downloads").join("barrel.glb");
    fs::create_dir_all(download.parent().expect("parent")).expect("downloads");
    fs::write(&download, procedural::barrel::barrel_glb(1024)).expect("write the raw barrel");
    let mut options = vec!["--profile", "prop", "--height", "0.9"];
    match ferro_assets::pipeline::Blender::locate() {
        Ok(blender) => println!("importing with {}", blender.version()),
        Err(error) => {
            println!("no Blender ({error}): builtin tools, no bake");
            options.push("--no-blender");
        }
    }
    let started = std::time::Instant::now();
    let out = import(&download, &dir, &options, &[]);
    println!("import took {:?}", started.elapsed());
    let data = imported(&out);
    println!(
        "{}",
        serde_json::to_string_pretty(&data).expect("json report")
    );
    assert_eq!(data["within_budget"], true, "{data}");
    let lod0 = data["lods"][0]["triangles"].as_u64().expect("count");
    assert!((500..=5000).contains(&lod0), "{lod0} triangles in LOD0");
    let validated = success("validate", &["--content", arg(&content)]);
    assert_eq!(validated["errors"], 0, "{validated}");
    let Some(preview) = preview_of(
        "m7_barrel_is_imported_within_budget_with_a_preview",
        &data,
        &content,
    ) else {
        return;
    };
    let copy = dir.join("m7-barrel-preview.png");
    fs::copy(&preview, &copy).expect("copy the preview");
    println!("preview: {}", copy.display());
}
