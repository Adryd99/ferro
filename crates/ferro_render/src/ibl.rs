//! Image-based light (ADR-0102): the cube maps and SH irradiance of an environment, baked on the
//! GPU from an equirectangular HDR image or from the procedural sky, and the split-sum BRDF LUT.
//! Compute pipelines are created on first use (ADR-0028: every pipeline costs a compilation on
//! lavapipe).

use std::collections::BTreeMap;
use std::num::NonZeroU64;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::error::RenderError;
use crate::gpu::catch_errors;
use crate::scene::Sky;
use crate::shader::{self, ShaderProgram};

/// Format of the environment cube maps and of the BRDF LUT.
pub(crate) const CUBE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Smallest and largest side of an environment's source cube.
const SOURCE_SIZE_RANGE: (u32, u32) = (32, 1024);
/// Largest side of the prefiltered specular cube.
const SPECULAR_SIZE: u32 = 128;
/// Mips of the specular cube: perceptual roughness 0, 0.2, ..., 1 (WGSL: `frame.environment.w`
/// is the highest).
pub(crate) const SPECULAR_MIPS: u32 = 6;
/// Largest side of the source mip the SH projection reads.
const SH_SOURCE_SIZE: u32 = 32;
/// Sides of the procedural sky's cubes.
const SKY_SOURCE_SIZE: u32 = 64;
const SKY_SPECULAR_SIZE: u32 = 32;
/// GGX samples per texel of the specular prefilter.
const PREFILTER_SAMPLES: u32 = 64;
/// Side of the BRDF LUT and its samples per texel (visible-normal sampling, ADR-0102).
pub(crate) const BRDF_LUT_SIZE: u32 = 64;
const BRDF_SAMPLES: u32 = 128;
/// Invocations per workgroup edge of the 2D bake kernels.
const WORKGROUP: u32 = 8;

/// Side of the source cube for an equirectangular image `width` texels wide: the power of two
/// at or below a quarter of the width, between 32 and 1024.
pub(crate) fn source_size(width: u32) -> u32 {
    let quarter = (width / 4).max(1);
    let floor_pow2 = 1u32 << (31 - quarter.leading_zeros());
    floor_pow2.clamp(SOURCE_SIZE_RANGE.0, SOURCE_SIZE_RANGE.1)
}

/// Mips of a full chain from `size` down to 1.
fn full_mips(size: u32) -> u32 {
    32 - size.max(1).leading_zeros()
}

/// GPU mirror of the WGSL `Bake` struct (80 bytes): the parameters of one bake dispatch.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct BakeUniform {
    size: [f32; 4],
    sampling: [f32; 4],
    zenith: [f32; 4],
    horizon: [f32; 4],
    ground: [f32; 4],
}

#[cfg(test)]
impl BakeUniform {
    /// Every field with its byte offset (layout test, ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        use std::mem::offset_of;
        vec![
            ("size", offset_of!(Self, size)),
            ("sampling", offset_of!(Self, sampling)),
            ("zenith", offset_of!(Self, zenith)),
            ("horizon", offset_of!(Self, horizon)),
            ("ground", offset_of!(Self, ground)),
        ]
    }
}

/// GPU mirror of the WGSL `EnvironmentSh` struct (144 bytes), written by the bake.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct EnvironmentShUniform {
    coefficients: [[f32; 4]; 9],
}

#[cfg(test)]
impl EnvironmentShUniform {
    /// Every field with its byte offset (layout test, ADR-0021).
    pub(crate) fn field_offsets() -> Vec<(&'static str, usize)> {
        vec![("coefficients", std::mem::offset_of!(Self, coefficients))]
    }
}

