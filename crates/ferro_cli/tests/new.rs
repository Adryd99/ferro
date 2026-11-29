//! End-to-end tests of `ferro new` (design §9, ADR-0161): the files of a new game, its
//! registration in the CLI, `--dry-run`, and the names, folders and workspaces it refuses.
//!
//! Every test works on a temporary copy of the three files the command reads and edits (the
//! workspace manifest, the CLI's manifest and its games list): no game is ever created in the
//! repository.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{code, json_stdout, stderr, stdout, temp_dir, write};
use ferro_app::{Game, RunOptions, run_headless};
use ferro_core::{AssetPath, ContentRoot};
use serde_json::Value;
use toml_edit::DocumentMut;

/// The files `ferro new` reads and edits, relative to the workspace root.
const EDITED: [&str; 3] = [
    "Cargo.toml",
    "crates/ferro_cli/Cargo.toml",
    "crates/ferro_cli/src/games.rs",
];

/// The files of a new game, in the order the command lists them.
const GAME_FILES: [&str; 15] = [
    "Cargo.toml",
    "CLAUDE.md",
    "src/lib.rs",
    "tests/smoke.rs",
    "content/raw/.gitkeep",
    "content/processed/.gitkeep",
    "content/scenes/empty.ron",
    "content/prefabs/.gitkeep",
    "content/materials/.gitkeep",
    "content/particles/.gitkeep",
    "content/sounds/.gitkeep",
    "content/style/.gitkeep",
    "content/input/.gitkeep",
    "content/scenarios/.gitkeep",
    "content/golden/.gitkeep",
];

/// The repository's version of `file`.
fn original(file: &str) -> String {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::read_to_string(repo.join(file)).expect("a file of the repository")
}

/// A fresh temporary workspace with copies of the files `ferro new` edits.
fn workspace(name: &str) -> PathBuf {
    let dir = temp_dir("ferro_new", name);
    for file in EDITED {
        write(&dir, file, original(file));
    }
    dir
}

/// Runs `ferro <args>` in `dir`, which must be a temporary folder with its own workspace
/// manifest, so that the command never finds the repository.
fn ferro_in(dir: &Path, args: &[&str]) -> Output {
    assert!(
        dir.starts_with(env!("CARGO_TARGET_TMPDIR")) && dir.join("Cargo.toml").is_file(),
        "`ferro new` runs only in temporary workspaces: {}",
        dir.display()
    );
    Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("the ferro binary should start")
}

/// Runs `ferro <args> --json` in `dir`, expects exit code `expected`, returns the envelope.
fn json_in(dir: &Path, expected: i32, args: &[&str]) -> Value {
    let mut line = args.to_vec();
    line.push("--json");
    let out = ferro_in(dir, &line);
    assert_eq!(
        code(&out),
        Some(expected),
        "{line:?}\nstdout: {}\nstderr: {}",
        stdout(&out),
        stderr(&out)
    );
    json_stdout(&out)
}

/// The text of `file` in the workspace `dir`.
fn read(dir: &Path, file: &str) -> String {
    fs::read_to_string(dir.join(file)).unwrap_or_else(|_| panic!("{file} exists"))
}

/// `text` with `line` inserted before the 1-based line `at`.
fn inserted(text: &str, at: usize, line: &str) -> String {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    let added = format!("{line}\n");
    lines.insert(at - 1, &added);
    lines.concat()
}

/// The 1-based line of the end marker of `text`.
fn end_marker(text: &str) -> usize {
    text.lines()
        .position(|line| line.trim().ends_with("ferro-new: games end"))
        .expect("the end marker")
        + 1
}

/// The games registered between the markers of `text`: the leading name of every line.
fn block(text: &str) -> Vec<String> {
    text.lines()
        .skip_while(|line| !line.trim().ends_with("ferro-new: games begin"))
        .skip(1)
        .take_while(|line| !line.trim().ends_with("ferro-new: games end"))
        .filter_map(|line| {
            let name: String = line
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            (!name.is_empty()).then_some(name)
        })
        .collect()
}

