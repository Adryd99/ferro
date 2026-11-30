//! End-to-end tests of `ferro golden` (ADR-0070, ADR-0200, ADR-0201) on a tiny scene in a
//! content folder of its own: the checks of the manifest, of the listed scenarios and of the
//! references (no GPU), then, with a GPU, goldens that pass, fail with their diff files, are
//! skipped outside the canonical environment, fail when required, refuse to bless, the
//! screenshots of a listed scenario, and a `--filter` that takes only the selected screenshot.
//!
//! The references of the GPU tests are rendered by this machine, so `FERRO_GOLDEN_FORCE=1`
//! compares them on any adapter. Without a usable adapter those tests write
//! `skipped <test>: <reason>` on stderr and pass, unless `FERRO_GPU_REQUIRE=1` (ADR-0023).
//! The ignored tests (`-- --ignored golden`) need the canonical environment: one blesses with
//! `--update --filter` and checks that only the selected reference is written,
//! `golden_trainer_goldens_match_their_references` checks the trainer's own goldens.

mod common;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{arg, code, json_stdout, stderr, stdout, temp_dir, with_game, write};
use serde_json::Value;

/// The variables of the golden settings and of the llvmpipe gate (ADR-0070).
const GOLDEN_VARS: [&str; 4] = [
    "FERRO_GOLDEN_BLESS",
    "FERRO_GOLDEN_FORCE",
    "FERRO_GOLDEN_REQUIRE",
    "GALLIUM_OVERRIDE_CPU_CAPS",
];

/// A scene seen by the primary camera `cam`: a grey floor and a red box.
const SCENE: &str = r#"Scene(seed: 2, entities: [
    (name: "floor", components: { "MeshRenderer": (primitive: Plane, material: "materials/grey.ron") },
     transform: (scale: (10, 1, 10))),
    (name: "box", components: { "MeshRenderer": (primitive: Cube, material: "materials/red.ron") },
     transform: (pos: (0, 0.5, -3), yaw_deg: 30)),
    (name: "cam", components: { "Camera": (primary: true) },
     transform: (pos: (0, 1.5, 2), pitch_deg: -11.3)),
])"#;

/// A content folder for `test` with the scene `scenes/<scene>.ron`, its materials and, if
/// given, the manifest `golden/golden.ron`.
fn content(test: &str, scene: &str, manifest: Option<&str>) -> PathBuf {
    let dir = temp_dir("ferro_golden", test);
    write(&dir, &format!("scenes/{scene}.ron"), SCENE);
    write(
        &dir,
        "materials/grey.ron",
        "Material(albedo_tint: (0.5, 0.5, 0.5))",
    );
    write(
        &dir,
        "materials/red.ron",
        "Material(albedo_tint: (0.8, 0.05, 0.05))",
    );
    if let Some(manifest) = manifest {
        write(&dir, "golden/golden.ron", manifest);
    }
    dir
}

/// Runs `ferro <args> --content <content> --json` with the golden variables of the caller
/// removed, then `env` set.
fn ferro_in(content: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut line = args.to_vec();
    line.push("--json");
    ferro_text(content, &line, env)
}

/// [`ferro_in`] without `--json`: the human output.
fn ferro_text(content: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut line = args.to_vec();
    line.extend(["--content", arg(content)]);
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
    command.args(with_game(&line));
    for var in GOLDEN_VARS {
        command.env_remove(var);
    }
    for (name, value) in env {
        command.env(name, value);
    }
    command.output().expect("the ferro binary should start")
}

/// The JSON envelope of `out`, after checking its exit code.
fn envelope(out: &Output, expected: i32) -> Value {
    assert_eq!(
        code(out),
        Some(expected),
        "stdout: {}\nstderr: {}",
        stdout(out),
        stderr(out)
    );
    json_stdout(out)
}

