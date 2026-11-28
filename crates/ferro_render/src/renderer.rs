//! The renderer: owns GPU resources, turns a [`RenderScene`] into a frame and captures it
//! (ADR-0020).

use std::collections::BTreeMap;

use ferro_assets::{MeshData, TextureData, TextureFormat};

use crate::capture::{Capture, CaptureInfo, FrameMetrics, Image, PassMetrics};
use crate::error::RenderError;
use crate::frame::{Batch, FramePlan, FrameUniform, PipelineKey, plan};
use crate::gpu::{AdapterInfo, Gpu};
use crate::handle::{MaterialHandle, MeshHandle, TextureHandle};
use crate::material::{GpuMaterial, MaterialDesc, MaterialModel, MaterialUniform, TextureSlot};
use crate::mesh::{self, GpuMesh};
use crate::pipeline::{self, DEPTH_CLEAR, DEPTH_FORMAT, Layouts, OUTPUT_FORMAT};
use crate::readback::{map_read, padded_bytes_per_row, unpad_rows};
use crate::scene::RenderScene;
use crate::settings::RenderSettings;
use crate::shader::{self, ShaderProgram};
use crate::texture::{self, GpuTexture};
use crate::timing::GpuTimer;

/// Passes of a frame, in order (M4 adds shadow, depth prepass, sky and post).
const PASSES: [&str; 1] = ["opaque"];

/// The shader program drawing `model` (M3 stage 1: unlit for every model).
fn program_for(model: MaterialModel) -> &'static ShaderProgram {
    match model {
        MaterialModel::StandardPbr | MaterialModel::Unlit => &ShaderProgram::FORWARD_UNLIT,
    }
}

/// Textures bound to material slots left empty.
#[derive(Debug)]
struct DefaultTextures {
    albedo: GpuTexture,
    normal: GpuTexture,
    orm: GpuTexture,
}

/// Color, depth and readback buffer for offscreen frames of one size.
#[derive(Debug)]
struct OffscreenTarget {
    width: u32,
    height: u32,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    readback: wgpu::Buffer,
    padded_bytes_per_row: u32,
}

