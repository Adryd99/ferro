//! The asset database: loads models and textures from the content folder, caches them by path
//! and drops them on explicit invalidation (hot reload is driven from outside; ADR-0030).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferro_core::AssetPath;

use crate::color::ColorSpace;
use crate::decode::{ImageFileFormat, decode_texture};
use crate::error::AssetError;
use crate::gltf_read::load_gltf;
use crate::ktx::read_ktx2;
use crate::model::{Mesh, Model};
use crate::raster::{HdrFormat, Mips};
use crate::root::ContentRoot;
use crate::texture::TextureData;
use crate::uri::join_relative;

/// The texture file types [`AssetDb::texture`] loads.
pub const TEXTURE_EXTENSIONS: &str = "`ktx2`, `png`, `jpg`, `jpeg`, `hdr` or `exr`";

/// A mesh selected from a cached model (`file.glb#mesh0`), sharing the model's memory; the
/// primitives' material indices point into the model's materials.
#[derive(Debug, Clone)]
pub struct MeshRef {
    model: Arc<Model>,
    index: usize,
}

impl MeshRef {
    /// The selected mesh, or `None` if `index` is not a mesh of `model`.
    pub fn new(model: Arc<Model>, index: usize) -> Option<Self> {
        (index < model.meshes.len()).then_some(Self { model, index })
    }

    /// The whole model the mesh belongs to.
    pub fn model(&self) -> &Arc<Model> {
        &self.model
    }

    /// Index of the mesh in [`Model::meshes`].
    pub fn index(&self) -> usize {
        self.index
    }

    /// The mesh.
    pub fn mesh(&self) -> &Mesh {
        &self.model.meshes[self.index]
    }
}

#[derive(Debug)]
struct CachedModel {
    model: Arc<Model>,
    /// External files (buffers, images) the model was built from.
    dependencies: Vec<AssetPath>,
}

/// Loads assets from a content folder and caches them by path. Single-threaded: every method
/// takes `&mut self`; results are shared [`Arc`]s that stay valid after invalidation.
#[derive(Debug)]
pub struct AssetDb {
    root: ContentRoot,
    models: BTreeMap<AssetPath, CachedModel>,
    textures: BTreeMap<(AssetPath, ColorSpace), Arc<TextureData>>,
}

impl AssetDb {
    /// An empty database over `root`.
    pub fn new(root: ContentRoot) -> Self {
        Self {
            root,
            models: BTreeMap::new(),
            textures: BTreeMap::new(),
        }
    }

    /// The content folder.
    pub fn root(&self) -> &ContentRoot {
        &self.root
    }

    /// The whole glTF/GLB file at `path` (which must have no `#label`).
    pub fn model(&mut self, path: &AssetPath) -> Result<Arc<Model>, AssetError> {
        if let Some(label) = path.label() {
            return Err(AssetError::UnexpectedLabel {
                path: path.path().to_owned(),
                label: label.to_owned(),
                what: "models (use a mesh selection for one mesh)",
            });
        }
        self.load_model(path)
    }

    /// The mesh selected by `path`: `file.glb#mesh<N>`, `file.glb#<mesh name>`, or
    /// `file.glb` for a file with a single mesh.
    pub fn mesh(&mut self, path: &AssetPath) -> Result<MeshRef, AssetError> {
        let model = self.load_model(&path.without_label())?;
        let index = model
            .select_mesh(path.label())
            .map_err(|error| AssetError::Select {
                path: path.to_string(),
                error,
            })?;
        Ok(MeshRef { model, index })
    }

    /// The texture at `path` with a full mip chain. KTX2 files load as stored; PNG and JPEG
    /// become RGBA8 in `space` (sRGB for color, linear for data); HDR and EXR become
    /// `Rgba16Float`. The cache keeps one entry per path and color space.
    pub fn texture(
        &mut self,
        path: &AssetPath,
        space: ColorSpace,
    ) -> Result<Arc<TextureData>, AssetError> {
        if let Some(label) = path.label() {
            return Err(AssetError::UnexpectedLabel {
                path: path.path().to_owned(),
                label: label.to_owned(),
                what: "textures",
            });
        }
        let key = (path.clone(), space);
        if let Some(texture) = self.textures.get(&key) {
            return Ok(Arc::clone(texture));
        }
        let extension = path.extension().unwrap_or_default();
        let texture = if extension == "ktx2" {
            let bytes = self.root.read(path)?;
            read_ktx2(&bytes).map_err(|error| AssetError::Ktx2 {
                path: path.to_string(),
                error,
            })?
        } else if let Some(format) = ImageFileFormat::from_extension(&extension) {
            let bytes = self.root.read(path)?;
            decode_texture(&bytes, format, space, HdrFormat::Rgba16Float, Mips::Full).map_err(
                |error| AssetError::Image {
                    path: path.to_string(),
                    error,
                },
            )?
        } else {
            return Err(AssetError::UnsupportedType {
                path: path.to_string(),
                found: extension,
                expected: TEXTURE_EXTENSIONS,
            });
        };
        let texture = Arc::new(texture);
        self.textures.insert(key, Arc::clone(&texture));
        Ok(texture)
    }

    /// Drops every cached entry built from the file at `path` (its `#label` is ignored),
    /// including models that read it as an external buffer or image. Returns the asset paths
    /// whose entries were dropped, sorted, so the caller can reload them.
    pub fn invalidate(&mut self, path: &AssetPath) -> Vec<AssetPath> {
        let file = path.without_label();
        let mut dropped = BTreeSet::new();
        self.models.retain(|key, cached| {
            let stale = *key == file || cached.dependencies.contains(&file);
            if stale {
                dropped.insert(key.clone());
            }
            !stale
        });
        self.textures.retain(|(key, _), _| {
            let stale = *key == file;
            if stale {
                dropped.insert(key.clone());
            }
            !stale
        });
        dropped.into_iter().collect()
    }

    /// Drops every cached entry.
    pub fn clear(&mut self) {
        self.models.clear();
        self.textures.clear();
    }

    /// The asset paths with cached entries, sorted.
    pub fn cached(&self) -> Vec<AssetPath> {
        let paths: BTreeSet<&AssetPath> = self
            .models
            .keys()
            .chain(self.textures.keys().map(|(path, _)| path))
            .collect();
        paths.into_iter().cloned().collect()
    }

    fn load_model(&mut self, file: &AssetPath) -> Result<Arc<Model>, AssetError> {
        if let Some(cached) = self.models.get(file) {
            return Ok(Arc::clone(&cached.model));
        }
        let extension = file.extension().unwrap_or_default();
        if extension != "glb" && extension != "gltf" {
            return Err(AssetError::UnsupportedType {
                path: file.to_string(),
                found: extension,
                expected: "`glb` or `gltf`",
            });
        }
        let bytes = self.root.read(file)?;
        let root = &self.root;
        let mut dependencies = Vec::new();
        let model = load_gltf(&bytes, &mut |relative| {
            let asset = join_relative(file, relative)?;
            let bytes = root.read(&asset).map_err(|error| error.to_string())?;
            dependencies.push(asset);
            Ok(bytes)
        })
        .map_err(|error| AssetError::Gltf {
            path: file.to_string(),
            error,
        })?;
        dependencies.sort();
        dependencies.dedup();
        let model = Arc::new(model);
        self.models.insert(
            file.clone(),
            CachedModel {
                model: Arc::clone(&model),
                dependencies,
            },
        );
        Ok(model)
    }
}
