//! The extract (ADR-0110): turns the world into the renderer's [`RenderScene`] every frame,
//! with the camera, the instances of every `MeshRenderer`, the environment's lights, the local
//! lights and the poses interpolated between two ticks. It reads the world and never writes it.

use std::collections::BTreeSet;

use ferro_assets::AssetDb;
use ferro_core::math::{Mat4, Quat};
use ferro_core::{AssetPath, ContentRoot, Transform};
use ferro_ecs::{Entity, World};
use ferro_render::{MaterialHandle, MeshHandle, RenderError, RenderInstance, RenderScene};
use ferro_scene::{Camera, Environment, MeshRenderer, PointLight, SpotLight, Style};

use crate::render::backend::RenderBackend;
use crate::render::cache::{GpuCache, Loading, MeshKey, ReloadReport};
use crate::render::camera::{CameraChoice, display_name, select_camera};
use crate::render::convert::{self, LightDesc};
use crate::render::error::{ExtractError, ExtractIssue};
use crate::render::poses::Poses;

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
    /// What the renderer draws.
    pub scene: RenderScene,
    /// The camera entity.
    pub camera: Entity,
    /// Its name (or handle, if unnamed).
    pub camera_name: String,
    /// The point and spot lights in entity order (drawn from M4 on).
    pub lights: Vec<LightDesc>,
    /// Problems of single entities and resources: entities with errors are not drawn.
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
/// is replaced.
#[derive(Debug)]
pub struct RenderExtract {
    content: ContentRoot,
    assets: AssetDb,
    cache: GpuCache,
    poses: Poses,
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
        }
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
    /// first time. Fails only without a usable camera; entities with problems are left out and
    /// listed in [`RenderFrame::issues`].
    pub fn extract(
        &mut self,
        world: &World,
        gpu: &mut dyn RenderBackend,
        request: &FrameRequest,
    ) -> Result<RenderFrame, ExtractError> {
        let camera = select_camera(world, &request.camera)?;
        let camera_name = display_name(world, camera);
        let view = self.camera(world, camera, &camera_name, request)?;
        let mut issues = Vec::new();
        let instances = self.instances(world, gpu, request.alpha, &mut issues);
        let lights = self.lights(world, request.alpha, &mut issues);
        let (sun, ambient) = environment(world, &mut issues);
        if let Some(style) = world.get_resource::<Style>() {
            issues.push(ExtractIssue::resource_warning(
                "Style.file",
                format!(
                    "the style `{}` is not applied: style files arrive with the M4 renderer \
                     (ADR-0105)",
                    style.file
                ),
            ));
        }
        if !lights.is_empty() {
            issues.push(ExtractIssue::resource_warning(
                "PointLight|SpotLight",
                format!(
                    "{} local light(s) are extracted but not drawn: local lights arrive with the \
                     M4 renderer (ADR-0100)",
                    lights.len()
                ),
            ));
        }
        Ok(RenderFrame {
            scene: RenderScene {
                camera: view,
                sun,
                ambient,
                instances,
                ..RenderScene::default()
            },
            camera,
            camera_name,
            lights,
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

    /// The instances of every entity with a `MeshRenderer` and a `Transform`, in entity order
    /// (one per mesh part).
    fn instances(
        &mut self,
        world: &World,
        gpu: &mut dyn RenderBackend,
        alpha: f32,
        issues: &mut Vec<ExtractIssue>,
    ) -> Vec<RenderInstance> {
        let drawn: Vec<(Entity, MeshRenderer, Transform)> = {
            let mut query = world.query::<(&MeshRenderer, &Transform)>();
            query
                .iter()
                .map(|(entity, (renderer, transform))| (entity, renderer.clone(), *transform))
                .collect()
        };
        let mut load = Loading {
            content: &self.content,
            assets: &mut self.assets,
            gpu,
        };
        let mut instances = Vec::with_capacity(drawn.len());
        for (entity, renderer, transform) in drawn {
            let name = display_name(world, entity);
            let key = match (&renderer.mesh, renderer.primitive) {
                (Some(_), Some(_)) | (None, None) => {
                    let problem = renderer.source_problem().unwrap_or_default();
                    issues.push(ExtractIssue::entity_error(
                        &name,
                        "MeshRenderer.mesh",
                        problem.to_owned(),
                    ));
                    continue;
                }
                (Some(mesh), None) => MeshKey::Asset(mesh.clone()),
                (None, Some(primitive)) => MeshKey::Primitive(primitive),
            };
            let meshes = match self.cache.mesh(&key, &mut load) {
                Ok(meshes) => meshes,
                Err(failure) => {
                    issues.push(
                        ExtractIssue::entity_error(&name, "MeshRenderer.mesh", failure.message)
                            .with_diagnostics(failure.diagnostics),
                    );
                    continue;
                }
            };
            let material = match self.cache.material(&renderer.material, &mut load) {
                Ok(material) => material,
                Err(failure) => {
                    issues.push(
                        ExtractIssue::entity_error(&name, "MeshRenderer.material", failure.message)
                            .with_diagnostics(failure.diagnostics),
                    );
                    continue;
                }
            };
            let matrix = self.poses.pose(entity, &transform, alpha).matrix();
            instances.extend(
                meshes
                    .into_iter()
                    .map(|mesh| instance(mesh, material, matrix)),
            );
        }
        instances
    }

    /// The point and spot lights in entity order, at their interpolated poses; the issues of
    /// lights out of range are appended to `issues` in entity order too.
    fn lights(&self, world: &World, alpha: f32, issues: &mut Vec<ExtractIssue>) -> Vec<LightDesc> {
        let mut found: Vec<(Entity, LightDesc)> = Vec::new();
        let mut problems: Vec<(Entity, ExtractIssue)> = Vec::new();
        {
            let mut points = world.query::<(&PointLight, &Transform)>();
            for (entity, (light, transform)) in points.iter() {
                match light.issues().into_iter().next() {
                    Some(issue) => {
                        problems.push((entity, light_issue(world, entity, "PointLight", &issue)));
                    }
                    None => {
                        let pose = self.poses.pose(entity, transform, alpha);
                        found.push((entity, LightDesc::point(light, &pose)));
                    }
                }
            }
        }
        {
            let mut spots = world.query::<(&SpotLight, &Transform)>();
            for (entity, (light, transform)) in spots.iter() {
                match light.issues().into_iter().next() {
                    Some(issue) => {
                        problems.push((entity, light_issue(world, entity, "SpotLight", &issue)));
                    }
                    None => {
                        let pose = self.poses.pose(entity, transform, alpha);
                        found.push((entity, LightDesc::spot(light, &pose)));
                    }
                }
            }
        }
        // Points before spots for the same entity: both sorts are stable.
        problems.sort_by_key(|(entity, _)| *entity);
        issues.extend(problems.into_iter().map(|(_, issue)| issue));
        found.sort_by_key(|(entity, _)| *entity);
        found.into_iter().map(|(_, light)| light).collect()
    }

    /// Rebuilds the renderer's resources of the changed files (`ReloadPlan::renderer`,
    /// ADR-0098): materials in place, textures and meshes uploaded again; a file that no longer
    /// loads keeps its last good version.
    pub fn reload(&mut self, changed: &[AssetPath], gpu: &mut dyn RenderBackend) -> ReloadReport {
        let mut load = Loading {
            content: &self.content,
            assets: &mut self.assets,
            gpu,
        };
        self.cache.reload(changed, &mut load)
    }

    /// Call after the world was replaced (a scene or prefab changed, `ReloadPlan::world`):
    /// forgets the previous poses and drops the resources `world` no longer uses.
    pub fn world_rebuilt(&mut self, world: &World) {
        self.poses.clear();
        let mut meshes = BTreeSet::new();
        let mut materials = BTreeSet::new();
        let mut query = world.query::<&MeshRenderer>();
        for (_, renderer) in query.iter() {
            match (&renderer.mesh, renderer.primitive) {
                (Some(mesh), None) => {
                    meshes.insert(MeshKey::Asset(mesh.clone()));
                }
                (None, Some(primitive)) => {
                    meshes.insert(MeshKey::Primitive(primitive));
                }
                _ => {}
            }
            materials.insert(renderer.material.clone());
        }
        self.cache.retain(&meshes, &materials, &mut self.assets);
    }

    /// Number of cached meshes, textures and materials (failures included).
    pub fn cached_counts(&self) -> (usize, usize, usize) {
        self.cache.counts()
    }
}

/// One drawn mesh part: the one place where instances are built (M4 adds the highlight).
fn instance(mesh: MeshHandle, material: MaterialHandle, transform: Mat4) -> RenderInstance {
    RenderInstance {
        mesh,
        material,
        transform,
    }
}

/// The issue of a light field out of range.
fn light_issue(
    world: &World,
    entity: Entity,
    component: &str,
    issue: &ferro_scene::FieldIssue,
) -> ExtractIssue {
    ExtractIssue::entity_error(
        &display_name(world, entity),
        &format!("{component}.{}", issue.field),
        format!(
            "light field out of range: expected {}, found {}",
            issue.expected, issue.found
        ),
    )
}

/// The sun and ambient light of the world's `Environment` (the default one without it), with
/// warnings for what the renderer does not draw yet.
fn environment(
    world: &World,
    issues: &mut Vec<ExtractIssue>,
) -> (ferro_render::Sun, ferro_render::Ambient) {
    let environment = world
        .get_resource::<Environment>()
        .map(|environment| environment.clone())
        .unwrap_or_default();
    if let Some(sky) = &environment.sky_hdri {
        issues.push(ExtractIssue::resource_warning(
            "Environment.sky_hdri",
            format!(
                "the sky image `{sky}` is not drawn: image-based lighting arrives with the M4 \
                 renderer (ADR-0102); the procedural sky is drawn instead"
            ),
        ));
    }
    if let Some(probes) = &environment.probes {
        issues.push(ExtractIssue::resource_warning(
            "Environment.probes",
            format!(
                "the light probes `{probes}` are not used: probes arrive with the M4 renderer \
                 (ADR-0102)"
            ),
        ));
    }
    (convert::sun(&environment), convert::ambient(&environment))
}
