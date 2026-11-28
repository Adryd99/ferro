//! The renderer: owns GPU resources and turns a [`RenderScene`] into a frame (opaque, sky and
//! tonemap passes, ADR-0024), captured offscreen (ADR-0020) or presented to a window
//! (ADR-0026), optionally with the caller's overlay (the HUD) on top (ADR-0027).

use std::collections::BTreeMap;

use ferro_assets::{MeshData, TextureData, TextureFormat};

use crate::capture::{Capture, CaptureInfo, FrameMetrics, Image, PassMetrics};
use crate::error::RenderError;
use crate::frame::{Batch, FramePlan, FrameUniform, PipelineKey, plan};
use crate::gpu::{AdapterInfo, Gpu, catch_errors};
use crate::handle::{MaterialHandle, MeshHandle, TextureHandle};
use crate::material::{GpuMaterial, MaterialDesc, MaterialError, MaterialModel, TextureSlot};
use crate::mesh::{self, GpuMesh};
use crate::overlay::FrameOutput;
use crate::pipeline::{self, CAPTURE_FORMAT, DEPTH_CLEAR, Layouts};
use crate::readback::map_read;
use crate::scene::RenderScene;
use crate::settings::RenderSettings;
use crate::shader::{self, ShaderProgram};
use crate::surface::WindowSurface;
use crate::target::{CaptureTarget, SceneTargets};
use crate::texture::{self, GpuTexture};
use crate::timing::GpuTimer;

/// Passes of a frame, in order (ADR-0024; M4 adds shadow, depth prepass, SSAO, transparent and
/// the rest of the post chain).
const PASSES: [&str; 3] = ["opaque", "sky", "tonemap"];
/// Position of each pass in [`PASSES`], which is also its timestamp slot.
const OPAQUE: usize = 0;
const SKY: usize = 1;
const TONEMAP: usize = 2;

/// The shader program drawing `model`.
fn program_for(model: MaterialModel) -> &'static ShaderProgram {
    match model {
        MaterialModel::StandardPbr => &ShaderProgram::FORWARD_STANDARD,
        MaterialModel::Unlit => &ShaderProgram::FORWARD_UNLIT,
    }
}

/// Counters of pass `index` before its GPU time is known.
fn pass_counters(index: usize, draw_calls: u32, triangles: u64) -> PassMetrics {
    PassMetrics {
        name: PASSES[index].to_owned(),
        draw_calls,
        triangles,
        gpu_ms: None,
    }
}

/// The image a frame ends in: a capture texture or a window's surface texture.
struct Output<'a> {
    view: &'a wgpu::TextureView,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    /// The tonemap pipeline writing into `format`.
    tonemap: &'a wgpu::RenderPipeline,
}

/// Textures bound to material slots left empty.
#[derive(Debug)]
struct DefaultTextures {
    albedo: GpuTexture,
    normal: GpuTexture,
    orm: GpuTexture,
}

impl DefaultTextures {
    /// White albedo, flat normal (128, 128, 255), white ORM.
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, adapter: &str) -> Result<Self, RenderError> {
        let solid = |label: &str, format, rgba| {
            texture::upload(device, queue, adapter, label, &texture::solid(format, rgba)).map_err(
                |source| RenderError::Texture {
                    label: label.to_owned(),
                    source,
                },
            )
        };
        Ok(Self {
            albedo: solid("default albedo", TextureFormat::Rgba8UnormSrgb, [255; 4])?,
            normal: solid(
                "default normal",
                TextureFormat::Rgba8Unorm,
                [128, 128, 255, 255],
            )?,
            orm: solid("default orm", TextureFormat::Rgba8Unorm, [255; 4])?,
        })
    }
}

/// Pipelines of the frame passes.
#[derive(Debug)]
struct Pipelines {
    /// One per (material model, mirrored) pair.
    forward: BTreeMap<PipelineKey, wgpu::RenderPipeline>,
    sky: wgpu::RenderPipeline,
    tonemap_module: wgpu::ShaderModule,
    /// Tonemap pipelines by output format, created on first use.
    tonemap: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
}

