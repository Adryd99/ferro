//! GPU resources of the extract (ADR-0110): meshes, textures and materials uploaded once per
//! asset and kept by key, failures included (a broken file is not read again every frame),
//! updated in place when their files change and pruned when a new world stops using them.

use std::collections::{BTreeMap, BTreeSet};

use ferro_assets::{AssetDb, AssetError, ColorSpace};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_render::{MaterialHandle, MeshHandle, RenderError, TextureHandle, procedural};
use ferro_scene::{Material, Primitive};

use crate::render::backend::RenderBackend;
use crate::render::convert::{MaterialTextures, material_desc};

/// Slices around the axis of the sphere primitive.
const SPHERE_SEGMENTS: u32 = 48;
/// Stacks from pole to pole of the sphere primitive.
const SPHERE_RINGS: u32 = 24;

/// Where the mesh of an instance comes from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MeshKey {
    /// A built-in shape of unit size.
    Primitive(Primitive),
    /// A mesh of a model file (`models/bot.glb#mesh0`).
    Asset(AssetPath),
}

/// Why an asset cannot be used: what failed and the diagnostics of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    /// What failed.
    pub(crate) message: String,
    /// The problems of the file, with positions when known.
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Failure {
    fn asset(error: &AssetError) -> Self {
        Self {
            message: error.to_string(),
            diagnostics: vec![error.to_diagnostic()],
        }
    }

    fn render(error: &RenderError) -> Self {
        Self {
            message: error.to_string(),
            diagnostics: Vec::new(),
        }
    }
}

/// A file that could not be reloaded: the last good version stays in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReloadFailure {
    /// The file.
    pub file: AssetPath,
    /// What failed.
    pub message: String,
    /// The problems of the file, with positions when known.
    pub diagnostics: Vec<Diagnostic>,
}

/// What a reload did to the renderer's resources (ADR-0098, ADR-0110).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReloadReport {
    /// Files whose resources were rebuilt, sorted.
    pub reloaded: Vec<AssetPath>,
    /// Files that could not be reloaded, sorted: the last good version stays.
    pub failed: Vec<ReloadFailure>,
    /// Changed files the renderer does not use or cannot reload yet (style files and sky
    /// images before M4), sorted.
    pub skipped: Vec<AssetPath>,
}

impl ReloadReport {
    /// Whether every file reloaded.
    pub fn is_ok(&self) -> bool {
        self.failed.is_empty()
    }
}

/// A material that loaded: its handle and the file it was built from.
#[derive(Debug, Clone)]
struct MaterialEntry {
    handle: MaterialHandle,
    material: Material,
}

/// The state of a material file: the last good version and the last failure.
#[derive(Debug, Clone, Default)]
struct MaterialSlot {
    good: Option<MaterialEntry>,
    failure: Option<Failure>,
}

/// What loading needs: the content folder, the asset database and the GPU.
pub(crate) struct Loading<'a> {
    /// The content folder (material files).
    pub(crate) content: &'a ContentRoot,
    /// Models and textures.
    pub(crate) assets: &'a mut AssetDb,
    /// Where resources are uploaded.
    pub(crate) gpu: &'a mut dyn RenderBackend,
}

/// The GPU resources of the extract, by key.
#[derive(Debug, Default)]
pub(crate) struct GpuCache {
    meshes: BTreeMap<MeshKey, Result<Vec<MeshHandle>, Failure>>,
    textures: BTreeMap<(AssetPath, ColorSpace), Result<TextureHandle, Failure>>,
    materials: BTreeMap<AssetPath, MaterialSlot>,
}

impl GpuCache {
    /// The meshes of `key` (one per glTF primitive), uploaded on first use.
    pub(crate) fn mesh(
        &mut self,
        key: &MeshKey,
        load: &mut Loading<'_>,
    ) -> Result<Vec<MeshHandle>, Failure> {
        if let Some(entry) = self.meshes.get(key) {
            return entry.clone();
        }
        let entry = upload_mesh(key, load);
        self.meshes.insert(key.clone(), entry.clone());
        entry
    }

    /// The material of the file `path`, loaded and uploaded on first use; after a failed reload
    /// the last good version.
    pub(crate) fn material(
        &mut self,
        path: &AssetPath,
        load: &mut Loading<'_>,
    ) -> Result<MaterialHandle, Failure> {
        if let Some(slot) = self.materials.get(path) {
            match (&slot.good, &slot.failure) {
                (Some(good), _) => return Ok(good.handle),
                (None, Some(failure)) => return Err(failure.clone()),
                (None, None) => {}
            }
        }
        let result = self.build_material(path, None, load);
        let slot = self.materials.entry(path.clone()).or_default();
        match result {
            Ok(entry) => {
                let handle = entry.handle;
                slot.good = Some(entry);
                slot.failure = None;
                Ok(handle)
            }
            Err(failure) => {
                slot.failure = Some(failure.clone());
                Err(failure)
            }
        }
    }

