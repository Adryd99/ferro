//! End-to-end tests of `ferro bake` and of the light probe checks of `ferro validate` (design §9,
//! ADR-0002, ADR-0190..0192): the probes of a scene's volume written where the scene names them,
//! the same bytes on every platform and thread count, the JSON and text output, the errors and
//! exit codes, and the probe files checked against their scenes.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{
    arg, code, diagnostic_lines, failure, ferro, json_stdout, stderr, stdout, success, temp_dir,
    write,
};
use ferro_core::Hash64;
use ferro_render::bake::ProbeFile;
use serde_json::Value;

/// A small yard: a floor slab with its top at y = 0, a red wall, a lamp, and a bot that moves
/// (its hitboxes), lit by the procedural sky; probes 1.75 m apart, the lowest layer inside the
/// floor. Only cubes, without rotations (`COURT` adds a sphere and a turned cube).
const YARD: &str = r#"Scene(
    environment: Environment(
        probes: "baked/yard.probes",
        probe_volume: ProbeVolume(min: (-3.5, -0.25, -3.5), max: (3.5, 2.75, 3.5), spacing: 1.75),
    ),
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0), scale: (8, 1, 8)),
         components: { "MeshRenderer": (primitive: Cube, material: "materials/gray.ron") }),
        (name: "wall", transform: (pos: (0, 1.5, -2.5), scale: (6, 3, 0.5)),
         components: { "MeshRenderer": (primitive: Cube, material: "materials/red.ron") }),
        (name: "lamp", transform: (pos: (2, 2, 0)),
         components: { "PointLight": (intensity: 5, range: 4) }),
        (name: "bot", transform: (pos: (1, 0, 1)),
         components: { "Hitboxes": (parts: []) },
         children: [
             (name: "body", transform: (pos: (0, 0.75, 0), scale: (0.4, 1.5, 0.3)),
              components: { "MeshRenderer": (primitive: Cube, material: "materials/red.ron") }),
         ]),
    ],
)
"#;

/// The bytes of the yard's probe file baked with `--samples 64 --bounces 2`, on every platform
/// and with any number of threads (ADR-0190, ADR-0192).
const YARD_PROBES_HASH: &str = "7fac1bf8fe14fe65";

/// A content folder with the yard and its materials.
fn yard(name: &str) -> PathBuf {
    let dir = temp_dir("ferro_bake", name);
    write(&dir, "scenes/yard.ron", YARD);
    write(
        &dir,
        "materials/gray.ron",
        "Material(albedo_tint: (0.5, 0.5, 0.5))\n",
    );
    write(
        &dir,
        "materials/red.ron",
        "Material(albedo_tint: (0.8, 0.1, 0.1))\n",
    );
    dir
}

/// `ferro bake <scene> --content <dir> <more> --json`: the envelope's `data`.
fn bake(dir: &Path, scene: &str, more: &[&str]) -> Value {
    let mut line = vec![
        scene,
        "--content",
        arg(dir),
        "--samples",
        "64",
        "--bounces",
        "2",
    ];
    line.extend_from_slice(more);
    success("bake", &line)
}

fn hash_of(file: &Path) -> String {
    Hash64::of(&fs::read(file).expect("the probe file")).to_string()
}

