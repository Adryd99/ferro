//! End-to-end tests of `ferro inspect`, `ferro query` and `ferro diff` on known states of the
//! trainer's range (design §9, ADR-0071, ADR-0092, ADR-0099).

mod common;

use std::fs;

use common::{arg, code, failure, ferro, stderr, stdout, success, temp_dir};
use serde_json::{Value, json};

/// The names of the matches of `ferro query`.
fn names(data: &Value) -> Vec<String> {
    data["matches"]
        .as_array()
        .expect("matches")
        .iter()
        .map(|m| m["name"].as_str().expect("named").to_owned())
        .collect()
}

#[test]
fn inspect_prints_the_whole_state_or_one_entity() {
    let data = success("inspect", &["scenes/range_a.ron"]);
    assert_eq!(data["scene"], "scenes/range_a.ron");
    assert_eq!(data["entities"], 8);
    let snapshot = &data["snapshot"];
    let names: Vec<&str> = snapshot["entities"]
        .as_array()
        .expect("entities")
        .iter()
        .map(|e| e["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(
        names,
        [
            "floor",
            "bot_1",
            "bot_1/body",
            "bot_1/head",
            "bot_1/weapon",
            "player_spawn",
            "cam_player_start",
            "cam_overview"
        ]
    );
    assert_eq!(snapshot["resources"]["SimTime"]["tick"], 0);
    assert_eq!(snapshot["resources"]["WorldRng"]["seed"], 42);

    let head = success(
        "inspect",
        &[
            "scenes/range_a.ron",
            "--tick",
            "0",
            "--entity",
            "bot_1/head",
        ],
    );
    assert_eq!(head["tick"], 0);
    assert_eq!(
        head["next_tick"], 1,
        "the state at tick 0 is after one tick"
    );
    let entity = &head["entity"];
    assert_eq!(entity["id"], "3v0");
    assert_eq!(entity["components"]["Attachment"]["parent"], "1v0");
    assert_eq!(entity["components"]["MeshRenderer"]["primitive"], "Sphere");
    assert!(head.get("snapshot").is_none());

    // Human output: the indented JSON.
    let out = ferro(&["inspect", "scenes/range_a.ron", "--entity", "player_spawn"]);
    assert_eq!(code(&out), Some(0), "{}", stderr(&out));
    let printed: Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    assert_eq!(printed["components"]["SpawnPoint"], json!(null));
    assert!(
        stdout(&out).starts_with("{\n  \"id\": \"5v0\","),
        "{}",
        stdout(&out)
    );

    let error = failure(1, &["inspect", "scenes/range_a.ron", "--entity", "bot1"]);
    assert_eq!(error["kind"], "not_found");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("no entity is called `bot1`; did you mean `bot_1`?")),
        "{error}"
    );
}

#[test]
fn inspect_out_writes_the_whole_snapshot_even_for_one_entity() {
    let dir = temp_dir("ferro_inspect", "out");
    let file = dir.join("nested").join("bot.json");
    let data = success(
        "inspect",
        &[
            "scenes/range_a.ron",
            "--tick",
            "10",
            "--entity",
            "bot_1",
            "--out",
            arg(&file),
        ],
    );
    assert_eq!(data["entity"]["name"], "bot_1");
    let written: Value =
        serde_json::from_str(&fs::read_to_string(&file).expect("written")).expect("JSON");
    assert_eq!(written["entities"].as_array().map(Vec::len), Some(8));
    assert_eq!(written["resources"]["SimTime"]["tick"], 11);

    let out = ferro(&[
        "inspect",
        "scenes/range_a.ron",
        "--tick",
        "10",
        "--out",
        arg(&file),
    ]);
    assert_eq!(code(&out), Some(0));
    let text = stdout(&out);
    assert!(
        text.starts_with("scenes/range_a.ron at tick 10: 8 entities, state hash "),
        "{text}"
    );
    assert!(text.trim_end().ends_with("bot.json"), "{text}");
}

#[test]
fn query_lists_the_entities_that_match_at_a_tick() {
    let data = success(
        "query",
        &["scenes/range_a.ron", "MeshRenderer.primitive == 'Cube'"],
    );
    assert_eq!(names(&data), ["bot_1/body", "bot_1/weapon"]);
    assert_eq!(data["count"], 2);
    assert_eq!(data["entities"], 8);
    assert_eq!(data["paths"], json!(["MeshRenderer.primitive"]));
    assert_eq!(
        data["matches"][0]["values"],
        json!({"MeshRenderer.primitive": "Cube"})
    );
    assert_eq!(data["matches"][0]["id"], "2v0");

    // Children are in world space: the head is at the design's head height.
    let data = success(
        "query",
        &[
            "scenes/range_a.ron",
            "Transform.translation.y > 1.6 && Transform.translation.y < 1.7",
        ],
    );
    assert_eq!(names(&data), ["bot_1/head"]);

    // An unset optional value or a missing component is no match, not an error.
    let data = success("query", &["scenes/range_a.ron", "Health.current < 50"]);
    assert_eq!(data["count"], 0);
    let data = success(
        "query",
        &[
            "scenes/range_a.ron",
            "--tick",
            "300",
            "BotBrain.reaction_ms == 220",
        ],
    );
    assert_eq!(names(&data), ["bot_1"], "the override of the scene");
    assert_eq!(data["tick"], 300);

    let out = ferro(&["query", "scenes/range_a.ron", "Health.max >= 150"]);
    assert_eq!(code(&out), Some(0));
    assert_eq!(
        stdout(&out),
        "bot_1 (1v0): Health.max = 150\n\
         1 of 8 entities matches `Health.max >= 150` in scenes/range_a.ron right after loading\n"
    );
}

