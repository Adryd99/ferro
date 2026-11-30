//! End-to-end tests of `ferro bench` (ADR-0203): `bench.json` and the run files, baselines saved
//! and compared (passed, regressed with exit 2, measured differently with exit 1, the adapter's
//! baseline in the content folder), and the trainer's baselines.
//!
//! The command needs a GPU. When the binary answers `gpu_unavailable` a test writes
//! `skipped <test>: <reason>` on the process stderr and passes, unless `FERRO_GPU_REQUIRE=1`
//! (ADR-0023).

mod common;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::{arg, code, ferro, json_stdout, stderr, stdout, temp_dir, trainer_content};
use ferro_testkit::bench::{self, BenchReport};
use serde_json::Value;

/// A content folder with a camera, a floor and a box (engine components only).
fn content(test: &str) -> PathBuf {
    let dir = temp_dir("ferro_bench", test);
    for (file, text) in [
        (
            "scenes/box.ron",
            r#"Scene(seed: 3, entities: [
    (name: "floor", components: { "MeshRenderer": (primitive: Plane, material: "materials/grey.ron") },
     transform: (scale: (10, 1, 10))),
    (name: "box", components: { "MeshRenderer": (primitive: Cube, material: "materials/red.ron") },
     transform: (pos: (0, 0.5, -3), yaw_deg: 30)),
    (name: "cam", components: { "Camera": (primary: true) },
     transform: (pos: (0, 1.5, 2), pitch_deg: -11.3)),
])"#,
        ),
        (
            "materials/grey.ron",
            "Material(albedo_tint: (0.5, 0.5, 0.5))",
        ),
        (
            "materials/red.ron",
            "Material(albedo_tint: (0.8, 0.05, 0.05))",
        ),
    ] {
        let path = dir.join("content").join(file);
        fs::create_dir_all(path.parent().expect("a folder")).expect("create the folder");
        fs::write(path, text).expect("write the file");
    }
    dir
}

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures.
fn gpu_required() -> bool {
    matches!(
        std::env::var("FERRO_GPU_REQUIRE").as_deref().map(str::trim),
        Ok("1" | "true")
    )
}

/// The JSON envelope of a bench, or `None` (after reporting the skip) without a GPU.
fn measured(out: &Output) -> Option<Value> {
    let doc = json_stdout(out);
    if doc["error"]["kind"] == "gpu_unavailable" {
        assert!(
            !gpu_required(),
            "FERRO_GPU_REQUIRE is set, but no adapter is usable: {}",
            doc["error"]["message"]
        );
        assert_eq!(code(out), Some(3));
        let test = std::thread::current()
            .name()
            .unwrap_or("a GPU test")
            .to_owned();
        // A failed write to stderr has nowhere else to go.
        let _ = writeln!(
            std::io::stderr(),
            "skipped {test}: {}",
            doc["error"]["message"]
        );
        return None;
    }
    Some(doc)
}

/// `ferro bench scenes/box.ron` in the content folder of `dir`: 3 frames after 1 of warmup at
/// 64 x 36 (unless `extra` gives a width) into `dir/out`, with `extra` arguments and `--json`.
fn bench_json(dir: &Path, extra: &[&str]) -> (Option<i32>, Option<Value>) {
    let content = dir.join("content");
    let out = dir.join("out");
    let mut line = vec![
        "bench",
        "scenes/box.ron",
        "--frames",
        "3",
        "--warmup",
        "1",
        "--height",
        "36",
        "--content",
        arg(&content),
        "--out",
        arg(&out),
        "--json",
    ];
    if !extra.contains(&"--width") {
        line.extend(["--width", "64"]);
    }
    line.extend_from_slice(extra);
    let output = ferro(&line);
    let doc = measured(&output);
    if doc.is_some() && code(&output) == Some(3) {
        panic!("{line:?}\nstderr: {}", stderr(&output));
    }
    (code(&output), doc)
}