#[test]
fn the_probes_of_the_scene_volume_are_written_where_the_scene_names_them() {
    let dir = yard("written");
    let data = bake(&dir, "scenes/yard.ron", &["--threads", "3"]);
    assert_eq!(data["scene"], "scenes/yard.ron");
    assert_eq!(data["file"], "baked/yard.probes");
    assert_eq!(data["referenced"], true);
    assert_eq!(data["grid"]["counts"], serde_json::json!([5, 3, 5]));
    assert_eq!(data["grid"]["probes"], 75);
    assert_eq!(data["grid"]["min"], serde_json::json!([-3.5, -0.25, -3.5]));
    assert_eq!(data["volume"]["spacing"], 1.75);
    assert_eq!(
        (
            data["settings"]["samples_per_probe"].as_u64(),
            data["settings"]["bounces"].as_u64()
        ),
        (Some(64), Some(2))
    );
    let input = &data["input"];
    assert_eq!(input["entities"], serde_json::json!(["floor", "wall"]));
    assert_eq!(
        (input["triangles"].as_u64(), input["materials"].as_u64()),
        (Some(24), Some(2))
    );
    assert_eq!(
        (input["lights"].as_u64(), input["environment"].as_str()),
        (Some(1), Some("sky"))
    );
    assert_eq!(
        input["left_out"],
        serde_json::json!([{"entity": "bot/body", "reason": "moves (`Hitboxes` on `bot`)"}])
    );
    // The lowest layer is inside the floor: its 25 probes take the light of the layer above.
    assert_eq!(data["result"]["invalid_probes"], 25);
    assert_eq!(data["result"]["threads"], 3);
    assert!(data["timings"]["trace_seconds"].as_f64().is_some());

    let file = dir.join("baked").join("yard.probes");
    assert_eq!(
        data["bytes"].as_u64(),
        fs::metadata(&file).ok().map(|m| m.len())
    );
    let probes = ProbeFile::read(&file, "baked/yard.probes").expect("a probe file");
    assert_eq!(probes.grid.counts, [5, 3, 5]);
    let record = probes.bake.expect("a bake record");
    assert_eq!(record.input_hash.to_string(), data["input_hash"]);
    assert_eq!(
        (record.samples_per_probe, record.bounces, record.seed),
        (64, 2, 0)
    );
    assert_eq!(record.invalid_probes, 25);

    // The same bytes with one thread, and on every platform.
    let first = hash_of(&file);
    bake(&dir, "scenes/yard.ron", &["--threads", "1"]);
    assert_eq!(
        hash_of(&file),
        first,
        "the thread count does not change the file"
    );
    eprintln!("yard probe file hash: {first}");
    assert_eq!(first, YARD_PROBES_HASH);
}

