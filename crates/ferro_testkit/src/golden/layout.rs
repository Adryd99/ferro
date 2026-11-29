//! Where golden references and outputs live (ADR-0008, ADR-0070).
//!
//! - reference: `<content>/golden/<scene>/<camera>_<tick>.png`;
//! - outputs: `<target>/golden-output/<scene>/<camera>_<tick>{.png,.diff.png,.expected.png,
//!   .compare.png,.json}`.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use ferro_core::AssetPath;
use schemars::JsonSchema;
use serde::Serialize;

use super::GoldenError;

/// Folder of the references inside a game's content folder.
pub const GOLDEN_DIR: &str = "golden";
/// Folder of renders and diffs inside the cargo target folder.
pub const OUTPUT_DIR: &str = "golden-output";

/// One golden image: a camera of a scene at a tick.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, JsonSchema)]
pub struct GoldenId {
    scene: String,
    camera: String,
    tick: u64,
}

/// A file written next to a render in the output folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFile {
    /// The render under test: `<camera>_<tick>.png`.
    Actual,
    /// The diff image: `<camera>_<tick>.diff.png`.
    Diff,
    /// A copy of the reference: `<camera>_<tick>.expected.png`.
    Expected,
    /// Reference, render and diff side by side: `<camera>_<tick>.compare.png`.
    Compare,
    /// The JSON report: `<camera>_<tick>.json`.
    Report,
}

impl OutputFile {
    /// Every output file of a golden.
    pub const ALL: [Self; 5] = [
        Self::Actual,
        Self::Diff,
        Self::Expected,
        Self::Compare,
        Self::Report,
    ];

    fn suffix(self) -> &'static str {
        match self {
            Self::Actual => ".png",
            Self::Diff => ".diff.png",
            Self::Expected => ".expected.png",
            Self::Compare => ".compare.png",
            Self::Report => ".json",
        }
    }
}

impl GoldenId {
    /// A golden of `camera` in `scene` at `tick`; names may use only `A-Z a-z 0-9 _ -`.
    pub fn new(scene: &str, camera: &str, tick: u64) -> Result<Self, GoldenError> {
        check_name("scene", scene)?;
        check_name("camera", camera)?;
        Ok(Self {
            scene: scene.to_owned(),
            camera: camera.to_owned(),
            tick,
        })
    }

    /// A golden named after a scene file (`scenes/range_a.ron` gives scene `range_a`).
    pub fn for_scene(scene: &AssetPath, camera: &str, tick: u64) -> Result<Self, GoldenError> {
        Self::new(&scene_name(scene), camera, tick)
    }

    /// The golden of a capture from the camera entity `camera` showing `view` (`None` for the
    /// final image) at `tick`, in the folder `scene` (ADR-0201): the `/` of hierarchical names
    /// becomes `-` and a view adds `-<view>` to the camera (`player-eye-albedo`), as the
    /// renderer's own goldens name theirs (`overview-ao`, ADR-0106).
    pub fn for_shot(
        scene: &str,
        camera: &str,
        view: Option<&str>,
        tick: u64,
    ) -> Result<Self, GoldenError> {
        let camera = camera.replace('/', "-");
        match view {
            Some(view) => Self::new(scene, &format!("{camera}-{view}"), tick),
            None => Self::new(scene, &camera, tick),
        }
    }

    /// Scene name (folder of the golden).
    pub fn scene(&self) -> &str {
        &self.scene
    }

    /// Camera name.
    pub fn camera(&self) -> &str {
        &self.camera
    }

    /// Tick of the render.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// `<camera>_<tick>`, the stem of every file of this golden.
    pub fn file_stem(&self) -> String {
        format!("{}_{}", self.camera, self.tick)
    }

    /// The reference image inside the game's content folder.
    pub fn reference_path(&self, content_root: &Path) -> PathBuf {
        content_root
            .join(GOLDEN_DIR)
            .join(&self.scene)
            .join(format!("{}.png", self.file_stem()))
    }

    /// An output file inside the output root (usually `target/golden-output`).
    pub fn output_path(&self, output_root: &Path, file: OutputFile) -> PathBuf {
        output_root
            .join(&self.scene)
            .join(format!("{}{}", self.file_stem(), file.suffix()))
    }
}

impl fmt::Display for GoldenId {
    /// `scene/camera@tick`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}@{}", self.scene, self.camera, self.tick)
    }
}