impl Pipelines {
    fn new(device: &wgpu::Device, layouts: &Layouts) -> Result<Self, RenderError> {
        let mut modules = BTreeMap::new();
        let mut forward = BTreeMap::new();
        for model in [MaterialModel::StandardPbr, MaterialModel::Unlit] {
            let program = program_for(model);
            if !modules.contains_key(program.file) {
                modules.insert(program.file, shader::create_module(device, program.file)?);
            }
            let module = &modules[program.file];
            for mirrored in [false, true] {
                let pipeline =
                    pipeline::forward_pipeline(device, layouts, module, program, mirrored);
                forward.insert(PipelineKey { model, mirrored }, pipeline);
            }
        }
        let sky_module = shader::create_module(device, ShaderProgram::SKY.file)?;
        let tonemap_module = shader::create_module(device, ShaderProgram::TONEMAP.file)?;
        let capture_tonemap =
            pipeline::tonemap_pipeline(device, layouts, &tonemap_module, CAPTURE_FORMAT);
        Ok(Self {
            forward,
            sky: pipeline::sky_pipeline(device, layouts, &sky_module),
            tonemap_module,
            tonemap: vec![(CAPTURE_FORMAT, capture_tonemap)],
        })
    }
}

/// Owns the GPU resources of a game and renders [`RenderScene`]s with them.
#[derive(Debug)]
pub struct Renderer {
    gpu: Gpu,
    layouts: Layouts,
    pipelines: Pipelines,
    sampler: wgpu::Sampler,
    defaults: DefaultTextures,
    frame_uniform: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    meshes: Vec<GpuMesh>,
    textures: Vec<GpuTexture>,
    materials: Vec<GpuMaterial>,
    /// Reused between frames; taken out while a frame is being recorded.
    instance_buffer: Option<wgpu::Buffer>,
    /// Reused between captures of the same size; taken out while a capture is in flight.
    capture_target: Option<CaptureTarget>,
    /// Scene targets of window frames, reused while the window keeps its size.
    window_targets: Option<SceneTargets>,
    timer: Option<GpuTimer>,
}

