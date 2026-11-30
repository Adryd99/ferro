//! The light probe bake of a world (ADR-0192): what the renderer's extract sees of the scene
//! right after loading, through a backend that keeps the CPU data of every upload instead of a
//! GPU, turned into the plain input of `ferro_render::bake` (ADR-0190): the world-space
//! triangles of the entities that do not move with the materials they are drawn with (the means
//! of their textures), the sun, the local lights and the sky.

use std::collections::BTreeMap;

use ferro_assets::{AssetDb, MeshData, TextureData};
use ferro_core::ContentRoot;
use ferro_ecs::{Component, Entity, World};
use ferro_physics::{BodyKind, CharacterController, Hitboxes, RigidBody};
use ferro_render::bake::{BakeEnvironment, BakeMaterial, BakeScene, EquirectImage};
use ferro_render::{
    EnvironmentHandle, Lut3d, LutHandle, MaterialDesc, MaterialHandle, MeshHandle, ParticleAssets,
    ParticleEffect, ParticleEffectHandle, ProbeGrid, ProbeGridHandle, RenderError, TextureHandle,
};
use ferro_scene::{Attachment, Environment, MeshRenderer, PointLight, ProbeVolume, SpotLight};
use serde::Serialize;
use serde::de::value::{Error as ValueError, U32Deserializer};
use serde::de::{DeserializeOwned, IntoDeserializer};

use crate::render::backend::RenderBackend;
use crate::render::cache::{GpuCache, Loading};
use crate::render::camera::display_name;
use crate::render::environment::{probe_volume_issues, skies};
use crate::render::error::ExtractIssue;
use crate::render::extract::instances;
use crate::render::lights::lights;
use crate::render::poses::Poses;

/// Ancestors followed at most when looking for what moves an entity.
const MAX_ATTACHMENT_DEPTH: usize = 64;

/// An entity whose meshes or lights the bake leaves out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeftOut {
    /// The entity's name (its handle if it has none).
    pub entity: String,
    /// Why: ``moves (`Hitboxes` on `bot_1`)``, ``transparent material `materials/glass.ron` ``.
    pub reason: String,
}

/// What the light probe bake of a world sees (ADR-0192), from [`bake_input`].
#[derive(Debug, Clone, PartialEq)]
pub struct BakeInput {
    /// Triangles, materials, sun, local lights and sky, for `ferro_render::bake`.
    pub scene: BakeScene,
    /// The probe volume of the world's `Environment`, if it has one.
    pub volume: Option<ProbeVolume>,
    /// The entities whose meshes are baked, in entity order.
    pub baked: Vec<String>,
    /// The entities left out (they move, or their material is transparent), in entity order.
    pub left_out: Vec<LeftOut>,
    /// The problems found, as the extract reports them: with an error the input is incomplete
    /// and must not be baked.
    pub issues: Vec<ExtractIssue>,
}

impl BakeInput {
    /// The issues that are errors.
    pub fn errors(&self) -> impl Iterator<Item = &ExtractIssue> {
        self.issues.iter().filter(|issue| issue.is_error())
    }

    /// Whether nothing kept a part of the scene out of the input.
    pub fn is_complete(&self) -> bool {
        self.errors().next().is_none()
    }
}