/// The golden folder of a scene file: its file name without the extension
/// (`scenes/range_a.ron` gives `range_a`, ADR-0070).
pub fn scene_name(scene: &AssetPath) -> String {
    let file = scene.path().rsplit('/').next().unwrap_or(scene.path());
    file.rsplit_once('.')
        .map_or(file, |(stem, _)| stem)
        .to_owned()
}

/// The golden folder of the screenshots of the scenario called `name` (ADR-0200):
/// `scenario-<name>` with the `/` of a name in a subfolder replaced by `-`.
pub fn scenario_scene(name: &str) -> String {
    format!("{SCENARIO_PREFIX}{}", name.replace('/', "-"))
}

/// The prefix of the golden folders of scenario screenshots, reserved for them (ADR-0200).
pub const SCENARIO_PREFIX: &str = "scenario-";

fn check_name(what: &'static str, name: &str) -> Result<(), GoldenError> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if valid {
        Ok(())
    } else {
        Err(GoldenError::InvalidName {
            what,
            name: name.to_owned(),
        })
    }
}

/// Every reference under `<content_root>/golden`, sorted by scene, camera and tick.
///
/// Non-PNG files are ignored; a PNG directly in `golden/` (outside a scene folder) or whose
/// name is not `<camera>_<tick>.png` is an error, so a misplaced or misnamed reference never
/// goes unnoticed.
pub fn discover_references(content_root: &Path) -> Result<Vec<GoldenId>, GoldenError> {
    let root = content_root.join(GOLDEN_DIR);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for entry in read_dir(&root)? {
        if !entry.is_dir() {
            if is_png_file(&entry) {
                return Err(GoldenError::MisplacedReference { path: entry });
            }
            continue;
        }
        let scene = file_name(&entry)?;
        for file in read_dir(&entry)? {
            if is_png_file(&file) {
                ids.push(parse_reference(&scene, &file)?);
            }
        }
    }
    ids.sort();
    Ok(ids)
}

/// A file with the `png` extension, in any case.
fn is_png_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

fn parse_reference(scene: &str, file: &Path) -> Result<GoldenId, GoldenError> {
    let bad_name = || GoldenError::BadReferenceName {
        path: file.to_path_buf(),
    };
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(bad_name)?;
    let (camera, tick) = stem.rsplit_once('_').ok_or_else(bad_name)?;
    let tick = tick.parse::<u64>().map_err(|_| bad_name())?;
    let id = GoldenId::new(scene, camera, tick).map_err(|_| bad_name())?;
    // Only the canonical spelling (no `.PNG`, `_012` or `_+12`) maps back to this file.
    let canonical = format!("{}.png", id.file_stem());
    if file.file_name().and_then(|n| n.to_str()) == Some(canonical.as_str()) {
        Ok(id)
    } else {
        Err(bad_name())
    }
}

fn read_dir(dir: &Path) -> Result<Vec<PathBuf>, GoldenError> {
    let entries = fs::read_dir(dir).map_err(|source| GoldenError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| GoldenError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        paths.push(entry.path());
    }
    paths.sort();
    Ok(paths)
}

fn file_name(path: &Path) -> Result<String, GoldenError> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| GoldenError::BadReferenceName {
            path: path.to_path_buf(),
        })
}

/// `<target>/golden-output`, with the target folder found by [`target_dir`].
pub fn default_output_root() -> PathBuf {
    target_dir().join(OUTPUT_DIR)
}

/// The cargo target folder of the running executable: its nearest ancestor holding
/// `CACHEDIR.TAG` (cargo writes it in every target folder, so `CARGO_TARGET_DIR` is honored);
/// otherwise `CARGO_TARGET_DIR`; otherwise `./target`.
pub fn target_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| find_target_dir(&exe))
        .or_else(|| std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("target"))
}

