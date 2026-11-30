//! Bind group layouts, shader modules and pipelines of the frame passes (ADR-0021 conventions,
//! ADR-0028 passes). Mesh and effect pipelines are created on first use and kept by key: on
//! lavapipe every pipeline is an LLVM compilation, and a frame of unlit cubes must not pay for
//! the PBR variants, nor a frame without bloom for the bloom chain.

use std::collections::BTreeMap;
use std::num::NonZeroU64;

use crate::decals::gpu::{DECAL_CLUSTER_STRIDE, GpuDecal, GpuDecalBounds};
use crate::draw::InstanceRaw;
use crate::error::RenderError;
use crate::frame::FrameUniform;
use crate::gpu::catch_errors;
use crate::ibl::EnvironmentShUniform;
use crate::lights::GpuLight;
use crate::lut::LutUniform;
use crate::material::{MaterialModel, MaterialUniform};
use crate::mesh::Vertex;
use crate::passes::light_culling::CLUSTER_STRIDE;
use crate::passes::shadow::ShadowPassUniform;
use crate::probes::ProbeGridUniform;
use crate::shader::{self, ShaderProgram};

/// Format of captured images: 8-bit sRGB, written by the tonemap pass.
pub(crate) const CAPTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Format of the scene target and of the bloom chain: linear HDR radiance.
pub(crate) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Samples per pixel of the scene target (design §6: MSAA 4x).
pub(crate) const MSAA_SAMPLES: u32 = 4;
/// Depth buffer format (scene, prepass and shadow maps); depth is reverse-Z (near = 1).
pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Depth clear value of reverse-Z: the far plane.
pub(crate) const DEPTH_CLEAR: f32 = 0.0;
/// World-space normals written by the depth prepass (ADR-0028).
pub(crate) const NORMALS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Half-resolution SSAO: occlusion and view distance (ADR-0103).
pub(crate) const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// Slope-scaled bias of the shadow casters: negative moves them away from the sun in reverse-Z
/// (ADR-0029).
const SHADOW_SLOPE_BIAS: f32 = -1.5;

/// Bind group layouts shared by the pipelines.
#[derive(Debug)]
pub(crate) struct Layouts {
    /// Group 0 of every pass: the frame uniform.
    pub frame: wgpu::BindGroupLayout,
    /// Group 1 of the mesh passes: material uniform, albedo, normal and ORM textures, sampler.
    pub material: wgpu::BindGroupLayout,
    /// Group 2 of the forward passes: shadow map, its comparison sampler, lights and clusters,
    /// decals and their clusters, the decal atlas and its sampler.
    pub lighting: wgpu::BindGroupLayout,
    /// Group 3 of the forward passes: SSAO, environment maps, BRDF LUT, probes (ADR-0102).
    pub indirect: wgpu::BindGroupLayout,
    /// Group 1 of the light culling pass: light and decal bounds and the cluster records it
    /// writes.
    pub culling: wgpu::BindGroupLayout,
    /// Group 2 of the shadow pass: the cascade being drawn.
    pub shadow_pass: wgpu::BindGroupLayout,
    /// Group 1 of the wireframe view: the mesh's vertex and index buffers as storage.
    pub wireframe: wgpu::BindGroupLayout,
    /// Group 1 of the sky pass: the environment cube and its sampler.
    pub sky: wgpu::BindGroupLayout,
    /// Group 1 of the GTAO draw: depth and normals of the prepass.
    pub ssao_gtao: wgpu::BindGroupLayout,
    /// Group 1 of the SSAO blur draws: the occlusion being blurred.
    pub ssao_blur: wgpu::BindGroupLayout,
    /// Group 1 of the bloom draws: the level they read and a linear sampler.
    pub bloom: wgpu::BindGroupLayout,
    /// Group 1 of the tonemap pass: the resolved HDR image and the bloom chain.
    pub post: wgpu::BindGroupLayout,
    /// Group 2 of the tonemap pass: the color grading LUT.
    pub lut: wgpu::BindGroupLayout,
}