/// The `field` and message of every diagnostic of a failure.
fn diagnostics(error: &Value) -> Vec<(String, String, Option<u64>)> {
    error["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .map(|d| {
            (
                d["field"].as_str().unwrap_or_default().to_owned(),
                d["message"].as_str().unwrap_or_default().to_owned(),
                d["line"].as_u64(),
            )
        })
        .collect()
}

#[test]
fn the_manifest_and_the_references_are_checked_before_anything_renders() {
    let broken = "Golden(\n\
                  \x20   scenes: [\n\
                  \x20       (scene: \"scenes/check.ron\", cameras: [\"cam\", \"camm\"],\n\
                  \x20        views: [\"ligth\"]),\n\
                  \x20       (scene: \"scenes/missing.ron\", cameras: [\"cam\"]),\n\
                  \x20   ],\n\
                  \x20   scenarios: [\"scenarios/none.ron\"],\n\
                  )\n";
    let dir = content("checks", "check", Some(broken));
    let doc = envelope(&ferro_in(&dir, &["golden"], &[]), 1);
    assert_eq!(doc["error"]["kind"], "validation");
    let found = diagnostics(&doc["error"]);
    let fields: Vec<&str> = found.iter().map(|(field, _, _)| field.as_str()).collect();
    assert_eq!(
        fields,
        [
            "scenes[0].views[0]",
            "scenes[0].cameras[1]",
            "scenes[1].scene",
            "scenarios[0]"
        ],
        "{found:?}"
    );
    assert_eq!(found[0].1, "unknown view `ligth` (did you mean `lit`?)");
    assert_eq!(found[0].2, Some(4), "the line of the value");
    assert_eq!(
        found[1].1,
        "the scene `scenes/check.ron` has no camera `camm` (did you mean `cam`?)"
    );
    // `ferro validate` checks the manifest the same way.
    let validate = envelope(&ferro_in(&dir, &["validate", "golden/golden.ron"], &[]), 1);
    let fields: Vec<String> = diagnostics(&validate["error"])
        .into_iter()
        .map(|(field, _, _)| field)
        .collect();
    assert!(
        fields.contains(&"scenes[0].cameras[1]".to_owned()),
        "{fields:?}"
    );

    // A reference that nothing renders would never be compared.
    let manifest = "Golden(scenes: [(scene: \"scenes/check.ron\", cameras: [\"cam\"])])";
    write(&dir, "golden/golden.ron", manifest);
    write(&dir, "golden/check/side_0.png", "not even a PNG");
    let doc = envelope(&ferro_in(&dir, &["golden"], &[]), 1);
    let found = diagnostics(&doc["error"]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .1
            .starts_with("the golden reference `check/side@0` would never be compared"),
        "{}",
        found[0].1
    );
    assert_eq!(
        doc["error"]["diagnostics"][0]["file"], "golden/check/side_0.png",
        "{doc}"
    );
    fs::remove_file(dir.join("golden/check/side_0.png")).expect("remove the orphan");
    write(&dir, "golden/check/side.png", "misnamed");
    let doc = envelope(&ferro_in(&dir, &["golden"], &[]), 1);
    assert!(
        doc["error"]["diagnostics"][0]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("is not named `<camera>_<tick>.png`"),
        "{doc}"
    );
    fs::remove_file(dir.join("golden/check/side.png")).expect("remove the misnamed file");

    // A filter that matches nothing lists what exists.
    let doc = envelope(&ferro_in(&dir, &["golden", "--filter", "nothing"], &[]), 1);
    assert_eq!(doc["error"]["kind"], "usage");
    assert!(
        doc["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("the goldens are: check/cam@0"),
        "{doc}"
    );

    // No manifest and no reference: nothing to check.
    let empty = content("checks_empty", "check", None);
    let doc = envelope(&ferro_in(&empty, &["golden"], &[]), 0);
    assert_eq!(doc["data"]["manifest"], Value::Null);
    assert_eq!(doc["data"]["goldens"], serde_json::json!([]));

    // A mistake in a listed scenario is a validation error before anything renders, with the
    // checks of `ferro validate` in the scenario file (ADR-0201), not a failed golden.
    write(
        &dir,
        "scenarios/peek.ron",
        "Scenario(\n    scene: \"scenes/check.ron\",\n    seed: 2,\n    run_ticks: 4,\n    \
         shots: [1],\n    shot_camera: \"camm\",\n)\n",
    );
    write(
        &dir,
        "golden/golden.ron",
        "Golden(scenarios: [\"scenarios/peek.ron\"])",
    );
    let doc = envelope(&ferro_in(&dir, &["golden"], &[]), 1);
    assert_eq!(doc["error"]["kind"], "validation");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.ends_with("nothing was rendered")),
        "{doc}"
    );
    let found = diagnostics(&doc["error"]);
    let fields: Vec<&str> = found.iter().map(|(field, _, _)| field.as_str()).collect();
    assert_eq!(fields, ["scenarios[0]", "shot_camera"], "{found:?}");
    assert!(
        found[0]
            .1
            .starts_with("the scenario `scenarios/peek.ron` is invalid (1 error; "),
        "{}",
        found[0].1
    );
    assert_eq!(
        found[1].1,
        "no camera `camm` in the scene `scenes/check.ron`; did you mean `cam`?"
    );
    assert_eq!(found[1].2, Some(6), "the line of `shot_camera`");
    let files: Vec<&str> = doc["error"]["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter_map(|d| d["file"].as_str())
        .collect();
    assert_eq!(files, ["golden/golden.ron", "scenarios/peek.ron"]);
    // `ferro validate` of everything reports the scenario's error once.
    let validate = envelope(&ferro_in(&dir, &["validate"], &[]), 1);
    let shot_camera = diagnostics(&validate["error"])
        .into_iter()
        .filter(|(field, _, _)| field == "shot_camera")
        .count();
    assert_eq!(shot_camera, 1, "{validate}");
}

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures.
fn gpu_required() -> bool {
    matches!(
        std::env::var("FERRO_GPU_REQUIRE").as_deref().map(str::trim),
        Ok("1" | "true")
    )
}

