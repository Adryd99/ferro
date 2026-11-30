//! The input of scenarios in the runner (ADR-0162): `look_at` on entities, children, hitboxes
//! and moving targets, actions pressed, held and released, the recorded session replayed with
//! the same hashes, recordings checked against the bindings, the checks before running, a
//! `look_at` that stops the run, and the sound lines that `Event` sees.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_app::{AppBuilder, Game, IssueKind, Phase};
use ferro_audio::PlaySound;
use ferro_core::math::Vec3;
use ferro_core::{ContentRoot, Diagnostic, SimTime, Tick, Transform};
use ferro_ecs::{Component, Entity, World};
use ferro_testkit::runner::{self, RunnerError, RunnerOptions, SESSION_INPUT, ScenarioRun};
use ferro_testkit::scenario::{Outcome, Scenario, ScenarioOutcome};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Moves its entity by `step` meters every tick: a target that runs.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Mover {
    step: [f32; 3],
}

/// Despawns its entity during tick `at`.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
struct Doomed {
    at: u64,
}

fn movers(world: &mut World) {
    for (_, (mover, transform)) in &mut world.query::<(&Mover, &mut Transform)>() {
        transform.translation += Vec3::from_array(mover.step);
    }
}

fn doom(world: &mut World) {
    let tick = world.resource::<SimTime>().tick.0;
    let due: Vec<Entity> = world
        .query::<&Doomed>()
        .iter()
        .filter(|(_, doomed)| doomed.at == tick)
        .map(|(entity, _)| entity)
        .collect();
    for entity in due {
        world.commands().despawn(entity);
    }
}

/// Asks for a beep from `speaker`, if the scene has one, at tick 3.
fn beeper(world: &mut World) {
    if world.resource::<SimTime>().tick != Tick(3) {
        return;
    }
    if let Some(speaker) = world.find_by_name("speaker") {
        world.send_event(PlaySound::new("sounds/beep.ron").with_emitter(speaker));
    }
}

fn setup(builder: &mut AppBuilder) {
    builder
        .register::<Mover>()
        .register::<Doomed>()
        .add_system(Phase::Gameplay, "movers", movers)
        .add_system(Phase::Gameplay, "doom", doom)
        .add_system(Phase::Gameplay, "beeper", beeper);
}

/// The test game; the tests pass their own content folders.
const GAME: Game = Game {
    name: "tracking",
    description: "targets for the input tests of the runner",
    content_dir: "unused: the tests pass their own content root",
    setup,
};

/// A floor, a player with a hitscan weapon that looks from its eye 1.5 m above its feet (the
/// child marked `Eye`, where its shots start too), a still target, a dummy with a chest hitbox,
/// a target with a hitbox that runs along +X and one that disappears at tick 2.
const RANGE: &str = r#"Scene(
    seed: 4,
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0)),
         components: { "Collider": (shape: Box(half_extents: (30, 0.5, 30))) }),
        (name: "player",
         components: {
             "CharacterController": (),
             "InputControlled": (),
             "ViewAngles": (yaw: 0, pitch: 0),
             "Hitscan": (range_m: 100.0, eye_height: 1.5),
         },
         children: [(name: "eye", transform: (pos: (0, 1.5, 0)), components: { "Eye": () })]),
        (name: "target", transform: (pos: (4, 1.5, -4))),
        (name: "dummy", transform: (pos: (-3, 0, -3), yaw_deg: 90),
         components: { "Hitboxes": (parts: [
             (name: "chest", shape: Sphere(radius: 0.2), offset: (translation: (0, 1.2, 0.5))),
         ]) }),
        (name: "runner", transform: (pos: (0, 1.5, -10)),
         components: {
             "Mover": (step: (0.25, 0, 0)),
             "Hitboxes": (parts: [(name: "core", shape: Sphere(radius: 0.3))]),
         }),
        (name: "doomed", transform: (pos: (0, 3, -5)), components: { "Doomed": (at: 2) }),
    ],
)"#;