/// The bake input of `world` (the state right after loading a scene), whose files are in
/// `content` (ADR-0192). Meshes, materials, textures, lights, sun and sky are those the extract
/// gives the renderer; entities that move (a `CharacterController`, `Hitboxes` or a `RigidBody`
/// that is not static, on the entity or an ancestor) and transparent materials are left out.
/// Problems of single entities and resources are in [`BakeInput::issues`], as in a frame.
pub fn bake_input(world: &World, content: &ContentRoot) -> BakeInput {
    let movers = movers(world);
    let keep = |entity: Entity| !movers.contains_key(&entity);
    let mut uploads = Uploads::default();
    let mut assets = AssetDb::new(ferro_assets::ContentRoot::new(content.path()));
    let mut cache = GpuCache::default();
    let mut issues = Vec::new();
    let poses = Poses::default();
    let (parts, lights, skies) = {
        let mut load = Loading {
            content,
            assets: &mut assets,
            gpu: &mut uploads,
        };
        let parts = instances(
            world,
            &mut cache,
            &mut load,
            (&poses, 1.0),
            &BTreeMap::new(),
            &mut issues,
            &keep,
        );
        let lights = lights(world, &poses, 1.0, &mut issues, &keep);
        let skies = skies(world, &mut cache, &mut load, &mut issues);
        (parts, lights, skies)
    };
    let environment = world
        .get_resource::<Environment>()
        .map(|environment| environment.clone())
        .unwrap_or_default();
    issues.extend(probe_volume_issues(&environment));
    let sky = match skies.environment {
        None => BakeEnvironment::Sky(skies.sky),
        Some(map) => uploads.sky(map, skies.sky, &mut issues),
    };
    let mut scene = BakeScene {
        sun: skies.sun,
        lights,
        environment: sky,
        ..BakeScene::default()
    };
    let mut left_out: BTreeMap<Entity, String> = movers;
    let mut baked = Vec::new();
    let mut materials: BTreeMap<MaterialHandle, Slot> = BTreeMap::new();
    for (entity, instance) in parts {
        let name = display_name(world, entity);
        let slot = *materials
            .entry(instance.material)
            .or_insert_with(|| uploads.material(instance.material, &mut scene, &name, &mut issues));
        match slot {
            Slot::Baked(index) => {
                let added = match uploads.mesh(instance.mesh) {
                    Some(mesh) => scene
                        .add_mesh(mesh, instance.transform, index)
                        .map_err(|error| error.to_string()),
                    None => Err("the mesh was not loaded".to_owned()),
                };
                match added {
                    // The parts of one entity come one after the other.
                    Ok(()) if baked.last() == Some(&name) => {}
                    Ok(()) => baked.push(name),
                    Err(message) => issues.push(ExtractIssue::entity_error(
                        &name,
                        "MeshRenderer.mesh",
                        format!("the mesh cannot be baked: {message}"),
                    )),
                }
            }
            Slot::Transparent => {
                let material = world
                    .get::<MeshRenderer>(entity)
                    .map(|renderer| renderer.material.to_string())
                    .unwrap_or_default();
                left_out.insert(
                    entity,
                    format!("transparent material `{material}` (no shadow, no bounce)"),
                );
            }
            Slot::Broken => {}
        }
    }
    BakeInput {
        scene,
        volume: environment.probe_volume,
        baked,
        left_out: left_out
            .into_iter()
            .map(|(entity, reason)| LeftOut {
                entity: display_name(world, entity),
                reason,
            })
            .collect(),
        issues,
    }
}

/// The entities with meshes or lights that move, with the reason: they or an ancestor (through
/// `Attachment`) have a component that moves them.
fn movers(world: &World) -> BTreeMap<Entity, String> {
    let mut candidates: Vec<Entity> = Vec::new();
    candidates.extend(
        world
            .query::<&MeshRenderer>()
            .iter()
            .map(|(entity, _)| entity),
    );
    candidates.extend(
        world
            .query::<&PointLight>()
            .iter()
            .map(|(entity, _)| entity),
    );
    candidates.extend(world.query::<&SpotLight>().iter().map(|(entity, _)| entity));
    candidates.sort_unstable();
    candidates.dedup();
    candidates
        .into_iter()
        .filter_map(|entity| mover(world, entity).map(|reason| (entity, reason)))
        .collect()
}

/// Why `entity` moves, if it does: the first of itself and its ancestors with a
/// `CharacterController`, `Hitboxes` or a `RigidBody` that is not static.
fn mover(world: &World, entity: Entity) -> Option<String> {
    let mut current = entity;
    for _ in 0..MAX_ATTACHMENT_DEPTH {
        let component = if world.get::<CharacterController>(current).is_some() {
            Some(CharacterController::NAME.to_owned())
        } else if world.get::<Hitboxes>(current).is_some() {
            Some(Hitboxes::NAME.to_owned())
        } else {
            world
                .get::<RigidBody>(current)
                .filter(|body| body.kind != BodyKind::Static)
                .map(|body| format!("{} ({:?})", RigidBody::NAME, body.kind))
        };
        if let Some(component) = component {
            return Some(format!(
                "moves (`{component}` on `{}`)",
                display_name(world, current)
            ));
        }
        current = world.get::<Attachment>(current)?.parent;
    }
    None
}

