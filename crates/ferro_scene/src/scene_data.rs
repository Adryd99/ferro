//! A loaded scene, ready to spawn (ADR-0094): entities in spawn order with their components
//! in the registry's JSON form, plus what the renderer and hot reload need.

use std::collections::BTreeMap;

use ferro_core::{AssetPath, Transform};
use ferro_ecs::{EcsError, Entity, Name, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::environment::{Environment, Style};
use crate::hierarchy::Attachment;
use crate::material::Material;

/// A scene file loaded, checked and resolved: prefabs expanded, overrides applied, references
/// checked. [`SceneData::spawn`] creates it in a world.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneData {
    /// The scene file.
    pub path: AssetPath,
    /// The scene's seed, if it has one.
    pub seed: Option<u64>,
    /// The style file, if the scene names one.
    pub style: Option<AssetPath>,
    /// Sky, sun and ambient light (the default when the scene has none).
    pub environment: Environment,
    /// The entities in spawn order: each one before its children, so a `parent` index is always
    /// smaller than the entity's own.
    pub entities: Vec<EntityData>,
    /// The materials used by the entities, read and checked (for the renderer).
    pub materials: BTreeMap<AssetPath, Material>,
    /// Every file the scene uses (without `#label`) and what it is, for hot reload (ADR-0098).
    pub dependencies: BTreeMap<AssetPath, Dependency>,
}

/// One entity of a [`SceneData`].
#[derive(Debug, Clone, PartialEq)]
pub struct EntityData {
    /// Full name: `bot_1`, `bot_1/weapon`.
    pub name: String,
    /// Index of the parent in [`SceneData::entities`], for children.
    pub parent: Option<usize>,
    /// Transform relative to the parent (the world transform for a root).
    pub local: Transform,
    /// Transform in the world: the parent's world transform composed with `local`.
    pub world: Transform,
    /// Components by name, in the registry's JSON form (`World::insert_json`), without `Name`,
    /// `Transform` and `Attachment`.
    pub components: BTreeMap<String, Value>,
}

/// What a file is to a scene, ordered by how much a change costs (ADR-0098).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Dependency {
    /// Any other referenced file (model, texture, sky image, probes).
    Asset,
    /// The style file.
    Style,
    /// A material file.
    Material,
    /// A prefab file.
    Prefab,
    /// The scene file itself.
    Scene,
}

impl Dependency {
    /// Whether a change of the file means rebuilding the world (scenes and prefabs) rather than
    /// reloading it in the renderer only.
    pub fn rebuilds_world(self) -> bool {
        matches!(self, Self::Scene | Self::Prefab)
    }
}

impl SceneData {
    /// The entity called `name` (a full name).
    pub fn entity(&self, name: &str) -> Option<&EntityData> {
        self.entities.iter().find(|entity| entity.name == name)
    }

    /// Spawns the entities in order (each with its `Name`, world `Transform`, an `Attachment`
    /// for children, and its components through the registry) and inserts the `Environment`
    /// and, if the scene names one, the `Style` resource. Returns the entities in the order of
    /// [`SceneData::entities`].
    ///
    /// The components must be registered (`ferro_scene::register` and the game's own); a
    /// failure leaves the entities spawned so far (the app being built is then discarded).
    ///
    /// # Panics
    ///
    /// If a `parent` index is not smaller than the entity's own (see [`SceneData::entities`]).
    pub fn spawn(&self, world: &mut World) -> Result<Vec<Entity>, EcsError> {
        let mut spawned: Vec<Entity> = Vec::with_capacity(self.entities.len());
        for data in &self.entities {
            let entity = world.spawn((Name::new(data.name.as_str()), data.world))?;
            if let Some(parent) = data.parent {
                let parent = *spawned
                    .get(parent)
                    .expect("SceneData lists every parent before its children");
                world.insert(
                    entity,
                    Attachment {
                        parent,
                        local: data.local,
                    },
                )?;
            }
            for (component, value) in &data.components {
                world.insert_json(entity, component, value.clone())?;
            }
            spawned.push(entity);
        }
        world.insert_resource(self.environment.clone());
        if let Some(file) = &self.style {
            world.insert_resource(Style { file: file.clone() });
        }
        Ok(spawned)
    }
}