/// The nearest ancestor of `exe` that contains `CACHEDIR.TAG`.
pub fn find_target_dir(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.join("CACHEDIR.TAG").is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use ferro_core::AssetPath;

    use super::{GoldenId, OutputFile, discover_references, find_target_dir};
    use crate::golden::GoldenError;

    #[test]
    fn paths_follow_the_layout() {
        let id = GoldenId::new("range_a", "main", 12).expect("valid");
        assert_eq!(id.file_stem(), "main_12");
        assert_eq!(id.to_string(), "range_a/main@12");
        assert_eq!(
            id.reference_path(Path::new("content")),
            Path::new("content/golden/range_a/main_12.png")
        );
        let out = Path::new("target/golden-output");
        assert_eq!(
            id.output_path(out, OutputFile::Actual),
            out.join("range_a").join("main_12.png")
        );
        assert_eq!(
            id.output_path(out, OutputFile::Diff),
            out.join("range_a").join("main_12.diff.png")
        );
        assert_eq!(
            id.output_path(out, OutputFile::Report),
            out.join("range_a").join("main_12.json")
        );
    }

    #[test]
    fn names_are_safe_file_names() {
        for bad in ["", "a/b", "..", "a b", "a\\b", "é"] {
            assert!(
                matches!(
                    GoldenId::new(bad, "main", 0),
                    Err(GoldenError::InvalidName { what: "scene", .. })
                ),
                "{bad:?}"
            );
        }
        assert!(GoldenId::new("range_a", "cam-2_left", 0).is_ok());
        let scene = AssetPath::parse("scenes/arena/style_reference.ron").expect("valid");
        let id = GoldenId::for_scene(&scene, "main", 3).expect("valid");
        assert_eq!(id.scene(), "style_reference");
        assert_eq!((id.camera(), id.tick()), ("main", 3));
    }

    #[test]
    fn shots_and_scenarios_have_golden_names() {
        let lit = GoldenId::for_shot("fps_course", "player/eye", None, 12).expect("valid");
        assert_eq!(lit.to_string(), "fps_course/player-eye@12");
        let ao =
            GoldenId::for_shot("style_reference", "cam_overview", Some("ao"), 0).expect("valid");
        assert_eq!(ao.file_stem(), "cam_overview-ao_0");
        assert!(GoldenId::for_shot("x", "cam one", None, 0).is_err());
        assert_eq!(super::scenario_scene("headshot"), "scenario-headshot");
        assert_eq!(super::scenario_scene("sub/peek"), "scenario-sub-peek");
        assert!(super::scenario_scene("a").starts_with(super::SCENARIO_PREFIX));
        let scene = AssetPath::parse("scenes/range_a.ron").expect("valid");
        assert_eq!(super::scene_name(&scene), "range_a");
    }

    #[test]
    fn discovery_lists_references_in_order() {
        let dir = tempfile::tempdir().expect("temp dir");
        let content = dir.path();
        assert!(discover_references(content).expect("no folder").is_empty());
        let scene = content.join("golden").join("range_a");
        fs::create_dir_all(&scene).expect("dirs");
        for name in ["main_12.png", "main_2.png", "side_cam_0.png", "notes.txt"] {
            fs::write(scene.join(name), b"x").expect("write");
        }
        let ids = discover_references(content).expect("valid names");
        let names: Vec<String> = ids.iter().map(ToString::to_string).collect();
        assert_eq!(
            names,
            ["range_a/main@2", "range_a/main@12", "range_a/side_cam@0"]
        );
        for bad in [
            "main.png",
            "main_012.png",
            "main_x.png",
            "main_3.PNG",
            "a b_1.png",
        ] {
            let path = scene.join(bad);
            fs::write(&path, b"x").expect("write");
            let err = discover_references(content).expect_err("misnamed reference");
            assert!(err.to_string().contains(bad), "{err}");
            fs::remove_file(&path).expect("remove");
        }
        // A reference outside a scene folder would never be checked.
        let loose = content.join("golden").join("main_3.png");
        fs::write(&loose, b"x").expect("write");
        let err = discover_references(content).expect_err("misplaced reference");
        assert!(matches!(err, GoldenError::MisplacedReference { .. }));
        assert!(
            err.to_string()
                .contains("references go in `golden/<scene>/<camera>_<tick>.png`"),
            "{err}"
        );
        fs::remove_file(&loose).expect("remove");
        fs::write(content.join("golden").join("README.txt"), b"x").expect("write");
        assert_eq!(
            discover_references(content)
                .expect("text files are fine")
                .len(),
            3
        );
    }

    #[test]
    fn target_dir_is_the_folder_with_the_cache_tag() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("custom-target");
        let deps = target.join("debug").join("deps");
        fs::create_dir_all(&deps).expect("dirs");
        fs::write(target.join("CACHEDIR.TAG"), b"Signature").expect("tag");
        assert_eq!(find_target_dir(&deps.join("test-abc")), Some(target));
        assert_eq!(find_target_dir(&dir.path().join("x")), None);
    }
}