/// Reports the skip of a GPU test (a failure with `FERRO_GPU_REQUIRE=1`).
fn skip(reason: &str) {
    assert!(
        !gpu_required(),
        "FERRO_GPU_REQUIRE is set, but no adapter is usable: {reason}"
    );
    let test = std::thread::current()
        .name()
        .unwrap_or("a GPU test")
        .to_owned();
    // A failed write to stderr has nowhere else to go.
    let _ = writeln!(std::io::stderr(), "skipped {test}: {reason}");
}

/// Renders the reference `golden/<scene>/cam_0.png` of `dir` with `ferro shot` on this machine
/// (96 x 54); `false` without a usable adapter.
fn render_reference(dir: &Path, scene: &str) -> bool {
    let out = dir.join("out");
    let shot = ferro_in(
        dir,
        &[
            "shot",
            &format!("scenes/{scene}.ron"),
            "--tick",
            "0",
            "--width",
            "96",
            "--height",
            "54",
            "--out",
            arg(&out),
        ],
        &[],
    );
    let doc = json_stdout(&shot);
    if doc["error"]["kind"] == "gpu_unavailable" {
        skip(doc["error"]["message"].as_str().unwrap_or_default());
        return false;
    }
    assert_eq!(code(&shot), Some(0), "{doc}");
    let reference = dir.join(format!("golden/{scene}/cam_0.png"));
    fs::create_dir_all(reference.parent().expect("a folder")).expect("the golden folder");
    fs::copy(out.join("shots/cam_0.png"), &reference).expect("copy the render");
    true
}

/// The only golden of a `ferro golden` document.
fn only(doc: &Value) -> &Value {
    let goldens = doc["goldens"]
        .as_array()
        .or_else(|| doc["data"]["goldens"].as_array())
        .or_else(|| doc["error"]["data"]["goldens"].as_array())
        .expect("goldens");
    assert_eq!(goldens.len(), 1, "{goldens:?}");
    &goldens[0]
}