#[test]
fn a_new_game_gets_its_crate_its_content_and_its_registration() {
    let dir = workspace("create");
    let doc = json_in(&dir, 0, &["new", "demo_game"]);
    assert_eq!(doc["command"], "new");
    let data = &doc["data"];
    assert_eq!(data["name"], "demo_game");
    assert_eq!(data["dir"], "games/demo_game");
    assert_eq!(data["dry_run"], false);
    let listed: Vec<String> = GAME_FILES
        .iter()
        .map(|file| format!("games/demo_game/{file}"))
        .collect();
    assert_eq!(data["files"], serde_json::json!(listed));
    let game = dir.join("games").join("demo_game");
    for file in GAME_FILES {
        let text = fs::read_to_string(game.join(file)).unwrap_or_else(|_| panic!("{file}"));
        assert!(!text.contains('\r'), "{file} has LF line endings");
        assert!(!text.contains("__GAME__"), "{file} has the name");
    }

    // The manifest inherits from the workspace, like games/angle_trainer.
    let manifest: DocumentMut = read(&game, "Cargo.toml").parse().expect("TOML");
    assert_eq!(manifest["package"]["name"].as_str(), Some("demo_game"));
    for key in ["version", "edition", "rust-version", "publish"] {
        assert_eq!(
            manifest["package"][key]["workspace"].as_bool(),
            Some(true),
            "{key}"
        );
    }
    for dependency in ["ferro_app", "ferro_core"] {
        assert_eq!(
            manifest["dependencies"][dependency]["workspace"].as_bool(),
            Some(true),
            "{dependency}"
        );
    }
    assert_eq!(manifest["lints"]["workspace"].as_bool(), Some(true));
    let lib = read(&game, "src/lib.rs");
    assert!(lib.contains("    name: \"demo_game\",\n"), "{lib}");
    assert!(
        lib.contains("    content_dir: concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/content\"),\n"),
        "{lib}"
    );
    assert!(read(&game, "tests/smoke.rs").contains("use demo_game::GAME;"));
    let claude = read(&game, "CLAUDE.md");
    for expected in [
        "# demo_game — istruzioni per l'agente",
        "[../../CLAUDE.md](../../CLAUDE.md)",
        "`cargo ferro --game demo_game validate`",
        "`cargo ferro --game demo_game sim scenes/empty.ron --ticks 128`",
        "`cargo ferro --game demo_game scenario --all`",
        "`cargo test -p demo_game`",
    ] {
        assert!(claude.contains(expected), "{expected}\n{claude}");
    }

    // The empty scene loads and runs, as the game's smoke test does.
    let content = ContentRoot::new(game.join("content"));
    let empty = Game {
        name: "demo_game",
        description: "the generated game",
        content_dir: "unused: the content folder is given",
        setup: |_| {},
    };
    let scene = AssetPath::parse("scenes/empty.ron").expect("a content path");
    let mut built = empty
        .scene_app(&content, &scene, None)
        .expect("the empty scene loads");
    assert_eq!(built.app.seed(), 1, "the seed of the scene");
    let report = run_headless(
        &mut built.app,
        &RunOptions {
            ticks: 16,
            ..RunOptions::default()
        },
    )
    .expect("a run without files");
    assert!(report.completed, "{:?}", report.failure());

    // One line in each file of the CLI, in the block of the games, which stays sorted by name
    // (whatever other games the repository links); the rest of the file is unchanged.
    for (index, (file, line)) in [
        (
            EDITED[1],
            "demo_game = { path = \"../../games/demo_game\" }",
        ),
        (EDITED[2], "    demo_game::GAME,"),
    ]
    .into_iter()
    .enumerate()
    {
        let edit = &data["edits"][index];
        assert_eq!(edit["file"], file);
        assert_eq!(edit["text"], line);
        let at = edit["line"]
            .as_u64()
            .and_then(|at| usize::try_from(at).ok())
            .expect("a line number");
        let after = read(&dir, file);
        let mut lines: Vec<&str> = after.split_inclusive('\n').collect();
        assert_eq!(lines[at - 1], format!("{line}\n"), "{file}:{at}");
        lines.remove(at - 1);
        assert_eq!(lines.concat(), original(file), "{file}: one line more");
        let games = block(&after);
        assert!(games.iter().any(|game| game == "demo_game"), "{games:?}");
        assert!(
            games.windows(2).all(|pair| pair[0] < pair[1]),
            "{file}: {games:?}"
        );
    }
    let cli: DocumentMut = read(&dir, EDITED[1]).parse().expect("still TOML");
    assert_eq!(
        cli["dependencies"]["demo_game"]["path"].as_str(),
        Some("../../games/demo_game")
    );
    assert_eq!(
        read(&dir, EDITED[0]),
        original(EDITED[0]),
        "the root is untouched"
    );
}