#[test]
fn the_text_output_summarizes_the_bake() {
    let dir = yard("text");
    let out = ferro(&[
        "bake",
        "scenes/yard.ron",
        "--content",
        arg(&dir),
        "--samples",
        "16",
        "--bounces",
        "1",
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.starts_with("scenes/yard.ron: baked 75 probes (5 x 3 x 5 from (-3.5, -0.25, -3.5) to (3.5, 2.75, 3.5))"),
        "{text}"
    );
    assert!(
        text.contains("input: 2 entities, 24 triangles, 2 materials, 1 local lights, the procedural sky; left out: bot/body (moves (`Hitboxes` on `bot`))"),
        "{text}"
    );
    assert!(
        text.contains("16 samples and 1 bounces per probe, seed 0"),
        "{text}"
    );
    assert!(text.contains("\n  wrote baked/yard.probes ("), "{text}");
    // Progress goes to the log on stderr, never to stdout.
    assert!(
        stderr(&out).contains("baking the light probes"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn a_scene_without_a_reference_gets_the_conventional_file_and_a_reminder() {
    let dir = yard("reference");
    write(
        &dir,
        "scenes/plain.ron",
        YARD.replace("        probes: \"baked/yard.probes\",\n", ""),
    );
    let mut line = vec![
        "bake",
        "scenes/plain.ron",
        "--content",
        arg(&dir),
        "--samples",
        "8",
    ];
    line.push("--json");
    let out = ferro(&line);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let data = &json_stdout(&out)["data"];
    assert_eq!(data["file"], "baked/plain.probes");
    assert_eq!(data["referenced"], false);
    assert!(dir.join("baked").join("plain.probes").is_file());
    assert!(
        stderr(&out).contains("add `probes: \\\"baked/plain.probes\\\"` to its environment"),
        "{}",
        stderr(&out)
    );

    // A scene that names another file gets that one.
    write(
        &dir,
        "scenes/shared.ron",
        YARD.replace("baked/yard.probes", "baked/shared/yard.probes"),
    );
    let data = bake(&dir, "scenes/shared.ron", &[]);
    assert_eq!(data["file"], "baked/shared/yard.probes");
    assert_eq!(data["referenced"], true);

    // --out writes anywhere; outside the content folder the scene cannot use the file.
    let elsewhere = temp_dir("ferro_bake", "reference_out");
    let out_file = elsewhere.join("trial.probes");
    let data = bake(&dir, "scenes/yard.ron", &["--out", arg(&out_file)]);
    assert_eq!(data["referenced"], false);
    assert!(out_file.is_file());
    assert!(!dir.join("baked").join("yard.probes").exists());
}

#[test]
fn errors_follow_the_cli_contract() {
    let dir = yard("errors");
    let content = arg(&dir);
    let builtin = failure(1, &["bake", "builtin:arena"]);
    assert_eq!(builtin["kind"], "usage");
    assert!(
        builtin["message"]
            .as_str()
            .is_some_and(|m| m.contains("scene written in code"))
    );
    let missing = failure(1, &["bake", "scenes/yrad.ron", "--content", content]);
    assert_eq!(missing["kind"], "not_found");
    assert!(
        missing["message"]
            .as_str()
            .is_some_and(|m| m.contains("did you mean `scenes/yard.ron`?")),
        "{missing}"
    );

    // No volume: the box of the static geometry to start from.
    write(&dir, "scenes/novolume.ron", YARD.replace(
        "        probe_volume: ProbeVolume(min: (-3.5, -0.25, -3.5), max: (3.5, 2.75, 3.5), spacing: 1.75),\n",
        "",
    ));
    let error = failure(1, &["bake", "scenes/novolume.ron", "--content", content]);
    assert_eq!(error["kind"], "validation");
    let message = error["message"].as_str().expect("message");
    assert!(message.contains("has no probe volume"), "{message}");
    assert!(
        message
            .contains("probe_volume: ProbeVolume(min: (-4, -1, -4), max: (4, 3, 4), spacing: 1.0)"),
        "{message}"
    );
    assert_eq!(error["diagnostics"][0]["field"], "environment.probe_volume");

    // A material that does not load: every problem, nothing written.
    write(
        &dir,
        "scenes/broken.ron",
        YARD.replace(
            "materials/red.ron\") }),\n        (name: \"lamp\"",
            "materials/rde.ron\") }),\n        (name: \"lamp\"",
        ),
    );
    let error = failure(1, &["bake", "scenes/broken.ron", "--content", content]);
    assert_eq!(error["kind"], "validation");
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("materials/rde.ron") && line.contains("did you mean")),
        "{lines:?}"
    );

    // Too dense for the renderer's grid, settings out of range: usage errors naming the option.
    let dense = failure(
        1,
        &[
            "bake",
            "scenes/yard.ron",
            "--content",
            content,
            "--spacing",
            "0.01",
        ],
    );
    assert_eq!(dense["kind"], "usage");
    assert!(
        dense["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("--spacing: ") && m.contains("65536")),
        "{dense}"
    );
    let zero = failure(
        1,
        &[
            "bake",
            "scenes/yard.ron",
            "--content",
            content,
            "--samples",
            "0",
        ],
    );
    assert_eq!(zero["kind"], "usage");
    // --counts with two layers in a volume without height: the option is to blame, and the flat
    // axis is named.
    write(
        &dir,
        "scenes/flat.ron",
        YARD.replace(
            "min: (-3.5, -0.25, -3.5), max: (3.5, 2.75, 3.5)",
            "min: (-3.5, 0.5, -3.5), max: (3.5, 0.5, 3.5)",
        ),
    );
    let flat = failure(
        1,
        &[
            "bake",
            "scenes/flat.ron",
            "--content",
            content,
            "--counts",
            "2,2,2",
        ],
    );
    assert_eq!(flat["kind"], "usage");
    let message = flat["message"].as_str().expect("message");
    assert!(
        message.starts_with("--counts: bake settings: field `max[1]`")
            && message.contains("flat along y")
            && message.contains("a single probe along y"),
        "{message}"
    );

    // Every probe inside a solid: nothing can fill them.
    write(
        &dir,
        "scenes/buried.ron",
        "Scene(\n    environment: Environment(\n        probe_volume: ProbeVolume(min: (-1, -1, -1), max: (1, 1, 1)),\n    ),\n    entities: [\n        (name: \"rock\", transform: (scale: 10),\n         components: { \"MeshRenderer\": (primitive: Cube, material: \"materials/gray.ron\") }),\n    ],\n)\n",
    );
    let buried = failure(
        1,
        &[
            "bake",
            "scenes/buried.ron",
            "--content",
            content,
            "--samples",
            "16",
        ],
    );
    assert_eq!(buried["kind"], "validation");
    assert!(
        buried["message"]
            .as_str()
            .is_some_and(|m| m.contains("every one of the 27 probes is inside geometry")),
        "{buried}"
    );
    assert!(!dir.join("baked").exists(), "no file was written");
}

/// `ferro validate --content <dir> <paths> --json` (success expected): the diagnostics.
fn validate_lines(dir: &Path, paths: &[&str]) -> Vec<String> {
    let mut line = vec!["--content", arg(dir)];
    line.extend_from_slice(paths);
    let data = success("validate", &line);
    diagnostic_lines(&data["diagnostics"])
}

#[test]
fn validate_checks_probe_files_against_their_scenes() {
    let dir = yard("validate");
    bake(&dir, "scenes/yard.ron", &[]);
    assert!(
        validate_lines(&dir, &[]).is_empty(),
        "a fresh bake is up to date"
    );
    let data = success("validate", &["--content", arg(&dir)]);
    let files = data["files"].as_array().expect("files");
    assert!(
        files
            .iter()
            .any(|f| f["file"] == "baked/yard.probes" && f["format"] == "probes"),
        "{files:?}"
    );

    // The scene changed after the bake: the file is stale.
    write(
        &dir,
        "materials/red.ron",
        "Material(albedo_tint: (0.1, 0.8, 0.1))\n",
    );
    let lines = validate_lines(&dir, &[]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "baked/yard.probes: warning: the light probes are older than `scenes/yard.ron`"
        ),
        "{lines:?}"
    );
    assert!(lines[0].contains("field `bake.input_hash`"), "{lines:?}");
    // Checking the probe file alone finds the scene that uses it.
    assert_eq!(validate_lines(&dir, &["baked/yard.probes"]), lines);
    // ... and checking the scene alone finds its probes.
    assert_eq!(validate_lines(&dir, &["scenes/yard.ron"]), lines);

    // Baked again with another grid: not the scene's volume.
    bake(&dir, "scenes/yard.ron", &["--counts", "2,2,2"]);
    let lines = validate_lines(&dir, &[]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("not the grid of the probe volume of `scenes/yard.ron`")
            && lines[0].contains("expected (-3.5, -0.25, -3.5) to (3.5, 2.75, 3.5), 5 x 3 x 5 probes, found (-3.5, -0.25, -3.5) to (3.5, 2.75, 3.5), 2 x 2 x 2 probes"),
        "{lines:?}"
    );
    bake(&dir, "scenes/yard.ron", &[]);
    assert!(validate_lines(&dir, &[]).is_empty());

    // Probe files no scene uses, and a scene with probes but no volume to bake them again.
    fs::copy(dir.join("baked/yard.probes"), dir.join("baked/old.probes")).expect("copy");
    write(&dir, "scenes/novolume.ron", YARD.replace(
        "        probe_volume: ProbeVolume(min: (-3.5, -0.25, -3.5), max: (3.5, 2.75, 3.5), spacing: 1.75),\n",
        "",
    ));
    let lines = validate_lines(&dir, &[]);
    assert_eq!(
        lines,
        [
            "baked/old.probes: warning: no scene uses the light probes `baked/old.probes`: a \
             scene names its probes in `environment.probes`, and `ferro bake <scene>` writes \
             them",
            "scenes/novolume.ron:3:17: warning: the scene names the light probes \
             `baked/yard.probes` but has no `probe_volume`: `ferro bake` cannot bake them \
             again (field `environment.probes`, expected a `ProbeVolume(min, max, spacing)` in \
             the environment, found nothing)"
        ]
    );
}

#[test]
fn broken_and_missing_probe_files_are_errors() {
    let dir = yard("broken");
    bake(&dir, "scenes/yard.ron", &[]);
    let file = dir.join("baked").join("yard.probes");
    let mut bytes = fs::read(&file).expect("read");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    fs::write(&file, &bytes).expect("write");
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    assert_eq!(error["kind"], "validation");
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("baked/yard.probes:"), "{lines:?}");
    assert!(lines[0].contains("the probe file is damaged"), "{lines:?}");

    // A Git LFS pointer that was never downloaded.
    write(
        &dir,
        "baked/yard.probes",
        "version https://git-lfs.github.com/spec/v1\noid sha256:00\nsize 8423\n",
    );
    let error = failure(
        1,
        &["validate", "--content", arg(&dir), "baked/yard.probes"],
    );
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(lines[0].contains("git lfs pull"), "{lines:?}");

    // A missing file: an error at the scene's reference, with the command that makes it.
    fs::remove_file(&file).expect("remove");
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("scenes/yard.ron:3:17: error: `baked/yard.probes` does not exist in the content folder (run `ferro bake scenes/yard.ron` to bake them)"),
        "{lines:?}"
    );
    // The scene still loads and runs without its probes: they are visual only.
    let data = success(
        "sim",
        &[
            "scenes/yard.ron",
            "--content",
            arg(&dir),
            "--ticks",
            "2",
            "--out",
            arg(&dir.join("out")),
        ],
    );
    assert_eq!(data["ticks"], 2);
}