/// Nothing the input controls.
const STILL: &str = r#"Scene(entities: [(name: "target", transform: (pos: (1, 0, -1)))])"#;

/// A controlled entity without a view.
const BLIND: &str = r#"Scene(entities: [
    (name: "player", components: { "InputControlled": () }),
    (name: "target", transform: (pos: (1, 0, -1))),
])"#;

/// A listener and a speaker the beeper plays from.
const SPEAKER: &str = r#"Scene(entities: [
    (name: "listener", components: { "AudioListener": () }),
    (name: "speaker", transform: (pos: (3, 0, -4))),
])"#;

/// The script of [`looking`]: the view goes to a still target, a hitbox, a running target (with
/// a shot), then the player walks for 20 ticks.
const SCRIPT: &str = r#"Script([
        (tick: 0, look_at: "target"),
        (tick: 5, look_at: "dummy/chest"),
        (tick: 9, look_at: "runner", action: Fire),
        (tick: 10, action: MoveForward, hold_ticks: 20),
    ])"#;

/// A 60-tick scenario of the range with `input`; its `At` ticks keep the states the test needs.
/// The shot of tick 9 hits the runner where the screen showed it when the tick started, which
/// is where `look_at` turned the view.
fn looking(input: &str) -> String {
    format!(
        r#"Scenario(
    scene: "scenes/range.ron",
    seed: 9,
    input: {input},
    run_ticks: 60,
    expect: [
        At(tick: 0, entity: "player", check: "ViewAngles.yaw > 314.99 && ViewAngles.yaw < 315.01 && ViewAngles.pitch == 0"),
        At(tick: 4, entity: "player/eye", check: "Transform.translation.y > 1.4"),
        At(tick: 5, entity: "player", check: "ViewAngles.pitch < 0"),
        At(tick: 8, entity: "runner", check: "Transform.translation.x == 2.25"),
        At(tick: 9, entity: "player", check: "ViewAngles.pitch > -0.01 && ViewAngles.pitch < 0.01"),
        Event(kind: "Shot", by: "player", entity: "runner", within_ticks: (9, 9)),
        At(tick: 59, entity: "player", check: "Transform.translation.z < -0.2"),
        NoErrors,
    ],
)"#
    )
}

/// A fresh folder under cargo's temporary directory for integration tests.
fn temp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("runner_input")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create the folder");
    dir
}

/// Writes `bytes` to `root/file`, creating its folder.
fn write(root: &Path, file: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("create the folder");
    fs::write(path, bytes).expect("write the file");
}

/// A content folder in `dir` with the test scenes.
fn content(dir: &Path) -> ContentRoot {
    for (file, text) in [
        ("scenes/range.ron", RANGE),
        ("scenes/still.ron", STILL),
        ("scenes/blind.ron", BLIND),
    ] {
        write(dir, file, text);
    }
    ContentRoot::new(dir)
}

fn scenario(text: &str) -> Scenario {
    Scenario::parse(text, "scenarios/test.ron").expect("a valid scenario")
}

fn options(out_dir: Option<PathBuf>) -> RunnerOptions {
    RunnerOptions {
        file: "scenarios/test.ron".to_owned(),
        out_dir,
        command: vec!["ferro".to_owned(), "scenario".to_owned()],
    }
}

/// Runs `text` on the test game with a fresh content folder named `name`.
fn run(name: &str, text: &str) -> Result<ScenarioRun, RunnerError> {
    let dir = temp_dir(name);
    runner::run(
        &GAME,
        &content(&dir.join("content")),
        &scenario(text),
        &options(None),
    )
}

/// The position of `name` in the state at `tick`.
fn position(run: &ScenarioRun, tick: u64, name: &str) -> [f64; 3] {
    let state = run.record.snapshot(tick).expect("a captured tick");
    let translation = &state.entities[name]["Transform"]["translation"];
    [0, 1, 2].map(|i| translation[i].as_f64().expect("a coordinate"))
}