/// What a material is to the bake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// Reflects or emits: index in `BakeScene::materials`.
    Baked(u32),
    /// Left out, like its shadow in the renderer.
    Transparent,
    /// Its textures cannot be read (an issue says why).
    Broken,
}

/// The extract's uploads, kept on the CPU: what each handle is.
#[derive(Debug, Default)]
struct Uploads {
    meshes: Vec<MeshData>,
    textures: Vec<TextureData>,
    materials: Vec<MaterialDesc>,
    environments: Vec<TextureData>,
    luts: usize,
    probe_grids: usize,
    /// Particle effects get handles and nothing else: particles are not part of the bake input.
    particle_effects: usize,
}

impl Uploads {
    /// The mesh of `handle`.
    fn mesh(&self, handle: MeshHandle) -> Option<&MeshData> {
        self.meshes.get(handle.index() as usize)
    }

    /// The bake material of the material `handle` (drawn on the entity `name`), added to
    /// `scene` unless it is transparent or its textures cannot be read.
    fn material(
        &self,
        handle: MaterialHandle,
        scene: &mut BakeScene,
        name: &str,
        issues: &mut Vec<ExtractIssue>,
    ) -> Slot {
        let Some(desc) = self.materials.get(handle.index() as usize) else {
            return Slot::Broken;
        };
        let texture = |slot: Option<TextureHandle>| {
            slot.and_then(|texture| self.textures.get(texture.index() as usize))
        };
        match BakeMaterial::from_textures(desc, texture(desc.albedo), texture(desc.orm)) {
            Ok(Some(material)) => {
                let index = u32::try_from(scene.materials.len()).unwrap_or(u32::MAX);
                scene.materials.push(material);
                Slot::Baked(index)
            }
            Ok(None) => Slot::Transparent,
            Err(error) => {
                issues.push(ExtractIssue::entity_error(
                    name,
                    "MeshRenderer.material",
                    format!("the material cannot be baked: {error}"),
                ));
                Slot::Broken
            }
        }
    }

    /// The bake environment of the sky image `map` with its intensity and rotation, or the
    /// procedural `sky` with an error when the bake cannot read the image.
    fn sky(
        &self,
        map: ferro_render::Environment,
        sky: ferro_render::Sky,
        issues: &mut Vec<ExtractIssue>,
    ) -> BakeEnvironment {
        let image = self
            .environments
            .get(map.map.index() as usize)
            .ok_or_else(|| "the image was not loaded".to_owned())
            .and_then(|image| EquirectImage::from_texture(image).map_err(|e| e.to_string()));
        match image {
            Ok(image) => BakeEnvironment::Map {
                image,
                intensity: map.intensity,
                rotation_degrees: map.rotation_degrees,
            },
            Err(message) => {
                issues.push(ExtractIssue::resource_error(
                    "Environment.sky_hdri",
                    format!("the sky image cannot be baked: {message}"),
                ));
                BakeEnvironment::Sky(sky)
            }
        }
    }
}

/// The handle of the resource after the `count` already uploaded: handles are their index in
/// upload order and deserialize from it (ADR-0020), the only way to make one outside the
/// renderer.
fn next_handle<T: DeserializeOwned>(kind: &'static str, count: usize) -> Result<T, RenderError> {
    let index = u32::try_from(count).map_err(|_| RenderError::TooManyResources {
        kind,
        max: u32::MAX,
    })?;
    let deserializer: U32Deserializer<ValueError> = index.into_deserializer();
    Ok(T::deserialize(deserializer).expect("handles deserialize from their index (ADR-0020)"))
}

impl RenderBackend for Uploads {
    fn add_mesh(&mut self, _label: &str, mesh: &MeshData) -> Result<MeshHandle, RenderError> {
        let handle = next_handle("mesh", self.meshes.len())?;
        self.meshes.push(mesh.clone());
        Ok(handle)
    }

