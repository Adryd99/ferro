//! Particle effects and the decal atlas in the GPU cache (ADR-0154): effect files read and
//! checked once with their textures and meshes uploaded, updated in place when they or their
//! assets change, and the frame's decal atlas, the content folder's or the engine's.

use std::collections::BTreeSet;

use ferro_assets::ColorSpace;
use ferro_core::{AssetPath, Diagnostic, RonSlice};
use ferro_render::decals::{ATLAS_CELL, DecalAtlas, engine_atlas};
use ferro_render::particles::RenderMode;
use ferro_render::{ParticleAssets, ParticleEffect, ParticleEffectHandle, RenderError};

use super::{Failure, GpuCache, Loading, MeshKey, Outcome};

/// The color of the decal atlas in the content folder (sRGB, straight alpha = coverage).
pub(crate) const ATLAS_ALBEDO: &str = "textures/decal_atlas.png";
/// The normal map of the decal atlas in the content folder (linear, green up).
pub(crate) const ATLAS_NORMAL: &str = "textures/decal_atlas_normal.png";

/// An effect that loaded: its handle, the checked file and the assets it was uploaded with.
#[derive(Debug, Clone)]
struct LoadedEffect {
    handle: ParticleEffectHandle,
    effect: ParticleEffect,
    textures: Vec<AssetPath>,
    meshes: Vec<AssetPath>,
}

/// The state of an effect file: the last good version and the last failure.
#[derive(Debug, Clone, Default)]
pub(crate) struct EffectSlot {
    good: Option<LoadedEffect>,
    failure: Option<Failure>,
}

/// What a frame needs of an effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EffectUse {
    /// The uploaded effect.
    pub(crate) handle: ParticleEffectHandle,
    /// Seconds after its start when it has no particle left; `None` if it loops.
    pub(crate) end_time: Option<f32>,
}

/// Where the frame's decal atlas comes from.
#[derive(Debug, Clone)]
pub(crate) enum AtlasSlot {
    /// [`ATLAS_ALBEDO`] of the content folder, with [`ATLAS_NORMAL`] if it exists: textures of
    /// the texture cache.
    Content {
        /// Whether the normal map exists.
        normal: bool,
    },
    /// The engine's generated atlas, uploaded once.
    Engine(Result<DecalAtlas, Failure>),
}

/// The content path of an atlas image ([`ATLAS_ALBEDO`], [`ATLAS_NORMAL`]).
pub(crate) fn atlas_path(path: &str) -> AssetPath {
    AssetPath::parse(path).expect("the decal atlas paths are valid asset paths")
}

impl GpuCache {
    /// The effect of the file `path`, read, checked and uploaded on first use; after a failed
    /// reload the last good version.
    pub(crate) fn effect(
        &mut self,
        path: &AssetPath,
        load: &mut Loading<'_>,
    ) -> Result<EffectUse, Failure> {
        if let Some(slot) = self.effects.get(path) {
            match (&slot.good, &slot.failure) {
                (Some(good), _) => return Ok(good.use_of()),
                (None, Some(failure)) => return Err(failure.clone()),
                (None, None) => {}
            }
        }
        let result = self.build_effect(path, None, load);
        let slot = self.effects.entry(path.clone()).or_default();
        match result {
            Ok(loaded) => {
                let used = loaded.use_of();
                slot.good = Some(loaded);
                slot.failure = None;
                Ok(used)
            }
            Err(failure) => {
                slot.failure = Some(failure.clone());
                Err(failure)
            }
        }
    }

