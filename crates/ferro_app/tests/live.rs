//! The live protocol (ADR-0210) against a session driven by a fake clock with a real world: no
//! window opens. Each test starts the server on a free port of `127.0.0.1`, connects through
//! `live.json` like `ferro live`, and drives the session's frames on the test thread while a
//! client thread waits for its answers. Without moving the clock no tick runs, so every call of
//! a test lands at a known tick boundary; [`Session::live_queued`] tells when a call is queued,
//! for the tests that move the clock in the frame that serves it. The screenshots need a GPU
//! adapter: without one that test writes `skipped ...` and passes (ADR-0023).

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use ferro_app::live::{
    ClientError, LIVE_EDIT, LiveClient, LiveInfo, LiveOptions, LiveServer, MAX_BATCH,
    MAX_CONNECTIONS, QueryFailure, RpcError, code,
};
use ferro_app::render::Offscreen;
use ferro_app::session::{
    FrameView, RESULTS, START, Session, SessionError, SessionInput, SessionOptions,
};
use ferro_app::{Game, GameFile, OutputReason, Phase};
use ferro_audio::{AudioEngine, Bus};
use ferro_core::{AssetPath, ContentRoot, Diagnostic, SimTime, Tick};
use ferro_ecs::{Snapshot, World};
use ferro_input::{InputFrame, Key, LookSettings, RawInput, SensitivitySetting};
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

/// A game whose system panics in tick 6.
const PANICS: Game = Game {
    name: "live_panics",
    description: "a system that panics in tick 6",
    content_dir: "unused: the tests pass their own content root",
    setup: |builder| {
        builder.add_system(Phase::Gameplay, "boom", |world| {
            if world.resource::<SimTime>().tick == Tick(6) {
                panic!("boom in tick 6");
            }
        });
    },
};

/// The tick after which a session of [`MENUS`] is over.
const SESSION_END: u64 = 5;

/// The end of a session of [`MENUS`] (ADR-0176): in the tick [`SESSION_END`].
fn session_over(world: &World) -> bool {
    world.resource::<SimTime>().tick == Tick(SESSION_END + 1)
}

/// The file [`MENUS`] writes when one of its sessions or a world ends.
fn session_file(world: &World, reason: OutputReason) -> Result<Vec<GameFile>, String> {
    Ok(vec![GameFile {
        folder: "sessions".to_owned(),
        extension: "txt".to_owned(),
        bytes: format!(
            "{reason:?} before tick {}\n",
            world.resource::<SimTime>().tick.0
        )
        .into_bytes(),
    }])
}

/// A game with a start menu and a results screen ([`START_MENU`], [`RESULTS_MENU`]), whose
/// sessions end after tick [`SESSION_END`] (ADR-0176).
const MENUS: Game = Game {
    name: "live_menus",
    description: "a start menu, results and sessions that end after tick 5",
    content_dir: "unused: the tests pass their own content root",
    setup: |builder| {
        let hooks = builder.hooks_mut();
        hooks.session_ended = Some(session_over);
        hooks.output = Some(session_file);
    },
};

const START_MENU: &str = r#"Screen(menu: (items: [Button(id: "play", label: "PLAY", action: Play)]))
"#;

const RESULTS_MENU: &str = r#"Screen(menu: (items: [Button(id: "again", label: "AGAIN", action: Play)]))
"#;

/// A start menu that chooses the scene `Play` builds (ADR-0176): [`SCENE`] or `OTHER_SCENE`.
const SCENE_MENU: &str = r#"Screen(menu: (items: [
    Choice(id: "scene", label: "SCENE", key: "start.scene", options: [
        (label: "RANGE", value: Text("scenes/range.ron")),
        (label: "OTHER", value: Text("scenes/other.ron")),
    ]),
    Button(id: "play", label: "PLAY", action: Play),
]))
"#;

/// The second scene of [`SCENE_MENU`], a copy of [`RANGE`].
const OTHER_SCENE: &str = "scenes/other.ron";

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

