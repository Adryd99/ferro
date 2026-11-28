//! Where import sources and outputs live (ADR-0032): sources under `content/raw/`, outputs
//! mirrored under `content/processed/`; files from outside the content folder are first copied
//! into `raw/<category>/`.

use std::fs;
use std::path::Path;

use ferro_core::{AssetPath, ContentError, ContentRoot};

use crate::content::write_content;
use crate::meta::ImportProfile;
use crate::pipeline::error::ImportError;
use crate::uri::{Uri, parse_uri};

/// Folder of raw sources inside the content folder.
pub const RAW: &str = "raw";
/// Folder of processed outputs inside the content folder.
pub const PROCESSED: &str = "processed";

/// Which import a source file needs, by extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    /// `glb` or `gltf`: [`import_model`](crate::pipeline::import_model).
    Model,
    /// `png`, `jpg` or `jpeg` (the albedo of a set):
    /// [`import_material`](crate::pipeline::import_material).
    Material,
    /// `hdr` or `exr`: [`import_hdri`](crate::pipeline::import_hdri).
    Hdri,
}

impl ImportKind {
    /// The import for a file name or path, if its extension is one the pipeline handles.
    pub fn of(file: &str) -> Option<Self> {
        let extension = file.rsplit_once('.')?.1.to_ascii_lowercase();
        match extension.as_str() {
            "glb" | "gltf" => Some(Self::Model),
            "png" | "jpg" | "jpeg" => Some(Self::Material),
            "hdr" | "exr" => Some(Self::Hdri),
            _ => None,
        }
    }
}

/// The `raw/` and `processed/` subfolder of a profile: `weapons`, `characters`, `props` or
/// `architecture`.
pub fn category_folder(profile: ImportProfile) -> &'static str {
    match profile {
        ImportProfile::HeroWeapon => "weapons",
        ImportProfile::Character => "characters",
        ImportProfile::Prop | ImportProfile::PropLarge => "props",
        ImportProfile::Architecture => "architecture",
    }
}

/// Checks that `source` is a whole file under `raw/`.
pub fn check_raw(source: &AssetPath) -> Result<(), ImportError> {
    if source.label().is_some() {
        return Err(ImportError::source(
            source,
            "a source is a whole file; remove the `#label`",
        ));
    }
    if !source.path().starts_with("raw/") {
        return Err(ImportError::source(
            source,
            "sources live under `raw/` in the content folder (design §7); move the file there",
        ));
    }
    Ok(())
}

/// The output for a source: the same path under `processed/` instead of `raw/`, with
/// `extension` (`raw/props/crate.gltf` → `processed/props/crate.glb`).
pub fn default_output(source: &AssetPath, extension: &str) -> Result<AssetPath, ImportError> {
    check_raw(source)?;
    let relative = &source.path()[RAW.len() + 1..];
    let stem = relative.rsplit_once('.').map_or(relative, |(stem, _)| stem);
    AssetPath::parse(&format!("{PROCESSED}/{stem}.{extension}"))
        .map_err(|error| ImportError::source(source, error.to_string()))
}

/// Checks an output path: a whole file under `processed/` with a name and the extension
/// `extension` (any case).
pub fn check_output(output: &AssetPath, extension: &str) -> Result<(), ImportError> {
    let named = output
        .path()
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(stem, _)| !stem.is_empty());
    let ok = output.label().is_none()
        && output.path().starts_with("processed/")
        && named
        && output.extension().as_deref() == Some(extension);
    if ok {
        Ok(())
    } else {
        Err(ImportError::source(
            output,
            format!("outputs are whole `name.{extension}` files under `processed/`"),
        ))
    }
}

/// The output path without its extension, whatever its case (`processed/props/Crate.GLB` →
/// `processed/props/Crate`): the prefix of the textures and collision file written next to it.
pub fn output_base(output: &AssetPath) -> String {
    let path = output.path();
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    match path[name_start..].rfind('.') {
        Some(dot) if dot > 0 => path[..name_start + dot].to_owned(),
        _ => path.to_owned(),
    }
}

/// The source as staged in the content folder, with the other files it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedSource {
    /// The copied source.
    pub source: AssetPath,
    /// Files it references (external buffers and images of a `.gltf`), copied next to it.
    pub resources: Vec<AssetPath>,
}