fn uniform_entry<T>(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(size_of::<T>() as u64),
        },
        count: None,
    }
}

fn storage_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    read_only: bool,
    min_size: u64,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(min_size),
        },
        count: None,
    }
}

/// A float texture of `dimension` read by fragment shaders.
fn texture_of(
    binding: u32,
    dimension: wgpu::TextureViewDimension,
    filterable: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn texture_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    texture_of(binding, wgpu::TextureViewDimension::D2, filterable)
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

impl Layouts {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        use wgpu::ShaderStages as Stages;
        use wgpu::TextureViewDimension as Dim;
        let fragment = Stages::FRAGMENT;
        // The particle simulation lights particles in compute (ADR-0151): the sun's shadow map
        // and the SH and probes of the indirect light are visible to it too.
        let lit_compute = Stages::FRAGMENT | Stages::COMPUTE;
        Self {
            frame: layout(
                device,
                "frame",
                &[uniform_entry::<FrameUniform>(
                    0,
                    Stages::VERTEX_FRAGMENT | Stages::COMPUTE,
                )],
            ),
            material: layout(
                device,
                "material",
                &[
                    uniform_entry::<MaterialUniform>(0, Stages::VERTEX_FRAGMENT),
                    texture_entry(1, true),
                    texture_entry(2, true),
                    texture_entry(3, true),
                    sampler_entry(4),
                ],
            ),
            lighting: layout(
                device,
                "lighting",
                &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: lit_compute,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: lit_compute,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                        count: None,
                    },
                    storage_entry(2, fragment, true, size_of::<GpuLight>() as u64),
                    storage_entry(3, fragment, true, u64::from(CLUSTER_STRIDE) * 4),
                    // The decals of the opaque pass and their atlas (ADR-0153).
                    storage_entry(4, fragment, true, u64::from(DECAL_CLUSTER_STRIDE) * 4),
                    storage_entry(5, fragment, true, size_of::<GpuDecal>() as u64),
                    texture_entry(6, true),
                    texture_entry(7, true),
                    sampler_entry(8),
                ],
            ),
            indirect: layout(
                device,
                "indirect light",
                &[
                    texture_entry(0, true),
                    texture_of(1, Dim::Cube, true),
                    texture_entry(2, true),
                    sampler_entry(3),
                    uniform_entry::<EnvironmentShUniform>(4, lit_compute),
                    uniform_entry::<ProbeGridUniform>(5, lit_compute),
                    storage_entry(6, lit_compute, true, 9 * 16),
                ],
            ),
            culling: layout(
                device,
                "light culling",
                &[
                    storage_entry(0, Stages::COMPUTE, true, 16),
                    storage_entry(1, Stages::COMPUTE, false, u64::from(CLUSTER_STRIDE) * 4),
                    storage_entry(2, Stages::COMPUTE, true, size_of::<GpuDecalBounds>() as u64),
                    storage_entry(
                        3,
                        Stages::COMPUTE,
                        false,
                        u64::from(DECAL_CLUSTER_STRIDE) * 4,
                    ),
                ],
            ),
            shadow_pass: layout(
                device,
                "shadow pass",
                &[uniform_entry::<ShadowPassUniform>(0, Stages::VERTEX)],
            ),
            wireframe: layout(
                device,
                "wireframe mesh",
                &[
                    storage_entry(0, Stages::VERTEX, true, size_of::<Vertex>() as u64),
                    storage_entry(1, Stages::VERTEX, true, 12),
                ],
            ),
            sky: layout(
                device,
                "sky environment",
                &[texture_of(0, Dim::Cube, true), sampler_entry(1)],
            ),
            ssao_gtao: layout(
                device,
                "gtao",
                &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: fragment,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: Dim::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    texture_entry(1, false),
                ],
            ),
            ssao_blur: layout(device, "ssao blur", &[texture_entry(2, false)]),
            bloom: layout(device, "bloom", &[texture_entry(0, true), sampler_entry(1)]),
            post: layout(
                device,
                "post",
                &[
                    texture_entry(0, false),
                    texture_entry(1, true),
                    sampler_entry(2),
                ],
            ),
            lut: layout(
                device,
                "color grading lut",
                &[
                    texture_of(0, Dim::D3, true),
                    sampler_entry(1),
                    uniform_entry::<LutUniform>(2, fragment),
                ],
            ),
        }
    }
}