    /// The texture `path` in color space `space`, uploaded on first use.
    fn texture(
        &mut self,
        path: &AssetPath,
        space: ColorSpace,
        load: &mut Loading<'_>,
    ) -> Result<TextureHandle, Failure> {
        let key = (path.clone(), space);
        if let Some(entry) = self.textures.get(&key) {
            return entry.clone();
        }
        let entry = upload_texture(path, space, load);
        self.textures.insert(key, entry.clone());
        entry
    }

    /// Reads the material file `path`, uploads its textures and creates the material, or
    /// updates `existing` in place.
    fn build_material(
        &mut self,
        path: &AssetPath,
        existing: Option<MaterialHandle>,
        load: &mut Loading<'_>,
    ) -> Result<MaterialEntry, Failure> {
        let material = ferro_scene::load_material(load.content, path).map_err(|error| Failure {
            message: format!("cannot load the material `{path}`"),
            diagnostics: error.diagnostics,
        })?;
        let mut textures = MaterialTextures::default();
        for (field, texture) in material.textures() {
            // Color in sRGB, data (normals, occlusion/roughness/metallic) linear (ADR-0021).
            let (slot, space) = match field {
                "albedo" => (&mut textures.albedo, ColorSpace::Srgb),
                "normal" => (&mut textures.normal, ColorSpace::Linear),
                "orm" => (&mut textures.orm, ColorSpace::Linear),
                other => {
                    let message = format!(
                        "material `{path}`: the renderer has no slot for the texture `{other}`"
                    );
                    return Err(Failure {
                        diagnostics: vec![
                            Diagnostic::error(message.clone())
                                .in_file(path.path())
                                .field(other),
                        ],
                        message,
                    });
                }
            };
            let handle = self
                .texture(texture, space, load)
                .map_err(|failure| Failure {
                    message: format!(
                        "material `{path}`: texture `{field}` (`{texture}`): {}",
                        failure.message
                    ),
                    diagnostics: failure.diagnostics,
                })?;
            *slot = Some(handle);
        }
        let desc = material_desc(&material, textures).map_err(|message| Failure {
            message: format!("material `{path}`: {message}"),
            diagnostics: vec![
                Diagnostic::error(message)
                    .in_file(path.path())
                    .field("model"),
            ],
        })?;
        let label = path.to_string();
        let handle = match existing {
            Some(handle) => load.gpu.update_material(handle, &desc).map(|()| handle),
            None => load.gpu.add_material(&label, &desc),
        }
        .map_err(|error| Failure::render(&error))?;
        Ok(MaterialEntry { handle, material })
    }

    /// Rebuilds what the changed files feed (ADR-0098): textures and meshes are uploaded again
    /// (new handles), materials are updated in place (same handles), and a file that no longer
    /// loads keeps its last good version. Materials that failed before are retried.
    pub(crate) fn reload(&mut self, changed: &[AssetPath], load: &mut Loading<'_>) -> ReloadReport {
        let files: BTreeSet<AssetPath> = changed.iter().map(AssetPath::without_label).collect();
        // Each cached asset the changes drop, with the changed file that dropped it (a model
        // also goes when one of its external buffers or images changes).
        let mut stale: BTreeMap<AssetPath, AssetPath> = BTreeMap::new();
        for file in &files {
            for dropped in load.assets.invalidate(file) {
                stale.entry(dropped).or_insert_with(|| file.clone());
            }
        }
        let mut reloaded = BTreeSet::new();
        let mut failed: BTreeMap<AssetPath, ReloadFailure> = BTreeMap::new();
        let mut fail = |file: &AssetPath, failure: Failure| {
            failed.entry(file.clone()).or_insert(ReloadFailure {
                file: file.clone(),
                message: failure.message,
                diagnostics: failure.diagnostics,
            });
        };

        let mut retextured = BTreeSet::new();
        for ((file, space), entry) in &mut self.textures {
            if !files.contains(file) {
                continue;
            }
            match upload_texture(file, *space, load) {
                Ok(handle) => {
                    *entry = Ok(handle);
                    retextured.insert(file.clone());
                    reloaded.insert(file.clone());
                }
                Err(failure) => {
                    if entry.is_err() {
                        *entry = Err(failure.clone());
                    }
                    fail(file, failure);
                }
            }
        }

        let paths: Vec<AssetPath> = self.materials.keys().cloned().collect();
        for path in paths {
            let Some(slot) = self.materials.get(&path) else {
                continue;
            };
            let changed_file = files.contains(&path);
            let uses_new_texture = slot.good.as_ref().is_some_and(|good| {
                good.material
                    .textures()
                    .iter()
                    .any(|(_, texture)| retextured.contains(*texture))
            });
            let retry = slot.failure.is_some();
            if !(changed_file || uses_new_texture || retry) {
                continue;
            }
            let existing = slot.good.as_ref().map(|good| good.handle);
            let result = self.build_material(&path, existing, load);
            let slot = self.materials.entry(path.clone()).or_default();
            match result {
                Ok(entry) => {
                    slot.good = Some(entry);
                    slot.failure = None;
                    reloaded.insert(path);
                }
                Err(failure) => {
                    slot.failure = Some(failure.clone());
                    if changed_file || uses_new_texture {
                        fail(&path, failure);
                    }
                }
            }
        }

        for (key, entry) in &mut self.meshes {
            let MeshKey::Asset(path) = key else {
                continue;
            };
            let file = path.without_label();
            let Some(cause) = stale
                .get(&file)
                .cloned()
                .or_else(|| files.contains(&file).then(|| file.clone()))
            else {
                continue;
            };
            match upload_mesh(key, load) {
                Ok(handles) => {
                    *entry = Ok(handles);
                    reloaded.insert(cause);
                    reloaded.insert(file);
                }
                Err(failure) => {
                    if entry.is_err() {
                        *entry = Err(failure.clone());
                    }
                    fail(&cause, failure.clone());
                    fail(&file, failure);
                }
            }
        }

        let skipped = files
            .iter()
            .filter(|file| !reloaded.contains(*file) && !failed.contains_key(*file))
            .cloned()
            .collect();
        ReloadReport {
            reloaded: reloaded.into_iter().collect(),
            failed: failed.into_values().collect(),
            skipped,
        }
    }