/// Writes `report` with every statistic of its times divided by `factor` (the comparison reads
/// the minimums).
fn faster_baseline(report: &Value, factor: f64, file: &Path) {
    fn scale(value: &mut Value, factor: f64) {
        match value {
            Value::Object(fields) => {
                for (name, field) in fields.iter_mut() {
                    let statistic =
                        ["min", "median", "p95", "max", "mean"].contains(&name.as_str());
                    if statistic && field.is_f64() {
                        let ms = field.as_f64().expect("a number");
                        *field = Value::from(ms / factor);
                    } else {
                        scale(field, factor);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| scale(item, factor)),
            _ => {}
        }
    }
    let mut faster = report.clone();
    scale(&mut faster["cpu"], factor);
    scale(&mut faster["gpu"], factor);
    fs::write(file, serde_json::to_string_pretty(&faster).expect("JSON")).expect("write");
}

#[test]
fn a_bench_writes_its_report_and_compares_it_with_baselines() {
    let dir = content("baselines");
    let base = dir.join("base.json");
    let (status, doc) = bench_json(&dir, &["--save-baseline", arg(&base)]);
    let Some(doc) = doc else {
        return;
    };
    assert_eq!(status, Some(0), "{doc}");
    let data = &doc["data"];
    let report = &data["report"];
    assert_eq!(report["version"], 1);
    let setup = &report["setup"];
    assert_eq!(setup["scene"], "scenes/box.ron");
    assert_eq!(setup["camera"], "cam");
    assert_eq!(
        (setup["width"].as_u64(), setup["height"].as_u64()),
        (Some(64), Some(36))
    );
    assert_eq!(
        (setup["frames"].as_u64(), setup["warmup"].as_u64()),
        (Some(3), Some(1))
    );
    assert_eq!(setup["seed"], 3);
    assert_eq!(report["cpu"]["tick_ms"]["samples"], 3);
    for field in ["min", "median", "p95", "max", "mean"] {
        assert!(report["cpu"]["capture_ms"][field].is_f64(), "{field}");
    }
    assert!(
        report["cpu"]["systems"]
            .as_array()
            .is_some_and(|systems| systems.iter().any(|s| s["name"] == "propagate_transforms")),
        "the engine systems are timed: {report}"
    );
    let passes = report["gpu"]["passes"].as_array().expect("passes");
    assert_eq!(passes[0]["name"], "shadow");
    assert_eq!(report["counters"]["instances"]["median"], 2);
    let key = report["adapter"]["key"].as_str().expect("a key").to_owned();
    assert!(report["build"]["profile"].is_string());
    assert_eq!(data["saved_baseline"], arg(&base));
    assert_eq!(data["baseline"], Value::Null);
    let out = dir.join("out");
    let files: Vec<&str> = data["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|file| file.as_str().expect("a file"))
        .collect();
    for file in [
        "run.json",
        "metrics.jsonl",
        "bench.json",
        "shots/cam_3.png",
        "shots/cam_3.json",
    ] {
        assert!(files.contains(&file), "{file} in {files:?}");
        assert!(out.join(file).is_file(), "{file}");
    }
    let saved = fs::read_to_string(&base).expect("the baseline");
    assert_eq!(
        saved,
        fs::read_to_string(out.join("bench.json")).expect("bench.json"),
        "a baseline is the report"
    );
    BenchReport::from_json(&saved, "base.json").expect("a report");

    // The same setup against itself, with a tolerance and a noise floor nothing exceeds (a
    // loaded machine can make a tick of microseconds many times slower): passed, in text.
    let content_dir = dir.join("content");
    let text = ferro(&[
        "bench",
        "scenes/box.ron",
        "--frames",
        "3",
        "--warmup",
        "1",
        "--width",
        "64",
        "--height",
        "36",
        "--content",
        arg(&content_dir),
        "--out",
        arg(&out),
        "--baseline",
        arg(&base),
        "--tolerance",
        "100",
        "--noise-floor-ms",
        "1000",
    ]);
    assert_eq!(code(&text), Some(0), "{}", stderr(&text));
    let printed = stdout(&text);
    assert!(
        printed.starts_with(
            "bench of scenes/box.ron from `cam` at 64x36: 3 frames after 1 of warmup, seed 3\n"
        ),
        "{printed}"
    );
    assert!(printed.contains("\nCPU tick: min "), "{printed}");
    assert!(
        printed.contains(&format!(
            "\nbaseline {}: passed, 0 regressed, 0 improved (the minimum of each series; ",
            base.display()
        )),
        "{printed}"
    );

    // A baseline a hundred times faster: regressions, exit 2 with the report as data.
    let fast = dir.join("fast.json");
    faster_baseline(report, 100.0, &fast);
    let (status, doc) = bench_json(&dir, &["--baseline", arg(&fast), "--noise-floor-ms", "0"]);
    let doc = doc.expect("the GPU is still there");
    assert_eq!(status, Some(2), "{doc}");
    let error = &doc["error"];
    assert_eq!(error["kind"], "test_failed");
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.contains("series slower than the baseline"),
        "{message}"
    );
    assert!(message.contains("cpu.capture"), "{message}");
    let comparison = &doc["data"]["baseline"]["comparison"];
    assert!(comparison["regressed"].as_u64() >= Some(1), "{comparison}");
    assert_eq!(doc["data"]["baseline"]["file"], arg(&fast));

    // Another size is refused before measuring, with the difference in the baseline file.
    let (status, doc) = bench_json(&dir, &["--baseline", arg(&base), "--width", "32"]);
    let doc = doc.expect("the GPU is still there");
    assert_eq!(status, Some(1), "{doc}");
    assert_eq!(doc["error"]["kind"], "validation");
    let diagnostic = &doc["error"]["diagnostics"][0];
    assert_eq!(diagnostic["file"], arg(&base));
    assert_eq!(
        diagnostic["message"],
        "size: 64x36 in the baseline, 32x36 now"
    );

    // The adapter's baseline in the content folder: missing, saved, then compared.
    let (status, doc) = bench_json(&dir, &["--baseline"]);
    let doc = doc.expect("the GPU is still there");
    assert_eq!(status, Some(1), "{doc}");
    assert_eq!(doc["error"]["kind"], "not_found");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.starts_with(&format!(
                "`scenes/box.ron` has no baseline on the adapter `{key}`: "
            ))),
        "{doc}"
    );
    let (status, doc) = bench_json(&dir, &["--save-baseline"]);
    assert_eq!(status, Some(0), "{doc:?}");
    let default = content_dir.join("bench").join(format!("box.{key}.json"));
    assert!(default.is_file(), "{}", default.display());

    // A build of another profile does not replace it before measuring (ADR-0203): a debug
    // `cargo ferro bench --save-baseline` would overwrite the release baseline of the adapter.
    let saved = fs::read_to_string(&default).expect("the default baseline");
    let mut other: Value = serde_json::from_str(&saved).expect("JSON");
    let profile = other["build"]["profile"].as_str().expect("a profile");
    let flipped = if profile == "release" {
        "debug"
    } else {
        "release"
    };
    other["build"]["profile"] = Value::from(flipped);
    let other = serde_json::to_string_pretty(&other).expect("JSON");
    fs::write(&default, &other).expect("write");
    let (status, doc) = bench_json(&dir, &["--save-baseline"]);
    let doc = doc.expect("the GPU is still there");
    assert_eq!(status, Some(1), "{doc}");
    assert_eq!(doc["error"]["kind"], "usage");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains(&format!("was measured with a {flipped} build"))),
        "{doc}"
    );
    assert_eq!(
        fs::read_to_string(&default).expect("the baseline"),
        other,
        "not replaced"
    );
    fs::write(&default, &saved).expect("restore the baseline");
    let (status, doc) = bench_json(
        &dir,
        &[
            "--baseline",
            "--tolerance",
            "100",
            "--noise-floor-ms",
            "1000",
        ],
    );
    let doc = doc.expect("the GPU is still there");
    assert_eq!(status, Some(0), "{doc}");
    assert_eq!(
        doc["data"]["baseline"]["file"],
        default.display().to_string()
    );
    assert_eq!(doc["data"]["baseline"]["comparison"]["regressed"], 0);

    // A bench that does not complete leaves no report of an earlier run behind.
    assert!(out.join("bench.json").is_file());
    let (status, doc) = bench_json(&dir, &["--camera", "nobody"]);
    let doc = doc.expect("the GPU is still there");
    assert_eq!(status, Some(1), "{doc}");
    assert!(!out.join("bench.json").exists(), "the stale report is gone");
}

