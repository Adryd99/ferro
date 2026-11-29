//! The live protocol (ADR-0210) against a session driven by a fake clock with a real world: no
//! window opens. Each test starts the server on a free port of `127.0.0.1`, connects through
//! `live.json` like `ferro live`, and drives the session's frames on the test thread while a
//! client thread waits for its answers. Without moving the clock no tick runs, so every call of
//! a test lands at a known tick boundary. The screenshots need a GPU adapter: without one that
//! test writes `skipped ...` and passes (ADR-0023).

use std::fs;
use std::io::Write as _;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use ferro_app::Game;
use ferro_app::live::{
    ClientError, LIVE_EDIT, LiveClient, LiveInfo, LiveOptions, LiveServer, QueryFailure, RpcError,
    code,
};
use ferro_app::render::Offscreen;
use ferro_app::session::{FrameView, Session, SessionOptions};
use ferro_audio::{AudioEngine, Bus};
use ferro_core::{AssetPath, ContentRoot, Diagnostic, Tick};
use ferro_ecs::Snapshot;
use ferro_input::LookSettings;
use ferro_render::AdapterRequest;
use ferro_ui::ScreenSize;
use serde_json::{Map, Value, json};

/// A game with no components or systems of its own.
const GAME: Game = Game {
    name: "live_test",
    description: "the engine's content and subsystems alone",
    content_dir: "unused: the tests pass their own content root",
    setup: |_| {},
};

const SCENE: &str = "scenes/range.ron";

/// A floor, a player whose eye is the primary camera, and an overview camera; the style file
/// gives the look.
const RANGE: &str = r#"Scene(
    seed: 5,
    style: "style/look.ron",
    entities: [
        (name: "floor", transform: (pos: (0, -0.5, 0), scale: (20, 1, 20)),
         components: {
             "Collider": (shape: Box(half_extents: (10, 0.5, 10))),
             "MeshRenderer": (primitive: Cube, material: "materials/grey.ron"),
         }),
        (name: "player", prefab: "prefabs/player.ron"),
        (name: "cam_overview", components: { "Camera": (fov_y_degrees: 60) },
         transform: (pos: (0, 10, 10), pitch_deg: -45)),
    ],
)
"#;

const PLAYER: &str = r#"Prefab(
    components: {
        "CharacterController": (),
        "InputControlled": (),
        "ViewAngles": (yaw: 0, pitch: 0),
    },
    children: [
        (name: "eye", transform: (pos: (0, 1.6, 0)), components: { "Camera": (primary: true) }),
    ],
)
"#;

const GREY: &str = "Material(model: StandardPbr, albedo_tint: (0.5, 0.5, 0.5))\n";

const LOOK: &str = "Style(bloom: (intensity: 0.3))\n";

/// The longest wait of a client: generous, the session answers within a few frames.
const TIMEOUT: Duration = Duration::from_secs(20);

/// One tick at 128 Hz.
const TICK_NS: u64 = 7_812_500;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    fs::write(path, text).expect("write");
}

/// The answers of a fake `state.query` evaluator: the expression and the entity count, or a
/// validation error for the expression `bad`.
fn count(snapshot: &Snapshot, expression: &str) -> Result<Value, QueryFailure> {
    if expression == "bad" {
        return Err(QueryFailure {
            message: "invalid expression `bad` at column 1".to_owned(),
            diagnostics: vec![Diagnostic::error("invalid expression").field("expression")],
        });
    }
    Ok(json!({ "expression": expression, "count": snapshot.entities.len() }))
}

/// A live session on a temporary content folder, its clock and its output folder.
struct Live {
    session: Option<Session>,
    now: Duration,
    out: PathBuf,
    dir: tempfile::TempDir,
}