/// Copies `file` (from anywhere) into `raw/<folder>/` of `root`, with the external buffers and
/// images a `.gltf` references (which must lie in its folder or below). A file already inside
/// `raw/` is returned as it is, however its path is spelled (relative, with `..`, verbatim).
/// A file already staged with the same bytes is reused; a different file with the same name is
/// an error, and then nothing is copied: a raw source is never replaced.
pub fn stage_source(
    root: &ContentRoot,
    file: &Path,
    folder: &str,
) -> Result<StagedSource, ImportError> {
    let shown = file.display().to_string();
    if let Some(asset) = raw_asset_of(root, file) {
        return Ok(StagedSource {
            source: asset,
            resources: Vec::new(),
        });
    }
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| ImportError::source(&shown, "the file name is not valid UTF-8"))?;
    let bytes = fs::read(file).map_err(|error| ImportError::Work {
        action: "read",
        path: file.to_path_buf(),
        error,
    })?;
    let target = AssetPath::parse(&format!("{RAW}/{folder}/{name}"))
        .map_err(|error| ImportError::source(&shown, error.to_string()))?;
    let mut copies = Vec::new();
    let mut resources = Vec::new();
    if target.extension().as_deref() == Some("gltf") {
        let base = file.parent().unwrap_or_else(|| Path::new(""));
        for relative in
            external_uris(&bytes).map_err(|reason| ImportError::source(&shown, reason))?
        {
            if relative.split('/').any(|segment| segment == "..") {
                return Err(ImportError::source(
                    &shown,
                    format!("references `{relative}` outside its folder; copy it in by hand"),
                ));
            }
            let resource = AssetPath::parse(&format!("{RAW}/{folder}/{relative}"))
                .map_err(|error| ImportError::source(&shown, error.to_string()))?;
            let data = fs::read(base.join(&relative)).map_err(|error| ImportError::Work {
                action: "read",
                path: base.join(&relative),
                error,
            })?;
            resources.push(resource.clone());
            copies.push((resource, data));
        }
    }
    copies.push((target.clone(), bytes));
    // Every target is checked before anything is written.
    let mut pending = Vec::new();
    for (asset, data) in copies {
        match root.read(&asset) {
            Ok(existing) if existing == data => {}
            Ok(_) => {
                return Err(ImportError::source(
                    &shown,
                    format!(
                        "`{asset}` already exists in the content folder with different content; \
                         rename the file, or delete the old source if nothing uses it"
                    ),
                ));
            }
            Err(ContentError::NotFound { .. }) => pending.push((asset, data)),
            Err(error) => return Err(error.into()),
        }
    }
    for (asset, data) in &pending {
        write_content(root, asset, data)?;
    }
    Ok(StagedSource {
        source: target,
        resources,
    })
}

/// The asset path of `file` if it lies under `raw/` of `root`, comparing canonical paths so a
/// relative path, `..` segments or a verbatim (`\\?\`) prefix still match.
fn raw_asset_of(root: &ContentRoot, file: &Path) -> Option<AssetPath> {
    let canonical_root = fs::canonicalize(root.path()).ok()?;
    let canonical_file = fs::canonicalize(file).ok()?;
    ContentRoot::new(canonical_root)
        .asset_path_of(&canonical_file)
        .filter(|asset| check_raw(asset).is_ok())
}