#[test]
fn goldens_pass_fail_skip_and_refuse_to_bless_off_the_canonical_environment() {
    let scene = "e2e_flow";
    let manifest = format!(
        "Golden(scenes: [(scene: \"scenes/{scene}.ron\", cameras: [\"cam\"], size: (96, 54))])"
    );
    let dir = content("flow", scene, Some(&manifest));
    if !render_reference(&dir, scene) {
        return;
    }
    let force = [("FERRO_GOLDEN_FORCE", "1")];
    // The same machine renders the same image.
    let doc = envelope(&ferro_in(&dir, &["golden"], &force), 0);
    let golden = only(&doc);
    assert_eq!(golden["status"], "passed", "{golden}");
    assert_eq!(golden["id"], format!("{scene}/cam@0"));
    assert_eq!(golden["reference"], format!("golden/{scene}/cam_0.png"));
    assert_eq!(golden["comparison"]["differing_pixels"], 0);
    let report = PathBuf::from(golden["report"].as_str().expect("a report"));
    assert!(report.is_file(), "{}", report.display());
    assert_eq!(doc["data"]["summary"]["passed"], 1);

    // A changed reference fails, with the diff and the side-by-side image to open.
    let reference = dir.join(format!("golden/{scene}/cam_0.png"));
    let mut changed = ferro_testkit::image_io::load_rgba(&reference).expect("the reference");
    for x in 0..48 {
        for y in 0..27 {
            changed.put_pixel(x, y, ferro_testkit::Rgba([255, 0, 255, 255]));
        }
    }
    ferro_testkit::image_io::save_png(&reference, &changed).expect("save");
    let doc = envelope(&ferro_in(&dir, &["golden"], &force), 2);
    assert_eq!(doc["error"]["kind"], "test_failed");
    let golden = only(&doc);
    assert_eq!(golden["status"], "failed", "{golden}");
    for file in ["diff", "compare", "actual"] {
        let path = PathBuf::from(golden[file].as_str().expect("a file"));
        assert!(path.is_file(), "{file}: {}", path.display());
    }
    let text = ferro_text(&dir, &["golden"], &force);
    let text = String::from_utf8(text.stdout).expect("UTF-8");
    assert!(
        text.contains(&format!("FAILED   {scene}/cam@0 (")),
        "{text}"
    );
    assert!(text.contains("diff: "), "{text}");
    let diff = PathBuf::from(golden["diff"].as_str().expect("a diff"));

    // Off the canonical environment (no llvmpipe CPU-caps override) goldens are skipped, never
    // passed, and leave no output behind.
    let doc = envelope(&ferro_in(&dir, &["golden"], &[]), 0);
    let golden = only(&doc);
    assert_eq!(golden["status"], "skipped", "{golden}");
    assert_eq!(doc["data"]["summary"]["skipped"], 1);
    assert_eq!(doc["data"]["summary"]["passed"], 0);
    assert_eq!(doc["data"]["gate"]["decision"], "skip");
    assert!(!diff.exists(), "the outputs of an earlier run are removed");
    let required = envelope(
        &ferro_in(&dir, &["golden"], &[("FERRO_GOLDEN_REQUIRE", "1")]),
        2,
    );
    assert_eq!(only(&required)["status"], "failed");
    let refused = envelope(&ferro_in(&dir, &["golden", "--update"], &[]), 2);
    let golden = only(&refused);
    assert_eq!(golden["status"], "failed");
    assert!(
        golden["message"]
            .as_str()
            .unwrap_or_default()
            .starts_with("refusing to bless outside the canonical environment"),
        "{golden}"
    );
    assert_eq!(
        ferro_testkit::image_io::load_rgba(&reference).expect("the reference"),
        changed,
        "nothing was written"
    );
}