#[test]
fn query_errors_give_the_column() {
    let error = failure(1, &["query", "scenes/range_a.ron", "Health.current <"]);
    assert_eq!(error["kind"], "validation");
    assert_eq!(
        error["message"],
        "invalid expression `Health.current <` at column 17: expected a number or a path \
         after `<`, found end of input"
    );
    assert_eq!(error["diagnostics"][0]["column"], 17);
    assert_eq!(error["diagnostics"][0]["found"], "end of input");

    let error = failure(1, &["query", "scenes/range_a.ron", "Health.max == 'many'"]);
    assert_eq!(error["diagnostics"][0]["column"], 12);
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("cannot compare number 150 with string \"many\"")),
        "{error}"
    );

    let out = ferro(&["query", "scenes/range_a.ron", "Health.max = 1"]);
    assert_eq!(code(&out), Some(1));
    assert_eq!(
        stderr(&out).trim_end(),
        "error: invalid expression `Health.max = 1` at column 12: expected `==` (a single `=` \
         is not an operator), found `=`"
    );
}

#[test]
fn diff_lists_the_changes_and_check_fails_on_them() {
    let dir = temp_dir("ferro_diff", "states");
    let start = dir.join("start.json");
    let later = dir.join("later.json");
    success("inspect", &["scenes/range_a.ron", "--out", arg(&start)]);
    success(
        "inspect",
        &["scenes/range_a.ron", "--tick", "999", "--out", arg(&later)],
    );

    let data = success("diff", &[arg(&start), arg(&later)]);
    assert_eq!(data["identical"], false);
    let changes = data["changes"].as_array().expect("changes");
    assert_eq!(data["count"].as_u64(), Some(changes.len() as u64));
    let paths: Vec<(&str, &str)> = changes
        .iter()
        .map(|c| {
            (
                c["scope"].as_str().expect("scope"),
                c["path"].as_str().expect("path"),
            )
        })
        .collect();
    // The bot moved (and its children with it), it now has a peek motion, the clock ran.
    assert!(paths.contains(&("entity", "PeekMotion")), "{paths:?}");
    assert!(paths.contains(&("resource", "SimTime.tick")), "{paths:?}");
    assert!(
        paths.iter().all(|(_, path)| !path.starts_with("BotBrain")),
        "the brain does not change: {paths:?}"
    );
    let tick = changes
        .iter()
        .find(|c| c["path"] == "SimTime.tick")
        .expect("the tick");
    assert_eq!(
        (tick["before"].as_u64(), tick["after"].as_u64()),
        (Some(0), Some(1000))
    );

    // Human output: one line per change, then the count.
    let out = ferro(&["diff", arg(&start), arg(&later)]);
    assert_eq!(code(&out), Some(0));
    let text = stdout(&out);
    assert!(
        text.contains("resource SimTime.tick: 0 -> 1000\n"),
        "{text}"
    );
    assert!(
        text.trim_end().ends_with(&format!(
            "differences from {} to {}",
            start.display(),
            later.display()
        )),
        "{text}"
    );

    // --check: identical is fine, different is a failed check (exit 2) with the changes.
    let same = success("diff", &[arg(&start), arg(&start), "--check"]);
    assert_eq!(same["identical"], true);
    let out = ferro(&["diff", arg(&start), arg(&later), "--check", "--json"]);
    assert_eq!(code(&out), Some(2));
    let doc: Value = serde_json::from_str(&stdout(&out)).expect("one JSON document");
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["error"]["kind"], "test_failed");
    assert_eq!(doc["error"]["exit_code"], 2);
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("the snapshots differ in ")),
        "{doc}"
    );
    assert_eq!(doc["data"]["changes"], data["changes"]);
    let out = ferro(&["diff", arg(&start), arg(&later), "--check"]);
    assert_eq!(code(&out), Some(2));
    assert!(stdout(&out).contains("SimTime.tick"), "the diff on stdout");
    assert!(stderr(&out).starts_with("error: the snapshots differ in "));
}

#[test]
fn diff_reports_files_that_are_not_snapshots() {
    let dir = temp_dir("ferro_diff", "invalid");
    fs::create_dir_all(&dir).expect("dir");
    let start = dir.join("start.json");
    success("inspect", &["scenes/range_a.ron", "--out", arg(&start)]);
    let text = dir.join("text.json");
    fs::write(&text, "{\"allocator\": {\"free\": [], \"slots\": 0}}").expect("write");
    let error = failure(1, &["diff", arg(&start), arg(&text)]);
    assert_eq!(error["kind"], "validation");
    assert_eq!(error["diagnostics"][0]["line"], 1);
    let error = failure(1, &["diff", arg(&start), "missing.json"]);
    assert_eq!(error["kind"], "not_found");
}