/// The longest wait of a client for a screenshot: the first lavapipe capture of a loaded
/// machine is slow.
const GPU_TIMEOUT: Duration = Duration::from_secs(120);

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
    /// Starts the server and the session, and runs the first frame; `change` adjusts the
    /// session's options (it gets the output folder).
    fn start(change: impl FnOnce(SessionOptions, &Path) -> SessionOptions) -> Self {
        let mut live = Self::new(GAME, change);
        live.advance();
        live
    }

    /// Starts the server and a session of `game`, before its first frame.
    fn new(game: Game, change: impl FnOnce(SessionOptions, &Path) -> SessionOptions) -> Self {
        Self::with_files(game, &[], change)
    }

    /// [`Live::new`] with `files` (content path, text) added to the content folder.
    fn with_files(
        game: Game,
        files: &[(&str, &str)],
        change: impl FnOnce(SessionOptions, &Path) -> SessionOptions,
    ) -> Self {
        let dir = tempfile::tempdir().expect("folder");
        for (file, text) in [
            (SCENE, RANGE),
            ("prefabs/player.ron", PLAYER),
            ("materials/grey.ron", GREY),
            ("style/look.ron", LOOK),
        ]
        .iter()
        .chain(files)
        {
            write(dir.path(), file, text);
        }
        let out = dir.path().join("out");
        let server = LiveServer::start(0, &out, game.name, SCENE).expect("the server starts");
        let options = SessionOptions {
            out_dir: Some(out.clone()),
            live: Some(LiveOptions {
                server,
                query: Some(Box::new(count)),
            }),
            ..SessionOptions::new(AssetPath::parse(SCENE).expect("a path"))
        };
        let options = change(options, &out);
        let session = Session::start(game, ContentRoot::new(dir.path()), options)
            .unwrap_or_else(|error| panic!("{error}"));
        Self {
            session: Some(session),
            now: Duration::from_millis(1_000),
            out,
            dir,
        }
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
        self.client_with(TIMEOUT)
    }

    /// A client whose waits last at most `timeout`.
    fn client_with(&self, timeout: Duration) -> LiveClient {
        LiveClient::open(&self.out, timeout).expect("the client connects")
    }

    /// Waits, without running a frame, until `calls` calls are queued for the session.
    fn wait_queued(&mut self, calls: usize) {
        let started = Instant::now();
        while self.session().live_queued() < calls {
            assert!(started.elapsed() < TIMEOUT, "the calls never arrived");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// A raw connection that sent `line`, and the reader of its answers.
    fn send_raw(&self, line: &str) -> (TcpStream, BufReader<TcpStream>) {
        let info = LiveInfo::read(&self.out).expect("live.json");
        let address = info.address.parse().expect("an address");
        let mut stream = TcpStream::connect_timeout(&address, TIMEOUT).expect("connect");
        stream.set_read_timeout(Some(TIMEOUT)).expect("timeout");
        writeln!(stream, "{line}").expect("write");
        let reader = BufReader::new(stream.try_clone().expect("clone"));
        (stream, reader)
    }

    /// The token of `live.json`.
    fn token(&self) -> String {
        LiveInfo::read(&self.out).expect("live.json").token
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
    // An entity that does not exist is `not_found`, as in `state.inspect`.
    let nobody = live.error(
        "state.set",
        json!({"assignments": ["Environment.sun.intensity=7", "nobody:Camera.fov_y_degrees=50"]}),
    );
    assert_eq!(
        (nobody.code, nobody.kind()),
        (code::NOT_FOUND, Some("not_found"))
    );
    assert!(
        nobody.message.contains("no entity is called `nobody`"),
        "{}",
        nobody.message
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
            "invert_y": true, "crosshair_gap": 6,
            "style.bloom.intensity": 0.7, "style.tonemapper": "aces_fitted",
        }),
    );
    assert_eq!(changed["fov"], 100.0);
    assert_eq!(changed["sensitivity"], 0.5);
    // Every setting of the menu, by the name `settings.set` takes (ADR-0176).
    assert_eq!(
        (
            changed["invert_y"].clone(),
            changed["crosshair_gap"].clone()
        ),
        (json!(true), json!(6.0))
    );
    assert!(changed["sensitivity_cs2"].is_number() && changed["fov_horizontal"].is_number());
    assert_eq!(changed["style"]["overrides"]["bloom.intensity"], 0.7);
    assert_eq!(
        changed["style"]["values"]["bloom"]["intensity"],
        f64::from(0.7_f32),
        "an f32 of the style"
    );
    let session = live.session();
    // As from the settings menu, sensitivity and inversion reach the world's look settings from
    // the next world built (ADR-0176): the player's settings hold them now.
    assert_eq!(
        session.settings().sensitivity,
        SensitivitySetting::Valorant(0.5)
    );
    assert!(session.settings().invert_y);
    let look = *session.world().resource::<LookSettings>();
    assert!(
        (look.sensitivity.valorant_sens() - 0.4).abs() < 1e-9 && !look.invert_y,
        "the world plays on with its own: {look:?}"
    );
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

    // Errors name the setting as the client wrote it.
    let volume = live.error("settings.set", json!({"volume": 120}));
    assert_eq!(
        volume.message,
        "invalid parameters of `settings.set`: setting `volume` expects a volume from 0 to 100, \
         found 120"
    );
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
fn the_start_menu_and_the_results_stay_and_a_step_stops_where_a_game_ends() {
    let mut live = Live::with_files(
        MENUS,
        &[
            ("ui/start.ron", START_MENU),
            ("ui/results.ron", RESULTS_MENU),
        ],
        |options, _| SessionOptions {
            start_menu: true,
            ..options
        },
    );
    live.advance();
    assert_eq!(live.session().menus().current(), Some(START));
    // Only the start menu's own buttons leave it (ADR-0176): `resume` is refused, and `pause`
    // finds the session already paused.
    let refused = live.error("resume", json!({}));
    assert_eq!(refused.code, code::REFUSED, "{}", refused.message);
    assert!(refused.message.contains("`start`"), "{}", refused.message);
    let paused = live.ok("pause", json!({}));
    assert_eq!(
        (paused["paused"].clone(), paused["next_tick"].clone()),
        (json!(true), json!(0))
    );
    assert_eq!(live.session().menus().current(), Some(START));
    // A paused session steps; a tick that ends one of the game's sessions writes its file and
    // opens its results, as in `advance`, and the step stops there.
    let stepped = live.ok("step", json!({"ticks": 20}));
    assert_eq!(
        (stepped["ran"].clone(), stepped["tick"].clone()),
        (json!(SESSION_END + 1), json!(SESSION_END))
    );
    assert_eq!(live.session().menus().current(), Some(RESULTS));
    let files = live.session().game_files().to_vec();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(
        fs::read_to_string(&files[0]).expect("the game's file"),
        format!("SessionEnded before tick {}\n", SESSION_END + 1)
    );
    let refused = live.error("resume", json!({}));
    assert_eq!(refused.code, code::REFUSED, "{}", refused.message);
    assert!(refused.message.contains("`results`"), "{}", refused.message);
    // A step asked for on the results runs its ticks; the results stay open.
    assert_eq!(live.ok("step", json!({"ticks": 2}))["ran"], 2);
    assert_eq!(live.session().menus().current(), Some(RESULTS));
    let report = live.finish();
    assert_eq!(
        report.game_files.len(),
        2,
        "and the world's end at the finish"
    );
}

#[test]
fn the_handshake_names_the_scene_the_start_menu_built_and_live_json_the_first_one() {
    let mut live = Live::with_files(
        GAME,
        &[("ui/start.ron", SCENE_MENU), (OTHER_SCENE, RANGE)],
        |options, _| SessionOptions {
            start_menu: true,
            ..options
        },
    );
    live.advance();
    assert_eq!(live.session().menus().current(), Some(START));
    // OTHER, then PLAY: the session builds the other scene (ADR-0176).
    for key in [Key::ArrowRight, Key::ArrowDown, Key::Enter] {
        live.now += Duration::from_millis(1);
        let now = live.now;
        live.session()
            .input(now, SessionInput::Raw(RawInput::key_down(key)));
    }
    assert!(!live.session().is_paused(), "playing");
    assert_eq!(live.session().scene().to_string(), OTHER_SCENE);
    let handshake = live.ok("handshake", json!({}));
    assert_eq!(handshake["scene"], OTHER_SCENE, "the scene played now");
    // `live.json` is written once, when the server starts (ADR-0210): the scene it started with.
    assert_eq!(LiveInfo::read(&live.out).expect("live.json").scene, SCENE);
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
fn a_pause_before_the_first_frame_starts_the_game_stopped() {
    // `ferro run --live` writes live.json before the window opens: a client may pause first.
    let mut live = Live::new(GAME, |options, _| options);
    let mut client = live.client();
    let pause = thread::spawn(move || client.call("pause", Map::new()));
    live.wait_queued(1);
    assert_eq!(live.advance(), 0, "the first frame runs no tick");
    let paused = pause.join().expect("the client").expect("paused");
    assert_eq!(
        paused,
        json!({"paused": true, "tick": null, "next_tick": 0})
    );
    assert!(live.session().is_paused());
    assert_eq!(live.play(4), 0, "the clock starts stopped");
    assert_eq!(live.play(400), 0);
    assert_eq!(live.ok("resume", json!({}))["paused"], false);
    assert_eq!(live.play(3), 3, "the game time starts at the resume");
}

#[test]
fn a_focus_loss_before_the_first_frame_starts_the_game_stopped() {
    let mut live = Live::new(GAME, |options, _| options);
    let now = live.now;
    live.session().input(now, SessionInput::Focus(false));
    assert!(live.session().is_paused());
    assert_eq!(live.advance(), 0);
    assert_eq!(live.play(4), 0, "the pause menu holds the clock");
}

#[test]
fn a_pause_answers_the_tick_where_the_game_stops() {
    let mut live = Live::start(|options, _| options);
    live.play(2);
    let mut client = live.client();
    let pause = thread::spawn(move || client.call("pause", Map::new()));
    live.wait_queued(1);
    // The frame that serves the pause runs the ticks due before it, then pauses.
    assert_eq!(live.play(3), 3);
    let paused = pause.join().expect("the client").expect("paused");
    let next = live.session().app().current_tick().0;
    assert_eq!(next, 5);
    assert_eq!(
        (paused["tick"].clone(), paused["next_tick"].clone()),
        (json!(next - 1), json!(next)),
        "the answer names the tick where the game stopped"
    );
    assert_eq!(live.play(4), 0, "no tick after the answer");
    assert_eq!(live.session().app().current_tick().0, next);
}

#[test]
fn a_pause_and_a_step_in_one_batch_release_the_keys_first() {
    let mut live = Live::start(|options, _| options);
    let now = live.now;
    live.session()
        .input(now, SessionInput::Raw(RawInput::key_down(Key::KeyW)));
    live.play(2);
    let forward = |live: &mut Live| {
        live.session()
            .world()
            .resource::<InputFrame>()
            .axis("MoveForward")
    };
    assert_eq!(forward(&mut live), 1.0, "W is held");
    let mut client = live.client();
    let token = client.token().to_owned();
    let batch = json!([
        {"jsonrpc": "2.0", "id": 1, "method": "pause", "params": {"token": token}},
        {"jsonrpc": "2.0", "id": 2, "method": "step", "params": {"token": token, "ticks": 3}},
    ])
    .to_string();
    let answers = thread::spawn(move || client.exchange(&batch));
    live.wait_queued(2);
    let now = live.now;
    let frame = live.session().advance(now).expect("advance");
    assert_eq!(
        frame.ticks, 3,
        "the frame that served the step counts its ticks (metrics.jsonl)"
    );
    let answers = answers.join().expect("the client").expect("the answers");
    assert_eq!(answers[1]["result"]["ran"], 3, "{answers}");
    assert_eq!(
        forward(&mut live),
        0.0,
        "the pause released W before the stepped ticks"
    );
}

#[test]
fn a_step_that_stops_the_simulation_ends_the_session() {
    let mut live = Live::new(PANICS, |options, _| options);
    live.advance();
    live.play(2);
    live.ok("pause", json!({}));
    let mut client = live.client();
    let step = thread::spawn(move || client.call("step", map(json!({"ticks": 10}))));
    live.wait_queued(1);
    let now = live.now;
    let error = live
        .session()
        .advance(now)
        .expect_err("the stepped tick 6 panicked");
    let SessionError::Stopped(issue) = &error else {
        panic!("a stopped simulation, found {error}");
    };
    assert_eq!(issue.tick, Some(Tick(6)));
    assert_eq!(issue.system.as_deref(), Some("boom"));
    assert!(live.session().should_quit(), "the window closes");
    match step.join().expect("the client") {
        Err(ClientError::Rpc(error)) => {
            assert_eq!(error.code, code::INTERNAL_ERROR);
            assert!(
                error.message.contains("boom in tick 6")
                    && error.message.contains("after 4 of 10 ticks"),
                "{}",
                error.message
            );
        }
        other => panic!("expected the error of the step, found {other:?}"),
    }
    let report = live.finish();
    let failure = report.run.failure().expect("the run stopped");
    assert_eq!(failure.tick, Some(Tick(6)));
    assert!(!report.run.completed);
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

#[test]
fn screenshots_whose_client_left_are_dropped_and_free_their_connection() {
    let mut live = Live::start(|options, _| options);
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": "screenshot",
                      "params": {"token": live.token()}})
    .to_string();
    // Every place waits for a frame screenshot that no frame shows.
    let clients: Vec<_> = (0..MAX_CONNECTIONS).map(|_| live.send_raw(&line)).collect();
    let started = Instant::now();
    while live.session().live_waiting() < MAX_CONNECTIONS {
        assert!(started.elapsed() < TIMEOUT, "the screenshots never arrived");
        live.advance();
        thread::sleep(Duration::from_millis(1));
    }
    drop(clients);
    while live.session().live_waiting() > 0 {
        assert!(
            started.elapsed() < TIMEOUT,
            "the abandoned screenshots stayed"
        );
        live.advance();
        thread::sleep(Duration::from_millis(1));
    }
    // Their connections closed: a new client is served (the acceptor sees them gone at once,
    // or within a few polls).
    let handshake = loop {
        match live.call("handshake", json!({})) {
            Ok(handshake) => break handshake,
            Err(error) => {
                assert!(
                    started.elapsed() < TIMEOUT,
                    "the places stayed taken: {error}"
                );
                thread::sleep(Duration::from_millis(50));
            }
        }
    };
    assert_eq!(handshake["game"], GAME.name);
    let report = live.finish();
    assert!(report.live.expect("summary").screenshots.is_empty());
}

#[test]
fn a_frame_serves_whole_request_lines_up_to_max_batch_calls() {
    let mut live = Live::start(|options, _| options);
    let token = live.token();
    let batch = |calls: usize| {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "handshake",
                             "params": {"token": token}});
        Value::Array(vec![request; calls]).to_string()
    };
    let (_first, mut first) = live.send_raw(&batch(40));
    let (_second, mut second) = live.send_raw(&batch(40));
    live.wait_queued(80);
    live.advance();
    assert_eq!(
        live.session().live_queued(),
        40,
        "one batch: two would be 80 calls"
    );
    live.advance();
    assert_eq!(live.session().live_queued(), 0);
    for reader in [&mut first, &mut second] {
        let mut line = String::new();
        reader.read_line(&mut line).expect("the answers");
        let answers: Value = serde_json::from_str(&line).expect("JSON");
        assert_eq!(answers.as_array().map(Vec::len), Some(40));
    }
    let (_over, mut over) = live.send_raw(&batch(MAX_BATCH + 1));
    let mut line = String::new();
    over.read_line(&mut line).expect("the answer");
    let refused: Value = serde_json::from_str(&line).expect("JSON");
    assert_eq!(refused["error"]["code"], code::INVALID_REQUEST, "{refused}");
    assert_eq!(live.session().live_queued(), 0, "nothing of it was queued");
}