/// A view of mip `mip` of `texture` as a 2D array (all layers): storage writes and loads.
fn mip_view(texture: &wgpu::Texture, mip: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("environment mip"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        base_mip_level: mip,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

fn cube_texture(device: &wgpu::Device, label: &str, size: u32, mips: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CUBE_FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn cube_view(texture: &wgpu::Texture, label: &str) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some(label),
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}

/// Bytes of a cube of side `size` with `mips` levels in [`CUBE_FORMAT`].
fn cube_bytes(size: u32, mips: u32) -> u64 {
    (0..mips)
        .map(|mip| {
            let side = u64::from((size >> mip).max(1));
            side * side * 6 * 8
        })
        .sum()
}

/// The baked maps of one environment: the source cube (background and filter input), the
/// GGX-prefiltered specular cube and the convolved SH irradiance.
#[derive(Debug)]
pub(crate) struct EnvironmentMaps {
    source: wgpu::Texture,
    specular: wgpu::Texture,
    /// The source cube with its box-filtered mips: the sky pass background.
    pub source_view: wgpu::TextureView,
    /// The prefiltered reflections, mip m at roughness m / (mips - 1).
    pub specular_view: wgpu::TextureView,
    /// Nine convolved SH coefficients (WGSL `EnvironmentSh`).
    pub sh: wgpu::Buffer,
    /// Group 1 of the sky pass: the source cube and its sampler.
    pub sky_group: wgpu::BindGroup,
    /// GPU memory of the maps in bytes.
    pub bytes: u64,
}

impl EnvironmentMaps {
    /// Empty maps with a source cube of side `source_size` (a power of two) and a specular cube
    /// of side `specular_size`, to be filled by a [`Baker`].
    pub(crate) fn new(
        device: &wgpu::Device,
        sky_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        label: &str,
        source_size: u32,
        specular_size: u32,
    ) -> Self {
        let source_mips = full_mips(source_size);
        let source = cube_texture(device, label, source_size, source_mips);
        let specular = cube_texture(device, label, specular_size, SPECULAR_MIPS);
        let source_view = cube_view(&source, label);
        let specular_view = cube_view(&specular, label);
        let sh = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size_of::<EnvironmentShUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let sky_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: sky_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        let bytes = cube_bytes(source_size, source_mips) + cube_bytes(specular_size, SPECULAR_MIPS);
        Self {
            source,
            specular,
            source_view,
            specular_view,
            sh,
            sky_group,
            bytes,
        }
    }

    /// Maps for an equirectangular image `width` texels wide.
    pub(crate) fn for_equirect(
        device: &wgpu::Device,
        sky_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        label: &str,
        width: u32,
    ) -> Self {
        let size = source_size(width);
        Self::new(
            device,
            sky_layout,
            sampler,
            label,
            size,
            size.min(SPECULAR_SIZE),
        )
    }

    /// Maps of the procedural sky (small: the gradient has no detail).
    pub(crate) fn for_sky(
        device: &wgpu::Device,
        sky_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) -> Self {
        Self::new(
            device,
            sky_layout,
            sampler,
            "procedural sky",
            SKY_SOURCE_SIZE,
            SKY_SPECULAR_SIZE,
        )
    }
}

/// The split-sum BRDF LUT, computed once per renderer.
#[derive(Debug)]
pub(crate) struct BrdfLut {
    /// `BRDF_LUT_SIZE`² texels; the texture is also a copy source (read back by the tests).
    pub view: wgpu::TextureView,
}

/// One kind of bake dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BakeStep {
    Equirect,
    Sky,
    Downsample,
    ProjectSh,
    Prefilter,
    BrdfLut,
}

impl BakeStep {
    fn program(self) -> &'static ShaderProgram {
        match self {
            Self::Equirect => &ShaderProgram::ENVIRONMENT_EQUIRECT,
            Self::Sky => &ShaderProgram::ENVIRONMENT_SKY,
            Self::Downsample => &ShaderProgram::ENVIRONMENT_DOWNSAMPLE,
            Self::ProjectSh => &ShaderProgram::ENVIRONMENT_SH,
            Self::Prefilter => &ShaderProgram::ENVIRONMENT_PREFILTER,
            Self::BrdfLut => &ShaderProgram::BRDF_LUT,
        }
    }
}

/// Binding numbers of `environment_bake.wgsl` (group 0).
mod binding {
    pub const BAKE: u32 = 0;
    pub const CUBE_OUT: u32 = 1;
    pub const EQUIRECT: u32 = 2;
    pub const CUBE_IN: u32 = 3;
    pub const SOURCE_CUBE: u32 = 4;
    pub const SAMPLER: u32 = 5;
    pub const SH_OUT: u32 = 6;
    pub const LUT_OUT: u32 = 7;
}

fn compute_entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    }
}

fn storage_texture(dimension: wgpu::TextureViewDimension) -> wgpu::BindingType {
    wgpu::BindingType::StorageTexture {
        access: wgpu::StorageTextureAccess::WriteOnly,
        format: CUBE_FORMAT,
        view_dimension: dimension,
    }
}

