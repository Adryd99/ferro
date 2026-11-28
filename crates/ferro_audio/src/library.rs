//! The sound events a game declares in `content/sounds/**/*.ron` (ADR-0060).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use ferro_core::{AssetPath, ContentError, ContentRoot, Diagnostic, RonSlice};

use crate::definition::SoundDef;
use crate::error::AudioError;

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

    /// Reads and validates every `*.ron` file under `<content_root>/sounds`, in path order
    /// ([`ContentRoot::list`]: exact letter case, hidden entries skipped). All problems of all
    /// files are reported together; a missing folder is an empty library.
    pub fn load_dir(content_root: &Path) -> Result<Self, AudioError> {
        let root = ContentRoot::new(content_root);
        let mut diagnostics = Vec::new();
        let files = definition_files(&root, &mut diagnostics);
        let mut library = Self::new();
        for id in files {
            let file = id.to_string();
            let text = match root.read_to_string(&id) {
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

    /// `problem` about the sound `id`, in the file `id` and, when its text is known, at the
    /// line and column of its field.
    pub(crate) fn place(&self, id: &str, problem: Diagnostic) -> Diagnostic {
        match self
            .sounds
            .get(id)
            .and_then(|entry| entry.source.as_deref())
        {
            Some(text) => place(&RonSlice::document(id, text), problem),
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

/// `problem` in the file of `document`, at the line and column of its field (a field left to
/// its default points at the struct that holds it, ADR-0093).
pub(crate) fn place(document: &RonSlice<'_>, problem: Diagnostic) -> Diagnostic {
    match problem.field.clone() {
        Some(field) => document.place(problem, &field),
        None => problem.in_file(document.file()),
    }
}

/// The `*.ron` files under `sounds/`, sorted by path so that the result and the diagnostics never
/// depend on the file system. A missing folder has none; a `.ron` file whose name cannot be a
/// sound id, and a folder that cannot be listed or is spelled with another letter case, are
/// problems in `diagnostics`.
fn definition_files(root: &ContentRoot, diagnostics: &mut Vec<Diagnostic>) -> Vec<AssetPath> {
    let folder = AssetPath::parse(SoundLibrary::DIR).expect("`sounds` is a valid asset path");
    match root.list(Some(&folder), Some("ron")) {
        Ok(listing) => {
            for name in listing.skipped {
                if name.to_ascii_lowercase().ends_with(".ron") {
                    diagnostics.push(
                        Diagnostic::error(
                            "the file name cannot be a sound id (it is not UTF-8, or has `#` or \
                             `\\`)",
                        )
                        .in_file(name),
                    );
                }
            }
            listing.files
        }
        Err(ContentError::NotFound { .. }) => Vec::new(),
        Err(error) => {
            diagnostics.push(error.to_diagnostic());
            Vec::new()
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
    fn the_listing_follows_the_rules_of_the_content_folder() {
        let root = tempfile::tempdir().expect("temp dir");
        // Hidden entries are not content: this file would be an error otherwise.
        write(root.path(), "sounds/.backup/old.ron", "not even RON");
        write(
            root.path(),
            "sounds/odd#name.ron",
            r#"(files: ["sounds/a.wav"])"#,
        );
        write(root.path(), "sounds/ok.ron", r#"(files: ["sounds/a.wav"])"#);
        let err = SoundLibrary::load_dir(root.path()).expect_err("a name that is no id");
        let [problem] = err.diagnostics() else {
            panic!("one problem expected: {err:?}");
        };
        assert_eq!(problem.file.as_deref(), Some("sounds/odd#name.ron"));
        assert!(
            problem.message.contains("cannot be a sound id"),
            "{problem}"
        );

        let other = tempfile::tempdir().expect("temp dir");
        write(
            other.path(),
            "Sounds/shot.ron",
            r#"(files: ["sounds/a.wav"])"#,
        );
        let err = SoundLibrary::load_dir(other.path()).expect_err("another letter case");
        let [problem] = err.diagnostics() else {
            panic!("one problem expected: {err:?}");
        };
        assert!(
            problem
                .message
                .contains("differs in letter case from `Sounds`"),
            "the same error on Windows and Linux: {problem}"
        );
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