impl Renderer {
    /// Creates pipelines and default resources on `gpu`.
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
            let timer = GpuTimer::new(&device, &queue, PASSES.len() as u32);
            Ok(Self {
                gpu,
                layouts,
                pipelines,
                sampler,
                defaults,
                frame_uniform,
                frame_bind_group,
                meshes: Vec::new(),
                textures: Vec::new(),
                materials: Vec::new(),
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

    /// Uploads `mesh`; tangents are generated if it has none (ADR-0021). `label` (usually the
    /// asset path) names the mesh in errors and GPU debuggers.
    pub fn add_mesh(&mut self, label: &str, mesh: &MeshData) -> Result<MeshHandle, RenderError> {
        let handle = MeshHandle::new(next_index("mesh", self.meshes.len())?);
        let device = self.gpu.device();
        let uploaded = catch_errors(device, "uploading a mesh", || {
            mesh::upload(device, label, mesh)
        })?
        .map_err(|source| RenderError::Mesh {
            label: label.to_owned(),
            source,
        })?;
        self.meshes.push(uploaded);
        Ok(handle)
    }

    /// Uploads `texture` with all its mip levels and layers. BC formats need an adapter with
    /// `TEXTURE_COMPRESSION_BC` and fail with a clear error otherwise.
    pub fn add_texture(
        &mut self,
        label: &str,
        texture: &TextureData,
    ) -> Result<TextureHandle, RenderError> {
        let handle = TextureHandle::new(next_index("texture", self.textures.len())?);
        let (device, queue) = (self.gpu.device(), self.gpu.queue());
        let adapter = &self.gpu.info().name;
        let uploaded = catch_errors(device, "uploading a texture", || {
            texture::upload(device, queue, adapter, label, texture)
        })?
        .map_err(|source| RenderError::Texture {
            label: label.to_owned(),
            source,
        })?;
        self.textures.push(uploaded);
        Ok(handle)
    }

    /// Creates a material. Textures must exist and match their slot (sRGB albedo, linear
    /// normal and ORM maps).
    pub fn add_material(
        &mut self,
        label: &str,
        desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        let handle = MaterialHandle::new(next_index("material", self.materials.len())?);
        let material = self.build_material(label, desc)?;
        self.materials.push(material);
        Ok(handle)
    }

    /// Replaces material `handle` with `desc` (hot reload): instances keep the handle.
    pub fn update_material(
        &mut self,
        handle: MaterialHandle,
        desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        let Some(current) = self.materials.get(handle.slot()) else {
            return Err(RenderError::UnknownHandle {
                kind: "material",
                index: handle.index(),
                loaded: self.materials.len(),
            });
        };
        let label = current.label.clone();
        let material = self.build_material(&label, desc)?;
        self.materials[handle.slot()] = material;
        Ok(())
    }

    /// The description material `handle` was created from.
    pub fn material(&self, handle: MaterialHandle) -> Option<&MaterialDesc> {
        self.materials.get(handle.slot()).map(|m| &m.desc)
    }

    /// Number of triangles of mesh `handle`.
    pub fn mesh_triangles(&self, handle: MeshHandle) -> Option<u32> {
        self.meshes.get(handle.slot()).map(|m| m.triangle_count)
    }

    fn build_material(&self, label: &str, desc: &MaterialDesc) -> Result<GpuMaterial, RenderError> {
        let material_error = |source| RenderError::Material {
            label: label.to_owned(),
            source,
        };
        desc.validate().map_err(material_error)?;
        let slots = [
            (TextureSlot::Albedo, desc.albedo, &self.defaults.albedo),
            (TextureSlot::Normal, desc.normal, &self.defaults.normal),
            (TextureSlot::Orm, desc.orm, &self.defaults.orm),
        ];
        let mut views = Vec::with_capacity(slots.len());
        for (slot, handle, default) in slots {
            let texture = match handle {
                None => default,
                Some(handle) => self.textures.get(handle.slot()).ok_or_else(|| {
                    material_error(MaterialError::new(
                        slot.field(),
                        format!("a texture handle below {}", self.textures.len()),
                        handle.index().to_string(),
                    ))
                })?,
            };
            slot.check(&texture.info).map_err(material_error)?;
            views.push(&texture.view);
        }
        let textures = [views[0], views[1], views[2]];
        let device = self.gpu.device();
        catch_errors(device, "creating a material", || {
            GpuMaterial::new(
                device,
                self.gpu.queue(),
                &self.layouts.material,
                &self.sampler,
                label,
                desc,
                textures,
            )
        })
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
        let frame = self.prepare(scene, settings, width, height)?;
        // Cached GPU objects are taken out while the frame is in flight; after an error they
        // are recreated by the next capture.
        let device = self.gpu.device().clone();
        let target = match self.capture_target.take() {
            Some(target) if target.size() == (width, height) => target,
            _ => catch_errors(&device, "creating the capture targets", || {
                CaptureTarget::new(&device, &self.layouts.post, width, height)
            })?,
        };
        let instances = self.upload_instances(&frame)?;
        let tonemap_index = self.tonemap_pipeline(CAPTURE_FORMAT)?;
        self.write_frame_uniform(scene, settings, width, height);

        let output = Output {
            view: &target.output_view,
            format: CAPTURE_FORMAT,
            size: (width, height),
            tonemap: &self.pipelines.tonemap[tonemap_index].1,
        };
        let timer = self.timer.as_ref();
        let (submission, mut passes) = catch_errors(&device, "rendering a frame", || {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("capture"),
            });
            let passes = self.encode_frame(
                &mut encoder,
                &frame,
                &target.scene,
                &instances,
                &output,
                timer,
            );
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
                metrics: FrameMetrics::from_passes(instance_count(&frame), passes),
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
        let (width, height) = surface.size();
        let frame = self.prepare(scene, settings, width, height)?;
        let tonemap_index = self.tonemap_pipeline(surface.format())?;
        let device = self.gpu.device().clone();
        let Some(acquired) = surface.acquire(&device)? else {
            return Ok(None);
        };
        let size = acquired.texture.texture.size();
        let (width, height) = (size.width, size.height);
        let targets = match self.window_targets.take() {
            Some(targets) if (targets.width, targets.height) == (width, height) => targets,
            _ => catch_errors(&device, "creating the window targets", || {
                SceneTargets::new(&device, &self.layouts.post, width, height)
            })?,
        };
        let instances = self.upload_instances(&frame)?;
        self.write_frame_uniform(scene, settings, width, height);

        let tonemap = &self.pipelines.tonemap[tonemap_index].1;
        let passes = catch_errors(&device, "presenting a frame", || {
            let view = acquired
                .texture
                .texture
                .create_view(&wgpu::TextureViewDescriptor {
                    label: Some("window frame"),
                    format: Some(surface.format()),
                    ..Default::default()
                });
            let output = Output {
                view: &view,
                format: surface.format(),
                size: (width, height),
                tonemap,
            };
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("window frame"),
            });
            let passes =
                self.encode_frame(&mut encoder, &frame, &targets, &instances, &output, None);
            self.run_overlay(&mut encoder, &output, overlay);
            self.gpu.queue().submit([encoder.finish()]);
            self.gpu.queue().present(acquired.texture);
            passes
        })?;
        if acquired.suboptimal {
            surface.configure(&device)?;
        }
        self.window_targets = Some(targets);
        self.instance_buffer = Some(instances);
        Ok(Some(FrameMetrics::from_passes(
            instance_count(&frame),
            passes,
        )))
    }