/// A mesh pipeline, by pass and variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum PipelineKey {
    /// Opaque or transparent pass, one per material model.
    Forward {
        model: MaterialModel,
        mirrored: bool,
    },
    /// Overdraw view of the opaque and transparent passes (ADR-0101).
    Overdraw {
        model: MaterialModel,
        mirrored: bool,
    },
    /// Depth prepass (ADR-0028).
    Prepass { alpha_tested: bool, mirrored: bool },
    /// Shadow casters (ADR-0029).
    Shadow { alpha_tested: bool, mirrored: bool },
    /// Highlight outline (ADR-0101).
    Outline { mirrored: bool },
    /// Wireframe view (ADR-0101): double-sided (alpha-tested) models show both faces.
    Wireframe { alpha_tested: bool, mirrored: bool },
}

/// A fullscreen effect pipeline of the SSAO (ADR-0103) and bloom (ADR-0104) passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum EffectKey {
    /// GTAO at half resolution.
    Gtao,
    /// Horizontal SSAO blur.
    SsaoBlurX,
    /// Vertical SSAO blur.
    SsaoBlurY,
    /// First bloom downsample, with exposure and threshold.
    BloomPrefilter,
    /// Bloom downsample.
    BloomDown,
    /// Bloom upsample, added to the level above.
    BloomUp,
}

impl EffectKey {
    /// The keys of the SSAO pass.
    pub(crate) const SSAO: [Self; 3] = [Self::Gtao, Self::SsaoBlurX, Self::SsaoBlurY];
    /// The keys of the bloom pass.
    pub(crate) const BLOOM: [Self; 3] = [Self::BloomPrefilter, Self::BloomDown, Self::BloomUp];

    fn program(self) -> &'static ShaderProgram {
        match self {
            Self::Gtao => &ShaderProgram::SSAO_GTAO,
            Self::SsaoBlurX => &ShaderProgram::SSAO_BLUR_X,
            Self::SsaoBlurY => &ShaderProgram::SSAO_BLUR_Y,
            Self::BloomPrefilter => &ShaderProgram::BLOOM_PREFILTER,
            Self::BloomDown => &ShaderProgram::BLOOM_DOWN,
            Self::BloomUp => &ShaderProgram::BLOOM_UP,
        }
    }
}

/// The shader modules of the frame, created once.
#[derive(Debug)]
struct Modules {
    forward: wgpu::ShaderModule,
    shadow: wgpu::ShaderModule,
    wireframe: wgpu::ShaderModule,
    sky: wgpu::ShaderModule,
    tonemap: wgpu::ShaderModule,
    light_culling: wgpu::ShaderModule,
    ssao: wgpu::ShaderModule,
    bloom: wgpu::ShaderModule,
}

/// Every pipeline of the frame: the fixed ones and those created on first use.
#[derive(Debug)]
pub(crate) struct Pipelines {
    modules: Modules,
    meshes: BTreeMap<PipelineKey, wgpu::RenderPipeline>,
    effects: BTreeMap<EffectKey, wgpu::RenderPipeline>,
    /// The sky: the environment map or the procedural gradient.
    pub sky: wgpu::RenderPipeline,
    /// The light culling compute shader.
    pub light_culling: wgpu::ComputePipeline,
    /// Tonemap pipelines by output format, created on first use.
    tonemap: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
}

