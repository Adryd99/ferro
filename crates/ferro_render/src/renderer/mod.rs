//! The renderer: owns GPU resources and turns a [`RenderScene`] into a frame through the pass
//! list of ADR-0028 (shadow, depth prepass, light culling, SSAO, opaque, sky, transparent,
//! bloom, tonemap), captured offscreen (ADR-0020) or presented to a window (ADR-0026),
//! optionally with the caller's overlay (the HUD) on top (ADR-0027).

mod upload;

use crate::capture::{Capture, CaptureInfo, FrameCounters, FrameMetrics, Image};
use crate::cascades;
use crate::culling::{Frustum, Sphere};
use crate::draw::{self, FramePlan, PlannedInstance};
use crate::error::RenderError;
use crate::frame::{FrameInputs, FrameUniform};
use crate::gpu::{AdapterInfo, Gpu, catch_errors};
use crate::handle::LutHandle;
use crate::ibl::{Baker, BrdfLut, EnvironmentMaps};
use crate::indirect::{self, IndirectKey, IndirectResources};
use crate::lights::FrameLights;
use crate::lut::{GpuLut, Lut3d};
use crate::material::GpuMaterial;
use crate::mesh::GpuMesh;
use crate::overlay::FrameOutput;
use crate::passes::{self, FRAME_PASSES, FrameContext, tonemap};
use crate::pipeline::{CAPTURE_FORMAT, Layouts, Pipelines};
use crate::probes::GpuProbeGrid;
use crate::readback::map_read;
use crate::resources::FrameResources;
use crate::scene::{RenderScene, Sky};
use crate::settings::{DebugView, RenderSettings};
use crate::surface::WindowSurface;
use crate::target::{self, CaptureTarget, SceneTargets};
use crate::texture::GpuTexture;
use crate::timing::GpuTimer;
use upload::DefaultTextures;

/// A frame ready to be recorded: its draw lists, counters and the choices of its passes.
struct PreparedFrame {
    plan: FramePlan,
    visible_lights: u32,
    /// The SSAO pass computes occlusion.
    ssao: bool,
    /// Levels of the bloom chain, 0 without bloom.
    bloom_levels: u32,
    /// Environment and probes of group 3.
    indirect: IndirectKey,
    lut: Option<LutHandle>,
}

/// Owns the GPU resources of a game and renders [`RenderScene`]s with them.
#[derive(Debug)]
pub struct Renderer {
    gpu: Gpu,
    layouts: Layouts,
    pipelines: Pipelines,
    /// Material textures: trilinear, anisotropic, repeating.
    sampler: wgpu::Sampler,
    /// Environment maps, LUTs and the post chain: linear, clamped.
    linear_sampler: wgpu::Sampler,
    defaults: DefaultTextures,
    frame_uniform: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    resources: FrameResources,
    meshes: Vec<GpuMesh>,
    textures: Vec<GpuTexture>,
    /// GPU memory of the uploaded and generated textures.
    texture_bytes: u64,
    materials: Vec<GpuMaterial>,
    /// The environment bake (ADR-0102).
    baker: Baker,
    brdf_lut: BrdfLut,
    /// The procedural sky baked as an environment, and the sky it was baked from.
    sky_maps: EnvironmentMaps,
    sky_baked: Option<Sky>,
    environments: Vec<EnvironmentMaps>,
    probe_grids: Vec<GpuProbeGrid>,
    /// Bound when a scene has no probe grid.
    no_probes: GpuProbeGrid,
    luts: Vec<GpuLut>,
    /// Bound when the settings have no LUT (never sampled: the LUT strength is then 0).
    identity_lut: GpuLut,
    /// Reused between frames; taken out while a frame is being recorded.
    instance_buffer: Option<wgpu::Buffer>,
    /// Reused between captures of the same size; taken out while a capture is in flight.
    capture_target: Option<CaptureTarget>,
    /// Scene targets of window frames, reused while the window keeps its size.
    window_targets: Option<SceneTargets>,
    timer: Option<GpuTimer>,
}

