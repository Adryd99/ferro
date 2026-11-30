//! The definition of done of M8 end to end (design §11, ADR-0155, ADR-0156): the trainer's
//! shooting scenario `scenarios/m8_shot_effects.ron` passes with each shot, its sound request and
//! its sound line in the tick of the shot, and the session it records, rendered by `ferro render
//! --input`, shows the muzzle flash, the sparks, the bullet hole and the blood where the shots put
//! them, checked with pixel probes and the counters of each frame; the first frame shows the
//! course's floor decal and smoke column.
//!
//! The renders need a GPU: without one the test writes `skipped <test>: <reason>` on the process
//! stderr and passes, unless `FERRO_GPU_REQUIRE=1` (ADR-0023).

mod common;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use common::{arg, code, ferro, json_stdout, stderr, success, temp_dir};
use ferro_app::gameplay::muzzle;
use ferro_core::AssetPath;
use ferro_core::math::Vec3;
use ferro_render::Camera;
use ferro_scene::ShotEffects;
use ferro_testkit::RgbaImage;
use serde_json::Value;

/// The scenario of the definition of done.
const SCENARIO: &str = "scenarios/m8_shot_effects.ron";

/// Its scene.
const COURSE: &str = "scenes/fps_course.ron";

/// The tick of the shot at the wall.
const WALL_SHOT: u64 = 270;

/// The tick of the shot at the bot's head.
const BOT_SHOT: u64 = 500;

/// The ticks rendered: the start, the wall before its shot, the flash, the sparks (the round
/// arrives 1.5 ticks after the press), the hole once the dust has settled, the bot before its
/// shot and the blood.
const FRAMES: [u64; 7] = [0, 269, 270, 276, 460, 499, 508];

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

/// Runs the scenario into `out` and returns its run folder, after checking that it passed.
fn run_scenario(out: &Path) -> PathBuf {
    let data = success("scenario", &[SCENARIO, "--out", arg(out)]);
    let entry = &data["scenarios"][0];
    assert_eq!(entry["outcome"], "passed", "{entry}");
    assert_eq!(entry["completed_ticks"], entry["run_ticks"]);
    out.join("scenarios/m8_shot_effects")
}

/// The lines of an `events.jsonl`.
fn events(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join("events.jsonl"))
        .expect("events.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect()
}

/// The `data` of the `Shot` event of `tick`.
fn shot_at(events: &[Value], tick: u64) -> Value {
    events
        .iter()
        .find(|event| event["kind"] == "Shot" && event["tick"] == tick)
        .map(|event| event["data"].clone())
        .unwrap_or_else(|| panic!("no Shot at tick {tick}"))
}

/// A JSON array of three numbers as a vector.
fn vec3(value: &Value) -> Vec3 {
    let parts: Vec<f32> = value
        .as_array()
        .expect("three numbers")
        .iter()
        .map(|number| number.as_f64().expect("a number") as f32)
        .collect();
    Vec3::new(parts[0], parts[1], parts[2])
}