#[test]
fn the_human_output_lists_files_edits_and_next_steps() {
    let dir = workspace("human");
    let out = ferro_in(&dir, &["new", "arena_game"]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.starts_with("created games/arena_game (15 files) in "),
        "{text}"
    );
    assert!(
        text.contains("\n  games/arena_game/content/scenes/empty.ron\n"),
        "{text}"
    );
    let registered: Vec<&str> = text
        .lines()
        .skip_while(|line| *line != "registered it in the CLI:")
        .skip(1)
        .take(2)
        .collect();
    assert_eq!(registered.len(), 2, "{text}");
    for (line, (file, added)) in registered.iter().zip([
        (
            "crates/ferro_cli/Cargo.toml",
            "arena_game = { path = \"../../games/arena_game\" }",
        ),
        ("crates/ferro_cli/src/games.rs", "arena_game::GAME,"),
    ]) {
        let (place, written) = line.trim_start().split_once(": ").expect("file:line: text");
        let (edited, number) = place.split_once(':').expect("file:line");
        assert_eq!((edited, written), (file, added), "{line}");
        assert!(number.parse::<usize>().is_ok(), "{line}");
    }
    assert!(
        text.contains("\nnext: rebuild ferro (`cargo build -p ferro_cli`"),
        "{text}"
    );
}

#[test]
fn a_dry_run_lists_the_same_files_and_edits_and_writes_nothing() {
    let dir = workspace("dry_run");
    let doc = json_in(&dir, 0, &["new", "demo_game", "--dry-run"]);
    let data = &doc["data"];
    assert_eq!(data["dry_run"], true);
    assert_eq!(
        data["files"].as_array().map(Vec::len),
        Some(GAME_FILES.len())
    );
    assert_eq!(
        data["edits"][0]["text"],
        "demo_game = { path = \"../../games/demo_game\" }"
    );
    assert!(!dir.join("games").exists(), "no game folder");
    for file in EDITED {
        assert_eq!(read(&dir, file), original(file), "{file} unchanged");
    }
    let out = ferro_in(&dir, &["new", "demo_game", "--dry-run"]);
    assert_eq!(code(&out), Some(0));
    let text = stdout(&out);
    assert!(
        text.starts_with("would create games/demo_game (15 files) in "),
        "{text}"
    );
    assert!(text.contains("\nwould register it in the CLI:\n"), "{text}");
    // The same run without --dry-run writes what was listed.
    let real = json_in(&dir, 0, &["new", "demo_game"]);
    assert_eq!(real["data"]["files"], data["files"]);
    assert_eq!(real["data"]["edits"], data["edits"]);
}

#[test]
fn existing_folders_bad_names_and_known_games_are_refused() {
    let dir = workspace("refused");
    fs::create_dir_all(dir.join("games").join("taken_game")).expect("a folder");
    let doc = json_in(&dir, 1, &["new", "taken_game"]);
    assert_eq!(doc["error"]["kind"], "usage");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("`games/taken_game` already exists in ")),
        "{doc}"
    );
    for (name, expected) in [
        ("My-Game", "is not a valid game name"),
        ("2fast", "is not a valid game name"),
        ("fn", "is a Rust keyword"),
        ("ferro_extra", "is taken by the engine"),
        ("serde_json", "is already a dependency of the workspace"),
        ("angle_trainer", "is already a dependency of the workspace"),
    ] {
        let doc = json_in(&dir, 1, &["new", name]);
        assert_eq!(doc["error"]["kind"], "usage", "{name}");
        let message = doc["error"]["message"].as_str().expect("a message");
        assert!(message.contains(expected), "{name}: {message}");
    }
    for file in EDITED {
        assert_eq!(read(&dir, file), original(file), "{file} unchanged");
    }
    let games: Vec<String> = fs::read_dir(dir.join("games"))
        .expect("games/")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into()
        })
        .collect();
    assert_eq!(games, ["taken_game"], "nothing was created");
}