/// The view of the player in the state at `tick`: (yaw, pitch).
fn view(run: &ScenarioRun, tick: u64) -> (f64, f64) {
    let state = run.record.snapshot(tick).expect("a captured tick");
    let angles = &state.entities["player"]["ViewAngles"];
    let angle = |name: &str| angles[name].as_f64().expect("an angle");
    (angle("yaw"), angle("pitch"))
}

/// Yaw (in [0, 360)) and pitch in degrees of a view from `eye` towards `point` (ADR-0050).
fn angles(eye: [f64; 3], point: [f64; 3]) -> (f64, f64) {
    let [x, y, z] = [0, 1, 2].map(|i| point[i] - eye[i]);
    let yaw = (-x).atan2(-z).to_degrees().rem_euclid(360.0);
    let pitch = y.atan2((x * x + z * z).sqrt()).to_degrees();
    (yaw, pitch)
}

fn assert_close(found: (f64, f64), expected: (f64, f64), what: &str) {
    assert!(
        (found.0 - expected.0).abs() < 1e-3 && (found.1 - expected.1).abs() < 1e-3,
        "{what}: found {found:?}, expected {expected:?}"
    );
}

#[test]
fn look_at_turns_the_view_at_once_towards_entities_hitboxes_and_moving_targets() {
    let run = run("looking", &looking(SCRIPT)).expect("the scenario runs");
    assert_eq!(
        run.result.outcome,
        ScenarioOutcome::Passed,
        "{}",
        run.result.report
    );
    // Each from the eye to the target as they were at the end of the tick before.
    assert_close(
        view(&run, 0),
        angles([0.0, 1.5, 0.0], [4.0, 1.5, -4.0]),
        "the still target, from the state after loading",
    );
    // The dummy faces +X after its yaw of 90 degrees: the chest's offset +Z points to +X.
    assert_close(
        view(&run, 5),
        angles(position(&run, 4, "player/eye"), [-2.5, 1.2, -3.0]),
        "the chest hitbox at the pose of the dummy",
    );
    assert_eq!(
        view(&run, 4),
        view(&run, 0),
        "nothing turns between the steps"
    );
    assert_close(
        view(&run, 9),
        angles(position(&run, 8, "player/eye"), position(&run, 8, "runner")),
        "the runner where it was when tick 9 started",
    );
    let walked = position(&run, 59, "player");
    assert!(
        walked[2] < -0.2 && walked[0] > 0.0,
        "towards the runner: {walked:?}"
    );
}

#[test]
fn actions_are_pressed_held_and_released_and_a_shot_samples_the_look() {
    let run = run("actions", &looking(SCRIPT)).expect("the scenario runs");
    let session = run.session.as_ref().expect("a script records its session");
    assert_eq!(session.ticks, 60, "every tick of the run");
    let frame = |tick| session.frame(Tick(tick)).expect("inside the session");
    assert_ne!(frame(0).mouse, [0.0; 2], "the turn of tick 0");
    assert_eq!(
        frame(1).mouse,
        [0.0; 2],
        "the view turns in the tick of the step only"
    );
    assert_eq!(
        frame(0).axis2("Look").to_array(),
        frame(0).mouse,
        "Look follows the mouse"
    );
    let shot = frame(9);
    assert_eq!(shot.presses.len(), 1);
    assert_eq!(shot.presses[0].action, "Fire");
    assert_eq!(
        shot.presses[0].mouse, shot.mouse,
        "the shot leaves after the turn of the same tick"
    );
    assert!(shot.is_held("Fire"));
    let walk = frame(10);
    assert!(walk.is_released("Fire") && !walk.is_held("Fire"));
    assert_eq!(walk.axis("MoveForward"), 1.0);
    assert_eq!(frame(29).axis("MoveForward"), 1.0, "20 ticks from tick 10");
    assert_eq!(frame(30).axis("MoveForward"), 0.0);
    // Sparse: the turns (a mouse motion lasts its tick), the shot, the walk and its end.
    let stored: Vec<u64> = session.frames.iter().map(|f| f.tick.0).collect();
    assert_eq!(stored, [0, 5, 9, 10, 30]);
}