#[test]
fn every_shot_has_its_sound_request_and_sound_line_in_its_tick() {
    let dir = run_scenario(&temp_dir("ferro_shot_effects", "log"));
    let events = events(&dir);
    let shots: Vec<(u64, &str, &str)> = events
        .iter()
        .filter(|event| {
            ["Shot", "Kill", "PlaySound", "SoundPlayed"]
                .contains(&event["kind"].as_str().unwrap_or(""))
        })
        .map(|event| {
            (
                event["tick"].as_u64().expect("a tick"),
                event["kind"].as_str().expect("a kind"),
                event["entity"].as_str().expect("an entity"),
            )
        })
        .collect();
    assert_eq!(
        shots,
        [
            (WALL_SHOT, "Shot", "wall"),
            (WALL_SHOT, "PlaySound", "player"),
            (WALL_SHOT, "SoundPlayed", "player"),
            (BOT_SHOT, "Shot", "bot_1"),
            (BOT_SHOT, "Kill", "bot_1"),
            // The trainer's headshot and kill sounds (ADR-0179), asked for in `Gameplay`, then the
            // gunshot of the shot effects.
            (BOT_SHOT, "PlaySound", "player"),
            (BOT_SHOT, "PlaySound", "player"),
            (BOT_SHOT, "PlaySound", "player"),
            (BOT_SHOT, "SoundPlayed", "player"),
            (BOT_SHOT, "SoundPlayed", "player"),
            (BOT_SHOT, "SoundPlayed", "player"),
        ]
    );
    for event in events
        .iter()
        .filter(|event| event["kind"] == "Shot" || event["kind"] == "Kill")
    {
        assert_eq!(event["by"], "player", "{event}");
    }
    for tick in [WALL_SHOT, BOT_SHOT] {
        let shot = shot_at(&events, tick);
        // The gunshot's lines among the trainer's other sounds of the tick.
        let of_tick = |kind: &str| {
            events
                .iter()
                .find(|event| {
                    event["kind"] == kind
                        && event["tick"] == tick
                        && [&event["data"]["sound"], &event["data"]["file"]]
                            .iter()
                            .any(|name| name.as_str().is_some_and(|name| name.contains("gunshot")))
                })
                .map(|event| event["data"].clone())
                .unwrap_or_else(|| panic!("no {kind} at tick {tick}"))
        };
        // The player's ShotEffects ask for the gunshot from the eye the shot left (ADR-0155).
        let request = of_tick("PlaySound");
        assert_eq!(request["sound"], "sounds/gunshot.ron");
        assert_eq!(request["emitter"], shot["by"], "played by the shooter");
        assert_eq!(request["position"], shot["origin"]);
        // The audio plays the generated WAV on the effects bus, in the head (no `spatial`).
        let played = of_tick("SoundPlayed");
        assert_eq!(played["file"], "sounds/gunshot.wav");
        assert_eq!(played["bus"], "Sfx");
        assert_eq!(played["tick"], tick);
        assert_eq!(played["pan"], 0.0);
    }
    let wall = shot_at(&events, WALL_SHOT);
    assert!(
        wall["part"].is_null(),
        "world geometry: a hole, sparks and dust"
    );
    assert_eq!(wall["normal"], serde_json::json!([0.0, 0.0, 1.0]));
    let bot = shot_at(&events, BOT_SHOT);
    assert_eq!(bot["part"], "head", "a hitbox: blood");
}

/// The data of a render that succeeded, or `None` (after reporting the skip) without a GPU.
fn render(args: &[&str]) -> Option<Value> {
    let (out, doc) = try_render(args)?;
    assert_eq!(code(&out), Some(0), "{args:?}\nstderr: {}", stderr(&out));
    Some(doc["data"].clone())
}