/// The names in the folder `dir`, sorted.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("a folder")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn a_name_on_disk_with_another_letter_case_is_never_written() {
    // Windows would give `baked/yard.probes` the new spelling, Linux would add a second file:
    // either way the scenes and the disk disagree on the other system (ADR-0093).
    let dir = yard("case");
    bake(&dir, "scenes/yard.ron", &[]);
    let file = dir.join("baked").join("yard.probes");
    let before = hash_of(&file);
    write(
        &dir,
        "scenes/case.ron",
        YARD.replace("baked/yard.probes", "baked/Yard.probes"),
    );

    // `ferro validate` points at the reference and does not send the user to `ferro bake`.
    let case_error = "scenes/case.ron:3:17: error: `baked/Yard.probes` differs in letter case \
                      from `baked/yard.probes` on disk; content paths are case-sensitive on every \
                      platform (fix the letter case in `environment.probes`, or name another \
                      file) (field `environment.probes`, expected `baked/yard.probes`, found \
                      `baked/Yard.probes`)";
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    assert_eq!(diagnostic_lines(&error["diagnostics"]), [case_error]);

    // `ferro bake` refuses the reference, and a --out spelled differently inside the content
    // folder; the file on disk keeps its name and its bytes.
    let refused = failure(1, &["bake", "scenes/case.ron", "--content", arg(&dir)]);
    assert_eq!(refused["kind"], "validation");
    let lines = diagnostic_lines(&refused["diagnostics"]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "scenes/case.ron:3:17: error: the environment of `scenes/case.ron` names the light \
             probes `baked/Yard.probes`, but `baked/Yard.probes` differs in letter case from \
             `baked/yard.probes` on disk"
        ) && lines[0].ends_with(
            "expected `baked/yard.probes`, the name on disk, found `baked/Yard.probes`)"
        ),
        "{lines:?}"
    );
    let respelled = dir.join("baked").join("YARD.probes");
    let refused = failure(
        1,
        &[
            "bake",
            "scenes/yard.ron",
            "--content",
            arg(&dir),
            "--out",
            arg(&respelled),
        ],
    );
    assert_eq!(refused["kind"], "usage");
    assert!(
        refused["message"]
            .as_str()
            .is_some_and(|m| m.contains("write the name as it is on disk (`baked/yard.probes`)")),
        "{refused}"
    );
    assert_eq!(names_in(&dir.join("baked")), ["yard.probes"]);
    assert_eq!(hash_of(&file), before);

    // The only scene that names the file spells it differently: the error at its reference is
    // the one line, the file on disk is not reported as unused as well, and checking that file
    // alone finds the reference.
    fs::remove_file(dir.join("scenes").join("yard.ron")).expect("remove");
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    assert_eq!(diagnostic_lines(&error["diagnostics"]), [case_error]);
    let error = failure(
        1,
        &["validate", "--content", arg(&dir), "baked/yard.probes"],
    );
    assert_eq!(diagnostic_lines(&error["diagnostics"]), [case_error]);
}

