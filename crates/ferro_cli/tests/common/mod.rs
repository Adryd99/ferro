//! Helpers shared by the end-to-end tests of the M2 commands: running the binary, reading its
//! output and building content folders.

#![allow(dead_code)] // Each test crate uses a part of the helpers.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

/// The game the tests use: the angle trainer, whose content they read.
pub const GAME: &str = "angle_trainer";

/// Runs `ferro` with `args`, plus `--game angle_trainer` when `args` choose no game: with a
/// second game linked (`ferro new`), content commands need `--game` (ADR-0099, ADR-0161), and
/// the flag is global, so every command accepts it.
pub fn ferro(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(with_game(args))
        .output()
        .expect("the ferro binary should start")
}

/// `args` with `--game angle_trainer` at the end unless they have `--game` already.
pub fn with_game<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut line = args.to_vec();
    if !line.contains(&"--game") {
        line.extend(["--game", GAME]);
    }
    line
}

/// stdout as text.
pub fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("stdout should be UTF-8")
}

/// stderr as text.
pub fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("stderr should be UTF-8")
}

/// stdout as the one JSON document of `--json`.
pub fn json_stdout(output: &Output) -> Value {
    serde_json::from_str(&stdout(output)).expect("stdout should be exactly one JSON document")
}

/// The exit code.
pub fn code(output: &Output) -> Option<i32> {
    output.status.code()
}

/// Runs `ferro <args> --json`, expects exit code 0 and returns the envelope's `data`.
pub fn success(command: &str, args: &[&str]) -> Value {
    let mut line = vec![command];
    line.extend_from_slice(args);
    line.push("--json");
    let out = ferro(&line);
    assert_eq!(code(&out), Some(0), "{line:?}\nstderr: {}", stderr(&out));
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], true, "{doc}");
    assert_eq!(doc["command"], command);
    doc["data"].clone()
}

/// Runs `ferro <args> --json`, expects exit code `expected` and returns the envelope's
/// `error`.
pub fn failure(expected: i32, args: &[&str]) -> Value {
    let mut line = args.to_vec();
    line.push("--json");
    let out = ferro(&line);
    assert_eq!(
        code(&out),
        Some(expected),
        "{line:?}\nstdout: {}",
        stdout(&out)
    );
    let doc = json_stdout(&out);
    assert_eq!(doc["ok"], false, "{doc}");
    assert_eq!(doc["error"]["exit_code"], expected);
    doc["error"].clone()
}

/// The `file:line:col: severity: message` lines of a diagnostics array.
pub fn diagnostic_lines(diagnostics: &Value) -> Vec<String> {
    diagnostics
        .as_array()
        .expect("an array of diagnostics")
        .iter()
        .map(|d| {
            let diagnostic: ferro_core::Diagnostic =
                serde_json::from_value(d.clone()).expect("a diagnostic");
            diagnostic.to_string()
        })
        .collect()
}

/// A fresh directory under cargo's temporary directory for integration tests.
pub fn temp_dir(group: &str, name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(group)
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// `dir` as a command-line argument.
pub fn arg(dir: &Path) -> &str {
    dir.to_str().expect("temporary paths are UTF-8")
}

/// The content folder of the angle trainer.
pub fn trainer_content() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/angle_trainer/content")
}

/// Copies the folder `from` into `to`, recursively.
pub fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create the copy");
    for entry in fs::read_dir(from).expect("read the folder") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy a file");
        }
    }
}

/// Writes `text` to `root/file`, creating its folder.
pub fn write(root: &Path, file: &str, text: impl AsRef<[u8]>) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a parent")).expect("create the folder");
    fs::write(path, text).expect("write the file");
}

/// A mono 16-bit PCM WAV file of `samples` at `rate` Hz.
pub fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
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
