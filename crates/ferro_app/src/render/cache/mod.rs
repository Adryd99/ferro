//! GPU resources of the extract (ADR-0110, ADR-0113, ADR-0154, ADR-0192): meshes, textures and
//! materials, the look of the scene (style files, their LUTs, sky images), its baked light
//! probes, particle effects and the decal atlas, uploaded once per asset and kept by key,
//! failures included (a broken file is not read again every frame), updated in place when their
//! files change and pruned when a new world stops using them.

mod effects;
mod look;
mod probes;

use std::collections::{BTreeMap, BTreeSet};

use ferro_assets::{AssetDb, AssetError, ColorSpace};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_render::{
    EnvironmentHandle, LutHandle, MaterialHandle, MeshHandle, ProbeGridHandle, RenderError,
    TextureHandle, procedural,
};
use ferro_scene::{Material, Primitive};

pub(crate) use self::effects::{ATLAS_ALBEDO, EffectUse, atlas_path};
use self::effects::{AtlasSlot, EffectSlot};
use self::look::StyleSlot;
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

    /// A failure of a content file: `message` and the file's diagnostic.
    fn content(message: String, diagnostic: Diagnostic) -> Self {
        Self {
            message,
            diagnostics: vec![diagnostic],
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
    /// Changed files the renderer does not use (sounds, files of other scenes), sorted.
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
    /// Sky images baked as environments (ADR-0102).
    skies: BTreeMap<AssetPath, Result<EnvironmentHandle, Failure>>,
    /// Style files (ADR-0105).
    styles: BTreeMap<AssetPath, StyleSlot>,
    /// Color grading LUTs of the styles.
    luts: BTreeMap<AssetPath, Result<LutHandle, Failure>>,
    /// Particle effect files (ADR-0154).
    effects: BTreeMap<AssetPath, EffectSlot>,
    /// The decal atlas, once a frame needed it.
    atlas: Option<AtlasSlot>,
    /// Baked light probe grids (ADR-0191).
    probe_grids: BTreeMap<AssetPath, Result<ProbeGridHandle, Failure>>,
}

/// What a reload did so far: the files rebuilt and those that failed (the first failure of each
/// file is kept).
#[derive(Debug, Default)]
struct Outcome {
    reloaded: BTreeSet<AssetPath>,
    failed: BTreeMap<AssetPath, ReloadFailure>,
}

impl Outcome {
    /// Records that `file` could not be reloaded.
    fn fail(&mut self, file: &AssetPath, failure: Failure) {
        self.failed.entry(file.clone()).or_insert(ReloadFailure {
            file: file.clone(),
            message: failure.message,
            diagnostics: failure.diagnostics,
        });
    }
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
        let desc = material_desc(&material, textures);
        let label = path.to_string();
        let handle = match existing {
            Some(handle) => load.gpu.update_material(handle, &desc).map(|()| handle),
            None => load.gpu.add_material(&label, &desc),
        }
        .map_err(|error| Failure::render(&error))?;
        Ok(MaterialEntry { handle, material })
    }

    /// Rebuilds what the changed files feed (ADR-0098, ADR-0113, ADR-0154, ADR-0192): textures,
    /// meshes, sky images, LUTs and probe grids are uploaded again (new handles), materials and
    /// particle effects are updated in place (same handles), styles are read again, the decal
    /// atlas is decided again, and a file that no longer loads keeps its last good version.
    /// Materials, styles and effects that failed before are retried.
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
        let mut outcome = Outcome::default();

        let mut retextured = BTreeSet::new();
        for ((file, space), entry) in &mut self.textures {
            if !files.contains(file) {
                continue;
            }
            match upload_texture(file, *space, load) {
                Ok(handle) => {
                    *entry = Ok(handle);
                    retextured.insert(file.clone());
                    outcome.reloaded.insert(file.clone());
                }
                Err(failure) => {
                    if entry.is_err() {
                        *entry = Err(failure.clone());
                    }
                    outcome.fail(file, failure);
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
                    outcome.reloaded.insert(path);
                }
                Err(failure) => {
                    slot.failure = Some(failure.clone());
                    if changed_file || uses_new_texture {
                        outcome.fail(&path, failure);
                    }
                }
            }
        }

        let mut remeshed = BTreeSet::new();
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
                    outcome.reloaded.insert(cause);
                    remeshed.insert(file.clone());
                    outcome.reloaded.insert(file);
                }
                Err(failure) => {
                    if entry.is_err() {
                        *entry = Err(failure.clone());
                    }
                    outcome.fail(&cause, failure.clone());
                    outcome.fail(&file, failure);
                }
            }
        }

        self.reload_effects(&files, (&retextured, &remeshed), load, &mut outcome);
        self.reload_looks(&files, load, &mut outcome);
        self.reload_probes(&files, load, &mut outcome);
        let skipped = files
            .iter()
            .filter(|file| !outcome.reloaded.contains(*file) && !outcome.failed.contains_key(*file))
            .cloned()
            .collect();
        ReloadReport {
            reloaded: outcome.reloaded.into_iter().collect(),
            failed: outcome.failed.into_values().collect(),
            skipped,
        }
    }

    /// Keeps only what a new world uses (`used`): its meshes, materials and particle effects,
    /// the textures and meshes of the materials and effects kept, its sky image, its style and
    /// that style's LUT, its probe file, the decal atlas, and the asset database entries they
    /// come from. The GPU memory of what is dropped stays allocated (the v1 renderer frees
    /// nothing, ADR-0020).
    pub(crate) fn retain(&mut self, used: &Used, assets: &mut AssetDb) {
        let Used {
            meshes,
            materials,
            sky,
            style,
            effects,
            probes,
        } = used;
        let (effect_textures, effect_meshes) = self.retain_effects(effects);
        self.meshes
            .retain(|key, _| meshes.contains(key) || effect_meshes.contains(key));
        self.materials.retain(|path, _| materials.contains(path));
        self.retain_looks(sky.as_ref(), style.as_ref());
        self.retain_probes(probes.as_ref());
        let mut textures: BTreeSet<AssetPath> = self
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
        textures.extend(effect_textures);
        self.textures.retain(|(path, _), _| textures.contains(path));
        let models: BTreeSet<AssetPath> = meshes
            .iter()
            .chain(&effect_meshes)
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

/// What a world draws with, for [`GpuCache::retain`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Used {
    /// The meshes of its `MeshRenderer`s.
    pub(crate) meshes: BTreeSet<MeshKey>,
    /// Their material files.
    pub(crate) materials: BTreeSet<AssetPath>,
    /// The sky image of its `Environment`.
    pub(crate) sky: Option<AssetPath>,
    /// Its style file.
    pub(crate) style: Option<AssetPath>,
    /// The particle effects of its emitters and shot effects.
    pub(crate) effects: BTreeSet<AssetPath>,
    /// The probe file of its `Environment`.
    pub(crate) probes: Option<AssetPath>,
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