impl Pipelines {
    pub(crate) fn new(device: &wgpu::Device, layouts: &Layouts) -> Result<Self, RenderError> {
        let modules = Modules {
            forward: shader::create_module(device, ShaderProgram::FORWARD_STANDARD.file)?,
            shadow: shader::create_module(device, ShaderProgram::SHADOW.file)?,
            wireframe: shader::create_module(device, ShaderProgram::WIREFRAME.file)?,
            sky: shader::create_module(device, ShaderProgram::SKY.file)?,
            tonemap: shader::create_module(device, ShaderProgram::TONEMAP.file)?,
            light_culling: shader::create_module(device, ShaderProgram::LIGHT_CULLING.file)?,
            ssao: shader::create_module(device, ShaderProgram::SSAO_GTAO.file)?,
            bloom: shader::create_module(device, ShaderProgram::BLOOM_DOWN.file)?,
        };
        let sky = sky_pipeline(device, layouts, &modules.sky);
        let light_culling = light_culling_pipeline(device, layouts, &modules.light_culling);
        let capture_tonemap = tonemap_pipeline(device, layouts, &modules.tonemap, CAPTURE_FORMAT);
        Ok(Self {
            modules,
            meshes: BTreeMap::new(),
            effects: BTreeMap::new(),
            sky,
            light_culling,
            tonemap: vec![(CAPTURE_FORMAT, capture_tonemap)],
        })
    }

    /// Creates the pipeline of `key` if it does not exist yet.
    pub(crate) fn ensure(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        key: PipelineKey,
    ) -> Result<(), RenderError> {
        if self.meshes.contains_key(&key) {
            return Ok(());
        }
        let pipeline = catch_errors(device, "creating a mesh pipeline", || {
            mesh_pipeline(device, layouts, &self.modules, key)
        })?;
        self.meshes.insert(key, pipeline);
        Ok(())
    }

    /// Creates the effect pipeline of `key` if it does not exist yet.
    pub(crate) fn ensure_effect(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        key: EffectKey,
    ) -> Result<(), RenderError> {
        if self.effects.contains_key(&key) {
            return Ok(());
        }
        let pipeline = catch_errors(device, "creating an effect pipeline", || {
            effect_pipeline(device, layouts, &self.modules, key)
        })?;
        self.effects.insert(key, pipeline);
        Ok(())
    }

    /// The pipeline of `key`.
    ///
    /// # Panics
    ///
    /// If [`Self::ensure`] was not called for `key`: frames create their pipelines while they
    /// are prepared, before anything is recorded.
    pub(crate) fn mesh(&self, key: PipelineKey) -> &wgpu::RenderPipeline {
        &self.meshes[&key]
    }

    /// The effect pipeline of `key`.
    ///
    /// # Panics
    ///
    /// If [`Self::ensure_effect`] was not called for `key` while the frame was prepared.
    pub(crate) fn effect(&self, key: EffectKey) -> &wgpu::RenderPipeline {
        &self.effects[&key]
    }

    /// Index of the tonemap pipeline writing into `format`, created on first use.
    pub(crate) fn tonemap_index(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        format: wgpu::TextureFormat,
    ) -> Result<usize, RenderError> {
        if let Some(index) = self.tonemap.iter().position(|(f, _)| *f == format) {
            return Ok(index);
        }
        let pipeline = catch_errors(device, "creating a tonemap pipeline", || {
            tonemap_pipeline(device, layouts, &self.modules.tonemap, format)
        })?;
        self.tonemap.push((format, pipeline));
        Ok(self.tonemap.len() - 1)
    }

    /// The tonemap pipeline at `index` (from [`Self::tonemap_index`]).
    pub(crate) fn tonemap(&self, index: usize) -> &wgpu::RenderPipeline {
        &self.tonemap[index].1
    }