    /// Reads the effect file `path`, uploads its textures and meshes and uploads the effect, or
    /// updates `existing` in place.
    fn build_effect(
        &mut self,
        path: &AssetPath,
        existing: Option<ParticleEffectHandle>,
        load: &mut Loading<'_>,
    ) -> Result<LoadedEffect, Failure> {
        let text = load.content.read_to_string(path).map_err(|error| {
            Failure::content(
                format!("cannot read the particle effect `{path}`: {error}"),
                error.to_diagnostic(),
            )
        })?;
        let effect = ParticleEffect::parse(&text, path.path()).map_err(|diagnostics| Failure {
            message: format!("the particle effect `{path}` is not valid"),
            diagnostics,
        })?;
        let mut assets = ParticleAssets::default();
        let mut textures = Vec::new();
        let mut meshes = Vec::new();
        for (index, emitter) in effect.emitters.iter().enumerate() {
            if let Some(texture) = &emitter.texture
                && !assets.textures.contains_key(texture)
            {
                // Colors in sRGB; `.hdr` and `.exr` load as half floats (ADR-0151).
                let handle = self
                    .texture(texture, ColorSpace::Srgb, load)
                    .map_err(|failure| Failure {
                        message: format!(
                            "particle effect `{path}`: texture `{texture}` \
                             (emitters[{index}].texture): {}",
                            failure.message
                        ),
                        diagnostics: failure.diagnostics,
                    })?;
                assets.textures.insert(texture.clone(), handle);
                textures.push(texture.clone());
            }
            if let RenderMode::Mesh(mesh) = &emitter.render
                && !assets.meshes.contains_key(mesh)
            {
                let field = format!("emitters[{index}].render");
                let handles =
                    self.mesh(&MeshKey::Asset(mesh.clone()), load)
                        .map_err(|failure| Failure {
                            message: format!(
                                "particle effect `{path}`: mesh `{mesh}` ({field}): {}",
                                failure.message
                            ),
                            diagnostics: failure.diagnostics,
                        })?;
                let [handle] = handles[..] else {
                    let message = format!(
                        "particle effect `{path}`: the mesh `{mesh}` has {} primitives; a \
                         particle mesh has one",
                        handles.len()
                    );
                    let diagnostic = Diagnostic::error(message.clone())
                        .expected("a mesh of one primitive")
                        .found(format!("{} primitives", handles.len()));
                    return Err(Failure::content(
                        message,
                        RonSlice::document(path.path(), &text).place(diagnostic, &field),
                    ));
                };
                assets.meshes.insert(mesh.clone(), handle);
                meshes.push(mesh.clone());
            }
        }
        let uploaded = match existing {
            Some(handle) => load
                .gpu
                .update_particle_effect(handle, &effect, &assets)
                .map(|()| handle),
            None => load
                .gpu
                .add_particle_effect(&path.to_string(), &effect, &assets),
        };
        let handle = uploaded.map_err(|error| effect_failure(path, &text, &error))?;
        Ok(LoadedEffect {
            handle,
            effect,
            textures,
            meshes,
        })
    }

    /// The frame's decal atlas (ADR-0154): the content folder's [`ATLAS_ALBEDO`] (with
    /// [`ATLAS_NORMAL`] if it exists) when it exists, otherwise the engine's, decided and
    /// uploaded on first use.
    pub(crate) fn decal_atlas(&mut self, load: &mut Loading<'_>) -> Result<DecalAtlas, Failure> {
        let slot = match &self.atlas {
            Some(slot) => slot.clone(),
            None => {
                let slot = if load.content.exists(&atlas_path(ATLAS_ALBEDO)) {
                    AtlasSlot::Content {
                        normal: load.content.exists(&atlas_path(ATLAS_NORMAL)),
                    }
                } else {
                    AtlasSlot::Engine(upload_engine_atlas(load))
                };
                self.atlas = Some(slot.clone());
                slot
            }
        };
        match slot {
            AtlasSlot::Engine(result) => result,
            AtlasSlot::Content { normal } => {
                let albedo = self.texture(&atlas_path(ATLAS_ALBEDO), ColorSpace::Srgb, load)?;
                let normal = if normal {
                    Some(self.texture(&atlas_path(ATLAS_NORMAL), ColorSpace::Linear, load)?)
                } else {
                    None
                };
                Ok(DecalAtlas { albedo, normal })
            }
        }
    }

