//! The sound events a game declares in `content/sounds/**/*.ron` (ADR-0060).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferro_core::{AssetPath, Diagnostic};

use crate::definition::SoundDef;
use crate::error::AudioError;
use crate::locate;

/// Sound events by id, in id order. The id of a sound is the content path of its definition
/// file (`sounds/rifle_shot.ron`), the same string prefabs and gameplay code use to play it.
///
/// Definitions read by [`load_dir`](Self::load_dir) keep the text of their file, so that
/// problems found later (e.g. a missing audio file in [`AudioEngine::load`]) still point at a
/// line and column.
///
/// [`AudioEngine::load`]: crate::AudioEngine::load
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundLibrary {
    sounds: BTreeMap<String, Entry>,
}

/// A definition and, when it was read from a file, the text of that file.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    def: SoundDef,
    source: Option<Arc<str>>,
}

impl SoundLibrary {
    /// Folder of the content root that holds the definitions.
    pub const DIR: &'static str = "sounds";

    /// An empty library.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads and validates every `*.ron` file under `<content_root>/sounds`, in path order.
    /// All problems of all files are reported together; a missing folder is an empty library.
    pub fn load_dir(content_root: &Path) -> Result<Self, AudioError> {
        let mut files = Vec::new();
        let mut diagnostics = Vec::new();
        let dir = content_root.join(Self::DIR);
        if dir.is_dir() {
            collect_ron_files(&dir, Self::DIR, &mut files, &mut diagnostics);
        }
        let mut library = Self::new();
        for (id, path) in files {
            let file = id.to_string();
            let text = match fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => {
                    diagnostics.push(
                        Diagnostic::error(format!("cannot read the sound definition: {err}"))
                            .in_file(file),
                    );
                    continue;
                }
            };
            match SoundDef::from_ron(&text, &file) {
                Ok(def) => {
                    let source = Some(Arc::from(text));
                    library.sounds.insert(file, Entry { def, source });
                }
                Err(err) => diagnostics.extend(err.into_diagnostics()),
            }
        }
        if diagnostics.is_empty() {
            Ok(library)
        } else {
            Err(AudioError::Content(diagnostics))
        }
    }

    /// Adds or replaces the sound `id`, returning the previous definition. A definition added
    /// in code has no file text: its later problems name the file and the field, not a line.
    pub fn insert(&mut self, id: AssetPath, def: SoundDef) -> Option<SoundDef> {
        let entry = Entry { def, source: None };
        self.sounds
            .insert(id.to_string(), entry)
            .map(|previous| previous.def)
    }

    /// The definition of the sound `id`.
    pub fn get(&self, id: &str) -> Option<&SoundDef> {
        self.sounds.get(id).map(|entry| &entry.def)
    }

    /// Every sound, in id order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &SoundDef)> {
        self.sounds
            .iter()
            .map(|(id, entry)| (id.as_str(), &entry.def))
    }

    /// `problem` about the sound `id`, in the file `id` and, when its text is known and the
    /// field of `problem` is found in it, at the field's line and column.
    pub(crate) fn place(&self, id: &str, problem: Diagnostic) -> Diagnostic {
        match self
            .sounds
            .get(id)
            .and_then(|entry| entry.source.as_deref())
        {
            Some(text) => locate::place(problem, text, id),
            None => problem.in_file(id),
        }
    }

    /// Number of sounds.
    pub fn len(&self) -> usize {
        self.sounds.len()
    }

    /// True when there is no sound.
    pub fn is_empty(&self) -> bool {
        self.sounds.is_empty()
    }
}

