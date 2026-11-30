//! Bind group layouts and pipelines of the particles (ADR-0151): the simulation and sort compute
//! pipelines and one draw pipeline per mode (sprite or mesh) and view (final or overdraw), all
//! created on first use (ADR-0028: every pipeline is an LLVM compilation on lavapipe) or ahead of
//! it by the warm-up of the effects a world can draw (ADR-0193).

use std::collections::BTreeMap;
use std::num::NonZeroU64;

use super::gpu::{
    GpuEmitterDraw, GpuEmitterParams, GpuParticle, GpuParticleFrame, GpuParticleSlot,
};
use crate::error::RenderError;
use crate::gpu::catch_errors;
use crate::mesh::Vertex;
use crate::pipeline::{
    ADDITIVE, Layouts, MSAA_SAMPLES, RenderSpec, depth_test, hdr_target, render_pipeline,
};
use crate::shader::{self, ShaderProgram};

/// Bind group layouts of the particle passes.
#[derive(Debug)]
pub(crate) struct ParticleLayouts {
    /// Group 1 of the simulation: parameters, draws, slots, particles, order, sorted draws,
    /// prepass depth and normals, frame counts.
    pub simulate: wgpu::BindGroupLayout,
    /// Group 1 of the draws: parameters, draws, particles, order (read only), prepass depth.
    pub draw: wgpu::BindGroupLayout,
    /// Group 2 of the draws: the emitter's texture and its sampler.
    pub texture: wgpu::BindGroupLayout,
}

fn storage(
    binding: u32,
    visibility: wgpu::ShaderStages,
    read_only: bool,
    element: usize,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: NonZeroU64::new(element as u64),
        },
        count: None,
    }
}

fn depth_texture(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn float_texture(
    binding: u32,
    visibility: wgpu::ShaderStages,
    filterable: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

impl ParticleLayouts {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        use wgpu::ShaderStages as Stages;
        let compute = Stages::COMPUTE;
        let vertex = Stages::VERTEX;
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        Self {
            simulate: layout(
                "particle simulation",
                &[
                    storage(0, compute, true, size_of::<GpuEmitterParams>()),
                    storage(1, compute, true, size_of::<GpuEmitterDraw>()),
                    storage(2, compute, true, size_of::<GpuParticleSlot>()),
                    storage(3, compute, false, size_of::<GpuParticle>()),
                    storage(4, compute, false, 4),
                    storage(5, compute, true, 4),
                    depth_texture(6, compute),
                    float_texture(7, compute, false),
                    wgpu::BindGroupLayoutEntry {
                        binding: 8,
                        visibility: compute,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(size_of::<GpuParticleFrame>() as u64),
                        },
                        count: None,
                    },
                ],
            ),
            draw: layout(
                "particle draws",
                &[
                    storage(0, vertex, true, size_of::<GpuEmitterParams>()),
                    storage(1, vertex, true, size_of::<GpuEmitterDraw>()),
                    storage(3, vertex, true, size_of::<GpuParticle>()),
                    storage(4, vertex, true, 4),
                    depth_texture(6, Stages::FRAGMENT),
                ],
            ),
            texture: layout(
                "particle texture",
                &[
                    float_texture(0, Stages::FRAGMENT, true),
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: Stages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            ),
        }
    }
}

/// A draw pipeline of the particles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DrawKey {
    /// Mesh particles (otherwise sprites).
    pub mesh: bool,
    /// The overdraw view's fragment count (otherwise the final image).
    pub overdraw: bool,
}

impl DrawKey {
    fn program(self) -> &'static ShaderProgram {
        match (self.mesh, self.overdraw) {
            (false, false) => &ShaderProgram::PARTICLE_SPRITE,
            (true, false) => &ShaderProgram::PARTICLE_MESH,
            (false, true) => &ShaderProgram::PARTICLE_SPRITE_OVERDRAW,
            (true, true) => &ShaderProgram::PARTICLE_MESH_OVERDRAW,
        }
    }
}

/// The particle pipelines created so far.
#[derive(Debug, Default)]
pub(crate) struct ParticlePipelines {
    simulate_module: Option<wgpu::ShaderModule>,
    draw_module: Option<wgpu::ShaderModule>,
    compute_layout: Option<wgpu::PipelineLayout>,
    simulate: Option<wgpu::ComputePipeline>,
    sort: Option<wgpu::ComputePipeline>,
    draws: BTreeMap<DrawKey, wgpu::RenderPipeline>,
}