    /// Validates the frame's input and plans its draw calls.
    fn prepare(
        &self,
        scene: &RenderScene,
        settings: &RenderSettings,
        width: u32,
        height: u32,
    ) -> Result<FramePlan, RenderError> {
        let max = self.gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(RenderError::InvalidSize { width, height, max });
        }
        scene.validate()?;
        settings.validate()?;
        self.check_handles(scene)?;
        Ok(plan(&scene.instances, |material| {
            self.materials[material.slot()].desc.model
        }))
    }

    fn write_frame_uniform(
        &self,
        scene: &RenderScene,
        settings: &RenderSettings,
        width: u32,
        height: u32,
    ) {
        self.gpu.queue().write_buffer(
            &self.frame_uniform,
            0,
            bytemuck::bytes_of(&FrameUniform::new(scene, settings, width, height)),
        );
    }

    /// Index in `pipelines.tonemap` of the pipeline writing into `format`, created on first
    /// use.
    fn tonemap_pipeline(&mut self, format: wgpu::TextureFormat) -> Result<usize, RenderError> {
        if let Some(index) = self
            .pipelines
            .tonemap
            .iter()
            .position(|(f, _)| *f == format)
        {
            return Ok(index);
        }
        let device = self.gpu.device();
        let pipeline = catch_errors(device, "creating a tonemap pipeline", || {
            pipeline::tonemap_pipeline(
                device,
                &self.layouts,
                &self.pipelines.tonemap_module,
                format,
            )
        })?;
        self.pipelines.tonemap.push((format, pipeline));
        Ok(self.pipelines.tonemap.len() - 1)
    }

    /// Writes the frame's instance data into the (possibly grown) instance buffer.
    fn upload_instances(&mut self, frame: &FramePlan) -> Result<wgpu::Buffer, RenderError> {
        let bytes: &[u8] = bytemuck::cast_slice(&frame.instances);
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

    /// Records the passes of one frame; the tonemap pass writes into `output`. Returns the
    /// counters of each pass.
    fn encode_frame(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FramePlan,
        targets: &SceneTargets,
        instances: &wgpu::Buffer,
        output: &Output<'_>,
        timer: Option<&GpuTimer>,
    ) -> Vec<PassMetrics> {
        vec![
            self.encode_opaque(encoder, frame, targets, instances, timer),
            self.encode_sky(encoder, targets, timer),
            self.encode_tonemap(encoder, targets, output, timer),
        ]
    }

    /// Hands the finished frame to the caller's `overlay`, right after the tonemap pass and
    /// before anything else is recorded (design §6, pass 9).
    fn run_overlay(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &Output<'_>,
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

    /// Opaque pass: clears the multisampled color and depth, then one draw call per batch.
    fn encode_opaque(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FramePlan,
        targets: &SceneTargets,
        instances: &wgpu::Buffer,
        timer: Option<&GpuTimer>,
    ) -> PassMetrics {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(PASSES[OPAQUE]),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(DEPTH_CLEAR),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: timer.and_then(|t| t.pass_writes(OPAQUE as u32)),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_vertex_buffer(1, instances.slice(..));
        let (mut draw_calls, mut triangles) = (0, 0);
        let mut bound: Option<&Batch> = None;
        for batch in &frame.batches {
            let mesh = &self.meshes[batch.mesh.slot()];
            if bound.is_none_or(|b| b.pipeline != batch.pipeline) {
                pass.set_pipeline(&self.pipelines.forward[&batch.pipeline]);
            }
            if bound.is_none_or(|b| b.material != batch.material) {
                pass.set_bind_group(1, &self.materials[batch.material.slot()].bind_group, &[]);
            }
            if bound.is_none_or(|b| b.mesh != batch.mesh) {
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            }
            bound = Some(batch);
            pass.draw_indexed(0..mesh.index_count, 0, batch.instances.clone());
            draw_calls += 1;
            triangles += u64::from(mesh.triangle_count)
                * u64::from(batch.instances.end - batch.instances.start);
        }
        pass_counters(OPAQUE, draw_calls, triangles)
    }

    /// Sky pass: fills the pixels without geometry and resolves the multisampled color.
    fn encode_sky(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &SceneTargets,
        timer: Option<&GpuTimer>,
    ) -> PassMetrics {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(PASSES[SKY]),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.color_view,
                depth_slice: None,
                resolve_target: Some(&targets.resolve_view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: timer.and_then(|t| t.pass_writes(SKY as u32)),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipelines.sky);
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.draw(0..3, 0..1);
        pass_counters(SKY, 1, 1)
    }

    /// Tonemap pass: exposure and curve from the resolved HDR image into the output.
    fn encode_tonemap(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &SceneTargets,
        output: &Output<'_>,
        timer: Option<&GpuTimer>,
    ) -> PassMetrics {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(PASSES[TONEMAP]),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: timer.and_then(|t| t.pass_writes(TONEMAP as u32)),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(output.tonemap);
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_bind_group(1, &targets.post_bind_group, &[]);
        pass.draw(0..3, 0..1);
        pass_counters(TONEMAP, 1, 1)
    }

    /// Fails if an instance references a mesh or material this renderer does not have.
    fn check_handles(&self, scene: &RenderScene) -> Result<(), RenderError> {
        for (index, instance) in scene.instances.iter().enumerate() {
            let checks = [
                ("mesh", instance.mesh.index(), self.meshes.len()),
                ("material", instance.material.index(), self.materials.len()),
            ];
            for (kind, handle, loaded) in checks {
                if handle as usize >= loaded {
                    return Err(RenderError::InvalidScene {
                        field: format!("instances[{index}].{kind}"),
                        expected: format!("a {kind} handle below {loaded}"),
                        found: handle.to_string(),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Number of mesh instances in `frame`.
fn instance_count(frame: &FramePlan) -> u32 {
    u32::try_from(frame.instances.len()).unwrap_or(u32::MAX)
}

/// Index of the next resource of `kind`, or an error past `u32::MAX` resources.
fn next_index(kind: &'static str, count: usize) -> Result<u32, RenderError> {
    u32::try_from(count).map_err(|_| RenderError::TooManyResources {
        kind,
        max: u32::MAX,
    })
}

#[cfg(test)]
mod tests {
    use super::{OPAQUE, PASSES, Renderer, SKY, TONEMAP, next_index, pass_counters, program_for};
    use crate::capture::Capture;
    use crate::gpu::Gpu;
    use crate::material::MaterialModel;
    use crate::shader::ShaderProgram;
    use crate::surface::WindowSurface;

    fn assert_send<T: Send>() {}

    #[test]
    fn renderer_and_frames_can_move_to_another_thread() {
        assert_send::<Renderer>();
        assert_send::<Gpu>();
        assert_send::<Capture>();
        assert_send::<WindowSurface<'static>>();
    }

    #[test]
    fn every_model_has_a_validated_program() {
        for model in [MaterialModel::StandardPbr, MaterialModel::Unlit] {
            assert!(ShaderProgram::ALL.contains(program_for(model)), "{model:?}");
        }
        assert_ne!(
            program_for(MaterialModel::StandardPbr),
            program_for(MaterialModel::Unlit)
        );
        assert_eq!(next_index("mesh", 3).ok(), Some(3));
    }

    #[test]
    fn passes_run_in_the_order_of_adr_0024() {
        assert_eq!(PASSES, ["opaque", "sky", "tonemap"]);
        assert_eq!([OPAQUE, SKY, TONEMAP], [0, 1, 2]);
        let pass = pass_counters(SKY, 1, 1);
        assert_eq!((pass.name.as_str(), pass.gpu_ms), ("sky", None));
    }
}
