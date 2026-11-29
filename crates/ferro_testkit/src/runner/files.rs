//! The files the runner adds to a run's output directory (ADR-0160, ADR-0162):
//! `snapshot_<tick>.json` for every tick of `Scenario::snapshot_ticks`, `report.json` and, for a
//! script, `session.input.ron`; `ferro_app` writes the others (ADR-0014, ADR-0099).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferro_input::InputRecording;
use serde::Serialize;

use super::RunnerError;
use super::shots::SHOTS_DIR;

/// Name of the deterministic result of a scenario run.
pub const REPORT_JSON: &str = "report.json";

/// Name of the recording of a scripted run's input (ADR-0162): `ferro sim --input` replays it.
pub const SESSION_INPUT: &str = "session.input.ron";

/// Name of the snapshot file of the state at `tick`.
pub fn snapshot_file(tick: u64) -> String {
    format!("snapshot_{tick}.json")
}

/// Whether `name` is a file this module writes (`report.json`, `session.input.ron`,
/// `snapshot_<digits>.json`).
fn is_runner_file(name: &str) -> bool {
    name == REPORT_JSON
        || name == SESSION_INPUT
        || name
            .strip_prefix("snapshot_")
            .and_then(|rest| rest.strip_suffix(".json"))
            .is_some_and(|tick| !tick.is_empty() && tick.bytes().all(|b| b.is_ascii_digit()))
}

/// Creates `dir` if needed and removes the runner's files of a previous run, so that the folder
/// shows only the coming one (the run files of `ferro_app` are rewritten by `HeadlessRun`): its
/// own files and the PNG and JSON files of `shots/` (ADR-0200).
pub(crate) fn prepare(dir: &Path) -> Result<(), RunnerError> {
    fs::create_dir_all(dir).map_err(|source| write_error(dir, source))?;
    remove_files(dir, is_runner_file)?;
    let shots = dir.join(SHOTS_DIR);
    if shots.is_dir() {
        remove_files(&shots, |name| {
            name.ends_with(".png") || name.ends_with(".json")
        })?;
    }
    Ok(())
}

/// Removes the files of `dir` whose names `stale` selects.
fn remove_files(dir: &Path, stale: impl Fn(&str) -> bool) -> Result<(), RunnerError> {
    let entries = fs::read_dir(dir).map_err(|source| write_error(dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| write_error(dir, source))?;
        let selected = entry.file_name().to_str().is_some_and(&stale);
        if selected && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let path = entry.path();
            match fs::remove_file(&path) {
                Err(source) if source.kind() != io::ErrorKind::NotFound => {
                    return Err(write_error(&path, source));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Writes the state at `tick` (indented JSON, the format of `ferro inspect --out`) and
/// returns the file name.
pub(crate) fn write_snapshot(
    dir: &Path,
    tick: u64,
    snapshot: &ferro_ecs::Snapshot,
) -> Result<String, RunnerError> {
    let name = snapshot_file(tick);
    write(&dir.join(&name), snapshot.to_pretty_json())?;
    Ok(name)
}

/// Writes the recorded input of a scripted run as [`SESSION_INPUT`] and returns the file name.
pub(crate) fn write_session(dir: &Path, session: &InputRecording) -> Result<String, RunnerError> {
    let path = dir.join(SESSION_INPUT);
    let text = session
        .to_ron()
        .map_err(|diagnostic| write_error(&path, io::Error::other(diagnostic.to_string())))?;
    write(&path, text)?;
    Ok(SESSION_INPUT.to_owned())
}

/// Writes `value` as indented JSON with a final newline to `dir/name` and returns the name.
pub(crate) fn write_json<T: Serialize>(
    dir: &Path,
    name: &str,
    value: &T,
) -> Result<String, RunnerError> {
    let path = dir.join(name);
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|error| write_error(&path, io::Error::from(error)))?;
    text.push('\n');
    write(&path, text)?;
    Ok(name.to_owned())
}

fn write(path: &Path, text: String) -> Result<(), RunnerError> {
    fs::write(path, text).map_err(|source| write_error(path, source))
}

fn write_error(path: &Path, source: io::Error) -> RunnerError {
    RunnerError::Write {
        path: PathBuf::from(path),
        source,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{SESSION_INPUT, is_runner_file, prepare, snapshot_file};

    #[test]
    fn only_the_runners_own_files_are_removed() {
        assert!(is_runner_file("report.json"));
        assert!(is_runner_file(SESSION_INPUT));
        assert!(is_runner_file(&snapshot_file(12)));
        for other in [
            "snapshot.json",
            "snapshot_.json",
            "snapshot_1a.json",
            "run.json",
            "notes.txt",
            "walk.input.ron",
        ] {
            assert!(!is_runner_file(other), "{other}");
        }
        let dir = tempfile::tempdir().expect("temporary folder");
        for name in [
            "report.json",
            "snapshot_3.json",
            SESSION_INPUT,
            "snapshot.json",
            "notes.txt",
        ] {
            fs::write(dir.path().join(name), "x").expect("write");
        }
        let shots = dir.path().join("shots");
        fs::create_dir_all(&shots).expect("shots folder");
        for name in ["cam_3.png", "cam_3.json", "keep.txt"] {
            fs::write(shots.join(name), "x").expect("write");
        }
        prepare(dir.path()).expect("prepare");
        let names = |folder: &std::path::Path| {
            let mut left: Vec<String> = fs::read_dir(folder)
                .expect("read")
                .map(|entry| entry.expect("entry").file_name().to_string_lossy().into())
                .collect();
            left.sort();
            left
        };
        assert_eq!(names(dir.path()), ["notes.txt", "shots", "snapshot.json"]);
        assert_eq!(names(&shots), ["keep.txt"], "old screenshots are removed");
    }
}