#[test]
fn a_scene_that_does_not_load_still_uses_its_probes() {
    let dir = yard("unloadable");
    bake(&dir, "scenes/yard.ron", &[]);
    write(
        &dir,
        "scenes/yard.ron",
        YARD.replace("materials/gray.ron", "materials/gary.ron"),
    );
    // The scene's own error, and no claim that nothing uses its probes.
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("scenes/yard.ron:") && line.contains("materials/gary.ron")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("no scene uses")),
        "{lines:?}"
    );
    // The probe file alone: its scene is found, though it does not load.
    assert!(validate_lines(&dir, &["baked/yard.probes"]).is_empty());
    // Its reference is still checked: a missing file is an error at the reference too.
    fs::remove_file(dir.join("baked").join("yard.probes")).expect("remove");
    let error = failure(1, &["validate", "--content", arg(&dir)]);
    let lines = diagnostic_lines(&error["diagnostics"]);
    assert!(
        lines.iter().any(|line| line.starts_with(
            "scenes/yard.ron:3:17: error: `baked/yard.probes` does not exist in the content folder"
        )),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("materials/gary.ron")),
        "{lines:?}"
    );
}

/// A floor, a ball and a turned crate: a procedural sphere and rotations, whose sines and
/// cosines come from `libm` (ADR-0190, ADR-0192).
const COURT: &str = r#"Scene(
    environment: Environment(
        probes: "baked/court.probes",
        probe_volume: ProbeVolume(min: (-2, -0.25, -2), max: (2, 1.75, 2), spacing: 2.0),
    ),
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0), scale: (6, 1, 6)),
         components: { "MeshRenderer": (primitive: Cube, material: "materials/gray.ron") }),
        (name: "ball", transform: (pos: (0.5, 0.6, 0.5), scale: 1.2),
         components: { "MeshRenderer": (primitive: Sphere, material: "materials/red.ron") }),
        (name: "crate", transform: (pos: (-1, 0.4, -1), yaw_deg: 35, pitch_deg: 20, scale: 0.8),
         components: { "MeshRenderer": (primitive: Cube, material: "materials/gray.ron") }),
    ],
)
"#;

