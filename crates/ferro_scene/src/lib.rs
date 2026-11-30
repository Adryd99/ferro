//! RON scene and prefab format: loading, validation, hot reload and JSON Schema.
//!
//! Layer 2 of the engine (ADR-0005): it knows the ECS and the core types, not the subsystems.
//! Every piece of content is RON text under the game's `content/` folder (design §5):
//!
//! - **Scenes** (`Scene(seed, style, environment, entities: [...])`) and **prefabs**
//!   (`Prefab(components: {...}, children: [...])`), whose entities have a name, a prefab, a
//!   [`TransformDesc`], `components`, `overrides` and `children` (ADR-0094). Component values
//!   are read by name through the registry with their own types (ADR-0091).
//! - [`load_scene`] reads a scene and everything it references, resolves prefabs (once each,
//!   with cycle detection), applies `components` then `overrides`, checks every asset
//!   reference, and reports **every** problem as a [`Diagnostic`](ferro_core::Diagnostic) with
//!   file, line, column and field ([`LoadError`]). Its [`SceneData`] spawns the entities in file
//!   order, depth-first.
//! - Children are entities named `<parent>/<child>` with an [`Attachment`];
//!   [`propagate_transforms`] keeps every `Transform` in world space (ADR-0095).
//! - The engine's content: [`MeshRenderer`] with a mesh or a [`Primitive`], [`Material`] files,
//!   the [`Environment`] (sky image or procedural [`Sky`], sun, probes and the [`ProbeVolume`]
//!   that `ferro bake` fills, ADR-0192) and [`Style`] resources (ADR-0096, ADR-0113), the
//!   [`Camera`], [`PointLight`] and [`SpotLight`] components (ADR-0110), the enemy [`Highlight`]
//!   (ADR-0101, ADR-0113) and the effects: the [`ParticleEmitter`], the static [`Decal`] and the
//!   [`ShotEffects`] of a shooter with its [`BulletHole`] (ADR-0154, ADR-0155), registered by
//!   [`register`]; the loader checks their ranges where they are written ([`component_issues`],
//!   [`Environment::issues`]).
//! - [`ContentKind`] detects, checks and gives the JSON Schema of each format (`ferro
//!   validate`, `ferro schema`); [`SceneData::dependencies`] drives hot reload (ADR-0098).
//!
//! ```
//! use ferro_core::{AssetPath, ContentRoot};
//! use ferro_ecs::World;
//!
//! let dir = tempfile::tempdir()?;
//! std::fs::create_dir_all(dir.path().join("scenes"))?;
//! std::fs::write(
//!     dir.path().join("scenes/empty.ron"),
//!     "Scene(seed: 7, entities: [(name: \"spawn\", transform: (pos: (0, 0, -6)))])",
//! )?;
//! let mut world = World::new();
//! ferro_scene::register(&mut world)?;
//! let scene = ferro_scene::load_scene(
//!     &ContentRoot::new(dir.path()),
//!     world.registry(),
//!     &AssetPath::parse("scenes/empty.ron")?,
//! )?;
//! assert_eq!(scene.seed, Some(7));
//! let entities = scene.spawn(&mut world)?;
//! assert_eq!(world.find_by_name("spawn"), Some(entities[0]));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod camera;
mod decal;
mod environment;
mod error;
mod format;
mod hierarchy;
mod highlight;
mod kind;
mod light;
mod limits;
mod load;
mod material;
mod mesh;
mod particle;
mod probe_volume;
mod register;
mod scene_data;
mod shot;
mod transform;

pub use camera::Camera;
pub use decal::{Decal, DecalCell, DecalFade, DecalImage, MAX_DECAL_NORMAL_STRENGTH};
pub use environment::{Environment, Sky, Style, Sun};
pub use error::LoadError;
pub use hierarchy::{Attachment, propagate_transforms};
pub use highlight::{Highlight, MAX_OUTLINE_PX};
pub use kind::ContentKind;
pub use light::{MAX_SPOT_ANGLE_DEGREES, PointLight, SpotLight};
pub use limits::{FieldIssue, component_issues};
pub use load::{check_prefab, load_material, load_scene};
pub use material::{Material, MaterialIssue, MaterialModel, StyleParams};
pub use mesh::{MeshRenderer, Primitive};
pub use particle::ParticleEmitter;
pub use probe_volume::ProbeVolume;
pub use register::{RESERVED_COMPONENTS, register};
pub use scene_data::{Dependency, EntityData, SceneData};
pub use shot::{
    BulletHole, DEFAULT_TRACER_SPEED, MAX_HOLE_SIZE, MAX_SHOT_EFFECT_FILES, MIN_HOLE_SIZE,
    MIN_TRACER_SPEED, ShotEffects,
};
pub use transform::{Scale, TransformDesc, TransformError};