    /// Number of pipelines created so far: the sky and light culling ones, the tonemap ones and
    /// the mesh and effect pipelines created on first use (ADR-0193).
    pub(crate) fn count(&self) -> usize {
        2 + self.tonemap.len() + self.meshes.len() + self.effects.len()
    }
}

/// Everything that tells one render pipeline from another.
pub(crate) struct RenderSpec<'a> {
    pub program: &'static ShaderProgram,
    pub module: &'a wgpu::ShaderModule,
    pub groups: &'a [Option<&'a wgpu::BindGroupLayout>],
    pub buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    pub primitive: wgpu::PrimitiveState,
    pub depth: Option<wgpu::DepthStencilState>,
    pub samples: u32,
    pub target: Option<wgpu::ColorTargetState>,
}

/// The render pipeline of `spec`.
pub(crate) fn render_pipeline(device: &wgpu::Device, spec: RenderSpec<'_>) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(spec.program.name),
        bind_group_layouts: spec.groups,
        immediate_size: 0,
    });
    let targets = [spec.target];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(spec.program.name),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: spec.module,
            entry_point: spec.program.vertex,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: spec.buffers,
        },
        primitive: spec.primitive,
        depth_stencil: spec.depth,
        multisample: wgpu::MultisampleState {
            count: spec.samples,
            ..wgpu::MultisampleState::default()
        },
        fragment: spec
            .program
            .fragment
            .map(|entry_point| wgpu::FragmentState {
                module: spec.module,
                entry_point: Some(entry_point),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: if targets[0].is_some() { &targets } else { &[] },
            }),
        multiview_mask: None,
        cache: None,
    })
}

/// Triangle lists with back faces (or front faces for outlines, or none for double-sided
/// materials) culled; mirrored instances wind clockwise.
fn triangles(cull_mode: Option<wgpu::Face>, mirrored: bool) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        front_face: if mirrored {
            wgpu::FrontFace::Cw
        } else {
            wgpu::FrontFace::Ccw
        },
        cull_mode,
        ..Default::default()
    }
}

/// Reverse-Z depth test (`Greater`), writing depth unless `write` is false.
pub(crate) fn depth_test(
    write: bool,
    bias: wgpu::DepthBiasState,
) -> Option<wgpu::DepthStencilState> {
    Some(wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(wgpu::CompareFunction::Greater),
        stencil: wgpu::StencilState::default(),
        bias,
    })
}

fn color_target(
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend,
        write_mask: wgpu::ColorWrites::ALL,
    })
}

pub(crate) fn hdr_target(blend: Option<wgpu::BlendState>) -> Option<wgpu::ColorTargetState> {
    color_target(HDR_FORMAT, blend)
}

/// Adds the source to the target: the fragment count of the overdraw view and the bloom
/// upsamples.
pub(crate) const ADDITIVE: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// The forward program of `model`.
pub(crate) fn forward_program(model: MaterialModel) -> &'static ShaderProgram {
    match model {
        MaterialModel::StandardPbr => &ShaderProgram::FORWARD_STANDARD,
        MaterialModel::Unlit => &ShaderProgram::FORWARD_UNLIT,
        MaterialModel::Foliage => &ShaderProgram::FORWARD_FOLIAGE,
        MaterialModel::Transparent => &ShaderProgram::FORWARD_TRANSPARENT,
        MaterialModel::Emissive => &ShaderProgram::FORWARD_EMISSIVE,
    }
}

/// Back faces are culled except for double-sided (alpha-tested) materials.
fn mesh_culling(alpha_tested: bool) -> Option<wgpu::Face> {
    (!alpha_tested).then_some(wgpu::Face::Back)
}

