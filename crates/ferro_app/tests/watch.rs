//! The content watcher reports changed files as sorted asset paths (ADR-0098), headless, on a
//! temporary folder.

use std::path::Path;
use std::time::{Duration, Instant};

use ferro_app::ContentWatcher;
use ferro_core::{AssetPath, ContentRoot};

/// Collects changes until `wanted` were all reported or `limit` passed.
fn changes_until(watcher: &mut ContentWatcher, wanted: &[&str], limit: Duration) -> Vec<String> {
    let started = Instant::now();
    let mut seen: Vec<String> = Vec::new();
    while started.elapsed() < limit {
        let batch = watcher
            .wait(Duration::from_millis(200))
            .expect("the watcher works");
        for path in batch {
            let path = path.to_string();
            if !seen.contains(&path) {
                seen.push(path);
            }
        }
        if wanted
            .iter()
            .all(|wanted| seen.iter().any(|seen| seen == wanted))
        {
            break;
        }
    }
    seen
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    std::fs::write(path, text).expect("write");
}

#[test]
fn changed_files_are_reported_as_sorted_asset_paths() {
    let dir = tempfile::tempdir().expect("temporary folder");
    write(dir.path(), "scenes/a.ron", "Scene()");
    write(dir.path(), "materials/red.ron", "Material()");
    let mut watcher = ContentWatcher::new(&ContentRoot::new(dir.path()), Duration::from_millis(50))
        .expect("the watcher starts");
    assert_eq!(watcher.poll().expect("poll"), Vec::<AssetPath>::new());

    write(dir.path(), "scenes/a.ron", "Scene(seed: 1)");
    write(
        dir.path(),
        "materials/red.ron",
        "Material(roughness_scale: 0.5)",
    );
    write(dir.path(), ".hidden/tmp.ron", "x");
    write(dir.path(), "scenes/.a.ron.swp", "x");
    let seen = changes_until(
        &mut watcher,
        &["materials/red.ron", "scenes/a.ron"],
        Duration::from_secs(20),
    );
    assert!(seen.contains(&"scenes/a.ron".to_owned()), "{seen:?}");
    assert!(seen.contains(&"materials/red.ron".to_owned()), "{seen:?}");
    assert!(
        seen.iter()
            .all(|path| !path.split('/').any(|s| s.starts_with('.'))),
        "hidden entries are ignored: {seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|path| path == "scenes" || path == "materials"),
        "folders are not files: {seen:?}"
    );

    std::fs::remove_file(dir.path().join("scenes/a.ron")).expect("remove");
    let removed = changes_until(&mut watcher, &["scenes/a.ron"], Duration::from_secs(20));
    assert!(removed.contains(&"scenes/a.ron".to_owned()), "{removed:?}");
}

#[test]
fn one_batch_is_sorted_and_without_duplicates() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let mut watcher =
        ContentWatcher::new(&ContentRoot::new(dir.path()), Duration::from_millis(300))
            .expect("the watcher starts");
    for _ in 0..3 {
        write(dir.path(), "b.ron", "1");
        write(dir.path(), "a.ron", "2");
    }
    // Both files fall in one debounce window; wait until both are reported.
    let started = Instant::now();
    let mut batches = Vec::new();
    while started.elapsed() < Duration::from_secs(20) {
        let batch = watcher.wait(Duration::from_millis(500)).expect("wait");
        if !batch.is_empty() {
            batches.push(batch);
        }
        let all: Vec<&AssetPath> = batches.iter().flatten().collect();
        if all.iter().any(|p| p.path() == "a.ron") && all.iter().any(|p| p.path() == "b.ron") {
            break;
        }
    }
    for batch in &batches {
        let mut sorted = batch.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(batch, &sorted, "sorted and unique: {batches:?}");
    }
    let all: Vec<String> = batches.iter().flatten().map(ToString::to_string).collect();
    assert!(
        all.contains(&"a.ron".to_owned()) && all.contains(&"b.ron".to_owned()),
        "{all:?}"
    );
}

#[test]
fn a_missing_folder_cannot_be_watched() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let error = ContentWatcher::new(
        &ContentRoot::new(dir.path().join("missing")),
        ContentWatcher::DEFAULT_DEBOUNCE,
    )
    .expect_err("no such folder");
    assert!(
        error
            .to_string()
            .starts_with("cannot watch the content folder"),
        "{error}"
    );
}