#[test]
fn wrong_tolerances_and_files_are_user_errors() {
    let dir = content("errors");
    let content = dir.join("content");
    let out = ferro(&[
        "bench",
        "scenes/box.ron",
        "--tolerance=-1",
        "--content",
        arg(&content),
        "--json",
    ]);
    assert_eq!(code(&out), Some(1), "before opening the GPU");
    let doc = json_stdout(&out);
    assert_eq!(doc["error"]["kind"], "usage");
    let out = ferro(&[
        "bench",
        "scenes/nope.ron",
        "--content",
        arg(&content),
        "--json",
    ]);
    assert_eq!(code(&out), Some(1));
    assert_eq!(json_stdout(&out)["error"]["kind"], "not_found");
    let broken = dir.join("broken.json");
    fs::write(&broken, "{\"version\": 1}").expect("write");
    let (status, doc) = bench_json(&dir, &["--baseline", arg(&broken)]);
    let Some(doc) = doc else {
        return;
    };
    assert_eq!(status, Some(1), "{doc}");
    assert_eq!(doc["error"]["kind"], "validation");
    assert_eq!(doc["error"]["diagnostics"][0]["file"], arg(&broken));
    let (status, doc) = bench_json(&dir, &["--baseline", arg(&dir.join("none.json"))]);
    assert_eq!(status, Some(1));
    assert_eq!(doc.expect("a GPU")["error"]["kind"], "not_found");
}

#[test]
fn the_trainers_baselines_are_bench_reports_of_its_scenes() {
    let folder = trainer_content().join(bench::BENCH_DIR);
    let mut checked = 0;
    for entry in fs::read_dir(&folder).expect("the trainer has baselines in content/bench/") {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("a UTF-8 name")
            .to_owned();
        let text = fs::read_to_string(&path).expect("a text file");
        assert!(!text.contains('\r'), "{name}: LF line ends");
        let report = BenchReport::from_json(&text, &name)
            .unwrap_or_else(|diagnostic| panic!("{diagnostic}"));
        let setup = &report.setup;
        assert_eq!(
            format!("{}/{name}", bench::BENCH_DIR),
            bench::baseline_path(&setup.scene, &report.adapter.key),
            "the name of the baseline"
        );
        assert!(
            trainer_content().join(&setup.scene).is_file(),
            "{name}: the scene {} exists",
            setup.scene
        );
        assert_eq!(
            (setup.width, setup.height, report.build.profile.as_str()),
            (2560, 1440, "release"),
            "{name}: measured at the design's target with a release build"
        );
        checked += 1;
    }
    assert!(checked > 0, "no baseline in {}", folder.display());
}