    fn add_texture(
        &mut self,
        _label: &str,
        texture: &TextureData,
    ) -> Result<TextureHandle, RenderError> {
        let handle = next_handle("texture", self.textures.len())?;
        self.textures.push(texture.clone());
        Ok(handle)
    }

    fn add_material(
        &mut self,
        _label: &str,
        desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        let handle = next_handle("material", self.materials.len())?;
        self.materials.push(desc.clone());
        Ok(handle)
    }

    fn update_material(
        &mut self,
        handle: MaterialHandle,
        desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        let loaded = self.materials.len();
        let slot =
            self.materials
                .get_mut(handle.index() as usize)
                .ok_or(RenderError::UnknownHandle {
                    kind: "material",
                    index: handle.index(),
                    loaded,
                })?;
        *slot = desc.clone();
        Ok(())
    }

    fn add_environment(
        &mut self,
        _label: &str,
        image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError> {
        let handle = next_handle("environment", self.environments.len())?;
        self.environments.push(image.clone());
        Ok(handle)
    }

    fn add_lut(&mut self, _label: &str, _lut: &Lut3d) -> Result<LutHandle, RenderError> {
        let handle = next_handle("LUT", self.luts)?;
        self.luts += 1;
        Ok(handle)
    }

    fn add_particle_effect(
        &mut self,
        _label: &str,
        _effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError> {
        let handle = next_handle("particle effect", self.particle_effects)?;
        self.particle_effects += 1;
        Ok(handle)
    }

    fn update_particle_effect(
        &mut self,
        handle: ParticleEffectHandle,
        _effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<(), RenderError> {
        if (handle.index() as usize) < self.particle_effects {
            Ok(())
        } else {
            Err(RenderError::UnknownHandle {
                kind: "particle effect",
                index: handle.index(),
                loaded: self.particle_effects,
            })
        }
    }

    fn add_probe_grid(
        &mut self,
        _label: &str,
        _grid: &ProbeGrid,
    ) -> Result<ProbeGridHandle, RenderError> {
        let handle = next_handle("probe grid", self.probe_grids)?;
        self.probe_grids += 1;
        Ok(handle)
    }
}

#[cfg(test)]
mod tests {
    use ferro_render::{
        MeshHandle, ParticleAssets, ParticleEffect, ParticleEffectHandle, ProbeGridHandle,
        RenderError,
    };

    use super::{Uploads, next_handle};
    use crate::render::backend::RenderBackend;

    #[test]
    fn handles_are_made_from_their_index() {
        let mesh: MeshHandle = next_handle("mesh", 7).expect("a handle");
        assert_eq!(mesh.index(), 7);
        let grid: ProbeGridHandle = next_handle("probe grid", 0).expect("a handle");
        assert_eq!(grid.index(), 0);
        let too_many = next_handle::<MeshHandle>("mesh", u32::MAX as usize + 1);
        assert!(matches!(
            too_many,
            Err(RenderError::TooManyResources { kind: "mesh", .. })
        ));
    }

    #[test]
    fn particle_effects_get_fresh_handles_and_nothing_else() {
        let mut uploads = Uploads::default();
        let effect = ParticleEffect {
            emitters: Vec::new(),
        };
        let assets = ParticleAssets::default();
        let first = uploads
            .add_particle_effect("particles/dust.ron", &effect, &assets)
            .expect("a handle");
        let second = uploads
            .add_particle_effect("particles/smoke.ron", &effect, &assets)
            .expect("a handle");
        assert_eq!((first.index(), second.index()), (0, 1));
        uploads
            .update_particle_effect(second, &effect, &assets)
            .expect("a known handle");
        let unknown: ParticleEffectHandle = next_handle("particle effect", 2).expect("a handle");
        assert!(matches!(
            uploads.update_particle_effect(unknown, &effect, &assets),
            Err(RenderError::UnknownHandle {
                kind: "particle effect",
                index: 2,
                loaded: 2,
            })
        ));
        assert!(uploads.meshes.is_empty() && uploads.textures.is_empty());
    }
}