#[test]
fn the_session_replays_with_the_same_hash_at_every_tick() {
    let dir = temp_dir("replayed");
    let root = content(&dir.join("content"));
    let out = dir.join("out");
    let scripted = runner::run(
        &GAME,
        &root,
        &scenario(&looking(SCRIPT)),
        &options(Some(out.clone())),
    )
    .expect("the script runs");
    assert!(
        scripted.files.iter().any(|file| file == SESSION_INPUT),
        "{:?}",
        scripted.files
    );
    let text = fs::read_to_string(out.join(SESSION_INPUT)).expect("the session file");
    let session = scripted.session.as_ref().expect("a session");
    assert_eq!(text, session.to_ron().expect("RON"));
    write(&dir.join("content"), "recordings/looking.input.ron", &text);

    let replay = looking(r#"Recording("recordings/looking.input.ron")"#);
    let replayed =
        runner::run(&GAME, &root, &scenario(&replay), &options(None)).expect("the recording runs");
    assert_eq!(
        replayed.result.outcome,
        ScenarioOutcome::Passed,
        "{}",
        replayed.result.report
    );
    assert_eq!(replayed.run.hashes.len(), 60);
    assert_eq!(
        replayed.run.hashes, scripted.run.hashes,
        "the replay sees the same frames: the same state at every tick"
    );
    assert_eq!(replayed.result.final_hash, scripted.result.final_hash);
    assert!(replayed.session.is_none(), "a recording is its own session");
    assert_eq!(
        replayed.result.report.expectations,
        scripted.result.report.expectations
    );
}

#[test]
fn two_scripted_runs_are_identical() {
    let first = temp_dir("twice_a");
    let second = temp_dir("twice_b");
    let runs: Vec<ScenarioRun> = [&first, &second]
        .into_iter()
        .map(|dir| {
            runner::run(
                &GAME,
                &content(&dir.join("content")),
                &scenario(&looking(SCRIPT)),
                &options(Some(dir.join("out"))),
            )
            .expect("the scenario runs")
        })
        .collect();
    assert_eq!(runs[0].result, runs[1].result);
    assert_eq!(runs[0].run.hashes, runs[1].run.hashes);
    assert_eq!(runs[0].session, runs[1].session);
    for name in [
        "events.jsonl",
        "hashes.jsonl",
        "report.json",
        SESSION_INPUT,
        "snapshot_9.json",
    ] {
        let read = |dir: &Path| fs::read(dir.join("out").join(name)).expect("a run file");
        assert!(
            read(&first) == read(&second),
            "{name} differs between two runs"
        );
    }
}

/// The errors of an invalid scenario: `(field, message)`.
fn invalid(error: &RunnerError) -> Vec<(Option<String>, String)> {
    let RunnerError::Invalid { diagnostics, .. } = error else {
        panic!("expected an invalid scenario, found {error:?}");
    };
    diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| (d.field.clone(), d.message.clone()))
        .collect()
}