#[test]
fn the_screenshots_of_listed_scenarios_are_goldens() {
    let scene = "e2e_scenario";
    let manifest = "Golden(scenarios: [\"scenarios/peek.ron\"])";
    let dir = content("scenario", scene, Some(manifest));
    write(
        &dir,
        "scenarios/peek.ron",
        format!(
            "Scenario(scene: \"scenes/{scene}.ron\", seed: 2, run_ticks: 4, shots: [2], \
             shot_size: (96, 54))"
        ),
    );
    let out = dir.join("out");
    let force = [("FERRO_GOLDEN_FORCE", "1")];
    let first = ferro_in(&dir, &["golden", "--out", arg(&out)], &force);
    let doc = json_stdout(&first);
    if doc["error"]["data"]["adapter"].is_null() && doc["data"]["adapter"].is_null() {
        skip("no usable GPU adapter for `ferro golden`");
        return;
    }
    // Listed but without a reference: missing, with the screenshot written to the run folder.
    let doc = envelope(&first, 2);
    let golden = only(&doc);
    assert_eq!(golden["status"], "missing", "{golden}");
    assert_eq!(golden["id"], "scenario-peek/cam@2");
    assert_eq!(golden["source"], "scenarios/peek.ron");
    let shot = out.join("scenarios/peek/shots/cam_2.png");
    assert!(shot.is_file(), "{}", shot.display());
    let reference = dir.join("golden/scenario-peek/cam_2.png");
    fs::create_dir_all(reference.parent().expect("a folder")).expect("the golden folder");
    fs::copy(&shot, &reference).expect("the reference");
    let doc = envelope(&ferro_in(&dir, &["golden", "--out", arg(&out)], &force), 0);
    assert_eq!(only(&doc)["status"], "passed", "{doc}");
    // `ferro scenario` compares the screenshots that have a reference.
    let scenario = envelope(
        &ferro_in(
            &dir,
            &["scenario", "scenarios/peek.ron", "--out", arg(&out)],
            &force,
        ),
        0,
    );
    let shot = &scenario["data"]["scenarios"][0]["report"]["shots"][0];
    assert_eq!(shot["golden"]["status"], "passed", "{shot}");
    assert_eq!(
        shot["golden"]["reference"],
        "golden/scenario-peek/cam_2.png"
    );
    assert_eq!(scenario["data"]["summary"]["goldens"]["passed"], 1);
}

/// A content folder for `test` whose manifest lists `scenarios/<name>.ron`, a scenario of the
/// tiny scene with screenshots after ticks 1 and 3.
fn two_shot_scenario(test: &str, name: &str) -> PathBuf {
    let scene = format!("e2e_{name}");
    let manifest = format!("Golden(scenarios: [\"scenarios/{name}.ron\"])");
    let dir = content(test, &scene, Some(&manifest));
    write(
        &dir,
        &format!("scenarios/{name}.ron"),
        format!(
            "Scenario(scene: \"scenes/{scene}.ron\", seed: 2, run_ticks: 5, shots: [1, 3], \
             shot_size: (96, 54))"
        ),
    );
    dir
}

#[test]
fn a_filter_takes_only_the_selected_screenshots_of_a_scenario() {
    let dir = two_shot_scenario("filter", "filtered");
    let outputs = ferro_testkit::golden::default_output_root().join("scenario-filtered");
    let _ = fs::remove_dir_all(&outputs);
    let out = dir.join("out");
    let run = ferro_in(
        &dir,
        &[
            "golden",
            "--filter",
            "scenario-filtered/cam@1",
            "--out",
            arg(&out),
        ],
        &[("FERRO_GOLDEN_FORCE", "1")],
    );
    let doc = json_stdout(&run);
    if doc["error"]["data"]["adapter"].is_null() && doc["data"]["adapter"].is_null() {
        skip("no usable GPU adapter for `ferro golden`");
        return;
    }
    // No reference yet: the selected golden is missing, and only its files exist.
    let doc = envelope(&run, 2);
    let golden = only(&doc);
    assert_eq!(golden["id"], "scenario-filtered/cam@1");
    assert_eq!(golden["status"], "missing", "{golden}");
    let outputs = PathBuf::from(
        doc["error"]["data"]["output_root"]
            .as_str()
            .expect("the output root"),
    )
    .join("scenario-filtered");
    assert!(outputs.join("cam_1.png").is_file());
    for file in ["cam_3.png", "cam_3.json"] {
        assert!(!outputs.join(file).exists(), "{file} is not rendered");
    }
    let shots = out.join("scenarios/filtered/shots");
    assert!(shots.join("cam_1.png").is_file());
    assert!(
        !shots.join("cam_3.png").exists(),
        "the screenshot outside the filter is not taken"
    );
}

