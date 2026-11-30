//! A copy of the trainer's content in a temporary folder, for the window-session tests that
//! break a file on purpose (the runner's notices over the trainer's screens).

use std::fs;
use std::path::Path;

use angle_trainer::GAME;

/// The trainer's content folder copied into a new temporary folder.
pub fn content_copy() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temporary folder");
    copy_dir(GAME.content_root().path(), dir.path());
    dir
}

/// Replaces `from` with `to` in the file `file` of the copy `dir`, which must contain it.
pub fn break_file(dir: &Path, file: &str, from: &str, to: &str) {
    let path = dir.join(file);
    let text = fs::read_to_string(&path).expect("the file to break");
    let broken = text.replace(from, to);
    assert_ne!(
        broken, text,
        "{file} no longer holds `{from}`: update this test"
    );
    fs::write(&path, broken).expect("write the broken file");
}

/// Copies the folder `from` into `to`, recursively.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a folder");
    for entry in fs::read_dir(from).expect("a folder to copy") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("a copy");
        }
    }
}