    /// The reload of the effects (ADR-0098, ADR-0154): a changed effect file, one whose texture
    /// or mesh was uploaded again (`retextured`, `remeshed`) and one that failed before are
    /// rebuilt in place; a changed atlas image makes the next frame decide and upload the atlas
    /// again.
    pub(super) fn reload_effects(
        &mut self,
        files: &BTreeSet<AssetPath>,
        (retextured, remeshed): (&BTreeSet<AssetPath>, &BTreeSet<AssetPath>),
        load: &mut Loading<'_>,
        outcome: &mut Outcome,
    ) {
        let paths: Vec<AssetPath> = self.effects.keys().cloned().collect();
        for path in paths {
            let Some(slot) = self.effects.get(&path) else {
                continue;
            };
            let changed_file = files.contains(&path);
            let new_asset = slot.good.as_ref().is_some_and(|good| {
                good.textures
                    .iter()
                    .any(|texture| retextured.contains(texture))
                    || good
                        .meshes
                        .iter()
                        .any(|mesh| remeshed.contains(&mesh.without_label()))
            });
            let retry = slot.failure.is_some();
            if !(changed_file || new_asset || retry) {
                continue;
            }
            let existing = slot.good.as_ref().map(|good| good.handle);
            let result = self.build_effect(&path, existing, load);
            let slot = self.effects.entry(path.clone()).or_default();
            match result {
                Ok(loaded) => {
                    slot.good = Some(loaded);
                    slot.failure = None;
                    outcome.reloaded.insert(path);
                }
                Err(failure) => {
                    slot.failure = Some(failure.clone());
                    if changed_file || new_asset {
                        outcome.fail(&path, failure);
                    }
                }
            }
        }
        if self.atlas.is_some() {
            for image in [ATLAS_ALBEDO, ATLAS_NORMAL].map(atlas_path) {
                if files.contains(&image) {
                    self.atlas = None;
                    if !outcome.failed.contains_key(&image) {
                        outcome.reloaded.insert(image);
                    }
                }
            }
        }
    }

    /// Keeps only the effects of `used` and their slots; the textures and meshes they use are
    /// returned so that they are kept too, with the atlas images while the atlas comes from the
    /// content folder.
    pub(super) fn retain_effects(
        &mut self,
        used: &BTreeSet<AssetPath>,
    ) -> (BTreeSet<AssetPath>, BTreeSet<MeshKey>) {
        self.effects.retain(|path, _| used.contains(path));
        let mut textures = BTreeSet::new();
        let mut meshes = BTreeSet::new();
        for loaded in self.effects.values().filter_map(|slot| slot.good.as_ref()) {
            textures.extend(loaded.textures.iter().cloned());
            meshes.extend(loaded.meshes.iter().cloned().map(MeshKey::Asset));
        }
        if let Some(AtlasSlot::Content { normal }) = &self.atlas {
            textures.insert(atlas_path(ATLAS_ALBEDO));
            if *normal {
                textures.insert(atlas_path(ATLAS_NORMAL));
            }
        }
        (textures, meshes)
    }

    /// Number of cached particle effect files (failures included).
    pub(crate) fn effect_count(&self) -> usize {
        self.effects.len()
    }
}

impl LoadedEffect {
    fn use_of(&self) -> EffectUse {
        EffectUse {
            handle: self.handle,
            end_time: self.effect.end_time(),
        }
    }
}

/// The failure of uploading the effect `path` whose text is `text`: the renderer's problems
/// (texture formats, ADR-0151) placed at their fields in the file.
fn effect_failure(path: &AssetPath, text: &str, error: &RenderError) -> Failure {
    let diagnostics = match error {
        RenderError::ParticleEffect { problems, .. } => {
            let document = RonSlice::document(path.path(), text);
            problems
                .iter()
                .map(|problem| {
                    let field = problem.field.clone().unwrap_or_default();
                    document.place(problem.clone(), &field)
                })
                .collect()
        }
        _ => Vec::new(),
    };
    Failure {
        message: format!("the particle effect `{path}` cannot be uploaded: {error}"),
        diagnostics,
    }
}

/// Generates the engine's decal atlas and uploads its two images.
fn upload_engine_atlas(load: &mut Loading<'_>) -> Result<DecalAtlas, Failure> {
    let images = engine_atlas(ATLAS_CELL);
    let albedo = load
        .gpu
        .add_texture("engine decal atlas", &images.albedo)
        .map_err(|error| Failure::render(&error))?;
    let normal = load
        .gpu
        .add_texture("engine decal atlas normal", &images.normal)
        .map_err(|error| Failure::render(&error))?;
    Ok(DecalAtlas {
        albedo,
        normal: Some(normal),
    })
}