/// Appends the `*.ron` files below `dir` (whose content path is `prefix`), sorted by name at
/// every level so that the result and the diagnostics never depend on the file system.
fn collect_ron_files(
    dir: &Path,
    prefix: &str,
    files: &mut Vec<(AssetPath, PathBuf)>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            diagnostics
                .push(Diagnostic::error(format!("cannot list the folder: {err}")).in_file(prefix));
            return;
        }
    };
    let mut named = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => named.push((entry.file_name(), entry)),
            Err(err) => diagnostics
                .push(Diagnostic::error(format!("cannot list the folder: {err}")).in_file(prefix)),
        }
    }
    named.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, entry) in named {
        let content_path = format!("{prefix}/{}", name.to_string_lossy());
        let Some(name) = name.to_str() else {
            diagnostics.push(
                Diagnostic::error("file name is not valid UTF-8").in_file(content_path.clone()),
            );
            continue;
        };
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_dir {
            collect_ron_files(&entry.path(), &content_path, files, diagnostics);
            continue;
        }
        let is_ron = Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ron"));
        if !is_ron {
            continue;
        }
        match AssetPath::parse(&content_path) {
            Ok(id) => files.push((id, entry.path())),
            Err(err) => diagnostics.push(
                Diagnostic::error(format!("the file name cannot be a sound id: {err}"))
                    .in_file(content_path),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use ferro_core::{AssetPath, Diagnostic};

    use super::SoundLibrary;
    use crate::definition::SoundDef;

    fn write(root: &Path, path: &str, text: &str) {
        let full = root.join(path);
        fs::create_dir_all(full.parent().expect("parent")).expect("create dirs");
        fs::write(full, text).expect("write");
    }

    #[test]
    fn loads_nested_definitions_in_path_order() {
        let root = tempfile::tempdir().expect("temp dir");
        write(
            root.path(),
            "sounds/weapons/rifle.ron",
            r#"(files: ["sounds/rifle.wav"])"#,
        );
        write(
            root.path(),
            "sounds/click.ron",
            r#"(files: ["sounds/click.wav"])"#,
        );
        write(root.path(), "sounds/click.wav", "not a definition: ignored");
        write(root.path(), "sounds/README.md", "ignored");
        let library = SoundLibrary::load_dir(root.path()).expect("valid");
        let ids: Vec<&str> = library.iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["sounds/click.ron", "sounds/weapons/rifle.ron"]);
        assert_eq!(library.len(), 2);
        let rifle = library.get("sounds/weapons/rifle.ron").expect("rifle");
        assert_eq!(rifle.files[0].to_string(), "sounds/rifle.wav");
    }

    #[test]
    fn reports_every_problem_of_every_file() {
        let root = tempfile::tempdir().expect("temp dir");
        write(root.path(), "sounds/a.ron", "(files: [], bus: Master)");
        write(
            root.path(),
            "sounds/b.ron",
            "(files: [\"sounds/b.wav\"],\n volme: (1.0, 1.0))",
        );
        write(root.path(), "sounds/c.ron", r#"(files: ["sounds/c.wav"])"#);
        let err = SoundLibrary::load_dir(root.path()).expect_err("invalid");
        let files: Vec<&str> = err
            .diagnostics()
            .iter()
            .map(|d| d.file.as_deref().unwrap_or("?"))
            .collect();
        assert_eq!(files, ["sounds/a.ron", "sounds/a.ron", "sounds/b.ron"]);
        assert_eq!(err.diagnostics()[2].line, Some(2));
    }

    #[test]
    fn a_missing_folder_is_an_empty_library() {
        let root = tempfile::tempdir().expect("temp dir");
        assert!(
            SoundLibrary::load_dir(root.path())
                .expect("empty")
                .is_empty()
        );
    }

    #[test]
    fn insert_and_get_use_the_content_path() {
        let mut library = SoundLibrary::new();
        let id = AssetPath::parse("sounds/hit.ron").expect("valid");
        let def = SoundDef::new(AssetPath::parse("sounds/hit.wav").expect("valid"));
        assert!(library.insert(id.clone(), def.clone()).is_none());
        assert_eq!(library.get("sounds/hit.ron"), Some(&def));
        assert!(library.get("sounds/miss.ron").is_none());
        assert_eq!(library.insert(id, def.clone()), Some(def), "replaced");
    }

    #[test]
    fn loaded_definitions_place_later_problems_on_their_lines() {
        let root = tempfile::tempdir().expect("temp dir");
        write(
            root.path(),
            "sounds/shot.ron",
            "SoundDef(\n    files: [\n        \"sounds/a.wav\",\n        \"sounds/b.wav\",\n    ],\n)",
        );
        let mut library = SoundLibrary::load_dir(root.path()).expect("valid");
        let problem = || Diagnostic::error("cannot load").field("files[1]");
        let placed = library.place("sounds/shot.ron", problem());
        assert_eq!(placed.file.as_deref(), Some("sounds/shot.ron"));
        assert_eq!((placed.line, placed.column), (Some(4), Some(9)));

        // A definition replaced in code no longer matches the text: file and field only.
        let def = SoundDef::new(AssetPath::parse("sounds/a.wav").expect("valid"));
        let id = AssetPath::parse("sounds/shot.ron").expect("valid");
        library.insert(id, def);
        let unplaced = library.place("sounds/shot.ron", problem());
        assert_eq!(unplaced.file.as_deref(), Some("sounds/shot.ron"));
        assert_eq!(unplaced.line, None);
    }
}
