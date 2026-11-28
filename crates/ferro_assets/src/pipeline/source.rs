//! Where import sources and outputs live (ADR-0032): sources under `content/raw/`, outputs
//! mirrored under `content/processed/`; files from outside the content folder are first copied
//! into `raw/<category>/`.

use std::fs;
use std::path::Path;

use ferro_core::AssetPath;

use crate::meta::ImportProfile;
use crate::pipeline::error::ImportError;
use crate::root::ContentRoot;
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

/// Checks an output path: a whole file under `processed/` ending in `.extension`.
pub fn check_output(output: &AssetPath, extension: &str) -> Result<(), ImportError> {
    let ok = output.label().is_none()
        && output.path().starts_with("processed/")
        && output.extension().as_deref() == Some(extension);
    if ok {
        Ok(())
    } else {
        Err(ImportError::source(
            output,
            format!("outputs are whole `.{extension}` files under `processed/`"),
        ))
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
/// `raw/` is returned as it is.
pub fn stage_source(
    root: &ContentRoot,
    file: &Path,
    folder: &str,
) -> Result<StagedSource, ImportError> {
    let shown = file.display().to_string();
    if let Some(asset) = root
        .asset_path_of(file)
        .filter(|asset| check_raw(asset).is_ok())
    {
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
            root.write(&resource, &data)?;
            resources.push(resource);
        }
    }
    root.write(&target, &bytes)?;
    Ok(StagedSource {
        source: target,
        resources,
    })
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
    use ferro_core::AssetPath;

    use super::{ImportKind, category_folder, check_output, default_output, stage_source};
    use crate::meta::ImportProfile;
    use crate::root::ContentRoot;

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
        assert!(check_output(&asset("raw/a.glb"), "glb").is_err());
        assert!(check_output(&asset("processed/a.ktx2"), "glb").is_err());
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
        let again = stage_source(&root, &root.resolve(&staged.source), "other").expect("stage");
        assert_eq!(again.source, staged.source);
        assert!(again.resources.is_empty());
    }
}
