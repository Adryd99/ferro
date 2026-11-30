//! The extract (ADR-0110, ADR-0113, ADR-0154, ADR-0192): turns the world into the renderer's
//! [`RenderScene`] every frame, with the camera, the instances of every `MeshRenderer` (with
//! their highlights), the local lights, the particle effects of the emitters and of the shots,
//! the decals and bullet holes with their atlas, the environment's sun, skies and baked light
//! probes and the scene's look, at the poses interpolated between two ticks and at the scene
//! time of the frame. It reads the world and never writes it.

use std::collections::BTreeMap;
use std::time::Instant;

use ferro_assets::AssetDb;
use ferro_core::math::Quat;
use ferro_core::{AssetPath, ContentRoot, Transform};
use ferro_ecs::{Entity, World};
use ferro_render::{RenderError, RenderInstance, RenderScene};
use ferro_scene::{Attachment, Camera, Environment, Highlight, MeshRenderer, Style};

use crate::render::backend::RenderBackend;
use crate::render::cache::{GpuCache, Loading, MeshKey, ReloadReport, Used};
use crate::render::camera::{CameraChoice, display_name, select_camera};
use crate::render::convert;
use crate::render::effects::{frame_effects, scene_time, used_effects};
use crate::render::environment::{probes, skies};
use crate::render::error::{ExtractError, ExtractIssue};
use crate::render::lights::lights;
use crate::render::look::Look;
use crate::render::poses::Poses;
use crate::render::preload::{self, Preload};

/// Ancestors followed at most when looking for the highlight of an entity.
const MAX_ATTACHMENT_DEPTH: usize = 64;

/// What a frame is: the camera it is seen from, the interpolation factor and what the window
/// changes in the camera without touching the world.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameRequest {
    /// The camera.
    pub camera: CameraChoice,
    /// Blend between the state before the last tick (0) and the current state (1, exact).
    pub alpha: f32,
    /// Replaces the rotation of the camera's interpolated pose: the first-person view between
    /// ticks (`ferro_input::shown_view`), which follows the mouse without waiting for a tick.
    pub rotation: Option<Quat>,
    /// Replaces the camera's `fov_y_degrees`: the field of view of the player's settings.
    pub fov_y_degrees: Option<f32>,
}

impl Default for FrameRequest {
    /// The default camera, the current state, nothing replaced.
    fn default() -> Self {
        Self {
            camera: CameraChoice::Default,
            alpha: 1.0,
            rotation: None,
            fov_y_degrees: None,
        }
    }
}

/// One extracted frame.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderFrame {
    /// What the renderer draws: camera, sun, skies, local lights, instances.
    pub scene: RenderScene,
    /// The look to draw it with (the scene's style, [`Look::settings`]).
    pub look: Look,
    /// The camera entity.
    pub camera: Entity,
    /// Its name (or handle, if unnamed).
    pub camera_name: String,
    /// Problems of single entities and resources: entities with errors are not drawn as
    /// written.
    pub issues: Vec<ExtractIssue>,
}

impl RenderFrame {
    /// The issues that are errors.
    pub fn errors(&self) -> impl Iterator<Item = &ExtractIssue> {
        self.issues.iter().filter(|issue| issue.is_error())
    }
}

/// The renderer's view of a world: assets, GPU resources by asset path and the poses of the
/// previous tick (ADR-0110). One per renderer; [`RenderExtract::world_rebuilt`] after the world
/// is replaced. The first frame of every world preloads what its effects need (ADR-0193).
#[derive(Debug)]
pub struct RenderExtract {
    content: ContentRoot,
    assets: AssetDb,
    cache: GpuCache,
    poses: Poses,
    /// The current world was preloaded: false after `new` and `world_rebuilt`.
    preloaded: bool,
}

impl RenderExtract {
    /// An extract of the content folder `content`, with nothing loaded yet.
    pub fn new(content: ContentRoot) -> Self {
        let assets = AssetDb::new(ferro_assets::ContentRoot::new(content.path()));
        Self {
            content,
            assets,
            cache: GpuCache::default(),
            poses: Poses::default(),
            preloaded: false,
        }
    }