fn sampled_texture(dimension: wgpu::TextureViewDimension, filterable: bool) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension: dimension,
        multisampled: false,
    }
}

/// The bind group layout of `step`: only the bindings its entry point uses.
fn step_layout(device: &wgpu::Device, step: BakeStep) -> wgpu::BindGroupLayout {
    use wgpu::TextureViewDimension as Dim;
    let uniform = compute_entry(
        binding::BAKE,
        wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(size_of::<BakeUniform>() as u64),
        },
    );
    let cube_out = compute_entry(binding::CUBE_OUT, storage_texture(Dim::D2Array));
    let entries = match step {
        BakeStep::Equirect => vec![
            uniform,
            cube_out,
            compute_entry(binding::EQUIRECT, sampled_texture(Dim::D2, false)),
        ],
        BakeStep::Sky => vec![uniform, cube_out],
        BakeStep::Downsample => vec![
            uniform,
            cube_out,
            compute_entry(binding::CUBE_IN, sampled_texture(Dim::D2Array, false)),
        ],
        BakeStep::ProjectSh => vec![
            compute_entry(binding::CUBE_IN, sampled_texture(Dim::D2Array, false)),
            compute_entry(
                binding::SH_OUT,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(size_of::<EnvironmentShUniform>() as u64),
                },
            ),
        ],
        BakeStep::Prefilter => vec![
            uniform,
            cube_out,
            compute_entry(binding::SOURCE_CUBE, sampled_texture(Dim::Cube, true)),
            compute_entry(
                binding::SAMPLER,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
        ],
        BakeStep::BrdfLut => vec![
            uniform,
            compute_entry(binding::LUT_OUT, storage_texture(Dim::D2)),
        ],
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(step.program().name),
        entries: &entries,
    })
}

/// A compiled bake step.
#[derive(Debug)]
struct StepPipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}

/// One dispatch to record: its step, bind group and workgroup counts.
struct Dispatch {
    step: BakeStep,
    group: wgpu::BindGroup,
    workgroups: [u32; 3],
}

/// The compute pipelines of the environment bake, created on first use.
#[derive(Debug)]
pub(crate) struct Baker {
    module: wgpu::ShaderModule,
    steps: BTreeMap<BakeStep, StepPipeline>,
}

/// Workgroups covering a square of side `size` on each of `layers` layers.
fn workgroups(size: u32, layers: u32) -> [u32; 3] {
    let groups = size.div_ceil(WORKGROUP);
    [groups, groups, layers]
}

impl Baker {
    pub(crate) fn new(device: &wgpu::Device) -> Result<Self, RenderError> {
        let module = shader::create_module(device, ShaderProgram::ENVIRONMENT_SH.file)?;
        Ok(Self {
            module,
            steps: BTreeMap::new(),
        })
    }