fn mesh_pipeline(
    device: &wgpu::Device,
    layouts: &Layouts,
    modules: &Modules,
    key: PipelineKey,
) -> wgpu::RenderPipeline {
    let mesh_buffers = [Some(Vertex::layout()), Some(InstanceRaw::layout())];
    let lit_groups = [
        Some(&layouts.frame),
        Some(&layouts.material),
        Some(&layouts.lighting),
        Some(&layouts.indirect),
    ];
    let no_bias = wgpu::DepthBiasState::default();
    let spec = match key {
        PipelineKey::Forward { model, mirrored } | PipelineKey::Overdraw { model, mirrored } => {
            let overdraw = matches!(key, PipelineKey::Overdraw { .. });
            let transparent = model.is_transparent();
            let blend = match (overdraw, transparent) {
                (true, _) => Some(ADDITIVE),
                (false, true) => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                (false, false) => None,
            };
            RenderSpec {
                program: if overdraw {
                    &ShaderProgram::OVERDRAW
                } else {
                    forward_program(model)
                },
                module: &modules.forward,
                // The overdraw count reads only the material's alpha.
                groups: if overdraw {
                    &lit_groups[..2]
                } else {
                    &lit_groups
                },
                buffers: &mesh_buffers,
                primitive: triangles(mesh_culling(model.is_alpha_tested()), mirrored),
                depth: depth_test(!transparent, no_bias),
                samples: MSAA_SAMPLES,
                target: hdr_target(blend),
            }
        }
        PipelineKey::Prepass {
            alpha_tested,
            mirrored,
        } => RenderSpec {
            program: if alpha_tested {
                &ShaderProgram::PREPASS_FOLIAGE
            } else {
                &ShaderProgram::PREPASS
            },
            module: &modules.forward,
            groups: &lit_groups[..2],
            buffers: &mesh_buffers,
            primitive: triangles(mesh_culling(alpha_tested), mirrored),
            depth: depth_test(true, no_bias),
            samples: 1,
            target: color_target(NORMALS_FORMAT, None),
        },
        PipelineKey::Shadow {
            alpha_tested,
            mirrored,
        } => {
            let bias = wgpu::DepthBiasState {
                constant: 0,
                slope_scale: SHADOW_SLOPE_BIAS,
                clamp: 0.0,
            };
            let material = alpha_tested.then_some(&layouts.material);
            return render_pipeline(
                device,
                RenderSpec {
                    program: if alpha_tested {
                        &ShaderProgram::SHADOW_FOLIAGE
                    } else {
                        &ShaderProgram::SHADOW
                    },
                    module: &modules.shadow,
                    groups: &[Some(&layouts.frame), material, Some(&layouts.shadow_pass)],
                    buffers: &mesh_buffers,
                    primitive: triangles(mesh_culling(alpha_tested), mirrored),
                    depth: depth_test(true, bias),
                    samples: 1,
                    target: None,
                },
            );
        }
        PipelineKey::Outline { mirrored } => RenderSpec {
            program: &ShaderProgram::OUTLINE,
            module: &modules.forward,
            groups: &lit_groups[..1],
            buffers: &mesh_buffers,
            primitive: triangles(Some(wgpu::Face::Front), mirrored),
            depth: depth_test(true, no_bias),
            samples: MSAA_SAMPLES,
            target: hdr_target(None),
        },
        PipelineKey::Wireframe {
            alpha_tested,
            mirrored,
        } => {
            return render_pipeline(
                device,
                RenderSpec {
                    program: &ShaderProgram::WIREFRAME,
                    module: &modules.wireframe,
                    groups: &[Some(&layouts.frame), Some(&layouts.wireframe)],
                    buffers: &[Some(InstanceRaw::layout())],
                    // The faces the other passes draw: both for double-sided materials.
                    primitive: triangles(mesh_culling(alpha_tested), mirrored),
                    depth: depth_test(true, no_bias),
                    samples: MSAA_SAMPLES,
                    target: hdr_target(None),
                },
            );
        }
    };
    render_pipeline(device, spec)
}