    /// Loads now what `world` can draw with (ADR-0193): the particle effects of its emitters
    /// and of its shot effects, with their textures and meshes, the decal atlas when it has
    /// decals or shots that leave holes; then asks `gpu` to create the pipelines of those
    /// effects. Nothing is drawn and nothing is reported to a frame: an effect that does not
    /// load stays cached as a failure, which the frames that use it report.
    ///
    /// [`RenderExtract::extract`] calls it on the first frame of every world (after
    /// [`RenderExtract::new`] and [`RenderExtract::world_rebuilt`]); an offscreen command calls
    /// it before its first capture, so the capture's times do not include it. What it could not
    /// do is logged.
    pub fn preload(&mut self, world: &World, gpu: &mut dyn RenderBackend) -> Preload {
        let started = Instant::now();
        self.preloaded = true;
        let mut load = Loading {
            content: &self.content,
            assets: &mut self.assets,
            gpu,
        };
        let report = preload::preload(world, &mut self.cache, &mut load);
        preload::log(&report, started.elapsed());
        report
    }

    /// The content folder.
    pub fn content(&self) -> &ContentRoot {
        &self.content
    }

    /// Remembers the transforms of `world` as the state before the next tick: call it right
    /// before every tick, so that frames can blend the last two states.
    pub fn begin_tick(&mut self, world: &World) {
        self.poses.record(world);
    }

    /// The frame of `world` seen by `request.camera`, uploading what it needs to `gpu` the
    /// first time; the first frame of a world preloads its effects first
    /// ([`RenderExtract::preload`]). Fails only without a usable camera; entities and resources
    /// with problems are left out (or drawn with their defaults) and listed in
    /// [`RenderFrame::issues`].
    pub fn extract(
        &mut self,
        world: &World,
        gpu: &mut dyn RenderBackend,
        request: &FrameRequest,
    ) -> Result<RenderFrame, ExtractError> {
        if !self.preloaded {
            self.preload(world, gpu);
        }
        let camera = select_camera(world, &request.camera)?;
        let camera_name = display_name(world, camera);
        let view = self.camera(world, camera, &camera_name, request)?;
        let mut load = Loading {
            content: &self.content,
            assets: &mut self.assets,
            gpu,
        };
        let mut issues = Vec::new();
        let mut later = Vec::new();
        let highlights = highlights(world, &mut later);
        let instances = instances(
            world,
            &mut self.cache,
            &mut load,
            (&self.poses, request.alpha),
            &highlights,
            &mut issues,
            &|_| true,
        )
        .into_iter()
        .map(|(_, instance)| instance)
        .collect();
        issues.append(&mut later);
        let lights = lights(world, &self.poses, request.alpha, &mut issues, &|_| true);
        let time = scene_time(world, request.alpha);
        let effects = frame_effects(
            world,
            &mut self.cache,
            &mut load,
            (&self.poses, request.alpha),
            time,
            &mut issues,
        );
        let skies = skies(world, &mut self.cache, &mut load, &mut issues);
        let probes = probes(world, &mut self.cache, &mut load, &mut issues);
        let look = match world
            .get_resource::<Style>()
            .map(|style| style.file.clone())
        {
            None => Look::default(),
            Some(file) => {
                let (look, failure) = self.cache.look(&file, &mut load);
                if let Some(failure) = failure {
                    issues.push(
                        ExtractIssue::resource_error(
                            "Style.file",
                            format!("{}; the default look is used", failure.message),
                        )
                        .with_diagnostics(failure.diagnostics),
                    );
                }
                look
            }
        };
        Ok(RenderFrame {
            scene: RenderScene {
                camera: view,
                sun: skies.sun,
                sky: skies.sky,
                environment: skies.environment,
                probes,
                lights,
                instances,
                time,
                particles: effects.particles,
                decal_atlas: effects.atlas,
                decals: effects.decals,
                bullet_holes: effects.bullet_holes,
            },
            look,
            camera,
            camera_name,
            issues,
        })
    }