impl OffscreenTarget {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = |label, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let color = texture(
            "offscreen color",
            OUTPUT_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = texture(
            "offscreen depth",
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let padded_bytes_per_row = padded_bytes_per_row(width);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("offscreen readback"),
            size: u64::from(padded_bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            width,
            height,
            color_view: color.create_view(&wgpu::TextureViewDescriptor::default()),
            depth_view: depth.create_view(&wgpu::TextureViewDescriptor::default()),
            color,
            readback,
            padded_bytes_per_row,
        }
    }
}

/// Owns the GPU resources of a game and renders [`RenderScene`]s with them.
#[derive(Debug)]
pub struct Renderer {
    gpu: Gpu,
    layouts: Layouts,
    pipelines: BTreeMap<PipelineKey, wgpu::RenderPipeline>,
    sampler: wgpu::Sampler,
    defaults: DefaultTextures,
    frame_uniform: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    instance_buffer: Option<wgpu::Buffer>,
    meshes: Vec<GpuMesh>,
    textures: Vec<GpuTexture>,
    materials: Vec<GpuMaterial>,
    target: Option<OffscreenTarget>,
    timer: Option<GpuTimer>,
}

impl Renderer {
    /// Creates pipelines and default resources on `gpu`.
    pub fn new(gpu: Gpu) -> Result<Self, RenderError> {
        let device = gpu.device().clone();
        let queue = gpu.queue().clone();
        let adapter = gpu.info().name.clone();
        gpu_scope(&device, "creating the renderer", || {
            let layouts = Layouts::new(&device);
            let mut pipelines = BTreeMap::new();
            let mut modules = BTreeMap::new();
            for model in [MaterialModel::StandardPbr, MaterialModel::Unlit] {
                let program = program_for(model);
                if !modules.contains_key(program.file) {
                    modules.insert(program.file, shader::create_module(&device, program.file)?);
                }
                let module = &modules[program.file];
                for mirrored in [false, true] {
                    let key = PipelineKey { model, mirrored };
                    let pipeline =
                        pipeline::forward_pipeline(&device, &layouts, module, program, mirrored);
                    pipelines.insert(key, pipeline);
                }
            }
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
            let solid = |label: &str, format, rgba| {
                texture::upload(
                    &device,
                    &queue,
                    &adapter,
                    label,
                    &texture::solid(format, rgba),
                )
                .map_err(|source| RenderError::Texture {
                    label: label.to_owned(),
                    source,
                })
            };
            let defaults = DefaultTextures {
                albedo: solid("default albedo", TextureFormat::Rgba8UnormSrgb, [255; 4])?,
                normal: solid(
                    "default normal",
                    TextureFormat::Rgba8Unorm,
                    [128, 128, 255, 255],
                )?,
                orm: solid("default orm", TextureFormat::Rgba8Unorm, [255; 4])?,
            };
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
                instance_buffer: None,
                meshes: Vec::new(),
                textures: Vec::new(),
                materials: Vec::new(),
                target: None,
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
        let uploaded = gpu_scope(device, "uploading a mesh", || {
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
        let uploaded = gpu_scope(device, "uploading a texture", || {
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
            return Err(unknown_handle(
                "material",
                "update_material",
                handle.index(),
                self.materials.len(),
            ));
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
                    unknown_handle("texture", label, handle.index(), self.textures.len())
                })?,
            };
            slot.check(&texture.info).map_err(material_error)?;
            views.push(&texture.view);
        }
        let device = self.gpu.device();
        gpu_scope(device, "creating a material", || {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size_of::<MaterialUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.gpu.queue().write_buffer(
                &uniform,
                0,
                bytemuck::bytes_of(&MaterialUniform::new(desc)),
            );
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.layouts.material,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(views[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(views[1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(views[2]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            GpuMaterial {
                label: label.to_owned(),
                desc: desc.clone(),
                bind_group,
            }
        })
    }

    /// Renders `scene` offscreen at `width` x `height` and reads the image back.
    pub fn capture(
        &mut self,
        scene: &RenderScene,
        settings: &RenderSettings,
        width: u32,
        height: u32,
    ) -> Result<Capture, RenderError> {
        let max = self.gpu.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(RenderError::InvalidSize { width, height, max });
        }
        scene.validate()?;
        self.check_handles(scene)?;
        let frame = plan(&scene.instances, |material| {
            self.materials[material.slot()].desc.model
        });

        // Cached GPU objects are taken out while the frame is in flight; after an error they
        // are simply recreated by the next capture.
        let device = self.gpu.device().clone();
        let target = self
            .target
            .take()
            .filter(|t| (t.width, t.height) == (width, height))
            .unwrap_or_else(|| OffscreenTarget::new(&device, width, height));
        let instance_bytes: &[u8] = bytemuck::cast_slice(&frame.instances);
        let needed = (instance_bytes.len() as u64).max(wgpu::COPY_BUFFER_ALIGNMENT);
        let instances = self
            .instance_buffer
            .take()
            .filter(|buffer| buffer.size() >= needed)
            .unwrap_or_else(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instances"),
                    size: needed.next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            });

        let queue = self.gpu.queue();
        queue.write_buffer(
            &self.frame_uniform,
            0,
            bytemuck::bytes_of(&FrameUniform::new(scene, settings, width, height)),
        );
        if !instance_bytes.is_empty() {
            queue.write_buffer(&instances, 0, instance_bytes);
        }
        let mut metrics = FrameMetrics {
            instances: u32::try_from(frame.instances.len()).unwrap_or(u32::MAX),
            ..FrameMetrics::default()
        };
        let submission = gpu_scope(&device, "rendering a frame", || {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
            self.encode_opaque(
                &mut encoder,
                &frame,
                &target,
                &instances,
                settings,
                &mut metrics,
            );
            encoder.copy_texture_to_buffer(
                target.color.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &target.readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(target.padded_bytes_per_row),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            if let Some(timer) = &self.timer {
                timer.resolve(&mut encoder);
            }
            queue.submit([encoder.finish()])
        })?;

        let mut buffers = vec![&target.readback];
        if let Some(timer) = &self.timer {
            buffers.push(timer.readback());
        }
        map_read(&device, submission, &buffers)?;
        let pixels = read_mapped_image(&target, width, height);
        let timings = match &self.timer {
            Some(timer) => timer
                .read_mapped()
                .map(|t| t.into_iter().map(Some).collect()),
            None => Ok(vec![None; PASSES.len()]),
        };
        let (pixels, timings) = (pixels?, timings?);
        metrics.passes = PASSES
            .iter()
            .zip(timings)
            .map(|(name, gpu_ms)| PassMetrics {
                name: (*name).to_owned(),
                gpu_ms,
            })
            .collect();
        self.target = Some(target);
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
                metrics,
            },
        })
    }

    /// Records the opaque pass: clears color and depth, then one draw call per batch.
    fn encode_opaque(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FramePlan,
        target: &OffscreenTarget,
        instances: &wgpu::Buffer,
        settings: &RenderSettings,
        metrics: &mut FrameMetrics,
    ) {
        let [r, g, b] = settings.background().map(f64::from);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(PASSES[0]),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(DEPTH_CLEAR),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: self.timer.as_ref().and_then(|t| t.pass_writes(0)),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_vertex_buffer(1, instances.slice(..));
        let mut bound: Option<&Batch> = None;
        for batch in &frame.batches {
            let mesh = &self.meshes[batch.mesh.slot()];
            if bound.is_none_or(|b| b.pipeline != batch.pipeline) {
                pass.set_pipeline(&self.pipelines[&batch.pipeline]);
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
            metrics.draw_calls += 1;
            metrics.triangles += u64::from(mesh.triangle_count)
                * u64::from(batch.instances.end - batch.instances.start);
        }
    }

    /// Fails if an instance references a mesh or material this renderer does not have.
    fn check_handles(&self, scene: &RenderScene) -> Result<(), RenderError> {
        for (index, instance) in scene.instances.iter().enumerate() {
            if instance.mesh.slot() >= self.meshes.len() {
                return Err(RenderError::InvalidScene {
                    field: format!("instances[{index}].mesh"),
                    expected: format!("a mesh handle below {}", self.meshes.len()),
                    found: instance.mesh.index().to_string(),
                });
            }
            if instance.material.slot() >= self.materials.len() {
                return Err(RenderError::InvalidScene {
                    field: format!("instances[{index}].material"),
                    expected: format!("a material handle below {}", self.materials.len()),
                    found: instance.material.index().to_string(),
                });
            }
        }
        Ok(())
    }
}

/// The pixels of a mapped readback buffer, unmapping it in every case.
fn read_mapped_image(
    target: &OffscreenTarget,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, RenderError> {
    let pixels = target
        .readback
        .get_mapped_range(..)
        .map(|view| unpad_rows(&view, width, height, target.padded_bytes_per_row))
        .map_err(|err| RenderError::Readback(format!("image: {err}")));
    target.readback.unmap();
    pixels
}

/// Index of the next resource of `kind`, or an error past `u32::MAX` resources.
fn next_index(kind: &'static str, count: usize) -> Result<u32, RenderError> {
    u32::try_from(count).map_err(|_| RenderError::TooManyResources {
        kind,
        max: u32::MAX,
    })
}

fn unknown_handle(kind: &str, context: &str, index: u32, loaded: usize) -> RenderError {
    RenderError::InvalidScene {
        field: format!("{context}: {kind} handle"),
        expected: format!("a {kind} handle below {loaded}"),
        found: index.to_string(),
    }
}

/// Runs `body` inside wgpu error scopes, turning validation and out-of-memory errors into
/// [`RenderError::Gpu`] instead of wgpu's default panic.
fn gpu_scope<T>(
    device: &wgpu::Device,
    operation: &'static str,
    body: impl FnOnce() -> T,
) -> Result<T, RenderError> {
    let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = body();
    let validation_error = pollster::block_on(validation.pop());
    let memory_error = pollster::block_on(out_of_memory.pop());
    match validation_error.or(memory_error) {
        Some(error) => Err(RenderError::Gpu {
            operation,
            message: error.to_string(),
        }),
        None => Ok(value),
    }
}