/// A fullscreen effect of the SSAO or bloom pass (single sample, no depth).
fn effect_pipeline(
    device: &wgpu::Device,
    layouts: &Layouts,
    modules: &Modules,
    key: EffectKey,
) -> wgpu::RenderPipeline {
    let (module, group, target) = match key {
        EffectKey::Gtao => (
            &modules.ssao,
            &layouts.ssao_gtao,
            color_target(AO_FORMAT, None),
        ),
        EffectKey::SsaoBlurX | EffectKey::SsaoBlurY => (
            &modules.ssao,
            &layouts.ssao_blur,
            color_target(AO_FORMAT, None),
        ),
        EffectKey::BloomPrefilter | EffectKey::BloomDown => {
            (&modules.bloom, &layouts.bloom, hdr_target(None))
        }
        EffectKey::BloomUp => (&modules.bloom, &layouts.bloom, hdr_target(Some(ADDITIVE))),
    };
    render_pipeline(
        device,
        RenderSpec {
            program: key.program(),
            module,
            groups: &[Some(&layouts.frame), Some(group)],
            buffers: &[],
            primitive: wgpu::PrimitiveState::default(),
            depth: None,
            samples: 1,
            target,
        },
    )
}

/// The sky: a fullscreen triangle on the far plane, drawn only where the depth buffer still
/// holds the clear value.
fn sky_pipeline(
    device: &wgpu::Device,
    layouts: &Layouts,
    module: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    render_pipeline(
        device,
        RenderSpec {
            program: &ShaderProgram::SKY,
            module,
            groups: &[Some(&layouts.frame), Some(&layouts.sky)],
            buffers: &[],
            primitive: wgpu::PrimitiveState::default(),
            depth: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Equal),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            samples: MSAA_SAMPLES,
            target: hdr_target(None),
        },
    )
}

/// The tonemap pass writing into `format` (an sRGB format, ADR-0024).
fn tonemap_pipeline(
    device: &wgpu::Device,
    layouts: &Layouts,
    module: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    render_pipeline(
        device,
        RenderSpec {
            program: &ShaderProgram::TONEMAP,
            module,
            groups: &[
                Some(&layouts.frame),
                Some(&layouts.post),
                Some(&layouts.lut),
            ],
            buffers: &[],
            primitive: wgpu::PrimitiveState::default(),
            depth: None,
            samples: 1,
            target: color_target(format, None),
        },
    )
}

/// The light culling compute shader (ADR-0100).
fn light_culling_pipeline(
    device: &wgpu::Device,
    layouts: &Layouts,
    module: &wgpu::ShaderModule,
) -> wgpu::ComputePipeline {
    let program = &ShaderProgram::LIGHT_CULLING;
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(program.name),
        bind_group_layouts: &[Some(&layouts.frame), Some(&layouts.culling)],
        immediate_size: 0,
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(program.name),
        layout: Some(&layout),
        module,
        entry_point: program.compute,
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::{EffectKey, forward_program};
    use crate::material::MaterialModel;
    use crate::shader::ShaderProgram;

    #[test]
    fn every_model_has_a_validated_forward_program() {
        let mut programs = Vec::new();
        for model in MaterialModel::ALL {
            let program = forward_program(model);
            assert!(ShaderProgram::ALL.contains(program), "{model:?}");
            programs.push(program.name);
        }
        programs.dedup();
        assert_eq!(
            programs.len(),
            MaterialModel::ALL.len(),
            "one program per model"
        );
    }

    #[test]
    fn every_effect_has_a_validated_program() {
        for key in EffectKey::SSAO.into_iter().chain(EffectKey::BLOOM) {
            assert!(ShaderProgram::ALL.contains(key.program()), "{key:?}");
        }
        assert_eq!(EffectKey::SSAO[0].program().file, "ssao.wgsl");
        assert_eq!(EffectKey::BLOOM[0].program().file, "bloom.wgsl");
    }
}