    /// Creates the pipelines of `steps` that do not exist yet.
    fn ensure(&mut self, device: &wgpu::Device, steps: &[BakeStep]) -> Result<(), RenderError> {
        for &step in steps {
            if self.steps.contains_key(&step) {
                continue;
            }
            let program = step.program();
            let compiled = catch_errors(device, "creating an environment bake pipeline", || {
                let layout = step_layout(device, step);
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(program.name),
                        bind_group_layouts: &[Some(&layout)],
                        immediate_size: 0,
                    });
                let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(program.name),
                    layout: Some(&pipeline_layout),
                    module: &self.module,
                    entry_point: program.compute,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    cache: None,
                });
                StepPipeline { layout, pipeline }
            })?;
            self.steps.insert(step, compiled);
        }
        Ok(())
    }

    fn layout(&self, step: BakeStep) -> &wgpu::BindGroupLayout {
        &self.steps[&step].layout
    }

    /// Number of bake pipelines created so far (ADR-0193).
    pub(crate) fn pipeline_count(&self) -> usize {
        self.steps.len()
    }

    /// Records `dispatches` in one compute pass and submits them.
    fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        dispatches: &[Dispatch],
    ) {
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(label),
                timestamp_writes: None,
            });
            for dispatch in dispatches {
                pass.set_pipeline(&self.steps[&dispatch.step].pipeline);
                pass.set_bind_group(0, &dispatch.group, &[]);
                let [x, y, z] = dispatch.workgroups;
                pass.dispatch_workgroups(x, y, z);
            }
        }
        queue.submit([encoder.finish()]);
    }

    /// Bakes `maps` from the equirectangular HDR `image` (a 2D view of an `Rgba16Float` or
    /// `Rgba32Float` texture): source cube with mips, SH and specular cube.
    pub(crate) fn bake_equirect(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sampler: &wgpu::Sampler,
        image: &wgpu::TextureView,
        maps: &EnvironmentMaps,
    ) -> Result<(), RenderError> {
        let mut steps = vec![BakeStep::Equirect];
        steps.extend(FILTER_STEPS);
        self.ensure(device, &steps)?;
        let size = maps.source.width();
        let out = mip_view(&maps.source, 0);
        let group = self.group(
            device,
            BakeStep::Equirect,
            &uniform(device, BakeUniform::sized(size, size)),
            &[
                (binding::CUBE_OUT, wgpu::BindingResource::TextureView(&out)),
                (binding::EQUIRECT, wgpu::BindingResource::TextureView(image)),
            ],
        );
        let mut dispatches = vec![Dispatch {
            step: BakeStep::Equirect,
            group,
            workgroups: workgroups(size, 6),
        }];
        dispatches.extend(self.filters(device, sampler, maps));
        self.run(device, queue, "environment bake", &dispatches);
        Ok(())
    }

    /// Bakes `maps` from the procedural `sky` (its radiances with the intensity).
    pub(crate) fn bake_sky(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sampler: &wgpu::Sampler,
        sky: &Sky,
        maps: &EnvironmentMaps,
    ) -> Result<(), RenderError> {
        let mut steps = vec![BakeStep::Sky];
        steps.extend(FILTER_STEPS);
        self.ensure(device, &steps)?;
        let size = maps.source.width();
        let [zenith, horizon, ground] = sky.radiances().map(|[r, g, b]| [r, g, b, 0.0]);
        let params = BakeUniform {
            zenith,
            horizon,
            ground,
            ..BakeUniform::sized(size, size)
        };
        let out = mip_view(&maps.source, 0);
        let group = self.group(
            device,
            BakeStep::Sky,
            &uniform(device, params),
            &[(binding::CUBE_OUT, wgpu::BindingResource::TextureView(&out))],
        );
        let mut dispatches = vec![Dispatch {
            step: BakeStep::Sky,
            group,
            workgroups: workgroups(size, 6),
        }];
        dispatches.extend(self.filters(device, sampler, maps));
        self.run(device, queue, "procedural sky bake", &dispatches);
        Ok(())
    }

    /// The dispatches after the source cube's mip 0: its mips, the SH projection and the
    /// specular prefilter.
    fn filters(
        &self,
        device: &wgpu::Device,
        sampler: &wgpu::Sampler,
        maps: &EnvironmentMaps,
    ) -> Vec<Dispatch> {
        let size = maps.source.width();
        let mips = maps.source.mip_level_count();
        let mut dispatches = Vec::new();
        for mip in 1..mips {
            let side = (size >> mip).max(1);
            let input = mip_view(&maps.source, mip - 1);
            let out = mip_view(&maps.source, mip);
            let group = self.group(
                device,
                BakeStep::Downsample,
                &uniform(device, BakeUniform::sized(side, size)),
                &[
                    (binding::CUBE_OUT, wgpu::BindingResource::TextureView(&out)),
                    (binding::CUBE_IN, wgpu::BindingResource::TextureView(&input)),
                ],
            );
            dispatches.push(Dispatch {
                step: BakeStep::Downsample,
                group,
                workgroups: workgroups(side, 6),
            });
        }

        let sh_mip = (0..mips)
            .find(|&mip| (size >> mip) <= SH_SOURCE_SIZE)
            .unwrap_or(mips - 1);
        let sh_input = mip_view(&maps.source, sh_mip);
        let sh_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("environment sh"),
            layout: self.layout(BakeStep::ProjectSh),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: binding::CUBE_IN,
                    resource: wgpu::BindingResource::TextureView(&sh_input),
                },
                wgpu::BindGroupEntry {
                    binding: binding::SH_OUT,
                    resource: maps.sh.as_entire_binding(),
                },
            ],
        });
        dispatches.push(Dispatch {
            step: BakeStep::ProjectSh,
            group: sh_group,
            workgroups: [1, 1, 1],
        });

        let specular_size = maps.specular.width();
        let max_lod = (mips - 1) as f32;
        for mip in 0..SPECULAR_MIPS {
            let side = (specular_size >> mip).max(1);
            let roughness = mip as f32 / (SPECULAR_MIPS - 1) as f32;
            let mirror_lod = (size as f32 / side as f32).log2().min(max_lod);
            let params = BakeUniform {
                size: [side as f32, size as f32, roughness, max_lod],
                sampling: [PREFILTER_SAMPLES as f32, mirror_lod, 0.0, 0.0],
                ..BakeUniform::zeroed()
            };
            let out = mip_view(&maps.specular, mip);
            let group = self.group(
                device,
                BakeStep::Prefilter,
                &uniform(device, params),
                &[
                    (binding::CUBE_OUT, wgpu::BindingResource::TextureView(&out)),
                    (
                        binding::SOURCE_CUBE,
                        wgpu::BindingResource::TextureView(&maps.source_view),
                    ),
                    (binding::SAMPLER, wgpu::BindingResource::Sampler(sampler)),
                ],
            );
            dispatches.push(Dispatch {
                step: BakeStep::Prefilter,
                group,
                workgroups: workgroups(side, 6),
            });
        }
        dispatches
    }

    /// Computes the split-sum BRDF LUT.
    pub(crate) fn bake_brdf_lut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<BrdfLut, RenderError> {
        self.ensure(device, &[BakeStep::BrdfLut])?;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("brdf lut"),
            size: wgpu::Extent3d {
                width: BRDF_LUT_SIZE,
                height: BRDF_LUT_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: CUBE_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let params = BakeUniform {
            sampling: [BRDF_SAMPLES as f32, 0.0, 0.0, 0.0],
            ..BakeUniform::sized(BRDF_LUT_SIZE, BRDF_LUT_SIZE)
        };
        let group = self.group(
            device,
            BakeStep::BrdfLut,
            &uniform(device, params),
            &[(binding::LUT_OUT, wgpu::BindingResource::TextureView(&view))],
        );
        self.run(
            device,
            queue,
            "brdf lut",
            &[Dispatch {
                step: BakeStep::BrdfLut,
                group,
                workgroups: workgroups(BRDF_LUT_SIZE, 1),
            }],
        );
        Ok(BrdfLut { view })
    }

    /// A bind group of `step` with the uniform `params` and `resources`.
    fn group(
        &self,
        device: &wgpu::Device,
        step: BakeStep,
        params: &wgpu::Buffer,
        resources: &[(u32, wgpu::BindingResource<'_>)],
    ) -> wgpu::BindGroup {
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: binding::BAKE,
            resource: params.as_entire_binding(),
        }];
        entries.extend(
            resources
                .iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                }),
        );
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(step.program().name),
            layout: self.layout(step),
            entries: &entries,
        })
    }
}