#[test]
fn scripts_are_checked_against_the_bindings_and_the_scene_before_running() {
    let scripted = |scene: &str, script: &str| {
        format!(
            r#"Scenario(scene: "scenes/{scene}.ron", seed: 1, run_ticks: 10, input: Script({script}))"#
        )
    };
    let error = run(
        "unknown_action",
        &scripted("range", "[(tick: 0, action: Fier)]"),
    )
    .expect_err("no such action");
    assert_eq!(
        invalid(&error),
        [(
            Some("input.Script[0].action".to_owned()),
            "action `Fier` is not in the game's bindings; did you mean `Fire`?".to_owned()
        )]
    );
    let error = run("look_axis", &scripted("range", "[(tick: 0, action: Look)]"))
        .expect_err("an Axis2 action");
    assert!(
        invalid(&error)[0]
            .1
            .starts_with("`Look` is an Axis2 action")
    );

    let error = run(
        "no_target",
        &scripted("range", "[(tick: 2, look_at: \"taget\")]"),
    )
    .expect_err("no such target");
    let found = invalid(&error);
    assert_eq!(found[0].0.as_deref(), Some("input.Script[0].look_at"));
    assert!(
        found[0]
            .1
            .starts_with("no entity `taget` in the scene `scenes/range.ron`")
            && found[0].1.ends_with("did you mean `target`?"),
        "{}",
        found[0].1
    );
    let error = run(
        "no_hitbox",
        &scripted("range", "[(tick: 2, look_at: \"dummy/head\")]"),
    )
    .expect_err("no such hitbox");
    assert!(
        invalid(&error)[0]
            .1
            .contains(", nor an entity `dummy` with a hitbox `head`"),
        "{:?}",
        invalid(&error)
    );
    // The view cannot turn towards the controlled entity or a part of it: its eye is where it
    // looks from.
    for (name, target, message) in [
        (
            "own_eye",
            "player/eye",
            "`player/eye` is a part of the controlled entity `player` (its eye, a child or a \
             hitbox): `look_at` turns its view towards another entity",
        ),
        (
            "itself",
            "player",
            "`player` is the controlled entity: `look_at` turns its view towards another one",
        ),
    ] {
        let script = format!("[(tick: 0, look_at: \"target\"), (tick: 1, look_at: \"{target}\")]");
        let error = run(name, &scripted("range", &script)).expect_err("its own part");
        assert_eq!(
            invalid(&error),
            [(
                Some("input.Script[1].look_at".to_owned()),
                message.to_owned()
            )]
        );
    }

    let error = run(
        "uncontrolled",
        &scripted("still", "[(tick: 0, action: Jump)]"),
    )
    .expect_err("nobody to control");
    assert_eq!(
        invalid(&error),
        [(
            Some("input".to_owned()),
            "the scene `scenes/still.ron` has no controlled entity: a script is the input of the \
             first entity with `InputControlled`"
                .to_owned()
        )]
    );
    let error = run(
        "blind",
        &scripted("blind", "[(tick: 0, look_at: \"target\")]"),
    )
    .expect_err("no view");
    assert_eq!(
        invalid(&error)[0].0.as_deref(),
        Some("input.Script[0].look_at")
    );
    assert!(invalid(&error)[0].1.contains("has no `ViewAngles`"));
    // Actions alone need no view.
    let pressing = run(
        "blind_press",
        &scripted("blind", "[(tick: 0, action: Jump)]"),
    )
    .expect("a press needs no view");
    assert_eq!(pressing.result.outcome, ScenarioOutcome::Passed);

    // A broken bindings file of the game stops a script, with its own diagnostics.
    let dir = temp_dir("bad_bindings");
    let root = content(&dir.join("content"));
    write(
        &dir.join("content"),
        "input/bindings.ron",
        "Bindings(\n    actions: [(name: \"Fire\", kind: Trigger)],\n    bindings: [],\n)\n",
    );
    let text = scripted("range", "[(tick: 0, action: Fire)]");
    let error =
        runner::run(&GAME, &root, &scenario(&text), &options(None)).expect_err("broken bindings");
    let RunnerError::Invalid { diagnostics, .. } = &error else {
        panic!("expected an invalid scenario, found {error:?}");
    };
    assert_eq!(diagnostics[0].file.as_deref(), Some("input/bindings.ron"));
    assert_eq!(diagnostics[0].line, Some(2));
}

