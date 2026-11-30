//! End-to-end tests of `ferro live` (ADR-0210): the binary calls a live session of the trainer
//! that the test runs in its own process, without a window, driving its frames while the command
//! runs. They check the output, the JSON envelope and the exit codes, and that the client finds
//! the game through `live.json` and says so when there is none.

mod common;

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;

use common::{code, json_stdout, stderr, stdout, temp_dir, trainer_content};
use ferro_app::live::{LiveInfo, LiveOptions, LiveServer, PROTOCOL_VERSION};
use ferro_app::session::{Session, SessionOptions};
use ferro_core::{AssetPath, ContentRoot};
use serde_json::Value;

/// The trainer's range: a floor, `bot_1` and two cameras.
const SCENE: &str = "scenes/range_a.ron";

/// A live session of the trainer, its clock and its output folder.
struct Game {
    session: Session,
    now: Duration,
    out: PathBuf,
}

impl Game {
    /// Starts the server and the session in the folder `name` of the tests.
    fn start(name: &str) -> Self {
        let out = temp_dir("ferro_live", name);
        let server =
            LiveServer::start(0, &out, angle_trainer::GAME.name, SCENE).expect("the server starts");
        let options = SessionOptions {
            out_dir: Some(out.clone()),
            live: Some(LiveOptions {
                server,
                query: None,
            }),
            ..SessionOptions::new(AssetPath::parse(SCENE).expect("a path"))
        };
        let session = Session::start(
            angle_trainer::GAME,
            ContentRoot::new(trainer_content()),
            options,
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let mut game = Self {
            session,
            now: Duration::from_secs(1),
            out,
        };
        game.session.advance(game.now).expect("the first frame");
        game
    }

    /// Runs `ferro live <args> --out <the game's folder>` while the session serves frames.
    fn live(&mut self, args: &[&str]) -> Output {
        let mut line: Vec<String> = vec!["live".to_owned()];
        line.extend(args.iter().map(|arg| (*arg).to_owned()));
        line.extend(["--out".to_owned(), self.out.display().to_string()]);
        let command = thread::spawn(move || {
            Command::new(env!("CARGO_BIN_EXE_ferro"))
                .args(&line)
                .output()
                .expect("the ferro binary should start")
        });
        while !command.is_finished() {
            self.session.advance(self.now).expect("advance");
            thread::sleep(Duration::from_millis(2));
        }
        command.join().expect("the command thread")
    }

    /// `ferro live <args> --json`, expecting exit code 0: the `result` of the envelope.
    fn ok(&mut self, args: &[&str]) -> Value {
        let mut line = args.to_vec();
        line.push("--json");
        let out = self.live(&line);
        assert_eq!(code(&out), Some(0), "{line:?}\nstderr: {}", stderr(&out));
        let doc = json_stdout(&out);
        assert_eq!(
            (doc["ok"].clone(), doc["command"].clone()),
            (Value::Bool(true), "live".into())
        );
        assert_eq!(doc["data"]["method"], args[0]);
        doc["data"]["result"].clone()
    }

    /// `ferro live <args> --json`, expecting exit code `expected`: the `error` of the envelope.
    fn failure(&mut self, expected: i32, args: &[&str]) -> Value {
        let mut line = args.to_vec();
        line.push("--json");
        let out = self.live(&line);
        assert_eq!(
            code(&out),
            Some(expected),
            "{line:?}\nstdout: {}",
            stdout(&out)
        );
        let doc = json_stdout(&out);
        assert_eq!(doc["ok"], false, "{doc}");
        doc["error"].clone()
    }
}

#[test]
fn the_client_reads_and_changes_the_game_through_live_json() {
    let mut game = Game::start("reads_and_changes");
    let handshake = game.ok(&["handshake"]);
    assert_eq!(handshake["game"], "angle_trainer");
    assert_eq!(handshake["scene"], SCENE);
    assert_eq!(handshake["protocol"], PROTOCOL_VERSION);
    let version = game.ok(&["version"]);
    assert_eq!(version["ferro"], env!("CARGO_PKG_VERSION"));

    // Without --json the result is printed as indented JSON.
    let human = game.live(&["state.inspect", "entity=bot_1"]);
    assert_eq!(code(&human), Some(0), "{}", stderr(&human));
    let printed: Value = serde_json::from_str(&stdout(&human)).expect("the result as JSON");
    assert_eq!(printed["entity"]["name"], "bot_1");

    let set = game.ok(&["state.set", "Environment.sun.intensity=3"]);
    assert_eq!(
        set["applied"][0]["assignment"],
        "Environment.sun.intensity=3"
    );
    let sun = game
        .session
        .world()
        .resource::<ferro_scene::Environment>()
        .sun
        .intensity;
    assert_eq!(sun, 3.0);
    assert_eq!(game.ok(&["settings.set", "fov=90"])["fov"], 90.0);
    assert_eq!(game.session.request().fov_y_degrees, Some(90.0));
    assert_eq!(game.ok(&["pause"])["paused"], true);
    let stepped = game.ok(&["step", "ticks=2"]);
    assert_eq!(
        (stepped["ran"].clone(), stepped["next_tick"].clone()),
        (2.into(), 2.into())
    );
    assert_eq!(game.ok(&["resume"])["paused"], false);
}

#[test]
fn errors_of_the_game_keep_their_kind_and_exit_code() {
    let mut game = Game::start("errors");
    let missing = game.failure(1, &["state.inspect", "entity=bot_9"]);
    assert_eq!(missing["kind"], "not_found");
    let message = missing["message"].as_str().expect("a message");
    assert!(message.contains("did you mean `bot_1`?"), "{message}");
    let unknown = game.failure(1, &["state.inspct"]);
    assert_eq!(unknown["kind"], "usage");
    assert!(
        unknown["message"]
            .as_str()
            .is_some_and(|m| m.contains("state.inspect"))
    );
    let refused = game.failure(1, &["step"]);
    assert_eq!(refused["kind"], "usage", "step needs a paused game");
    let bad = game.failure(1, &["state.set", "bot_1:BotBrain.no_such_field=1"]);
    assert_eq!(bad["kind"], "usage");
    // This session has no evaluator of expressions: an error of the setup, not of the user.
    let query = game.failure(3, &["state.query", "Health.max > 1"]);
    assert_eq!(query["kind"], "internal");
    let params = game.failure(1, &["screenshot", "camera"]);
    assert_eq!(params["kind"], "usage", "a parameter without `=`");
}

#[test]
fn without_a_live_game_the_client_says_so() {
    let empty = temp_dir("ferro_live", "no_game");
    fs::create_dir_all(&empty).expect("folder");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args)
            .output()
            .expect("the ferro binary should start")
    };
    let out_dir = empty.display().to_string();
    let none = run(&["live", "handshake", "--out", &out_dir, "--json"]);
    assert_eq!(code(&none), Some(1));
    let doc = json_stdout(&none);
    assert_eq!(doc["error"]["kind"], "not_found");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("ferro run <scene> --live")),
        "{doc}"
    );
    // The live.json of a game that ended without removing it: nothing listens there.
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let stale = LiveInfo {
        protocol: PROTOCOL_VERSION,
        address: format!("127.0.0.1:{port}"),
        port,
        token: "0123456789abcdef0123456789abcdef".to_owned(),
        pid: 1,
        game: "angle_trainer".to_owned(),
        scene: SCENE.to_owned(),
    };
    fs::write(
        LiveInfo::path(&empty),
        serde_json::to_string(&stale).expect("JSON"),
    )
    .expect("write");
    let gone = run(&[
        "live",
        "handshake",
        "--out",
        &out_dir,
        "--timeout",
        "2",
        "--json",
    ]);
    assert_eq!(code(&gone), Some(1), "{}", stdout(&gone));
    let doc = json_stdout(&gone);
    assert_eq!(doc["error"]["kind"], "not_found");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("nothing listens")),
        "{doc}"
    );
    let zero = run(&[
        "live",
        "handshake",
        "--out",
        &out_dir,
        "--timeout",
        "0",
        "--json",
    ]);
    assert_eq!(code(&zero), Some(1));
    assert_eq!(json_stdout(&zero)["error"]["kind"], "usage");
}
