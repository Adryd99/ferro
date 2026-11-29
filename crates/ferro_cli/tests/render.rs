//! End-to-end tests of `ferro render`, `ferro shot` and `ferro sheet` (ADR-0111): the output
//! contract, the files, the exit codes and pixel probes of the trainer's range (DoD of M3: sky at
//! the top, floor at the bottom, the bot where the camera projects it).
//!
//! The commands need a GPU. When the binary answers `gpu_unavailable` a test writes
//! `skipped <test>: <reason>` on the process stderr and passes, unless `FERRO_GPU_REQUIRE=1`
//! (ADR-0023).

mod common;

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output};

use common::{arg, code, copy_dir, ferro, json_stdout, stderr, stdout, temp_dir, trainer_content};
use ferro_core::math::Vec3;
use ferro_render::Camera;
use ferro_testkit::RgbaImage;
use serde_json::Value;

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures.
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

/// The JSON envelope of a run, or `None` (after reporting the skip) if the machine has no GPU.
fn rendered(out: &Output) -> Option<Value> {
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

/// Runs `ferro <args> --json` and returns the `data` of a success, or `None` without a GPU.
fn render_ok(args: &[&str]) -> Option<Value> {
    let mut line = args.to_vec();
    line.push("--json");
    let out = ferro(&line);
    let doc = rendered(&out)?;
    assert_eq!(code(&out), Some(0), "{line:?}\nstderr: {}", stderr(&out));
    assert_eq!(doc["ok"], true, "{doc}");
    assert_eq!(doc["command"], args[0]);
    Some(doc["data"].clone())
}

/// Runs `ferro <args> --json` expecting exit code `expected`; the envelope's `error`, or `None`
/// without a GPU.
fn render_err(expected: i32, args: &[&str]) -> Option<Value> {
    let mut line = args.to_vec();
    line.push("--json");
    let out = ferro(&line);
    let doc = rendered(&out)?;
    assert_eq!(
        code(&out),
        Some(expected),
        "{line:?}\nstdout: {}",
        stdout(&out)
    );
    assert_eq!(doc["ok"], false, "{doc}");
    Some(doc["error"].clone())
}

fn read_json(file: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(file).expect("the file exists")).expect("JSON")
}

fn load(file: &Path) -> RgbaImage {
    ferro_testkit::image_io::load_rgba(file).expect("a PNG")
}

fn rgb(image: &RgbaImage, x: u32, y: u32) -> [i32; 3] {
    let p = image.get_pixel(x, y).0;
    [i32::from(p[0]), i32::from(p[1]), i32::from(p[2])]
}

/// The pixel where the camera of a sidecar sees `point`.
fn project(sidecar: &Value, point: Vec3) -> (u32, u32) {
    let camera: Camera =
        serde_json::from_value(sidecar["frame"]["camera"].clone()).expect("a camera");
    let (width, height) = (
        sidecar["width"].as_f64().expect("width") as f32,
        sidecar["height"].as_f64().expect("height") as f32,
    );
    let clip = camera.view_projection(width / height) * point.extend(1.0);
    let ndc = clip.truncate() / clip.w;
    assert!(
        clip.w > 0.0 && ndc.x.abs() < 1.0 && ndc.y.abs() < 1.0,
        "{point} is not in view"
    );
    (
        ((ndc.x * 0.5 + 0.5) * width) as u32,
        ((0.5 - ndc.y * 0.5) * height) as u32,
    )
}

fn is_sky(pixel: [i32; 3]) -> bool {
    let [r, g, b] = pixel;
    b > r + 20 && b >= g
}

fn is_gray(pixel: [i32; 3]) -> bool {
    let [r, g, b] = pixel;
    (r - g).abs() < 20 && (g - b).abs() < 20 && r > 30
}

fn is_red(pixel: [i32; 3]) -> bool {
    let [r, g, b] = pixel;
    r > g + 40 && r > b + 40
}