#[test]
fn recordings_are_read_from_the_content_and_checked_against_the_bindings() {
    let dir = temp_dir("recordings");
    let root = content(&dir.join("content"));
    let sprint = r#"InputRecording(
    version: 1,
    tick_rate: 128,
    bindings_hash: "0000000000000000",
    mouse_motion_action: "Look",
    look: (sensitivity: 0.028),
    ticks: 10,
    frames: [
        (tick: 0, axes: {"MoveForward": 1.0}),
        (tick: 2, held: ["Sprint"], axes: {"MoveForward": 1.0}),
    ],
)
"#;
    write(&dir.join("content"), "recordings/sprint.input.ron", sprint);
    let replaying = |file: &str| {
        format!(
            r#"Scenario(scene: "scenes/range.ron", seed: 1, run_ticks: 10, input: Recording("{file}"))"#
        )
    };
    let error = runner::run(
        &GAME,
        &root,
        &scenario(&replaying("recordings/sprint.input.ron")),
        &options(None),
    )
    .expect_err("Sprint is not an action");
    let RunnerError::Invalid { diagnostics, .. } = &error else {
        panic!("expected an invalid scenario, found {error:?}");
    };
    let sprinting = diagnostics.iter().find(|d| d.is_error()).expect("an error");
    assert_eq!(
        sprinting.file.as_deref(),
        Some("recordings/sprint.input.ron")
    );
    assert_eq!(sprinting.line, Some(10), "{sprinting}");
    assert!(
        diagnostics.iter().any(|d| !d.is_error()),
        "the bindings hash differs too: a warning with the error"
    );

    let error = runner::run(
        &GAME,
        &root,
        &scenario(&replaying("recordings/sprnt.input.ron")),
        &options(None),
    )
    .expect_err("no such recording");
    let RunnerError::Invalid { diagnostics, .. } = &error else {
        panic!("expected an invalid scenario, found {error:?}");
    };
    let missing: &Diagnostic = &diagnostics[0];
    assert_eq!(missing.file.as_deref(), Some("scenarios/test.ron"));
    assert_eq!(missing.field.as_deref(), Some("input.Recording"));
    assert!(
        missing
            .message
            .contains("did you mean `recordings/sprint.input.ron`?"),
        "{missing}"
    );
    assert_eq!(
        runner::check_input(
            &scenario(&replaying("recordings/sprnt.input.ron")),
            &root,
            "scenarios/test.ron"
        ),
        *diagnostics,
        "what `ferro validate` reports"
    );

    // Made with other bindings but with their actions: it runs, and the run returns the
    // warning, as the warnings of the format.
    let walk = sprint.replace(
        "        (tick: 2, held: [\"Sprint\"], axes: {\"MoveForward\": 1.0}),\n",
        "",
    );
    write(&dir.join("content"), "recordings/walk.input.ron", walk);
    let text = replaying("recordings/walk.input.ron")
        .replace("run_ticks: 10", "run_ticks: 10, shots: [4, 4]");
    let walked = runner::run(&GAME, &root, &scenario(&text), &options(None)).expect("it runs");
    assert_eq!(walked.result.outcome, ScenarioOutcome::Passed);
    let warnings: Vec<(Option<&str>, Option<&str>)> = walked
        .warnings
        .iter()
        .map(|w| (w.file.as_deref(), w.field.as_deref()))
        .collect();
    assert_eq!(
        warnings,
        [
            (Some("scenarios/test.ron"), Some("shots[1]")),
            (Some("recordings/walk.input.ron"), Some("bindings_hash")),
        ],
        "{:?}",
        walked.warnings
    );
    assert!(walked.warnings.iter().all(|w| !w.is_error()));
}

