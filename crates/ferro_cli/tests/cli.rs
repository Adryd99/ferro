//! End-to-end tests of the `ferro` binary: output contract, exit codes and JSON logs (ADR-0002).

use std::process::{Command, Output};

use serde_json::Value;

fn ferro(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(args)
        .output()
        .expect("the ferro binary should start")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("stdout should be UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("stderr should be UTF-8")
}

fn json_stdout(output: &Output) -> Value {
    serde_json::from_str(&stdout(output)).expect("stdout should be exactly one JSON document")
}

#[test]
fn version_prints_name_and_version() {
    let out = ferro(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        stdout(&out),
        format!("ferro {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn version_json_describes_the_build() {
    let out = ferro(&["--version", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], true);
    assert_eq!(doc["command"], "version");
    assert_eq!(doc["data"]["name"], "ferro");
    assert_eq!(doc["data"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(doc["data"]["target_os"], std::env::consts::OS);
    let features = doc["data"]["features"]
        .as_array()
        .expect("features should be an array");
    assert_eq!(
        features.iter().any(|f| f == "window"),
        cfg!(feature = "window")
    );
}

#[test]
fn help_succeeds_on_stdout() {
    let out = ferro(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).contains("Usage:"), "help should be on stdout");
}

#[test]
fn bare_invocation_is_a_user_error_with_help() {
    let out = ferro(&[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("Usage:"), "help should be on stderr");
}

#[test]
fn no_command_with_json_is_a_usage_error() {
    let out = ferro(&["--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["error"]["kind"], "usage");
    assert_eq!(doc["error"]["exit_code"], 1);
}

#[test]
fn unknown_flag_exits_with_1_not_clap_default_2() {
    let out = ferro(&["--bogus"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("--bogus"));
}

#[test]
fn unknown_flag_with_json_prints_the_error_envelope() {
    let out = ferro(&["--bogus", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], false);
    assert_eq!(doc["error"]["kind"], "usage");
    assert_eq!(doc["error"]["exit_code"], 1);
    let message = doc["error"]["message"]
        .as_str()
        .expect("message should be a string");
    assert!(
        message.contains("--bogus"),
        "message should name the bad argument: {message}"
    );
}

#[test]
fn json_mode_logs_json_lines_on_stderr() {
    let out = ferro(&["--version", "--json", "--log-level", "debug"]);
    assert_eq!(out.status.code(), Some(0));
    let lines: Vec<Value> = stderr(&out)
        .lines()
        .map(|line| serde_json::from_str(line).expect("every stderr line should be JSON"))
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l["level"] == "DEBUG" && l["fields"]["message"] == "ferro started"),
        "expected the startup debug event, got {lines:?}"
    );
    // stdout must still contain only the envelope.
    assert_eq!(json_stdout(&out)["ok"], true);
}

#[test]
fn default_log_level_hides_debug_events() {
    let out = ferro(&["--version", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(!stderr(&out).contains("ferro started"));
}