#[test]
fn a_client_that_timed_out_skips_the_late_answer() {
    let mut live = Live::start(|options, _| options);
    let mut client = live.client_with(Duration::from_millis(200));
    // No frame serves it meanwhile.
    assert!(matches!(
        client.call("handshake", Map::new()),
        Err(ClientError::Timeout { .. })
    ));
    client.set_timeout(TIMEOUT).expect("a timeout");
    let floor = live.serve(move || client.call("state.inspect", map(json!({"entity": "floor"}))));
    assert_eq!(
        floor.expect("the answer of the second call")["entity"]["name"],
        "floor"
    );
}

#[test]
fn a_live_server_in_another_folder_than_the_run_files_is_refused() {
    let dir = tempfile::tempdir().expect("folder");
    let elsewhere = dir.path().join("elsewhere");
    let server = LiveServer::start(0, &elsewhere, GAME.name, SCENE).expect("the server starts");
    let options = SessionOptions {
        out_dir: Some(dir.path().join("out")),
        live: Some(LiveOptions {
            server,
            query: None,
        }),
        ..SessionOptions::new(AssetPath::parse(SCENE).expect("a path"))
    };
    let error =
        Session::start(GAME, ContentRoot::new(dir.path()), options).expect_err("two folders");
    assert!(
        matches!(&error, SessionError::LiveFolder { server, .. } if *server == elsewhere),
        "{error}"
    );
    assert!(
        !LiveInfo::path(&elsewhere).exists(),
        "the refused server stopped"
    );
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
    // One client that calls at once: idle connections without a request are closed after
    // `AUTH_WAIT`, and the first lavapipe capture of a loaded machine can take longer.
    let mut client = live.client_with(GPU_TIMEOUT);
    let shots = thread::spawn(move || {
        let mut call = |params: Value| client.call("screenshot", map(params));
        let frame = call(json!({}));
        let bare = call(json!({"ui": false}));
        let shot =
            call(json!({"camera": "cam_overview", "view": "albedo", "width": 160, "height": 90}));
        let again =
            call(json!({"camera": "cam_overview", "view": "albedo", "width": 160, "height": 90}));
        let missing = call(json!({"camera": "cam_nowhere"}));
        (frame, bare, shot, again, missing)
    });
    while !shots.is_finished() {
        present(&mut live, &mut offscreen);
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
    // A world rebuilt by hot reload starts new run files: the session's `run.json` still lists
    // the screenshots taken before.
    let now = live.now;
    let scene = AssetPath::parse(SCENE).expect("a path");
    live.session()
        .apply_changes(now, &[scene], offscreen.renderer_mut());
    assert_eq!(live.session().app().current_tick(), Tick(0), "rebuilt");
    let mut client = live.client_with(GPU_TIMEOUT);
    let after = thread::spawn(move || {
        client.call(
            "screenshot",
            map(json!({"camera": "cam_overview", "width": 160, "height": 90})),
        )
    });
    while !after.is_finished() {
        present(&mut live, &mut offscreen);
        thread::sleep(Duration::from_millis(1));
    }
    let after = after.join().expect("the client").expect("a shot after it");
    assert_eq!(after["file"], "live/cam_overview_loaded.png");
    let report = live.finish();
    for file in [
        "live/frame_1.png",
        "live/frame_1.json",
        "live/cam_overview_1_albedo-2.json",
        "live/cam_overview_loaded.png",
    ] {
        assert!(
            report.run.files.contains(&file.to_owned()),
            "{file}: {:?}",
            report.run.files
        );
    }
    assert_eq!(report.live.expect("summary").screenshots.len(), 5);
}

/// One frame on screen: advance, extract and overlay, then the live screenshots of it.
fn present(live: &mut Live, offscreen: &mut Offscreen) {
    let size = ScreenSize::new(320, 180);
    let now = live.now;
    let session = live.session();
    session.advance(now).expect("advance");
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
}