#[test]
#[ignore = "golden: `cargo test -p ferro_cli -- --ignored golden` (canonical lavapipe, ADR-0008)"]
fn golden_update_with_a_filter_blesses_only_the_selected_screenshot() {
    let dir = two_shot_scenario("bless", "blessed");
    let out = dir.join("out");
    // The gate variable of the caller (set in the canonical environment), which `ferro_in`
    // removes by default.
    let caps = std::env::var("GALLIUM_OVERRIDE_CPU_CAPS").unwrap_or_default();
    let env = [("GALLIUM_OVERRIDE_CPU_CAPS", caps.as_str())];
    let update = ferro_in(
        &dir,
        &[
            "golden",
            "--update",
            "--filter",
            "scenario-blessed/cam@1",
            "--out",
            arg(&out),
        ],
        &env,
    );
    let doc = json_stdout(&update);
    let data = if doc["ok"] == true {
        &doc["data"]
    } else {
        &doc["error"]["data"]
    };
    if data["gate"]["decision"] != "run" {
        let required = matches!(
            std::env::var("FERRO_GOLDEN_REQUIRE")
                .as_deref()
                .map(str::trim),
            Ok("1" | "true")
        );
        assert!(!required, "FERRO_GOLDEN_REQUIRE is set: {doc}");
        let _ = writeln!(
            std::io::stderr(),
            "golden SKIPPED blessing with a filter: not the canonical environment: {}",
            data["gate"]
        );
        return;
    }
    assert_eq!(code(&update), Some(0), "{doc}");
    assert_eq!(
        data["blessed"],
        serde_json::json!(["golden/scenario-blessed/cam_1.png"]),
        "{data}"
    );
    assert!(dir.join("golden/scenario-blessed/cam_1.png").is_file());
    assert!(
        !dir.join("golden/scenario-blessed/cam_3.png").exists(),
        "nothing outside the filter is written"
    );
    // Without the filter: the blessed one passes, the other one is still missing.
    let all = ferro_in(&dir, &["golden", "--out", arg(&out)], &env);
    let doc = envelope(&all, 2);
    let statuses: Vec<(&str, &str)> = doc["error"]["data"]["goldens"]
        .as_array()
        .expect("goldens")
        .iter()
        .map(|g| {
            (
                g["id"].as_str().unwrap_or_default(),
                g["status"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("scenario-blessed/cam@1", "passed"),
            ("scenario-blessed/cam@3", "missing")
        ]
    );
}

#[test]
#[ignore = "golden: `cargo test -p ferro_cli -- --ignored golden` (canonical lavapipe, ADR-0008)"]
fn golden_trainer_goldens_match_their_references() {
    let out = temp_dir("ferro_golden", "trainer_out");
    let run = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(with_game(&["golden", "--out", arg(&out), "--json"]))
        .output()
        .expect("the ferro binary should start");
    let doc = json_stdout(&run);
    let data = if doc["ok"] == true {
        &doc["data"]
    } else {
        &doc["error"]["data"]
    };
    assert_eq!(
        code(&run),
        Some(0),
        "{}",
        serde_json::to_string_pretty(data).unwrap_or_default()
    );
    let summary = &data["summary"];
    if summary["skipped"].as_u64() > Some(0) {
        let _ = writeln!(
            std::io::stderr(),
            "golden SKIPPED trainer goldens: {}",
            data["gate"]
        );
    }
    assert_eq!(summary["failed"], 0, "{data}");
    assert_eq!(summary["missing"], 0, "{data}");
}