    /// The renderer's camera of the entity `camera` at its interpolated pose, with the
    /// rotation and field of view `request` replaces.
    fn camera(
        &self,
        world: &World,
        camera: Entity,
        name: &str,
        request: &FrameRequest,
    ) -> Result<ferro_render::Camera, ExtractError> {
        let invalid = |field: &str, expected: &str, found: String| ExtractError::InvalidCamera {
            camera: name.to_owned(),
            field: field.to_owned(),
            expected: expected.to_owned(),
            found,
        };
        let mut component = world
            .get::<Camera>(camera)
            .map(|camera| *camera)
            .ok_or_else(|| invalid("Camera", "a `Camera` component", "nothing".to_owned()))?;
        let transform = world
            .get::<Transform>(camera)
            .map(|transform| *transform)
            .ok_or_else(|| {
                invalid(
                    "Transform",
                    "a `Transform` (where the camera is)",
                    "nothing".to_owned(),
                )
            })?;
        let mut pose = self.poses.pose(camera, &transform, request.alpha);
        if let Some(rotation) = request.rotation {
            pose.rotation = rotation;
        }
        if let Some(fov_y_degrees) = request.fov_y_degrees {
            component.fov_y_degrees = fov_y_degrees;
        }
        let view = convert::camera(&component, pose);
        match view.validate() {
            Ok(()) => Ok(view),
            Err(RenderError::InvalidScene {
                field,
                expected,
                found,
            }) => {
                // `camera.fov_y_degrees` -> `Camera.fov_y_degrees`, `camera.transform.x` ->
                // `Transform.x`.
                let field = match field.strip_prefix("camera.transform.") {
                    Some(rest) => format!("Transform.{rest}"),
                    None => format!("Camera.{}", field.strip_prefix("camera.").unwrap_or(&field)),
                };
                Err(invalid(&field, &expected, found))
            }
            Err(other) => Err(invalid("Camera", "a valid camera", other.to_string())),
        }
    }

    /// Rebuilds the renderer's resources of the changed files (`ReloadPlan::renderer`, and the
    /// `unused` ones, which include the textures of particle effects; ADR-0098, ADR-0154):
    /// materials and particle effects in place, textures, meshes, sky images, LUTs and light
    /// probe grids uploaded again, styles read again, the decal atlas decided again; a file that
    /// no longer loads keeps its last good version.
    pub fn reload(&mut self, changed: &[AssetPath], gpu: &mut dyn RenderBackend) -> ReloadReport {
        let mut load = Loading {
            content: &self.content,
            assets: &mut self.assets,
            gpu,
        };
        self.cache.reload(changed, &mut load)
    }

    /// Call after the world was replaced (a scene or prefab changed, `ReloadPlan::world`):
    /// forgets the previous poses, drops the resources `world` no longer uses and preloads the
    /// new world with its first frame (ADR-0193).
    pub fn world_rebuilt(&mut self, world: &World) {
        self.poses.clear();
        self.preloaded = false;
        let environment = world.get_resource::<Environment>();
        let mut used = Used {
            effects: used_effects(world),
            sky: environment
                .as_ref()
                .and_then(|environment| environment.sky_hdri.clone()),
            probes: environment
                .as_ref()
                .and_then(|environment| environment.probes.clone()),
            style: world
                .get_resource::<Style>()
                .map(|style| style.file.clone()),
            ..Used::default()
        };
        let mut query = world.query::<&MeshRenderer>();
        for (_, renderer) in query.iter() {
            if let Some(key) = mesh_key(renderer) {
                used.meshes.insert(key);
            }
            used.materials.insert(renderer.material.clone());
        }
        self.cache.retain(&used, &mut self.assets);
    }

    /// Number of cached meshes, textures and materials (failures included).
    pub fn cached_counts(&self) -> (usize, usize, usize) {
        self.cache.counts()
    }

    /// Number of cached particle effect files (failures included).
    pub fn cached_effects(&self) -> usize {
        self.cache.effect_count()
    }
}

/// Where the mesh of a `MeshRenderer` comes from, if it names exactly one source.
fn mesh_key(renderer: &MeshRenderer) -> Option<MeshKey> {
    match (&renderer.mesh, renderer.primitive) {
        (Some(mesh), None) => Some(MeshKey::Asset(mesh.clone())),
        (None, Some(primitive)) => Some(MeshKey::Primitive(primitive)),
        _ => None,
    }
}