impl ParticlePipelines {
    /// Creates the simulation pipeline (and the sort one when `sort`) if missing.
    pub(crate) fn ensure_compute(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        particle: &ParticleLayouts,
        sort: bool,
    ) -> Result<(), RenderError> {
        if self.simulate.is_some() && (!sort || self.sort.is_some()) {
            return Ok(());
        }
        if self.simulate_module.is_none() {
            let file = ShaderProgram::PARTICLE_SIMULATE.file;
            self.simulate_module = Some(shader::create_module(device, file)?);
        }
        let module = self.simulate_module.as_ref().expect("created just above");
        let layout: &wgpu::PipelineLayout = self.compute_layout.get_or_insert_with(|| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("particle simulation"),
                bind_group_layouts: &[
                    Some(&layouts.frame),
                    Some(&particle.simulate),
                    Some(&layouts.lighting),
                    Some(&layouts.indirect),
                ],
                immediate_size: 0,
            })
        });
        let compute = |program: &ShaderProgram| {
            catch_errors(device, "creating a particle pipeline", || {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(program.name),
                    layout: Some(layout),
                    module,
                    entry_point: program.compute,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    cache: None,
                })
            })
        };
        if self.simulate.is_none() {
            self.simulate = Some(compute(&ShaderProgram::PARTICLE_SIMULATE)?);
        }
        if sort && self.sort.is_none() {
            self.sort = Some(compute(&ShaderProgram::PARTICLE_SORT)?);
        }
        Ok(())
    }

    /// Creates the draw pipeline of `key` if missing.
    pub(crate) fn ensure_draw(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        particle: &ParticleLayouts,
        key: DrawKey,
    ) -> Result<(), RenderError> {
        if self.draws.contains_key(&key) {
            return Ok(());
        }
        if self.draw_module.is_none() {
            let file = ShaderProgram::PARTICLE_SPRITE.file;
            self.draw_module = Some(shader::create_module(device, file)?);
        }
        let module = self.draw_module.as_ref().expect("created just above");
        let mesh_buffers = [Some(Vertex::layout())];
        let pipeline = catch_errors(device, "creating a particle pipeline", || {
            render_pipeline(
                device,
                RenderSpec {
                    program: key.program(),
                    module,
                    groups: &[
                        Some(&layouts.frame),
                        Some(&particle.draw),
                        Some(&particle.texture),
                    ],
                    buffers: if key.mesh { &mesh_buffers } else { &[] },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: key.mesh.then_some(wgpu::Face::Back),
                        ..Default::default()
                    },
                    depth: depth_test(false, wgpu::DepthBiasState::default()),
                    samples: MSAA_SAMPLES,
                    target: hdr_target(Some(if key.overdraw {
                        ADDITIVE
                    } else {
                        wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
                    })),
                },
            )
        })?;
        self.draws.insert(key, pipeline);
        Ok(())
    }

    /// Number of pipelines created so far (ADR-0193).
    pub(crate) fn count(&self) -> usize {
        usize::from(self.simulate.is_some()) + usize::from(self.sort.is_some()) + self.draws.len()
    }

    /// The simulation pipeline.
    ///
    /// # Panics
    ///
    /// If [`Self::ensure_compute`] did not run for the frame.
    pub(crate) fn simulate(&self) -> &wgpu::ComputePipeline {
        self.simulate
            .as_ref()
            .expect("ensured while the frame was prepared")
    }

    /// The sort pipeline.
    ///
    /// # Panics
    ///
    /// If [`Self::ensure_compute`] did not run with `sort` for a frame with sorted emitters.
    pub(crate) fn sort(&self) -> &wgpu::ComputePipeline {
        self.sort
            .as_ref()
            .expect("ensured while the frame was prepared")
    }

    /// The draw pipeline of `key`.
    ///
    /// # Panics
    ///
    /// If [`Self::ensure_draw`] did not run for `key` while the frame was prepared.
    pub(crate) fn draw(&self, key: DrawKey) -> &wgpu::RenderPipeline {
        &self.draws[&key]
    }
}

#[cfg(test)]
mod tests {
    use super::DrawKey;
    use crate::shader::ShaderProgram;

    #[test]
    fn every_draw_key_has_a_validated_program() {
        for mesh in [false, true] {
            for overdraw in [false, true] {
                let program = DrawKey { mesh, overdraw }.program();
                assert!(ShaderProgram::ALL.contains(program), "{program:?}");
                assert_eq!(program.file, "particle_draw.wgsl");
            }
        }
        assert!(ShaderProgram::ALL.contains(&ShaderProgram::PARTICLE_SIMULATE));
        assert!(ShaderProgram::ALL.contains(&ShaderProgram::PARTICLE_SORT));
    }
}