/// The relative URIs (percent-decoded) of the buffers and images of a glTF document.
fn external_uris(bytes: &[u8]) -> Result<Vec<String>, String> {
    let gltf = gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let mut uris = Vec::new();
    let buffers = gltf
        .document
        .buffers()
        .filter_map(|buffer| match buffer.source() {
            gltf::buffer::Source::Uri(uri) => Some(uri),
            gltf::buffer::Source::Bin => None,
        });
    let images = gltf
        .document
        .images()
        .filter_map(|image| match image.source() {
            gltf::image::Source::Uri { uri, .. } => Some(uri),
            gltf::image::Source::View { .. } => None,
        });
    for uri in buffers.chain(images) {
        if let Uri::Relative(path) = parse_uri(uri)? {
            uris.push(path);
        }
    }
    uris.sort();
    uris.dedup();
    Ok(uris)
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, ContentRoot};

    use super::{
        ImportKind, category_folder, check_output, default_output, output_base, stage_source,
    };
    use crate::content::write_content;
    use crate::meta::ImportProfile;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid")
    }

    #[test]
    fn outputs_mirror_the_raw_folder() {
        assert_eq!(
            default_output(&asset("raw/props/crate.gltf"), "glb").expect("output"),
            asset("processed/props/crate.glb")
        );
        assert_eq!(
            default_output(&asset("raw/hdri/noon.v2.exr"), "ktx2").expect("output"),
            asset("processed/hdri/noon.v2.ktx2")
        );
        assert!(default_output(&asset("models/crate.glb"), "glb").is_err());
        assert!(default_output(&asset("raw/crate.glb#mesh0"), "glb").is_err());
        assert!(check_output(&asset("processed/a.glb"), "glb").is_ok());
        assert!(check_output(&asset("processed/A.GLB"), "glb").is_ok());
        assert!(check_output(&asset("raw/a.glb"), "glb").is_err());
        assert!(check_output(&asset("processed/a.ktx2"), "glb").is_err());
        assert!(check_output(&asset("processed/.glb"), "glb").is_err());
        assert_eq!(
            output_base(&asset("processed/props/crate.glb")),
            "processed/props/crate"
        );
        assert_eq!(
            output_base(&asset("processed/props/Ball.GLB")),
            "processed/props/Ball"
        );
        assert_eq!(
            output_base(&asset("processed/v1.2/a.b.glb")),
            "processed/v1.2/a.b"
        );
        assert_eq!(category_folder(ImportProfile::PropLarge), "props");
        assert_eq!(
            ImportKind::of("raw/props/Crate.GLB"),
            Some(ImportKind::Model)
        );
        assert_eq!(
            ImportKind::of("rock_diff_1k.jpg"),
            Some(ImportKind::Material)
        );
        assert_eq!(ImportKind::of("noon.exr"), Some(ImportKind::Hdri));
        assert_eq!(ImportKind::of("model.fbx"), None);
        assert_eq!(ImportKind::of("README"), None);
    }

    #[test]
    fn outside_files_are_copied_into_raw_with_their_resources() {
        let outside = tempfile::tempdir().expect("temp dir");
        let content = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(content.path());
        let gltf = br#"{"asset": {"version": "2.0"},
            "buffers": [{"uri": "data/crate%20mesh.bin", "byteLength": 4}],
            "images": [{"uri": "crate.png"}, {"uri": "data:image/png;base64,AAAA"}]}"#;
        std::fs::create_dir_all(outside.path().join("data")).expect("dir");
        std::fs::write(outside.path().join("crate.gltf"), gltf).expect("write");
        std::fs::write(
            outside.path().join("data").join("crate mesh.bin"),
            [1, 2, 3, 4],
        )
        .expect("write");
        std::fs::write(outside.path().join("crate.png"), b"png").expect("write");

        let staged =
            stage_source(&root, &outside.path().join("crate.gltf"), "props").expect("stage");
        assert_eq!(staged.source, asset("raw/props/crate.gltf"));
        assert_eq!(
            staged.resources,
            [
                asset("raw/props/crate.png"),
                asset("raw/props/data/crate mesh.bin")
            ]
        );
        assert_eq!(
            root.read(&asset("raw/props/data/crate mesh.bin"))
                .expect("read"),
            [1, 2, 3, 4]
        );
        // A file already under raw/ stays where it is.
        let again = stage_source(
            &root,
            &root.resolve(&staged.source).expect("staged"),
            "other",
        )
        .expect("stage");
        assert_eq!(again.source, staged.source);
        assert!(again.resources.is_empty());
    }

    #[test]
    fn staged_sources_are_reused_never_replaced() {
        let outside = tempfile::tempdir().expect("temp dir");
        let content = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(content.path());
        let download = outside.path().join("model.glb");
        std::fs::write(&download, b"first model").expect("write");
        let first = stage_source(&root, &download, "props").expect("stage");
        assert_eq!(first.source, asset("raw/props/model.glb"));
        // The same file again: reused.
        let again = stage_source(&root, &download, "props").expect("same bytes");
        assert_eq!(again, first);

        // Another download with the same name: an error, and the raw source is untouched.
        std::fs::write(&download, b"another model").expect("write");
        let error = stage_source(&root, &download, "props").expect_err("different bytes");
        assert!(
            error.to_string().contains("already exists") && error.is_user_error(),
            "{error}"
        );
        assert_eq!(
            root.read(&first.source).expect("read"),
            b"first model".as_slice()
        );
    }

    #[test]
    fn a_raw_name_taken_with_other_letter_case_is_an_error_everywhere() {
        let outside = tempfile::tempdir().expect("temp dir");
        let content = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(content.path());
        write_content(&root, &asset("raw/props/Model.glb"), b"first model").expect("write");
        let download = outside.path().join("model.glb");
        std::fs::write(&download, b"another model").expect("write");
        // Windows would overwrite `Model.glb`, Linux would add a second file: both refused.
        let error = stage_source(&root, &download, "props").expect_err("other letter case");
        assert!(error.is_user_error(), "{error}");
        let diagnostic = &error.diagnostics()[0];
        assert_eq!(diagnostic.file.as_deref(), Some("raw/props/model.glb"));
        assert_eq!(
            diagnostic.expected.as_deref(),
            Some("`raw/props/Model.glb`")
        );
        assert_eq!(
            root.read(&asset("raw/props/Model.glb")).expect("read"),
            b"first model".as_slice()
        );
    }

    #[test]
    fn raw_files_are_recognized_however_their_path_is_spelled() {
        let content = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(content.path());
        let source = asset("raw/props/crate.glb");
        write_content(&root, &source, b"crate").expect("write");
        let detour = content
            .path()
            .join("raw")
            .join("props")
            .join("..")
            .join("props")
            .join("crate.glb");
        let canonical =
            std::fs::canonicalize(root.resolve(&source).expect("written")).expect("canonical");
        for file in [detour, canonical] {
            let staged = stage_source(&root, &file, "characters").expect("stage");
            assert_eq!(staged.source, source, "{}", file.display());
        }
        assert!(
            !root.exists(&asset("raw/characters/crate.glb")),
            "not copied again"
        );
    }
}