/// The instances of every entity with a `MeshRenderer` and a `Transform` that `keep` accepts, in
/// entity order (one per mesh part) with the entity they come from, at their poses blended by
/// `alpha` and with their highlights. The bake keeps only the entities that do not move
/// (ADR-0192).
pub(crate) fn instances(
    world: &World,
    cache: &mut GpuCache,
    load: &mut Loading<'_>,
    (poses, alpha): (&Poses, f32),
    highlights: &BTreeMap<Entity, Option<ferro_render::Highlight>>,
    issues: &mut Vec<ExtractIssue>,
    keep: &dyn Fn(Entity) -> bool,
) -> Vec<(Entity, RenderInstance)> {
    let drawn: Vec<(Entity, MeshRenderer, Transform)> = {
        let mut query = world.query::<(&MeshRenderer, &Transform)>();
        query
            .iter()
            .filter(|(entity, _)| keep(*entity))
            .map(|(entity, (renderer, transform))| (entity, renderer.clone(), *transform))
            .collect()
    };
    let mut instances = Vec::with_capacity(drawn.len());
    for (entity, renderer, transform) in drawn {
        let name = display_name(world, entity);
        let Some(key) = mesh_key(&renderer) else {
            let problem = renderer.source_problem().unwrap_or_default();
            issues.push(ExtractIssue::entity_error(
                &name,
                "MeshRenderer.mesh",
                problem.to_owned(),
            ));
            continue;
        };
        let meshes = match cache.mesh(&key, load) {
            Ok(meshes) => meshes,
            Err(failure) => {
                issues.push(
                    ExtractIssue::entity_error(&name, "MeshRenderer.mesh", failure.message)
                        .with_diagnostics(failure.diagnostics),
                );
                continue;
            }
        };
        let material = match cache.material(&renderer.material, load) {
            Ok(material) => material,
            Err(failure) => {
                issues.push(
                    ExtractIssue::entity_error(&name, "MeshRenderer.material", failure.message)
                        .with_diagnostics(failure.diagnostics),
                );
                continue;
            }
        };
        let matrix = poses.pose(entity, &transform, alpha).matrix();
        let highlight = highlight_of(world, highlights, entity);
        instances.extend(meshes.into_iter().map(|mesh| {
            let instance = RenderInstance {
                highlight,
                ..RenderInstance::new(mesh, material, matrix)
            };
            (entity, instance)
        }));
    }
    instances
}

/// The highlight of every entity with a `Highlight` component (`None` for one with a field out
/// of range, which gets an error in entity order).
fn highlights(
    world: &World,
    issues: &mut Vec<ExtractIssue>,
) -> BTreeMap<Entity, Option<ferro_render::Highlight>> {
    let mut found = BTreeMap::new();
    let mut query = world.query::<&Highlight>();
    for (entity, highlight) in query.iter() {
        let problem = highlight.issues().into_iter().next();
        if let Some(issue) = &problem {
            issues.push(ExtractIssue::entity_error(
                &display_name(world, entity),
                &format!("Highlight.{}", issue.field),
                format!(
                    "highlight field out of range: expected {}, found {}; drawn without the \
                     highlight",
                    issue.expected, issue.found
                ),
            ));
        }
        found.insert(
            entity,
            problem.is_none().then(|| convert::highlight(highlight)),
        );
    }
    found
}

/// The highlight `entity` is drawn with: that of the nearest of itself and its ancestors
/// (through `Attachment`) that has a `Highlight` component.
fn highlight_of(
    world: &World,
    highlights: &BTreeMap<Entity, Option<ferro_render::Highlight>>,
    entity: Entity,
) -> Option<ferro_render::Highlight> {
    if highlights.is_empty() {
        return None;
    }
    let mut current = entity;
    for _ in 0..MAX_ATTACHMENT_DEPTH {
        if let Some(highlight) = highlights.get(&current) {
            return *highlight;
        }
        current = world.get::<Attachment>(current)?.parent;
    }
    None
}