impl Live {
    /// Starts the server and the session; `change` adjusts the session's options (it gets the
    /// output folder).
    fn start(change: impl FnOnce(SessionOptions, &Path) -> SessionOptions) -> Self {
        let dir = tempfile::tempdir().expect("folder");
        for (file, text) in [
            (SCENE, RANGE),
            ("prefabs/player.ron", PLAYER),
            ("materials/grey.ron", GREY),
            ("style/look.ron", LOOK),
        ] {
            write(dir.path(), file, text);
        }
        let out = dir.path().join("out");
        let server = LiveServer::start(0, &out, GAME.name, SCENE).expect("the server starts");
        let options = SessionOptions {
            out_dir: Some(out.clone()),
            live: Some(LiveOptions {
                server,
                query: Some(Box::new(count)),
            }),
            ..SessionOptions::new(AssetPath::parse(SCENE).expect("a path"))
        };
        let options = change(options, &out);
        let session = Session::start(GAME, ContentRoot::new(dir.path()), options)
            .unwrap_or_else(|error| panic!("{error}"));
        let mut live = Self {
            session: Some(session),
            now: Duration::from_millis(1_000),
            out,
            dir,
        };
        live.advance();
        live
    }

    fn session(&mut self) -> &mut Session {
        self.session.as_mut().expect("a running session")
    }

    /// One frame at the clock time now.
    fn advance(&mut self) -> u32 {
        let now = self.now;
        self.session().advance(now).expect("advance").ticks
    }

    /// Moves the clock by `ticks` ticks and runs the frame: the ticks due run.
    fn play(&mut self, ticks: u64) -> u32 {
        self.now += Duration::from_nanos(ticks * TICK_NS);
        self.advance()
    }

    /// A client connected through `live.json`.
    fn client(&self) -> LiveClient {
        LiveClient::open(&self.out, TIMEOUT).expect("the client connects")
    }

    /// Runs `client` on its own thread while the session serves frames without moving the
    /// clock, until it returns.
    fn serve<T: Send + 'static>(&mut self, client: impl FnOnce() -> T + Send + 'static) -> T {
        let handle = thread::spawn(client);
        while !handle.is_finished() {
            self.advance();
            thread::sleep(Duration::from_millis(1));
        }
        handle.join().expect("the client thread")
    }

    /// Calls `method` with `params` from a new client while the session serves.
    fn call(&mut self, method: &'static str, params: Value) -> Result<Value, ClientError> {
        let mut client = self.client();
        self.serve(move || client.call(method, map(params)))
    }

    /// The result of a call that must succeed.
    fn ok(&mut self, method: &'static str, params: Value) -> Value {
        self.call(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    /// The error of a call that must fail.
    fn error(&mut self, method: &'static str, params: Value) -> RpcError {
        match self.call(method, params) {
            Err(ClientError::Rpc(error)) => error,
            other => panic!("{method}: expected an error of the game, found {other:?}"),
        }
    }

    /// Ends the session and returns what it wrote.
    fn finish(&mut self) -> ferro_app::session::SessionReport {
        self.session
            .take()
            .expect("a running session")
            .finish()
            .expect("finish")
    }
}

/// `value` (an object) as parameters.
fn map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => panic!("parameters are an object, found {other}"),
    }
}