    /// Keeps only the meshes and materials in `meshes` and `materials` (those a new world
    /// uses), the textures of the materials kept, and the asset database entries they come
    /// from. The GPU memory of what is dropped stays allocated (the v1 renderer frees nothing,
    /// ADR-0020).
    pub(crate) fn retain(
        &mut self,
        meshes: &BTreeSet<MeshKey>,
        materials: &BTreeSet<AssetPath>,
        assets: &mut AssetDb,
    ) {
        self.meshes.retain(|key, _| meshes.contains(key));
        self.materials.retain(|path, _| materials.contains(path));
        let textures: BTreeSet<AssetPath> = self
            .materials
            .values()
            .filter_map(|slot| slot.good.as_ref())
            .flat_map(|good| {
                good.material
                    .textures()
                    .into_iter()
                    .map(|(_, texture)| texture.clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        self.textures.retain(|(path, _), _| textures.contains(path));
        let models: BTreeSet<AssetPath> = meshes
            .iter()
            .filter_map(|key| match key {
                MeshKey::Asset(path) => Some(path.without_label()),
                MeshKey::Primitive(_) => None,
            })
            .collect();
        for cached in assets.cached() {
            if !models.contains(&cached) && !textures.contains(&cached) {
                assets.invalidate(&cached);
            }
        }
    }

    /// Number of cached meshes, textures and materials (failures included), for tests and logs.
    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        (self.meshes.len(), self.textures.len(), self.materials.len())
    }
}

/// Uploads the meshes of `key`: the unit primitive, or every primitive of the glTF mesh.
fn upload_mesh(key: &MeshKey, load: &mut Loading<'_>) -> Result<Vec<MeshHandle>, Failure> {
    match key {
        MeshKey::Primitive(primitive) => {
            let (label, mesh) = match primitive {
                Primitive::Cube => ("primitive Cube", procedural::cube(1.0)),
                Primitive::Plane => ("primitive Plane", procedural::plane(1.0, 1.0)),
                Primitive::Sphere => (
                    "primitive Sphere",
                    procedural::uv_sphere(0.5, SPHERE_SEGMENTS, SPHERE_RINGS),
                ),
            };
            let handle = load
                .gpu
                .add_mesh(label, &mesh)
                .map_err(|error| Failure::render(&error))?;
            Ok(vec![handle])
        }
        MeshKey::Asset(path) => {
            let mesh = load
                .assets
                .mesh(path)
                .map_err(|error| Failure::asset(&error))?;
            let primitives = &mesh.mesh().primitives;
            if primitives.is_empty() {
                return Err(Failure {
                    message: format!("mesh `{path}` has no primitives"),
                    diagnostics: Vec::new(),
                });
            }
            let mut handles = Vec::with_capacity(primitives.len());
            for (index, primitive) in primitives.iter().enumerate() {
                let label = if primitives.len() == 1 {
                    path.to_string()
                } else {
                    format!("{path} primitive {index}")
                };
                let handle = load
                    .gpu
                    .add_mesh(&label, &primitive.data)
                    .map_err(|error| Failure::render(&error))?;
                handles.push(handle);
            }
            Ok(handles)
        }
    }
}

/// Loads the texture `path` in `space` from the asset database and uploads it.
fn upload_texture(
    path: &AssetPath,
    space: ColorSpace,
    load: &mut Loading<'_>,
) -> Result<TextureHandle, Failure> {
    let texture = load
        .assets
        .texture(path, space)
        .map_err(|error| Failure::asset(&error))?;
    load.gpu
        .add_texture(&path.to_string(), &texture)
        .map_err(|error| Failure::render(&error))
}