impl Renderer {
    /// Creates the fixed pipelines and default resources on `gpu` and computes the BRDF LUT;
    /// the mesh and effect pipelines are created by the first frame that draws with them
    /// (ADR-0028).
    pub fn new(gpu: Gpu) -> Result<Self, RenderError> {
        let device = gpu.device().clone();
        let queue = gpu.queue().clone();
        let adapter = gpu.info().name.clone();
        catch_errors(&device, "creating the renderer", || {
            let layouts = Layouts::new(&device);
            let pipelines = Pipelines::new(&device, &layouts)?;
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("material sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                address_mode_w: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 16,
                ..Default::default()
            });
            let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("linear sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            });
            let defaults = DefaultTextures::new(&device, &queue, &adapter)?;
            let frame_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("frame uniform"),
                size: size_of::<FrameUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("frame"),
                layout: &layouts.frame,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame_uniform.as_entire_binding(),
                }],
            });
            let resources = FrameResources::new(&device, &queue, &layouts);
            let timer = GpuTimer::new(&device, &queue, FRAME_PASSES.len() as u32);
            let mut baker = Baker::new(&device)?;
            let brdf_lut = baker.bake_brdf_lut(&device, &queue)?;
            let sky_maps = EnvironmentMaps::for_sky(&device, &layouts.sky, &linear_sampler);
            let identity_lut = GpuLut::new(
                &device,
                &queue,
                &layouts.lut,
                &linear_sampler,
                "identity lut",
                &Lut3d::identity(2),
            );
            let texture_bytes = sky_maps.bytes;
            Ok(Self {
                no_probes: GpuProbeGrid::none(&device, &queue),
                gpu,
                layouts,
                pipelines,
                sampler,
                linear_sampler,
                defaults,
                frame_uniform,
                frame_bind_group,
                resources,
                meshes: Vec::new(),
                textures: Vec::new(),
                texture_bytes,
                materials: Vec::new(),
                baker,
                brdf_lut,
                sky_maps,
                sky_baked: None,
                environments: Vec::new(),
                probe_grids: Vec::new(),
                luts: Vec::new(),
                identity_lut,
                instance_buffer: None,
                capture_target: None,
                window_targets: None,
                timer,
            })
        })?
    }

    /// The GPU this renderer draws with (share its device and queue with the UI).
    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// Identity of the adapter.
    pub fn adapter_info(&self) -> &AdapterInfo {
        self.gpu.info()
    }

    /// Renders `scene` offscreen at `width` x `height` and reads the image back, with GPU pass
    /// timings when the adapter has timestamp queries.
    pub fn capture(
        &mut self,
        scene: &RenderScene,
        settings: &RenderSettings,
        width: u32,
        height: u32,
    ) -> Result<Capture, RenderError> {
        self.capture_with(scene, settings, width, height, |_| {})
    }

    /// [`Self::capture`] with `overlay` drawing on top of the finished image before it is read
    /// back: the HUD of `ferro shot` (design §6, pass 9; ADR-0027).
    ///
    /// The overlay is called once and records its passes into the frame's encoder (see
    /// [`FrameOutput`]); wgpu errors they cause are returned as [`RenderError::Gpu`] and leave
    /// the renderer usable. It returns nothing, so a caller whose drawing can fail keeps the
    /// result in a variable:
    ///
    /// ```no_run
    /// # use ferro_render::{AdapterRequest, FrameOutput, Gpu, RenderScene, RenderSettings, Renderer};
    /// # fn draw_hud(_: FrameOutput<'_>) -> Result<(), String> { Ok(()) }
    /// # let mut renderer = Renderer::new(Gpu::new(&AdapterRequest::from_env())?)?;
    /// # let (scene, settings) = (RenderScene::default(), RenderSettings::default());
    /// let mut hud = Ok(());
    /// let capture = renderer.capture_with(&scene, &settings, 960, 540, |output| {
    ///     hud = draw_hud(output);
    /// })?;
    /// if let Err(err) = hud {
    ///     eprintln!("HUD not drawn: {err}");
    /// }
    /// # Ok::<(), ferro_render::RenderError>(())
    /// ```
    pub fn capture_with(
        &mut self,
        scene: &RenderScene,
        settings: &RenderSettings,
        width: u32,
        height: u32,
        overlay: impl FnOnce(FrameOutput<'_>),
    ) -> Result<Capture, RenderError> {
        let (frame, instances) = self.prepare(scene, settings, width, height)?;
        // Cached GPU objects are taken out while the frame is in flight; after an error they
        // are recreated by the next capture.
        let device = self.gpu.device().clone();
        let mut target = match self.capture_target.take() {
            Some(target) if target.size() == (width, height) => target,
            _ => catch_errors(&device, "creating the capture targets", || {
                CaptureTarget::new(&device, &self.layouts, &self.linear_sampler, width, height)
            })?,
        };
        self.bind_indirect(&mut target.scene, frame.indirect)?;
        let tonemap_index = self
            .pipelines
            .tonemap_index(&device, &self.layouts, CAPTURE_FORMAT)?;
        let output = tonemap::Output {
            view: &target.output_view,
            format: CAPTURE_FORMAT,
            size: (width, height),
            pipeline: self.pipelines.tonemap(tonemap_index),
        };
        let timer = self.timer.as_ref();
        let ctx = self.context(&frame, settings, &target.scene, &instances, timer);
        let (submission, mut passes) = catch_errors(&device, "rendering a frame", || {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("capture"),
            });
            let passes = passes::encode_frame(&ctx, &mut encoder, &output);
            self.run_overlay(&mut encoder, &output, overlay);
            target.copy_to_readback(&mut encoder);
            if let Some(timer) = timer {
                timer.resolve(&mut encoder);
            }
            (self.gpu.queue().submit([encoder.finish()]), passes)
        })?;

        // On failure `map_read` leaves no buffer mapped: the timer stays usable and the capture
        // target is recreated by the next capture.
        let mut buffers = vec![("capture image", &target.readback)];
        buffers.extend(timer.map(|timer| ("pass timestamps", timer.readback())));
        map_read(&device, submission, &buffers)?;
        let pixels = target.read_mapped_pixels();
        let timings = match timer {
            Some(timer) => timer.read_mapped().map(Some),
            None => Ok(None),
        };
        let (pixels, timings) = (pixels?, timings?);
        for (pass, gpu_ms) in passes.iter_mut().zip(timings.into_iter().flatten()) {
            pass.gpu_ms = Some(gpu_ms);
        }
        let counters = self.counters(&frame, target.bytes());
        self.capture_target = Some(target);
        self.instance_buffer = Some(instances);

        let image = Image::from_rgba8(width, height, pixels)
            .ok_or_else(|| RenderError::Readback("the image has an unexpected size".to_owned()))?;
        Ok(Capture {
            image,
            info: CaptureInfo {
                width,
                height,
                tick: None,
                camera: scene.camera,
                settings: settings.clone(),
                adapter: self.gpu.info().clone(),
                gpu_features: self.gpu.features(),
                metrics: FrameMetrics::from_passes(counters, passes),
            },
        })
    }

    /// Renders `scene` into the next texture of `surface` and presents it (ADR-0026).
    ///
    /// Returns the frame's counters (without GPU timings, which would block every frame), or
    /// `None` if the surface had no texture to draw into (window occluded, minimized, or a
    /// timeout): try again with the next frame. [`RenderError::SurfaceLost`] means the caller
    /// must drop `surface` and create a new one.
    pub fn render_to_surface(
        &mut self,
        surface: &WindowSurface<'_>,
        scene: &RenderScene,
        settings: &RenderSettings,
    ) -> Result<Option<FrameMetrics>, RenderError> {
        self.render_to_surface_with(surface, scene, settings, |_| {})
    }

    /// [`Self::render_to_surface`] with `overlay` drawing on top of the finished frame before it
    /// is presented: the HUD (design §6, pass 9; ADR-0027). The overlay works as in
    /// [`Self::capture_with`] and is not called when the frame is skipped (`Ok(None)`).
    pub fn render_to_surface_with(
        &mut self,
        surface: &WindowSurface<'_>,
        scene: &RenderScene,
        settings: &RenderSettings,
        overlay: impl FnOnce(FrameOutput<'_>),
    ) -> Result<Option<FrameMetrics>, RenderError> {
        let device = self.gpu.device().clone();
        let tonemap_index =
            self.pipelines
                .tonemap_index(&device, &self.layouts, surface.format())?;
        let Some(acquired) = surface.acquire(&device)? else {
            return Ok(None);
        };
        let size = acquired.texture.texture.size();
        let (width, height) = (size.width, size.height);
        let (frame, instances) = self.prepare(scene, settings, width, height)?;
        let mut targets = match self.window_targets.take() {
            Some(targets) if (targets.width, targets.height) == (width, height) => targets,
            _ => catch_errors(&device, "creating the window targets", || {
                SceneTargets::new(&device, &self.layouts, &self.linear_sampler, width, height)
            })?,
        };
        self.bind_indirect(&mut targets, frame.indirect)?;

        let ctx = self.context(&frame, settings, &targets, &instances, None);
        let passes = catch_errors(&device, "presenting a frame", || {
            let view = acquired
                .texture
                .texture
                .create_view(&wgpu::TextureViewDescriptor {
                    label: Some("window frame"),
                    format: Some(surface.format()),
                    ..Default::default()
                });
            let output = tonemap::Output {
                view: &view,
                format: surface.format(),
                size: (width, height),
                pipeline: self.pipelines.tonemap(tonemap_index),
            };
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("window frame"),
            });
            let passes = passes::encode_frame(&ctx, &mut encoder, &output);
            self.run_overlay(&mut encoder, &output, overlay);
            self.gpu.queue().submit([encoder.finish()]);
            self.gpu.queue().present(acquired.texture);
            passes
        })?;
        if acquired.suboptimal {
            surface.configure(&device)?;
        }
        let counters = self.counters(&frame, targets.bytes());
        self.window_targets = Some(targets);
        self.instance_buffer = Some(instances);
        Ok(Some(FrameMetrics::from_passes(counters, passes)))
    }

    /// The environment maps of `frame`: the scene's environment or the procedural sky.
    fn environment_maps(&self, key: IndirectKey) -> &EnvironmentMaps {
        key.environment
            .and_then(|handle| self.environments.get(handle.slot()))
            .unwrap_or(&self.sky_maps)
    }

    /// Makes group 3 of `targets` bind the environment and probes of `key` (ADR-0102).
    fn bind_indirect(
        &self,
        targets: &mut SceneTargets,
        key: IndirectKey,
    ) -> Result<(), RenderError> {
        if targets
            .indirect
            .as_ref()
            .is_some_and(|(bound, _)| *bound == key)
        {
            return Ok(());
        }
        let probes = key
            .probes
            .and_then(|handle| self.probe_grids.get(handle.slot()))
            .unwrap_or(&self.no_probes);
        let device = self.gpu.device();
        let group = catch_errors(device, "binding the indirect light", || {
            indirect::bind_group(
                device,
                &self.layouts.indirect,
                &IndirectResources {
                    ao: &targets.ssao.result_view,
                    maps: self.environment_maps(key),
                    brdf_lut: &self.brdf_lut.view,
                    sampler: &self.linear_sampler,
                    probes,
                },
            )
        })?;
        targets.indirect = Some((key, group));
        Ok(())
    }

    /// The passes' view of the renderer for one frame; `targets` has its group 3 bound.
    fn context<'a>(
        &'a self,
        frame: &'a PreparedFrame,
        settings: &RenderSettings,
        targets: &'a SceneTargets,
        instances: &'a wgpu::Buffer,
        timer: Option<&'a GpuTimer>,
    ) -> FrameContext<'a> {
        let lut = frame
            .lut
            .and_then(|handle| self.luts.get(handle.slot()))
            .unwrap_or(&self.identity_lut);
        let indirect_group = targets
            .indirect
            .as_ref()
            .map(|(_, group)| group)
            .expect("bind_indirect runs before every frame is recorded");
        FrameContext {
            plan: &frame.plan,
            view: settings.debug_view,
            ssao: frame.ssao,
            bloom_levels: frame.bloom_levels,
            meshes: &self.meshes,
            materials: &self.materials,
            pipelines: &self.pipelines,
            resources: &self.resources,
            frame_group: &self.frame_bind_group,
            indirect_group,
            sky_group: &self.environment_maps(frame.indirect).sky_group,
            lut_group: &lut.bind_group,
            instances,
            targets,
            timer,
        }
    }

    /// Frame counters besides the passes', with `target_bytes` of scene and output targets.
    fn counters(&self, frame: &PreparedFrame, target_bytes: u64) -> FrameCounters {
        FrameCounters {
            instances: frame.plan.drawn(),
            culled_instances: frame.plan.culled,
            visible_lights: frame.visible_lights,
            texture_bytes: self.texture_bytes,
            target_bytes: target_bytes + self.resources.shadow_map.bytes(),
        }
    }

    /// Validates the frame's input, plans its draw lists (culling, cascades, lights), creates
    /// the pipelines it needs, bakes the procedural sky if it changed and uploads the frame's
    /// data. Returns the plan and the instance buffer.
    fn prepare(
        &mut self,
        scene: &RenderScene,
        settings: &RenderSettings,
        width: u32,
        height: u32,
    ) -> Result<(PreparedFrame, wgpu::Buffer), RenderError> {
        let max = self.gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(RenderError::InvalidSize { width, height, max });
        }
        scene.validate()?;
        settings.validate()?;
        self.check_handles(scene, settings)?;

        let aspect = width as f32 / height as f32;
        let info: Vec<PlannedInstance> = scene
            .instances
            .iter()
            .map(|instance| PlannedInstance {
                model: self.materials[instance.material.slot()].desc.model,
                bounds: self.meshes[instance.mesh.slot()]
                    .bounds
                    .transformed(&instance.transform),
            })
            .collect();
        let casters: Vec<Sphere> = info.iter().map(|instance| instance.bounds).collect();
        let camera = &scene.camera;
        let cascades = cascades::build(
            camera,
            aspect,
            scene.sun.direction,
            &settings.shadows,
            &casters,
        );
        let frustum = Frustum::from_view_projection(&camera.view_projection(aspect));
        let plan = draw::plan(
            &scene.instances,
            &info,
            &frustum,
            camera.transform.translation,
            &cascades,
        );
        let lights = FrameLights::new(&scene.lights, &camera.view_matrix(), |bounds| {
            frustum.intersects(bounds)
        });

        let view = settings.debug_view;
        let ssao = settings.ssao.is_enabled() && view.uses_ssao();
        let bloom_levels = if view == DebugView::Final && settings.bloom.is_enabled() {
            target::bloom_levels((width, height))
        } else {
            0
        };
        let device = self.gpu.device().clone();
        for key in passes::required_pipelines(&plan, view) {
            self.pipelines.ensure(&device, &self.layouts, key)?;
        }
        for key in passes::required_effects(ssao, bloom_levels) {
            self.pipelines.ensure_effect(&device, &self.layouts, key)?;
        }
        let (resolution, layers) = match u32::try_from(cascades.len()) {
            Ok(layers) if layers > 0 => (settings.shadows.resolution, layers),
            _ => (1, 1),
        };
        catch_errors(&device, "creating the shadow map", || {
            self.resources
                .ensure_shadow_map(&device, &self.layouts, resolution, layers);
        })?;
        if scene.environment.is_none() && self.sky_baked != Some(scene.sky) {
            self.bake_sky(&scene.sky)?;
        }

        let queue = self.gpu.queue();
        self.resources.lights.write(queue, &lights);
        let inputs = FrameInputs {
            width,
            height,
            cascades: &cascades,
            light_count: lights.count(),
            probes: scene.probes.is_some(),
            ssao,
            bloom_levels,
        };
        queue.write_buffer(
            &self.frame_uniform,
            0,
            bytemuck::bytes_of(&FrameUniform::new(scene, settings, inputs)),
        );
        let instances = self.upload_instances(&plan)?;
        Ok((
            PreparedFrame {
                plan,
                visible_lights: lights.count(),
                ssao,
                bloom_levels,
                indirect: IndirectKey {
                    environment: scene.environment.map(|environment| environment.map),
                    probes: scene.probes,
                },
                lut: settings.lut,
            },
            instances,
        ))
    }

    /// Bakes the procedural `sky` into the fallback environment maps (ADR-0102).
    fn bake_sky(&mut self, sky: &Sky) -> Result<(), RenderError> {
        let device = self.gpu.device().clone();
        let queue = self.gpu.queue().clone();
        catch_errors(&device, "baking the procedural sky", || {
            self.baker
                .bake_sky(&device, &queue, &self.linear_sampler, sky, &self.sky_maps)
        })??;
        self.sky_baked = Some(*sky);
        Ok(())
    }

    /// Writes the frame's instance data into the (possibly grown) instance buffer.
    fn upload_instances(&mut self, plan: &FramePlan) -> Result<wgpu::Buffer, RenderError> {
        let bytes: &[u8] = bytemuck::cast_slice(&plan.instances);
        let needed = (bytes.len() as u64).max(wgpu::COPY_BUFFER_ALIGNMENT);
        let device = self.gpu.device();
        let cached = self
            .instance_buffer
            .take()
            .filter(|buffer| buffer.size() >= needed);
        let buffer = match cached {
            Some(buffer) => buffer,
            None => catch_errors(device, "growing the instance buffer", || {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instances"),
                    size: needed.next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })?,
        };
        if !bytes.is_empty() {
            self.gpu.queue().write_buffer(&buffer, 0, bytes);
        }
        Ok(buffer)
    }

    /// Hands the finished frame to the caller's `overlay`, right after the tonemap pass and
    /// before anything else is recorded (design §6, pass 9).
    fn run_overlay(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &tonemap::Output<'_>,
        overlay: impl FnOnce(FrameOutput<'_>),
    ) {
        overlay(FrameOutput {
            device: self.gpu.device(),
            queue: self.gpu.queue(),
            encoder,
            view: output.view,
            format: output.format,
            size: output.size,
        });
    }

    /// Fails if the scene or the settings reference a resource this renderer does not have.
    fn check_handles(
        &self,
        scene: &RenderScene,
        settings: &RenderSettings,
    ) -> Result<(), RenderError> {
        let unknown =
            |field: String, kind: &str, handle: u32, loaded: usize| RenderError::InvalidScene {
                field,
                expected: format!("a {kind} handle below {loaded}"),
                found: handle.to_string(),
            };
        for (index, instance) in scene.instances.iter().enumerate() {
            let checks = [
                ("mesh", instance.mesh.index(), self.meshes.len()),
                ("material", instance.material.index(), self.materials.len()),
            ];
            for (kind, handle, loaded) in checks {
                if handle as usize >= loaded {
                    return Err(unknown(
                        format!("instances[{index}].{kind}"),
                        kind,
                        handle,
                        loaded,
                    ));
                }
            }
        }
        if let Some(environment) = &scene.environment {
            let (handle, loaded) = (environment.map.index(), self.environments.len());
            if handle as usize >= loaded {
                return Err(unknown(
                    "environment.map".to_owned(),
                    "environment",
                    handle,
                    loaded,
                ));
            }
        }
        if let Some(probes) = scene.probes {
            let (handle, loaded) = (probes.index(), self.probe_grids.len());
            if handle as usize >= loaded {
                return Err(unknown("probes".to_owned(), "probe grid", handle, loaded));
            }
        }
        if let Some(lut) = settings.lut
            && lut.slot() >= self.luts.len()
        {
            return Err(RenderError::InvalidSettings {
                field: "lut",
                expected: format!("a LUT handle below {}", self.luts.len()),
                found: lut.index().to_string(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::math::{Mat4, Vec3};

    use super::Renderer;
    use crate::capture::Capture;
    use crate::gpu::Gpu;
    use crate::material::{MaterialDesc, MaterialModel};
    use crate::readback::map_read;
    use crate::scene::{Camera, RenderInstance, RenderScene};
    use crate::settings::RenderSettings;
    use crate::surface::WindowSurface;
    use crate::{procedural, test_support};

    /// The texels of a single-sample `size` x `size` texture, `texel` bytes each, read back.
    fn read_texture(
        renderer: &Renderer,
        texture: &wgpu::Texture,
        size: u32,
        texel: u32,
        aspect: wgpu::TextureAspect,
    ) -> Vec<u8> {
        let (device, queue) = (renderer.gpu.device(), renderer.gpu.queue());
        let row = (size * texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test readback"),
            size: u64::from(row * size),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(size),
                },
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        let submission = queue.submit([encoder.finish()]);
        map_read(device, submission, &[("test readback", &buffer)]).expect("readback");
        let data = buffer.get_mapped_range(..).expect("mapped");
        let texels = data
            .chunks_exact(row as usize)
            .flat_map(|chunk| &chunk[..(size * texel) as usize])
            .copied()
            .collect();
        drop(data);
        buffer.unmap();
        texels
    }

    /// An IEEE half-precision float as f32 (normal numbers and zero are enough here).
    fn half(bits: u16) -> f32 {
        let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
        let exponent = i32::from((bits >> 10) & 0x1f);
        let mantissa = f32::from(bits & 0x3ff) / 1024.0;
        if exponent == 0 {
            sign * mantissa * 2f32.powi(-14)
        } else {
            sign * (1.0 + mantissa) * 2f32.powi(exponent - 15)
        }
    }

    #[test]
    fn depth_prepass_writes_depth_and_vertex_normals() {
        let Some(gpu) = test_support::gpu() else {
            return;
        };
        let mut renderer = Renderer::new(gpu).expect("renderer");
        let cube = renderer
            .add_mesh("test/cube", &procedural::cube(1.0))
            .expect("mesh");
        let solid = renderer
            .add_material("test/solid", &MaterialDesc::default())
            .expect("material");
        let glass = renderer
            .add_material(
                "test/glass",
                &MaterialDesc::solid(MaterialModel::Transparent, [0.5; 3]),
            )
            .expect("material");
        let size = 64;
        let mut scene = RenderScene {
            camera: Camera::look_at(Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO),
            instances: vec![RenderInstance::new(cube, solid, Mat4::IDENTITY)],
            ..RenderScene::default()
        };
        renderer
            .capture(&scene, &RenderSettings::default(), size, size)
            .expect("capture");
        let target = renderer
            .capture_target
            .as_ref()
            .expect("kept for the next capture");
        let (depth, normals) = &target.scene.prepass_textures;
        let normals = read_texture(&renderer, normals, size, 8, wgpu::TextureAspect::All);
        let depth = read_texture(&renderer, depth, size, 4, wgpu::TextureAspect::DepthOnly);
        let texel = |x: u32, y: u32| {
            let i = ((y * size + x) * 8) as usize;
            [0, 1, 2, 3].map(|c| {
                half(u16::from_le_bytes([
                    normals[i + c * 2],
                    normals[i + c * 2 + 1],
                ]))
            })
        };
        let depth_at = |x: u32, y: u32| {
            let i = ((y * size + x) * 4) as usize;
            f32::from_le_bytes([depth[i], depth[i + 1], depth[i + 2], depth[i + 3]])
        };
        // The front face (+Z) at the center, nothing in the corner.
        assert_eq!(texel(size / 2, size / 2), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(texel(1, 1), [0.0; 4]);
        // Reverse-Z depth of the face 2.5 m away, and the far plane in the corner.
        let clip = scene.camera.view_projection(1.0) * Vec3::new(0.0, 0.0, 0.5).extend(1.0);
        let expected = clip.z / clip.w;
        assert!(
            (depth_at(size / 2, size / 2) - expected).abs() < 1e-5,
            "{expected}"
        );
        assert_eq!(depth_at(1, 1), 0.0);

        // Transparent surfaces stay out of the prepass.
        scene.instances[0].material = glass;
        renderer
            .capture(&scene, &RenderSettings::default(), size, size)
            .expect("capture");
        let target = renderer.capture_target.as_ref().expect("kept");
        let normals = read_texture(
            &renderer,
            &target.scene.prepass_textures.1,
            size,
            8,
            wgpu::TextureAspect::All,
        );
        assert!(normals.iter().all(|&byte| byte == 0), "nothing drawn");
    }

    fn assert_send<T: Send>() {}

    #[test]
    fn renderer_and_frames_can_move_to_another_thread() {
        assert_send::<Renderer>();
        assert_send::<Gpu>();
        assert_send::<Capture>();
        assert_send::<WindowSurface<'static>>();
    }
}