/// The lines of a JSON Lines file.
fn lines(file: &Path) -> Vec<Value> {
    fs::read_to_string(file)
        .expect("the file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect()
}

#[test]
fn version_and_handshake_describe_the_game_and_live_json_lives_as_long_as_the_session() {
    let mut live = Live::start(|options, _| options);
    let info = LiveInfo::read(&live.out).expect("live.json");
    assert!(info.address.starts_with("127.0.0.1:"), "{}", info.address);
    assert_eq!(info.address, format!("127.0.0.1:{}", info.port));
    assert_eq!(
        (info.game.as_str(), info.scene.as_str()),
        (GAME.name, SCENE)
    );
    assert_eq!(info.token.len(), 32);
    // `version` is answered by the network thread: no frame is needed.
    let mut client = live.client();
    let version = client.call("version", Map::new()).expect("version");
    assert_eq!(version["protocol"], 1);
    assert_eq!(version["ferro"], env!("CARGO_PKG_VERSION"));
    live.play(3);
    let handshake = live.ok("handshake", json!({}));
    assert_eq!(handshake["game"], GAME.name);
    assert_eq!(handshake["scene"], SCENE);
    assert_eq!(
        (handshake["tick"].clone(), handshake["next_tick"].clone()),
        (json!(2), json!(3))
    );
    assert_eq!(handshake["paused"], false);
    assert_eq!(handshake["recording"], false);
    let methods: Vec<&str> = handshake["methods"]
        .as_array()
        .expect("methods")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(methods, ferro_app::live::METHODS);
    let report = live.finish();
    let summary = report.live.expect("the live summary");
    assert_eq!(summary.address, info.address);
    assert_eq!(summary.calls, 1, "version is not the session's");
    assert!(!LiveInfo::path(&live.out).exists(), "removed at the end");
}

#[test]
fn requests_without_the_right_token_are_refused_and_change_nothing() {
    let mut live = Live::start(|options, _| options);
    let before = live.session().world().state_hash().expect("hash");
    let mut client = live.client();
    let answers = live.serve(move || {
        [
            r#"{"jsonrpc": "2.0", "id": 1, "method": "state.set", "params": {"assignments": ["Environment.sun.intensity=9"]}}"#,
            r#"{"jsonrpc": "2.0", "id": 2, "method": "state.set", "params": {"token": "00000000000000000000000000000000", "assignments": ["Environment.sun.intensity=9"]}}"#,
            r#"{"jsonrpc": "2.0", "id": 3, "method": "pause", "params": {"token": 42}}"#,
        ]
        .map(|line| client.exchange(line).expect("an answer"))
    });
    for (answer, id) in answers.iter().zip(1..) {
        assert_eq!(answer["id"], id);
        assert_eq!(answer["error"]["code"], code::UNAUTHORIZED, "{answer}");
        assert_eq!(answer["error"]["data"]["kind"], "usage");
        assert!(answer.get("result").is_none());
    }
    assert!(
        answers[0]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("missing token")),
        "{}",
        answers[0]
    );
    let session = live.session();
    assert!(!session.is_paused());
    assert_eq!(session.world().state_hash().expect("hash"), before);
}