#[test]
fn a_shot_of_the_range_shows_sky_floor_and_bot() {
    let dir = temp_dir("ferro_render", "shot");
    let Some(data) = render_ok(&[
        "shot",
        "scenes/range_a.ron",
        "--width",
        "320",
        "--height",
        "180",
        "--out",
        arg(&dir),
    ]) else {
        return;
    };
    assert_eq!(data["scene"], "scenes/range_a.ron");
    assert_eq!(data["ticks"], 0, "right after loading");
    let shot = &data["shots"][0];
    assert_eq!(shot["camera"], "cam_player_start", "the primary camera");
    assert_eq!(shot["view"], "lit");
    assert_eq!(shot["tick"], Value::Null);
    assert_eq!(shot["png"], "shots/cam_player_start_loaded.png");
    assert!(data["adapter"]["name"].is_string());
    let files: Vec<&str> = data["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f.as_str().expect("a path"))
        .collect();
    assert!(files.contains(&"run.json") && files.contains(&"shots/cam_player_start_loaded.png"));

    let sidecar = read_json(&dir.join("shots/cam_player_start_loaded.json"));
    assert_eq!(sidecar["scene"], "scenes/range_a.ron");
    assert_eq!(
        (&sidecar["tick"], &sidecar["frame"]["tick"]),
        (&Value::Null, &Value::Null),
        "no tick ran"
    );
    assert_eq!(
        (sidecar["width"].as_u64(), sidecar["height"].as_u64()),
        (Some(320), Some(180))
    );
    assert_eq!(sidecar["state_hash"], shot["state_hash"]);
    assert!(sidecar["adapter"]["backend"].is_string());
    assert!(
        sidecar["timings"]["capture_ms"]
            .as_f64()
            .is_some_and(|ms| ms > 0.0)
    );
    assert_eq!(
        sidecar["frame"]["metrics"]["instances"], 4,
        "floor, and the body, head and weapon of the bot"
    );
    assert_eq!(
        sidecar.get("warnings"),
        None,
        "the style, the sky and the lights are all drawn (ADR-0113)"
    );
    assert_eq!(
        sidecar["frame"]["settings"]["tonemapper"], "agx",
        "the style"
    );

    let image = load(&dir.join("shots/cam_player_start_loaded.png"));
    assert_eq!(image.dimensions(), (320, 180));
    assert!(
        is_sky(rgb(&image, 160, 3)),
        "sky at the top: {:?}",
        rgb(&image, 160, 3)
    );
    assert!(
        is_gray(rgb(&image, 160, 176)),
        "floor at the bottom: {:?}",
        rgb(&image, 160, 176)
    );
    let (x, y) = project(&sidecar, Vec3::new(8.0, 0.75, 4.0));
    assert!(
        is_red(rgb(&image, x, y)),
        "the bot's body at ({x}, {y}): {:?}",
        rgb(&image, x, y)
    );
    let (x, y) = project(&sidecar, Vec3::new(8.0, 1.62, 4.0));
    assert!(
        is_red(rgb(&image, x, y)),
        "the bot's head at ({x}, {y}): {:?}",
        rgb(&image, x, y)
    );
}

#[test]
fn render_captures_the_listed_ticks_and_writes_the_files_of_sim() {
    let dir = temp_dir("ferro_render", "ticks");
    let Some(data) = render_ok(&[
        "render",
        "scenes/range_a.ron",
        "--shot",
        "12,0",
        "--camera",
        "cam_overview",
        "--width",
        "96",
        "--height",
        "54",
        "--out",
        arg(&dir),
    ]) else {
        return;
    };
    assert_eq!(data["ticks"], 13, "up to the last shot");
    let shots = data["shots"].as_array().expect("shots");
    let ticks: Vec<u64> = shots
        .iter()
        .map(|s| s["tick"].as_u64().expect("a tick"))
        .collect();
    assert_eq!(ticks, [0, 12]);
    assert_eq!(shots[1]["png"], "shots/cam_overview_12.png");
    assert_ne!(
        shots[0]["state_hash"], shots[1]["state_hash"],
        "the bot moved"
    );
    let sidecar = read_json(&dir.join("shots/cam_overview_12.json"));
    assert_eq!(sidecar["tick"], 12);
    assert_eq!(
        sidecar["frame"]["tick"], 12,
        "the renderer's frame has the same tick"
    );

    // The same run files as `ferro sim`: equal events and hashes, run.json lists the shots.
    let sim = temp_dir("ferro_render", "ticks_sim");
    let out = ferro(&[
        "sim",
        "scenes/range_a.ron",
        "--ticks",
        "13",
        "--out",
        arg(&sim),
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    for file in ["events.jsonl", "hashes.jsonl"] {
        assert_eq!(
            fs::read(dir.join(file)).expect("render file"),
            fs::read(sim.join(file)).expect("sim file"),
            "{file}"
        );
    }
    let run = read_json(&dir.join("run.json"));
    assert_eq!(run["final_hash"], data["final_hash"]);
    let listed: Vec<&str> = run["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f.as_str().expect("a path"))
        .collect();
    assert!(
        listed.contains(&"shots/cam_overview_0.png")
            && listed.contains(&"shots/cam_overview_12.json")
    );

    let image = load(&dir.join("shots/cam_overview_0.png"));
    assert!(is_sky(rgb(&image, 48, 1)), "{:?}", rgb(&image, 48, 1));
    assert!(is_gray(rgb(&image, 48, 50)), "{:?}", rgb(&image, 48, 50));
}

#[test]
fn debug_views_name_their_file_and_show_raw_values() {
    let dir = temp_dir("ferro_render", "albedo");
    let Some(data) = render_ok(&[
        "shot",
        "scenes/range_a.ron",
        "--camera",
        "cam_overview",
        "--view",
        "albedo",
        "--tick",
        "0",
        "--width",
        "160",
        "--height",
        "90",
        "--out",
        arg(&dir),
    ]) else {
        return;
    };
    assert_eq!(data["ticks"], 1);
    assert_eq!(data["shots"][0]["png"], "shots/cam_overview_0_albedo.png");
    let image = load(&dir.join("shots/cam_overview_0_albedo.png"));
    assert_eq!(
        rgb(&image, 80, 1),
        [0, 0, 0],
        "debug views have a black sky (ADR-0024)"
    );
    let sidecar = read_json(&dir.join("shots/cam_overview_0_albedo.json"));
    assert_eq!(sidecar["view"], "albedo");
    assert_eq!(sidecar["frame"]["settings"]["debug_view"], "albedo");
}

#[test]
fn a_sheet_has_a_labeled_cell_per_camera_and_view() {
    let dir = temp_dir("ferro_render", "sheet");
    let Some(data) = render_ok(&[
        "sheet",
        "scenes/range_a.ron",
        "--views",
        "lit,normals",
        "--width",
        "96",
        "--height",
        "54",
        "--out",
        arg(&dir),
    ]) else {
        return;
    };
    let sheet = &data["shots"][0];
    assert_eq!(sheet["png"], "shots/sheet_loaded.png");
    assert_eq!(
        sheet["cameras"],
        serde_json::json!(["cam_player_start", "cam_overview"])
    );
    assert_eq!(sheet["views"], serde_json::json!(["lit", "normals"]));
    let image = load(&dir.join("shots/sheet_loaded.png"));
    let (width, height) = image.dimensions();
    assert!(
        width > 2 * 96 && height > 2 * 54,
        "two columns, two rows: {width}x{height}"
    );
    let sidecar = read_json(&dir.join("shots/sheet_loaded.json"));
    let cells = sidecar["cells"].as_array().expect("cells");
    let shown: Vec<(&str, &str)> = cells
        .iter()
        .map(|c| {
            (
                c["camera"].as_str().expect("camera"),
                c["view"].as_str().expect("view"),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("cam_player_start", "lit"),
            ("cam_player_start", "normals"),
            ("cam_overview", "lit"),
            ("cam_overview", "normals")
        ]
    );

    // The default view alone: still one row per camera (the same two rows), in one column
    // (narrower: the labels set the width of a cell).
    let Some(data) = render_ok(&[
        "sheet",
        "scenes/range_a.ron",
        "--width",
        "96",
        "--height",
        "54",
        "--out",
        arg(&dir),
    ]) else {
        return;
    };
    assert_eq!(data["shots"][0]["views"], serde_json::json!(["lit"]));
    let (lit_width, lit_height) = load(&dir.join("shots/sheet_loaded.png")).dimensions();
    assert_eq!(lit_height, height, "two rows: {lit_width}x{lit_height}");
    assert!(
        lit_width < width / 2 + 16,
        "one column: {lit_width}x{lit_height} (two columns: {width}x{height})"
    );
}

#[test]
fn camera_and_content_problems_are_user_errors() {
    let dir = temp_dir("ferro_render", "errors");
    let Some(error) = render_err(
        1,
        &[
            "shot",
            "scenes/range_a.ron",
            "--camera",
            "cam_ovreview",
            "--out",
            arg(&dir),
        ],
    ) else {
        return;
    };
    assert_eq!(error["kind"], "not_found");
    assert_eq!(
        error["message"],
        "no entity is called `cam_ovreview`; cameras: cam_player_start, cam_overview"
    );
    let Some(error) = render_err(1, &["shot", "builtin:arena", "--out", arg(&dir)]) else {
        return;
    };
    assert_eq!(error["kind"], "not_found");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("the scene has no camera")),
        "{error}"
    );
    // `--set` bypasses the loader's checks: the extract finds the missing material.
    let Some(error) = render_err(
        1,
        &[
            "shot",
            "scenes/range_a.ron",
            "--set",
            "bot_1/head:MeshRenderer.material=\"materials/gone.ron\"",
            "--width",
            "32",
            "--height",
            "18",
            "--out",
            arg(&dir),
        ],
    ) else {
        return;
    };
    assert_eq!(error["kind"], "validation");
    let diagnostics = error["diagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics[0]["field"], "bot_1/head:MeshRenderer.material");
    assert_eq!(diagnostics[1]["file"], "materials/gone.ron");
    assert!(
        dir.join("run.json").is_file(),
        "the run files are written even when the shot fails"
    );
}

#[test]
fn the_human_output_lists_the_images() {
    let dir = temp_dir("ferro_render", "text");
    // With --json first: it says whether this machine has a GPU at all.
    let shot = [
        "shot",
        "scenes/range_a.ron",
        "--width",
        "64",
        "--height",
        "36",
    ];
    let mut line = shot.to_vec();
    line.extend(["--out", arg(&dir)]);
    if render_ok(&line).is_none() {
        return;
    }
    let out = ferro(&line);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert!(
        lines[0].starts_with("scenes/range_a.ron: 0 ticks at 128 Hz, seed 42, final hash "),
        "{text}"
    );
    assert!(lines[1].starts_with("rendered on "), "{text}");
    assert!(
        lines[2]
            .ends_with("cam_player_start_loaded.png (after loading, cam_player_start, lit, 64x36)"),
        "{text}"
    );
    assert_eq!(lines[3], format!("run files in {}", dir.display()));

    let out = ferro(&[
        "sheet",
        "scenes/range_a.ron",
        "--views",
        "lit,albedo",
        "--width",
        "32",
        "--height",
        "18",
        "--out",
        arg(&dir),
    ]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains(
            "sheet_loaded.png (2 x 2: cameras cam_player_start, cam_overview, views lit, albedo)"
        ),
        "{text}"
    );
}

#[test]
fn a_missing_adapter_is_gpu_unavailable_with_exit_code_3() {
    let dir = temp_dir("ferro_render", "no_gpu");
    let out = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(["shot", "scenes/range_a.ron", "--out", arg(&dir), "--json"])
        .env("WGPU_ADAPTER_NAME", "no adapter is called like this")
        .output()
        .expect("the ferro binary should start");
    assert_eq!(code(&out), Some(3), "{}", stderr(&out));
    let doc = json_stdout(&out);
    assert_eq!(doc["error"]["kind"], "gpu_unavailable");
    let message = doc["error"]["message"].as_str().expect("a message");
    assert!(
        message.contains("WGPU_ADAPTER_NAME") && message.contains("lavapipe"),
        "the message says what to install or set: {message}"
    );
}

#[test]
fn arguments_are_checked_before_any_rendering() {
    let out = ferro(&[
        "render",
        "scenes/range_a.ron",
        "--shot",
        "10",
        "--ticks",
        "5",
        "--json",
    ]);
    assert_eq!(code(&out), Some(1));
    let doc = json_stdout(&out);
    assert_eq!(doc["error"]["kind"], "usage");
    let out = ferro(&["shot", "scenes/range_a.ron", "--view", "normal", "--json"]);
    assert_eq!(code(&out), Some(1));
    let message = json_stdout(&out)["error"]["message"].to_string();
    assert!(message.contains("unknown view `normal`"), "{message}");
    let out = ferro(&["render", "scenes/range_a.ron", "--json"]);
    assert_eq!(code(&out), Some(1), "--shot is required");
}

#[test]
fn a_scene_from_another_content_folder_renders_its_own_materials() {
    let content = temp_dir("ferro_render", "content");
    copy_dir(&trainer_content(), &content);
    fs::write(
        content.join("materials/bot_red.ron"),
        "Material(model: Unlit, albedo_tint: (0.0, 1.0, 0.0))",
    )
    .expect("write");
    let dir = temp_dir("ferro_render", "content_out");
    let Some(data) = render_ok(&[
        "shot",
        "scenes/range_a.ron",
        "--content",
        arg(&content),
        "--width",
        "160",
        "--height",
        "90",
        "--out",
        arg(&dir),
    ]) else {
        return;
    };
    let sidecar = read_json(&dir.join(data["shots"][0]["json"].as_str().expect("json")));
    let image = load(&dir.join(data["shots"][0]["png"].as_str().expect("png")));
    let (x, y) = project(&sidecar, Vec3::new(8.0, 0.75, 4.0));
    let [r, g, b] = rgb(&image, x, y);
    // AgX desaturates the pure green of the unlit material, but it stays green.
    assert!(
        g > r + 80 && g > b + 80,
        "the unlit green bot: {:?}",
        [r, g, b]
    );
}

#[test]
fn the_course_is_seen_through_the_players_eye() {
    let dir = temp_dir("ferro_render", "course");
    let Some(data) = render_ok(&[
        "shot",
        "scenes/fps_course.ron",
        "--width",
        "320",
        "--height",
        "180",
        "--out",
        arg(&dir),
    ]) else {
        return;
    };
    let shot = &data["shots"][0];
    assert_eq!(
        shot["camera"], "player/eye",
        "the primary camera (ADR-0113)"
    );
    assert_eq!(shot["png"], "shots/player-eye_loaded.png");
    let sidecar = read_json(&dir.join("shots/player-eye_loaded.json"));
    let camera: Camera =
        serde_json::from_value(sidecar["frame"]["camera"].clone()).expect("a camera");
    assert!(
        camera
            .transform
            .translation
            .abs_diff_eq(Vec3::new(0.0, 1.62, 0.0), 1e-5),
        "at eye height above the start: {}",
        camera.transform.translation
    );
    assert!(camera.transform.forward().abs_diff_eq(Vec3::NEG_Z, 1e-5));
    let image = load(&dir.join("shots/player-eye_loaded.png"));
    assert!(
        is_sky(rgb(&image, 160, 3)),
        "sky at the top: {:?}",
        rgb(&image, 160, 3)
    );
    let (x, y) = project(&sidecar, Vec3::new(0.0, 1.5, -14.0));
    assert!(
        is_gray(rgb(&image, x, y)),
        "the wall ahead at ({x}, {y}): {:?}",
        rgb(&image, x, y)
    );
    let (x, y) = project(&sidecar, Vec3::new(-3.0, 1.0, -10.0));
    assert!(
        is_red(rgb(&image, x, y)),
        "the bot on the left at ({x}, {y}): {:?}",
        rgb(&image, x, y)
    );
}

#[test]
fn the_style_of_the_scene_sets_the_look_and_a_broken_one_is_a_content_error() {
    let content = temp_dir("ferro_render", "style");
    copy_dir(&trainer_content(), &content);
    fs::write(
        content.join("style/default.ron"),
        "Style(exposure_ev: -2.0, tonemapper: aces_fitted)",
    )
    .expect("write");
    let dir = temp_dir("ferro_render", "style_out");
    let shot = |dir: &Path| {
        [
            "shot".to_owned(),
            "scenes/range_a.ron".to_owned(),
            "--content".to_owned(),
            arg(&content).to_owned(),
            "--width".to_owned(),
            "64".to_owned(),
            "--height".to_owned(),
            "36".to_owned(),
            "--out".to_owned(),
            arg(dir).to_owned(),
        ]
    };
    let line = shot(&dir);
    let line: Vec<&str> = line.iter().map(String::as_str).collect();
    let Some(data) = render_ok(&line) else {
        return;
    };
    let sidecar = read_json(&dir.join(data["shots"][0]["json"].as_str().expect("json")));
    let settings = &sidecar["frame"]["settings"];
    assert_eq!(
        (&settings["exposure_ev"], &settings["tonemapper"]),
        (&Value::from(-2.0), &Value::from("aces_fitted"))
    );

    fs::write(
        content.join("style/default.ron"),
        "Style(\n    bloom: (intensity: 9.0),\n)\n",
    )
    .expect("write");
    let Some(error) = render_err(1, &line) else {
        return;
    };
    assert_eq!(error["kind"], "validation");
    let lines = common::diagnostic_lines(&error["diagnostics"]);
    assert!(lines[0].contains("Style.file"), "{lines:?}");
    assert!(
        lines.iter().any(
            |line| line.starts_with("style/default.ron:2:") && line.contains("bloom.intensity")
        ),
        "the style's own diagnostic: {lines:?}"
    );
}

/// A recording for the trainer's range: walk forward, turn and click (the range has no player,
/// so only the input frames, part of the state, change).
fn range_recording() -> String {
    ferro_input::ScriptedInput::new(
        ferro_core::TickRate::DEFAULT,
        ferro_input::LookSettings::default(),
    )
    .axis(0, "MoveForward", 1.0)
    .mouse(2, 40.0, -3.0)
    .fire(3, 0.5, 1.0)
    .length(8)
    .build(&ferro_app::engine::default_bindings())
    .expect("a valid script")
    .to_ron()
    .expect("RON text")
}

#[test]
fn input_recordings_are_checked_before_the_gpu_opens() {
    let builtin = common::failure(
        1,
        &[
            "render",
            "builtin:arena",
            "--shot",
            "0",
            "--input",
            "x.input.ron",
        ],
    );
    assert_eq!(builtin["kind"], "usage");
    let missing = common::failure(
        1,
        &[
            "shot",
            "scenes/range_a.ron",
            "--tick",
            "1",
            "--input",
            "nope.input.ron",
        ],
    );
    assert_eq!(missing["kind"], "not_found");
}

#[test]
fn render_replays_an_input_recording_like_sim() {
    let dir = temp_dir("ferro_render", "input");
    let recording = dir.join("range.input.ron");
    common::write(&dir, "range.input.ron", range_recording());
    let out = dir.join("render");
    let Some(data) = render_ok(&[
        "render",
        "scenes/range_a.ron",
        "--shot",
        "4",
        "--input",
        arg(&recording),
        "--width",
        "64",
        "--height",
        "36",
        "--out",
        arg(&out),
    ]) else {
        return;
    };
    let sim = common::success(
        "sim",
        &[
            "scenes/range_a.ron",
            "--input",
            arg(&recording),
            "--ticks",
            "5",
            "--out",
            arg(&dir.join("sim")),
        ],
    );
    assert_eq!(data["shots"][0]["state_hash"], sim["final_hash"]);
    let plain = common::success(
        "sim",
        &[
            "scenes/range_a.ron",
            "--ticks",
            "5",
            "--out",
            arg(&dir.join("plain")),
        ],
    );
    assert_ne!(
        data["shots"][0]["state_hash"], plain["final_hash"],
        "the input frames are part of the state"
    );
}