#[test]
fn a_look_at_that_cannot_be_applied_stops_the_run() {
    let text = r#"Scenario(
    scene: "scenes/range.ron",
    seed: 2,
    input: Script([(tick: 1, look_at: "target"), (tick: 5, look_at: "doomed")]),
    run_ticks: 20,
    expect: [
        At(tick: 3, entity: "player", check: "ViewAngles.yaw > 300"),
        At(tick: 6, entity: "player", check: "ViewAngles.yaw > 300"),
        NoErrors,
    ],
)"#;
    let dir = temp_dir("stopped");
    let out = dir.join("out");
    let run = runner::run(
        &GAME,
        &content(&dir.join("content")),
        &scenario(text),
        &options(Some(out.clone())),
    )
    .expect("the scenario runs");
    let result = &run.result;
    assert_eq!(result.outcome, ScenarioOutcome::Failed);
    assert_eq!((result.completed_ticks, result.final_hash), (5, None));
    let reason = "input.Script[1]: look_at `doomed` cannot be applied: there is no entity `doomed`";
    let stop = result.report.stopped.as_ref().expect("the stop");
    assert_eq!((stop.tick, stop.message.as_str()), (Some(5), reason));
    assert_eq!(run.record.errors.len(), 1, "{:?}", run.record.errors);
    let outcomes: Vec<Outcome> = result
        .report
        .expectations
        .iter()
        .map(|e| e.outcome)
        .collect();
    assert_eq!(
        outcomes,
        [Outcome::Passed, Outcome::Failed, Outcome::Failed]
    );
    assert_eq!(
        result.report.expectations[1].message,
        format!("no state at tick 6: the run stopped at tick 5: {reason}")
    );
    // The runner stopped the run with the input's reason (`HeadlessRun::stop_with`, ADR-0211):
    // it is the last error of `run.json`, an `unfinished` run, and the only one.
    let last = run.run.errors.last().expect("why the run stopped");
    assert_eq!(
        (last.kind, last.tick, last.message.as_str()),
        (IssueKind::Unfinished, Some(Tick(5)), reason)
    );
    assert_eq!(run.run.errors.len(), 1, "{:?}", run.run.errors);
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("run.json")).expect("run.json"))
            .expect("json");
    assert_eq!(written["errors"][0]["message"], reason);
    assert_eq!(written["errors"][0]["kind"], "unfinished");
    let hashes = std::fs::read_to_string(out.join("hashes.jsonl")).expect("hashes.jsonl");
    assert_eq!(
        hashes.lines().count(),
        5,
        "every tick that ran, the last one included"
    );
    let session = run.session.as_ref().expect("the ticks that ran");
    assert_eq!(session.ticks, 5);
}

/// A mono 16-bit PCM WAV file of `samples` at `rate` Hz.
fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).expect("a short sound");
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes()); // bytes per second
    out.extend_from_slice(&2_u16.to_le_bytes()); // bytes per frame
    out.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[test]
fn sound_lines_are_events_of_the_scenario() {
    let dir = temp_dir("sounds");
    let content_dir = dir.join("content");
    write(&content_dir, "scenes/speaker.ron", SPEAKER);
    write(
        &content_dir,
        "sounds/beep.ron",
        "SoundDef(files: [\"sounds/beep.wav\"], spatial: ())\n",
    );
    write(&content_dir, "sounds/beep.wav", wav(&[1000; 800], 8000));
    let text = r#"Scenario(
    scene: "scenes/speaker.ron",
    seed: 1,
    run_ticks: 6,
    expect: [
        Event(kind: "SoundPlayed", entity: "speaker", within_ticks: (3, 3)),
        Event(kind: "PlaySound", within_ticks: (3, 3)),
        NoErrors,
    ],
)"#;
    let run = runner::run(
        &GAME,
        &ContentRoot::new(&content_dir),
        &scenario(text),
        &options(None),
    )
    .expect("the scenario runs");
    run.result.report.assert_passed();
    let played = &run.result.report.expectations[0];
    let actual = played.actual.as_ref().expect("the line");
    assert_eq!(actual["data"]["sound"], "sounds/beep.ron");
    assert_eq!(actual["tick"], 3);
}