/// The steps every environment bake runs after its source.
const FILTER_STEPS: [BakeStep; 3] = [
    BakeStep::Downsample,
    BakeStep::ProjectSh,
    BakeStep::Prefilter,
];

impl BakeUniform {
    /// Parameters with only the output side and the source side set.
    fn sized(output: u32, source: u32) -> Self {
        Self {
            size: [output as f32, source as f32, 0.0, 0.0],
            ..Self::zeroed()
        }
    }
}

/// A uniform buffer holding `params`.
fn uniform(device: &wgpu::Device, params: BakeUniform) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("bake parameters"),
        contents: bytemuck::bytes_of(&params),
        usage: wgpu::BufferUsages::UNIFORM,
    })
}

#[cfg(test)]
mod tests {
    use super::{BakeUniform, EnvironmentShUniform, cube_bytes, full_mips, source_size};

    #[test]
    fn source_cubes_follow_the_image_width() {
        assert_eq!(source_size(2048), 512);
        assert_eq!(source_size(1000), 128, "power of two at or below a quarter");
        assert_eq!(source_size(16), 32, "smallest");
        assert_eq!(source_size(16384), 1024, "largest");
        assert_eq!(full_mips(64), 7);
        assert_eq!(full_mips(1), 1);
        assert_eq!(cube_bytes(2, 2), (4 + 1) * 6 * 8);
        assert_eq!(size_of::<BakeUniform>(), 80);
        assert_eq!(size_of::<EnvironmentShUniform>(), 144);
    }
}