/// The bytes of the court's probe file baked with `--samples 64 --bounces 2`, on every platform.
const COURT_PROBES_HASH: &str = "bdcc3284c7d93093";

#[test]
fn spheres_and_rotations_bake_the_same_bytes_on_every_platform() {
    let dir = yard("court");
    write(&dir, "scenes/court.ron", COURT);
    let data = bake(&dir, "scenes/court.ron", &[]);
    assert_eq!(
        data["input"]["entities"],
        serde_json::json!(["floor", "ball", "crate"])
    );
    let hash = hash_of(&dir.join("baked").join("court.probes"));
    eprintln!(
        "court probe file hash: {hash}, input hash {}",
        data["input_hash"]
    );
    assert_eq!(hash, COURT_PROBES_HASH);
}

#[test]
fn the_trainer_probes_are_up_to_date_on_every_platform() {
    // Baked on Windows: the same input hash on Linux, or `ferro validate` warns (ADR-0192).
    let data = success("validate", &["baked/fps_course.probes"]);
    assert_eq!(data["errors"], 0);
    assert_eq!(data["warnings"], 0, "{}", data["diagnostics"]);
}

#[test]
fn the_probe_header_has_a_schema() {
    let out = ferro(&["schema", "probes", "--json"]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let schema = &json_stdout(&out)["data"]["schema"];
    assert_eq!(schema["title"], "ProbeHeader");
    assert!(schema["properties"]["payload_hash"].is_object(), "{schema}");
}