#[test]
fn the_cli_files_need_their_markers() {
    let dir = workspace("markers");
    write(
        &dir,
        EDITED[2],
        original(EDITED[2]).replace("    // ferro-new: games begin\n", ""),
    );
    let doc = json_in(&dir, 1, &["new", "demo_game"]);
    assert_eq!(doc["error"]["kind"], "validation");
    let diagnostic = &doc["error"]["diagnostics"][0];
    assert_eq!(diagnostic["file"], EDITED[2]);
    assert_eq!(
        diagnostic["message"],
        "the marker line `// ferro-new: games begin` is missing"
    );

    // A game in the list of the CLI but not in its manifest is known too.
    let dir = workspace("listed");
    let games = original(EDITED[2]);
    let at = end_marker(&games);
    write(
        &dir,
        EDITED[2],
        inserted(&games, at, "    demo_game::GAME,"),
    );
    let doc = json_in(&dir, 1, &["new", "demo_game"]);
    assert_eq!(doc["error"]["kind"], "validation");
    let diagnostic = &doc["error"]["diagnostics"][0];
    assert_eq!(diagnostic["line"], at);
    assert_eq!(
        diagnostic["message"],
        "the game `demo_game` is already registered"
    );
    assert!(!dir.join("games").exists(), "nothing was created");
}

#[test]
fn workspaces_that_are_not_ferros_are_refused() {
    // A Cargo workspace without the CLI.
    let dir = temp_dir("ferro_new", "other_workspace");
    write(
        &dir,
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n",
    );
    let doc = json_in(&dir, 1, &["new", "demo_game"]);
    assert_eq!(doc["error"]["kind"], "not_found");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.ends_with(
                "is a Cargo workspace but not Ferro's: crates/ferro_cli/Cargo.toml and \
             crates/ferro_cli/src/games.rs missing"
            )),
        "{doc}"
    );
    // Ferro's files, but the games are not members.
    let dir = workspace("no_games");
    write(
        &dir,
        "Cargo.toml",
        original("Cargo.toml").replace(", \"games/*\"]", "]"),
    );
    let doc = json_in(&dir, 1, &["new", "demo_game"]);
    assert_eq!(doc["error"]["kind"], "not_found");
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("does not have `games/*` among its members (crates/*)")),
        "{doc}"
    );
    // ...unless the game itself is one.
    write(
        &dir,
        "Cargo.toml",
        original("Cargo.toml").replace(", \"games/*\"]", ", \"games/demo_game\"]"),
    );
    json_in(&dir, 0, &["new", "demo_game", "--dry-run"]);
    // A manifest that is not TOML.
    let dir = workspace("broken_manifest");
    write(&dir, "Cargo.toml", "[workspace\nmembers = []\n");
    let doc = json_in(&dir, 1, &["new", "demo_game"]);
    assert_eq!(doc["error"]["kind"], "validation");
}

/// The crate `ferro new` writes compiles and passes clippy with `-D warnings`, its smoke test
/// included, against the engine crates of this repository: in a temporary workspace whose
/// members are only `games/*` and whose engine dependencies point at the repository's crates.
/// It checks the engine in a target folder of its own (minutes), so it is ignored: `cargo test
/// -p ferro_cli --test new -- --ignored generated_crate` when the template, `Game` or the run
/// API change (ADR-0161).
#[test]
#[ignore = "checks the whole engine in a fresh target folder"]
fn the_generated_crate_compiles_and_passes_clippy() {
    let dir = temp_dir("ferro_new", "generated_crate");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the repository")
        .to_string_lossy()
        .replace('\\', "/");
    let manifest = original(EDITED[0])
        .replace(
            "members = [\"crates/*\", \"games/*\"]",
            "members = [\"games/*\"]",
        )
        .replace("path = \"crates/", &format!("path = \"{repo}/crates/"));
    assert!(
        manifest.contains("members = [\"games/*\"]")
            && manifest.contains(&format!("path = \"{repo}/crates/ferro_app\"")),
        "the layout of the workspace manifest changed:\n{manifest}"
    );
    write(&dir, EDITED[0], manifest);
    for file in ["Cargo.lock", EDITED[1], EDITED[2]] {
        write(&dir, file, original(file));
    }
    json_in(&dir, 0, &["new", "demo_game"]);
    // The workspace is made again at every run, its target folder is kept: later runs are
    // incremental.
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ferro_new_generated_target");
    let clippy = Command::new(env!("CARGO"))
        .args(["clippy", "-p", "demo_game", "--all-targets", "--offline"])
        .args(["--", "-D", "warnings"])
        .current_dir(&dir)
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .expect("cargo should start");
    assert!(clippy.status.success(), "{}", stderr(&clippy));
}