/// The process output and the JSON envelope of `ferro render <args> --json`, or `None` (after
/// reporting the skip) without a GPU.
fn try_render(args: &[&str]) -> Option<(std::process::Output, Value)> {
    let mut line = vec!["render"];
    line.extend_from_slice(args);
    line.push("--json");
    let out = ferro(&line);
    let doc = json_stdout(&out);
    if doc["error"]["kind"] == "gpu_unavailable" {
        assert!(
            !gpu_required(),
            "FERRO_GPU_REQUIRE is set, but no adapter is usable: {}",
            doc["error"]["message"]
        );
        assert_eq!(code(&out), Some(3));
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
    Some((out, doc))
}

#[test]
fn shot_effects_out_of_range_are_errors_at_their_field_from_the_first_frame() {
    // `--set` writes past the loader's limits (ADR-0099): a hole of 0.1 mm, whose box the
    // renderer would refuse in every frame after the first hit on the wall (an internal error on
    // `bullet_holes.decals[0].transform`). The shots leave no such hole, and every frame names
    // the content field instead (ADR-0155), before any shot.
    let out = temp_dir("ferro_shot_effects", "small_hole");
    let Some((process, doc)) = try_render(&[
        COURSE,
        "--shot",
        "0",
        "--set",
        "player:ShotEffects.hole.size=0.0001",
        "--out",
        arg(&out),
    ]) else {
        return;
    };
    assert_eq!(code(&process), Some(1), "{doc}");
    let error = &doc["error"];
    assert_eq!(error["kind"], "validation", "{doc}");
    let fields: Vec<&str> = error["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter_map(|diagnostic| diagnostic["field"].as_str())
        .collect();
    assert_eq!(fields, ["player:ShotEffects.hole.size"], "{doc}");
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.contains("expected a size in meters from 0.001 (1 mm) to 1, found 0.0001"),
        "{message}"
    );
}

/// One rendered frame: its image and its sidecar.
struct Frame {
    image: RgbaImage,
    sidecar: Value,
}

impl Frame {
    /// The frame of `tick` that `ferro render` wrote in `dir`.
    fn load(dir: &Path, tick: u64) -> Self {
        let stem = dir.join(format!("shots/player-eye_{tick}"));
        let sidecar = fs::read_to_string(stem.with_extension("json")).expect("the sidecar");
        Self {
            image: ferro_testkit::image_io::load_rgba(&stem.with_extension("png")).expect("a PNG"),
            sidecar: serde_json::from_str(&sidecar).expect("JSON"),
        }
    }

    /// A counter of the frame's metrics.
    fn metric(&self, name: &str) -> u64 {
        self.sidecar["frame"]["metrics"][name]
            .as_u64()
            .unwrap_or_else(|| panic!("no metric {name}"))
    }

    /// The pixel where the frame's camera sees `point`.
    fn project(&self, point: Vec3) -> (i64, i64) {
        let camera: Camera =
            serde_json::from_value(self.sidecar["frame"]["camera"].clone()).expect("a camera");
        let (width, height) = (
            self.sidecar["width"].as_f64().expect("width") as f32,
            self.sidecar["height"].as_f64().expect("height") as f32,
        );
        let clip = camera.view_projection(width / height) * point.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(
            clip.w > 0.0 && ndc.x.abs() < 1.0 && ndc.y.abs() < 1.0,
            "{point} is not in view"
        );
        (
            ((ndc.x * 0.5 + 0.5) * width) as i64,
            ((0.5 - ndc.y * 0.5) * height) as i64,
        )
    }

    /// The pixels within `radius` of `(x, y)`, clipped to the image.
    fn around(&self, (x, y): (i64, i64), radius: i64) -> Vec<[i32; 3]> {
        let (width, height) = self.image.dimensions();
        let mut pixels = Vec::new();
        for py in (y - radius)..=(y + radius) {
            for px in (x - radius)..=(x + radius) {
                if let (Ok(px), Ok(py)) = (u32::try_from(px), u32::try_from(py))
                    && px < width
                    && py < height
                {
                    let [r, g, b, _] = self.image.get_pixel(px, py).0;
                    pixels.push([i32::from(r), i32::from(g), i32::from(b)]);
                }
            }
        }
        pixels
    }
}

/// Rec. 709 luma of an sRGB pixel, in 0–255.
fn luma([r, g, b]: [i32; 3]) -> f32 {
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

/// The player's shot effects as the course loads them.
fn player_shot_effects() -> ShotEffects {
    let game = angle_trainer::GAME;
    let root = game.content_root();
    let scene = game
        .load_scene(&root, &AssetPath::parse(COURSE).expect("a path"))
        .unwrap_or_else(|error| panic!("{error}"));
    let player = scene.entity("player").expect("the player");
    serde_json::from_value(player.components["ShotEffects"].clone()).expect("shot effects")
}

#[test]
fn the_rendered_session_shows_the_flash_the_sparks_the_hole_and_the_blood() {
    let scenario = run_scenario(&temp_dir("ferro_shot_effects", "session"));
    let report: Value = serde_json::from_str(
        &fs::read_to_string(scenario.join("report.json")).expect("report.json"),
    )
    .expect("JSON");
    let session = scenario.join("session.input.ron");
    let out = temp_dir("ferro_shot_effects", "frames");
    let ticks: Vec<String> = FRAMES.iter().map(u64::to_string).collect();
    let ticks = ticks.join(",");
    let Some(data) = render(&[
        COURSE,
        "--input",
        arg(&session),
        "--shot",
        &ticks,
        "--ticks",
        "640",
        "--out",
        arg(&out),
    ]) else {
        return;
    };
    // The replay of the recorded session is the scenario's run (ADR-0162).
    assert_eq!(data["final_hash"], report["final_hash"]);
    let events = events(&out);
    let wall = shot_at(&events, WALL_SHOT);
    let bot = shot_at(&events, BOT_SHOT);
    let frame = |tick: u64| Frame::load(&out, tick);
    let (start, before_wall, flash, sparks, hole) =
        (frame(0), frame(269), frame(270), frame(276), frame(460));
    let (before_bot, blood) = (frame(499), frame(508));

    // The course's scenery at the start (ADR-0154): the smoke column draws and the yellow arrow
    // painted on the floor 3.5 m ahead is the one decal in view.
    assert_eq!(start.metric("visible_decals"), 1, "the floor's arrow");
    assert_eq!(start.metric("particle_draw_calls"), 1, "the smoke column");
    let arrow = start.around(start.project(Vec3::new(0.0, 0.0, -3.5)), 0)[0];
    let [r, _, b] = arrow;
    assert!(r > 170 && r - b > 40, "the arrow is yellow: {arrow:?}");

    // Before the wall's shot only the smoke column draws, out of view; no decal is in view.
    assert_eq!(before_wall.metric("particle_draw_calls"), 1);
    assert_eq!(before_wall.metric("visible_decals"), 0);

    // The shot's tick: the muzzle flash and the tracer start at the muzzle, right of, below and
    // in front of the eye (the player's `muzzle_offset`), and glow white there.
    let effects = player_shot_effects();
    let at = muzzle(
        vec3(&wall["origin"]),
        vec3(&wall["direction"]),
        effects.muzzle_offset,
    );
    let flashed = flash.around(flash.project(at), 1);
    let unlit = before_wall.around(before_wall.project(at), 1);
    let brightest = |pixels: &[[i32; 3]]| pixels.iter().map(|p| luma(*p)).fold(0.0, f32::max);
    assert!(
        brightest(&flashed) > 240.0 && brightest(&unlit) < 225.0,
        "the flash at the muzzle: {flashed:?}, before: {unlit:?}"
    );
    assert!(
        flash.metric("live_particles") >= before_wall.metric("live_particles") + 10,
        "the flash's sprites, streaks, smoke and the tracer"
    );
    assert!(flash.metric("particle_draw_calls") > 1);
    assert_eq!(flash.metric("visible_decals"), 0, "the round is in flight");

    // Six ticks later the round has hit the wall: warm sparks fly around the point hit and the
    // bullet hole is in view.
    let point = vec3(&wall["point"]);
    let warm = |frame: &Frame| {
        frame
            .around(frame.project(point), 30)
            .iter()
            .filter(|[r, _, b]| *r >= 215 && r - b >= 15)
            .count()
    };
    assert!(
        warm(&sparks) >= 20 && warm(&before_wall) == 0,
        "sparks around the hit: {} warm pixels, {} before",
        warm(&sparks),
        warm(&before_wall)
    );
    assert_eq!(sparks.metric("visible_decals"), 1, "the bullet hole");
    assert!(sparks.metric("live_particles") > flash.metric("live_particles"));

    // Once the dust has settled the hole stays: a dark crater where the round hit, on a wall
    // that was evenly lit there (about 178 with the trainer's exposure of -0.8 EV); only the
    // smoke column still draws.
    let darkest = |pixels: &[[i32; 3]]| pixels.iter().map(|p| luma(*p)).fold(255.0, f32::min);
    let crater = hole.around(hole.project(point), 2);
    let plain = before_wall.around(before_wall.project(point), 2);
    assert!(
        darkest(&crater) < 130.0 && darkest(&plain) > 165.0,
        "the hole: {crater:?}, the wall before: {plain:?}"
    );
    assert_eq!(hole.metric("visible_decals"), 1);
    assert_eq!(
        hole.metric("particle_draw_calls"),
        1,
        "the shot's effects ended"
    );

    // The head shot: blood where the round hit the head, darker and redder than the head was.
    let head = vec3(&bot["point"]);
    let before = before_bot.around(before_bot.project(head), 20);
    let after = blood.around(blood.project(head), 20);
    let stained = before
        .iter()
        .zip(&after)
        .filter(|(was, now)| was[1] - now[1] >= 15 && now[0] - now[1] >= 60)
        .count();
    assert!(stained >= 20, "{stained} stained pixels around the head");
    assert!(blood.metric("particle_draw_calls") > before_bot.metric("particle_draw_calls"));
    assert_eq!(
        blood.metric("visible_decals"),
        0,
        "characters show no decals"
    );
}