#[test]
fn bad_json_unknown_methods_and_wrong_parameters_get_their_errors() {
    let mut live = Live::start(|options, _| options);
    let mut client = live.client();
    let token = client.token().to_owned();
    let (bad, inspect) = live.serve(move || {
        let bad = client
            .exchange("{\"jsonrpc\": \"2.0\", ")
            .expect("an answer");
        // The connection still serves after a line that is not JSON.
        let inspect = client.call("state.inspect", Map::new()).expect("the state");
        (bad, inspect)
    });
    assert_eq!(bad["id"], Value::Null);
    assert_eq!(bad["error"]["code"], code::PARSE_ERROR);
    assert!(inspect["snapshot"].is_object());
    let unknown = live.error("state.inspekt", json!({}));
    assert_eq!(unknown.code, code::METHOD_NOT_FOUND);
    assert!(
        unknown.message.contains("did you mean `state.inspect`?"),
        "{}",
        unknown.message
    );
    let wrong = live.error("step", json!({"ticks": "many"}));
    assert_eq!(
        (wrong.code, wrong.kind()),
        (code::INVALID_PARAMS, Some("usage"))
    );
    let extra = live.error("state.inspect", json!({"entity": "player", "tick": 3}));
    assert!(
        extra.message.contains("unknown field `tick`"),
        "{}",
        extra.message
    );
    // A token outside `params` is a malformed request, with a hint.
    let mut client = live.client();
    let line = format!(r#"{{"jsonrpc": "2.0", "id": 9, "method": "pause", "token": "{token}"}}"#);
    let misplaced = live.serve(move || client.exchange(&line).expect("an answer"));
    assert_eq!(misplaced["error"]["code"], code::INVALID_REQUEST);
    assert!(!live.session().is_paused());
}

#[test]
fn inspect_reads_the_state_after_the_last_tick() {
    let mut live = Live::start(|options, _| options);
    assert_eq!(live.play(4), 4);
    let state = live.ok("state.inspect", json!({}));
    let session = live.session();
    assert_eq!(session.app().current_tick(), Tick(4));
    assert_eq!(
        (state["tick"].clone(), state["next_tick"].clone()),
        (json!(3), json!(4))
    );
    assert_eq!(state["scene"], SCENE);
    let hash = session.world().state_hash().expect("hash");
    assert_eq!(state["hash"], hash.to_string());
    let snapshot: Snapshot = serde_json::from_value(state["snapshot"].clone()).expect("a snapshot");
    assert_eq!(snapshot.hash(), hash, "the snapshot of `ferro inspect`");
    assert_eq!(state["entities"], snapshot.entities.len());
    let player = live.ok("state.inspect", json!({"entity": "player"}));
    assert_eq!(player["entity"]["name"], "player");
    assert!(player.get("snapshot").is_none());
    assert!(player["entity"]["components"]["ViewAngles"].is_object());
    let missing = live.error("state.inspect", json!({"entity": "plyer"}));
    assert_eq!(
        (missing.code, missing.kind()),
        (code::NOT_FOUND, Some("not_found"))
    );
    assert!(
        missing.message.contains("did you mean `player`?"),
        "{}",
        missing.message
    );
}

#[test]
fn query_uses_the_evaluator_the_session_was_given() {
    let mut live = Live::start(|options, _| options);
    live.play(2);
    let found = live.ok(
        "state.query",
        json!({"expression": "Camera.primary == true"}),
    );
    assert_eq!(found["expression"], "Camera.primary == true");
    assert_eq!(
        (found["scene"].clone(), found["tick"].clone()),
        (json!(SCENE), json!(1))
    );
    assert!(
        found["count"].as_u64().is_some_and(|count| count >= 4),
        "{found}"
    );
    let bad = live.error("state.query", json!({"expression": "bad"}));
    assert_eq!(
        (bad.code, bad.kind()),
        (code::INVALID_PARAMS, Some("validation"))
    );
    assert_eq!(bad.diagnostics().len(), 1);

    let mut without = Live::start(|mut options, _| {
        if let Some(live) = options.live.as_mut() {
            live.query = None;
        }
        options
    });
    let refused = without.error("state.query", json!({"expression": "x"}));
    assert_eq!(refused.code, code::REFUSED);
    assert!(refused.message.contains("evaluator"), "{}", refused.message);
}

#[test]
fn a_set_is_applied_at_a_tick_boundary_and_logged_as_a_live_edit() {
    let mut live = Live::start(|options, _| options);
    assert_eq!(live.play(3), 3);
    let set = live.ok(
        "state.set",
        json!({"assignments": ["cam_overview:Camera.fov_y_degrees=50", "Environment.sun.intensity=2"]}),
    );
    assert_eq!(set["next_tick"], 3, "the first tick that sees the edit");
    assert_eq!(set["applied"][0]["entities"], json!(["cam_overview"]));
    assert_eq!(set["applied"][1]["entities"], json!([]), "a resource");
    let session = live.session();
    let camera = session
        .world()
        .find_by_name("cam_overview")
        .expect("camera");
    assert_eq!(
        session
            .world()
            .get::<ferro_scene::Camera>(camera)
            .map(|camera| camera.fov_y_degrees),
        Some(50.0)
    );
    assert_eq!(
        session
            .world()
            .resource::<ferro_scene::Environment>()
            .sun
            .intensity,
        2.0
    );
    // All or none: the second assignment is wrong, so the first is undone.
    let before = live.session().world().state_hash().expect("hash");
    let error = live.error(
        "state.set",
        json!({"assignments": ["Environment.sun.intensity=7", "cam_overview:Camera.fov=1"]}),
    );
    assert_eq!(error.code, code::INVALID_PARAMS);
    assert!(
        error.message.contains("`cam_overview:Camera.fov=1`"),
        "{}",
        error.message
    );
    assert_eq!(live.session().world().state_hash().expect("hash"), before);
    assert_eq!(live.play(2), 2);
    let report = live.finish();
    assert_eq!(report.live.expect("summary").edits, 2);
    let events = lines(&live.out.join("events.jsonl"));
    let edits: Vec<&Value> = events
        .iter()
        .filter(|line| line["kind"] == LIVE_EDIT)
        .collect();
    assert_eq!(edits.len(), 2, "the refused call logged nothing");
    assert_eq!(edits[0]["tick"], 3);
    assert_eq!(
        edits[0]["data"],
        json!({"assignment": "cam_overview:Camera.fov_y_degrees=50", "entities": ["cam_overview"]})
    );
    assert_eq!(
        edits[1]["data"]["assignment"],
        "Environment.sun.intensity=2"
    );
    // Between the lines of tick 2 and those of tick 3, with the next world sequence number.
    let at = events
        .iter()
        .position(|line| line["kind"] == LIVE_EDIT)
        .expect("an edit");
    assert!(
        events[..at]
            .iter()
            .all(|line| line["tick"].as_u64() < Some(3))
    );
    assert!(
        events[at..]
            .iter()
            .all(|line| line["tick"].as_u64() >= Some(3))
    );
    let last_seq = events[..at]
        .iter()
        .filter_map(|line| line["seq"].as_u64())
        .max()
        .expect("the spawn lines");
    assert!(edits[0]["seq"].as_u64() > Some(last_seq), "{}", edits[0]);
    let run: Value =
        serde_json::from_str(&fs::read_to_string(live.out.join("run.json")).expect("run.json"))
            .expect("JSON");
    assert_eq!(run["events"], events.len(), "the edits are counted");
}

#[test]
fn a_recorded_session_refuses_live_edits() {
    let mut live = Live::start(|options, out| SessionOptions {
        record: Some(out.join("session.input.ron")),
        ..options
    });
    live.play(2);
    let refused = live.error(
        "state.set",
        json!({"assignments": ["Environment.sun.intensity=2"]}),
    );
    assert_eq!(
        (refused.code, refused.kind()),
        (code::REFUSED, Some("usage"))
    );
    assert!(refused.message.contains("--record"), "{}", refused.message);
    assert!(live.ok("handshake", json!({}))["recording"] == true);
}

#[test]
fn settings_change_what_the_session_uses_all_or_none() {
    let mut live = Live::start(|options, _| options);
    let settings = live.ok("settings.get", json!({}));
    assert_eq!(settings["style"]["file"], "style/look.ron");
    assert!(
        settings["style"]["overrides"]
            .as_object()
            .is_some_and(Map::is_empty)
    );
    let changed = live.ok(
        "settings.set",
        json!({
            "sensitivity": 0.5, "fov": 100, "volume": 30, "frame_cap": 240, "vsync": false,
            "style.bloom.intensity": 0.7, "style.tonemapper": "aces_fitted",
        }),
    );
    assert_eq!(changed["fov"], 100.0);
    assert_eq!(changed["style"]["overrides"]["bloom.intensity"], 0.7);
    assert_eq!(
        changed["style"]["values"]["bloom"]["intensity"],
        f64::from(0.7_f32),
        "an f32 of the style"
    );
    let session = live.session();
    let look = *session.world().resource::<LookSettings>();
    assert!((look.sensitivity.valorant_sens() - 0.5).abs() < 1e-9);
    assert_eq!(session.request().fov_y_degrees, Some(100.0));
    let volume = session
        .world()
        .resource::<AudioEngine>()
        .bus_volume(Bus::Master);
    assert!((volume - 0.3).abs() < 1e-6, "{volume}");
    assert_eq!(session.frame_limiter().cap(), 240);
    assert_eq!(session.take_vsync_change(), Some(false));
    let settings = session.render_settings();
    assert_eq!(settings.bloom.intensity, 0.7);
    assert_eq!(settings.tonemapper, ferro_render::Tonemapper::AcesFitted);

    // One wrong value: nothing changes.
    for wrong in [
        json!({"fov": 60, "volume": 120}),
        json!({"fov": 60, "style.bloom.intensity": 99}),
        json!({"fov": 60, "style.blom.intensity": 1}),
        json!({"style.lut": "luts/warm.cube"}),
        json!({"vsync": [true]}),
    ] {
        let error = live.error("settings.set", wrong.clone());
        assert_eq!(
            error.code,
            code::INVALID_PARAMS,
            "{wrong}: {}",
            error.message
        );
        assert_eq!(
            live.session().request().fov_y_degrees,
            Some(100.0),
            "{wrong}"
        );
    }
    // `null` gives back the camera's field of view and the style file's value.
    let back = live.ok(
        "settings.set",
        json!({"fov": null, "style.bloom.intensity": null}),
    );
    assert_eq!(back["fov_setting"], Value::Null);
    assert_eq!(live.session().request().fov_y_degrees, None);
    assert_eq!(
        live.session().render_settings().bloom.intensity,
        ferro_render::Style::default().bloom.intensity,
        "the style of the last frame: none was extracted, so the default"
    );
}

#[test]
fn pause_resume_and_step_move_the_simulation_only_when_asked() {
    let mut live = Live::start(|options, _| options);
    live.play(2);
    let refused = live.error("step", json!({"ticks": 3}));
    assert_eq!(refused.code, code::REFUSED, "{}", refused.message);
    let paused = live.ok("pause", json!({}));
    assert_eq!(
        (paused["paused"].clone(), paused["next_tick"].clone()),
        (json!(true), json!(2))
    );
    assert!(live.session().is_paused());
    assert_eq!(
        live.session().menus().current(),
        Some("pause"),
        "the menu of Esc"
    );
    assert_eq!(live.play(10), 0, "no tick while paused");
    let stepped = live.ok("step", json!({"ticks": 3}));
    assert_eq!(stepped, json!({"ran": 3, "tick": 4, "next_tick": 5}));
    assert_eq!(live.session().app().current_tick(), Tick(5));
    assert_eq!(live.ok("pause", json!({}))["paused"], true, "idempotent");
    let resumed = live.ok("resume", json!({}));
    assert_eq!(resumed["paused"], false);
    assert!(!live.session().is_paused());
    assert_eq!(
        live.play(2),
        2,
        "playing again, without catching up the pause"
    );
    assert_eq!(live.ok("resume", json!({}))["paused"], false);
    let report = live.finish();
    assert_eq!(
        report.run.completed_ticks, 7,
        "2 played, 3 stepped, 2 played"
    );
}

#[test]
fn batches_apply_together_and_notifications_get_no_answer() {
    let mut live = Live::start(|options, _| options);
    let mut client = live.client();
    let token = client.token().to_owned();
    // One message per line: the batch is one line of JSON.
    let batch = json!([
        {"jsonrpc": "2.0", "id": "set", "method": "state.set",
         "params": {"token": token, "assignments": ["Environment.sun.intensity=4"]}},
        {"jsonrpc": "2.0", "method": "pause", "params": {"token": token}},
        {"jsonrpc": "2.0", "id": "read", "method": "state.inspect",
         "params": {"token": token, "entity": "floor"}},
        {"jsonrpc": "2.0", "id": "version", "method": "version", "params": {"token": token}},
    ])
    .to_string();
    let resume = json!({"jsonrpc": "2.0", "method": "resume", "params": {"token": token}});
    let (batch, after) = live.serve(move || {
        let batch = client.exchange(&batch).expect("the answers of the batch");
        // A notification alone gets nothing: the next answer is the next request's.
        client.send(&resume.to_string()).expect("sent");
        let after = client.call("handshake", Map::new()).expect("handshake");
        (batch, after)
    });
    let answers = batch.as_array().expect("an array");
    let ids: Vec<&Value> = answers.iter().map(|answer| &answer["id"]).collect();
    assert_eq!(ids, [&json!("set"), &json!("read"), &json!("version")]);
    assert_eq!(answers[0]["result"]["next_tick"], 0);
    assert_eq!(answers[1]["result"]["entity"]["name"], "floor");
    assert_eq!(after["paused"], false, "the notification resumed");
    assert_eq!(
        live.session()
            .world()
            .resource::<ferro_scene::Environment>()
            .sun
            .intensity,
        4.0
    );
}

#[test]
fn two_clients_are_served_together() {
    let mut live = Live::start(|options, _| options);
    live.play(1);
    let clients: Vec<LiveClient> = (0..2).map(|_| live.client()).collect();
    let answers = live.serve(move || {
        let threads: Vec<_> = clients
            .into_iter()
            .enumerate()
            .map(|(index, mut client)| {
                thread::spawn(move || {
                    (0..10)
                        .map(|_| {
                            let entity = if index == 0 { "floor" } else { "cam_overview" };
                            client
                                .call("state.inspect", map(json!({"entity": entity})))
                                .map(|state| state["entity"]["name"].clone())
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("a client"))
            .collect::<Vec<_>>()
    });
    for (answers, name) in answers.iter().zip(["floor", "cam_overview"]) {
        assert_eq!(answers.len(), 10);
        for answer in answers {
            assert_eq!(answer.as_ref().expect("an answer"), name);
        }
    }
}

#[test]
fn the_end_of_the_session_answers_what_waits_and_closes_the_port() {
    let mut live = Live::start(|options, _| options);
    let info = LiveInfo::read(&live.out).expect("live.json");
    let mut idle = live.client();
    let mut waiting = live.client();
    let screenshot = thread::spawn(move || waiting.call("screenshot", Map::new()));
    while live.session().live_waiting() == 0 {
        live.advance();
        thread::sleep(Duration::from_millis(1));
    }
    let report = live.finish();
    match screenshot.join().expect("the client") {
        Err(ClientError::Rpc(error)) => assert_eq!(error.code, code::SESSION_ENDED),
        other => panic!("expected the end of the session, found {other:?}"),
    }
    assert_eq!(report.live.expect("summary").calls, 1);
    assert!(!LiveInfo::path(&live.out).exists());
    // The idle connection was closed, and nothing listens any more.
    assert!(idle.call("handshake", Map::new()).is_err());
    assert!(
        TcpStream::connect_timeout(
            &info.address.parse().expect("an address"),
            Duration::from_millis(500)
        )
        .is_err()
    );
}

#[test]
fn a_connection_beyond_the_limit_is_refused_with_an_answer() {
    let live = Live::start(|options, _| options);
    let info = LiveInfo::read(&live.out).expect("live.json");
    let address = info.address.parse().expect("an address");
    let open: Vec<TcpStream> = (0..ferro_app::live::MAX_CONNECTIONS)
        .map(|_| TcpStream::connect_timeout(&address, TIMEOUT).expect("connect"))
        .collect();
    // The acceptor sees them within its poll interval.
    thread::sleep(Duration::from_millis(300));
    let extra = TcpStream::connect_timeout(&address, TIMEOUT).expect("the connection opens");
    extra
        .set_read_timeout(Some(TIMEOUT))
        .expect("a read timeout");
    let mut answer = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(extra), &mut answer)
        .expect("the busy answer");
    let answer: Value = serde_json::from_str(&answer).expect("JSON");
    assert_eq!(answer["error"]["code"], code::BUSY, "{answer}");
    assert_eq!(answer["id"], Value::Null);
    drop(open);
}

/// `FERRO_GPU_REQUIRE`: `1` or `true` turns skips into failures.
fn gpu_required() -> bool {
    matches!(
        std::env::var("FERRO_GPU_REQUIRE").as_deref().map(str::trim),
        Ok("1" | "true")
    )
}

/// An offscreen renderer of `content`, or `None` after reporting the skip.
fn offscreen(content: &Path) -> Option<Offscreen> {
    match Offscreen::new(&AdapterRequest::from_env(), ContentRoot::new(content)) {
        Ok(offscreen) => Some(offscreen),
        Err(err) if err.is_no_adapter() => {
            assert!(
                !gpu_required(),
                "FERRO_GPU_REQUIRE is set, but no adapter is usable: {err}"
            );
            let test = thread::current().name().unwrap_or("a GPU test").to_owned();
            // A failed write to stderr has nowhere else to go.
            let _ = writeln!(std::io::stderr(), "skipped {test}: {err}");
            None
        }
        Err(err) => panic!("GPU setup failed: {err}"),
    }
}

#[test]
fn screenshots_of_the_frame_and_offscreen_are_written_with_their_sidecars() {
    let mut live = Live::start(|options, _| options);
    let Some(mut offscreen) = offscreen(live.dir.path()) else {
        return;
    };
    live.play(2);
    let mut client = live.client();
    let shots = thread::spawn(move || {
        let frame = client.call("screenshot", Map::new());
        let bare = client.call("screenshot", map(json!({"ui": false})));
        let shot = client.call(
            "screenshot",
            map(json!({"camera": "cam_overview", "view": "albedo", "width": 160, "height": 90})),
        );
        let again = client.call(
            "screenshot",
            map(json!({"camera": "cam_overview", "view": "albedo", "width": 160, "height": 90})),
        );
        let missing = client.call("screenshot", map(json!({"camera": "cam_nowhere"})));
        (frame, bare, shot, again, missing)
    });
    let size = ScreenSize::new(320, 180);
    while !shots.is_finished() {
        let session = live.session.as_mut().expect("a session");
        session.advance(live.now).expect("advance");
        let frame = session
            .extract(offscreen.renderer_mut())
            .expect("a frame to draw");
        let draw = session.overlay(size);
        let settings = session.render_settings();
        let view = FrameView {
            scene: &frame.scene,
            settings: &settings,
            ui: &draw,
            size: (size.width, size.height),
            camera: &frame.camera_name,
        };
        session.capture_live(offscreen.renderer_mut(), Some(view));
        thread::sleep(Duration::from_millis(1));
    }
    let (frame, bare, shot, again, missing) = shots.join().expect("the client");
    let frame = frame.expect("the frame on screen");
    assert_eq!(frame["source"], "frame");
    assert_eq!(frame["file"], "live/frame_1.png");
    assert_eq!(
        (frame["width"].clone(), frame["height"].clone()),
        (json!(320), json!(180))
    );
    assert_eq!(frame["camera"], "player/eye");
    assert_eq!(bare.expect("without the UI")["file"], "live/frame_1-2.png");
    let shot = shot.expect("an offscreen shot");
    assert_eq!(shot["source"], "offscreen");
    assert_eq!(shot["file"], "live/cam_overview_1_albedo.png");
    assert_eq!(shot["sidecar"], "live/cam_overview_1_albedo.json");
    assert_eq!(
        again.expect("again")["file"],
        "live/cam_overview_1_albedo-2.png"
    );
    match missing {
        Err(ClientError::Rpc(error)) => assert_eq!(error.code, code::NOT_FOUND),
        other => panic!("expected an unknown camera, found {other:?}"),
    }
    let path = PathBuf::from(frame["path"].as_str().expect("a path"));
    assert!(path.is_absolute(), "{}", path.display());
    let image = image::open(&path).expect("a PNG");
    assert_eq!((image.width(), image.height()), (320, 180));
    let sidecar: Value = serde_json::from_str(
        &fs::read_to_string(live.out.join("live/cam_overview_1_albedo.json")).expect("sidecar"),
    )
    .expect("JSON");
    assert_eq!(sidecar["camera"], "cam_overview");
    assert_eq!(sidecar["view"], "albedo");
    assert_eq!(sidecar["tick"], 1);
    // Copies to look at (the content folder is temporary).
    let keep = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ferro_app_live");
    fs::create_dir_all(&keep).expect("folder");
    for name in ["frame_1.png", "frame_1-2.png", "cam_overview_1_albedo.png"] {
        fs::copy(live.out.join("live").join(name), keep.join(name)).expect("copy");
    }
    let report = live.finish();
    assert!(report.run.files.contains(&"live/frame_1.png".to_owned()));
    assert!(report.run.files.contains(&"live/frame_1.json".to_owned()));
    assert_eq!(report.live.expect("summary").screenshots.len(), 4);
}
