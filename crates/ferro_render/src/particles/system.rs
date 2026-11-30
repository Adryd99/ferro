//! The particles of a renderer (ADR-0150, ADR-0151): the uploaded effects, the live particles
//! of the frame listed by the CPU, the GPU buffers they are simulated in, the simulation's
//! commands and the draws of the transparent pass. Nothing of a frame survives into the next
//! one but buffer capacity and caches.

use std::collections::BTreeMap;

use ferro_core::math::Vec3;

use super::effect::LoadedEffect;
use super::gpu::{
    GpuEmitterDraw, GpuEmitterParams, GpuParticle, GpuParticleFrame, GpuParticleSlot,
    SIMULATE_WORKGROUP,
};
use super::hash::emitter_seed;
use super::pipeline::{DrawKey, ParticleLayouts, ParticlePipelines};
use super::schedule::LiveParticle;
use crate::culling::{Frustum, Sphere};
use crate::error::RenderError;
use crate::gpu::catch_errors;
use crate::handle::{MeshHandle, ParticleEffectHandle, TextureHandle};
use crate::mesh::GpuMesh;
use crate::pipeline::Layouts;
use crate::scene::RenderScene;
use crate::settings::DebugView;
use crate::texture::{self, GpuTexture};

/// Most live particles in one frame (ADR-0151).
pub const MAX_FRAME_PARTICLES: usize = 262_144;
/// Side of the default sprite, a soft disc.
const SPRITE_SIZE: u32 = 64;

/// One emitter of one instance with live particles this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ParticleDraw {
    /// Distance of the instance's origin from the camera.
    pub distance: f32,
    /// Index of its [`GpuEmitterDraw`]: its particles are `first..first + count`.
    pub draw: u32,
    pub first: u32,
    pub count: u32,
    pub texture: Option<TextureHandle>,
    pub mesh: Option<MeshHandle>,
}

/// Counters of the frame's particles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ParticleCounts {
    /// Particles simulated and drawn.
    pub live: u32,
    /// Emitter draws (one draw call each).
    pub draws: u32,
    /// Whether an emitter needs the depth prepass (soft fade, collisions).
    pub needs_depth: bool,
}

/// The CPU lists of the frame, refilled every frame and kept for their capacity.
#[derive(Debug, Default)]
struct FrameLists {
    live: Vec<LiveParticle>,
    slots: Vec<GpuParticleSlot>,
    gpu_draws: Vec<GpuEmitterDraw>,
    /// Draws farthest first (ties in scene and file order).
    draws: Vec<ParticleDraw>,
    /// Draws whose particles the GPU sorts (`Alpha`), by [`GpuEmitterDraw`] index.
    sorted: Vec<u32>,
    needs_depth: bool,
    /// The draws need the overdraw pipelines (else the final ones).
    overdraw: bool,
}

/// GPU buffers of the frame's particles, grown to powers of two.
#[derive(Debug)]
struct FrameBuffers {
    particle_capacity: usize,
    draw_capacity: usize,
    slots: wgpu::Buffer,
    particles: wgpu::Buffer,
    order: wgpu::Buffer,
    draws: wgpu::Buffer,
    sorted: wgpu::Buffer,
    counts: wgpu::Buffer,
}

/// Bind groups of the frame: group 1 of the simulation and of the draws.
#[derive(Debug)]
struct FrameGroups {
    simulate: wgpu::BindGroup,
    draw: wgpu::BindGroup,
}

/// The particles of a renderer.
#[derive(Debug)]
pub(crate) struct ParticleSystem {
    layouts: ParticleLayouts,
    pipelines: ParticlePipelines,
    effects: Vec<LoadedEffect>,
    /// Index of the first parameters of each effect in `params_buffer`.
    first_params: Vec<u32>,
    /// Parameters of every emitter of every effect; rebuilt when an effect changes.
    params_buffer: Option<wgpu::Buffer>,
    params_dirty: bool,
    sprite: GpuTexture,
    /// GPU memory of `sprite` with its mips.
    sprite_bytes: u64,
    sampler: wgpu::Sampler,
    texture_groups: BTreeMap<Option<TextureHandle>, wgpu::BindGroup>,
    frame: FrameLists,
    buffers: Option<FrameBuffers>,
    groups: Option<FrameGroups>,
}

/// A storage buffer of `count` elements of `element` bytes (at least one).
fn buffer(
    device: &wgpu::Device,
    label: &str,
    count: usize,
    element: usize,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (count.max(1) * element) as u64,
        usage,
        mapped_at_creation: false,
    })
}

impl FrameBuffers {
    fn new(device: &wgpu::Device, particles: usize, draws: usize) -> Self {
        let particle_capacity = particles.max(1).next_power_of_two();
        let draw_capacity = draws.max(1).next_power_of_two();
        let upload = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        // Copy sources too: tests read the simulated particles back.
        let written = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        Self {
            particle_capacity,
            draw_capacity,
            slots: buffer(
                device,
                "particle slots",
                particle_capacity,
                size_of::<GpuParticleSlot>(),
                upload,
            ),
            particles: buffer(
                device,
                "particles",
                particle_capacity,
                size_of::<GpuParticle>(),
                written,
            ),
            order: buffer(device, "particle order", particle_capacity, 4, written),
            draws: buffer(
                device,
                "particle draws",
                draw_capacity,
                size_of::<GpuEmitterDraw>(),
                upload,
            ),
            sorted: buffer(device, "sorted particle draws", draw_capacity, 4, upload),
            counts: buffer(
                device,
                "particle counts",
                1,
                size_of::<GpuParticleFrame>(),
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
        }
    }

    fn fits(&self, particles: usize, draws: usize) -> bool {
        particles <= self.particle_capacity && draws <= self.draw_capacity
    }
}

impl ParticleSystem {
    /// The layouts, the default sprite and its sampler; pipelines and buffers come with the
    /// first frame that has particles.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        adapter: &str,
    ) -> Result<Self, RenderError> {
        let label = "default particle sprite";
        let disc = crate::procedural::soft_disc(SPRITE_SIZE);
        let sprite = texture::upload(device, queue, adapter, label, &disc).map_err(|source| {
            RenderError::Texture {
                label: label.to_owned(),
                source,
            }
        })?;
        let sprite_bytes = disc.mips.iter().map(|mip| mip.len() as u64).sum();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("particle sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Ok(Self {
            layouts: ParticleLayouts::new(device),
            pipelines: ParticlePipelines::default(),
            effects: Vec::new(),
            first_params: Vec::new(),
            params_buffer: None,
            params_dirty: true,
            sprite,
            sprite_bytes,
            sampler,
            texture_groups: BTreeMap::new(),
            frame: FrameLists::default(),
            buffers: None,
            groups: None,
        })
    }

    /// GPU memory of the default sprite and its mips.
    pub(crate) fn sprite_bytes(&self) -> u64 {
        self.sprite_bytes
    }

    /// Number of uploaded effects.
    pub(crate) fn effect_count(&self) -> usize {
        self.effects.len()
    }

    /// Adds `effect` and returns its handle.
    pub(crate) fn add(
        &mut self,
        effect: LoadedEffect,
    ) -> Result<ParticleEffectHandle, RenderError> {
        let index =
            u32::try_from(self.effects.len()).map_err(|_| RenderError::TooManyResources {
                kind: "particle effect",
                max: u32::MAX,
            })?;
        self.effects.push(effect);
        self.params_changed();
        Ok(ParticleEffectHandle::new(index))
    }

    /// Recomputes where the parameters of every effect start and marks the GPU copy stale.
    fn params_changed(&mut self) {
        self.first_params.clear();
        let mut next = 0_u32;
        for effect in &self.effects {
            self.first_params.push(next);
            next = next.saturating_add(u32::try_from(effect.emitters.len()).unwrap_or(u32::MAX));
        }
        self.params_dirty = true;
    }

    /// Replaces effect `handle` (hot reload): instances keep the handle.
    pub(crate) fn replace(
        &mut self,
        handle: ParticleEffectHandle,
        effect: LoadedEffect,
    ) -> Result<(), RenderError> {
        let loaded = self.effects.len();
        let slot = self
            .effects
            .get_mut(handle.slot())
            .ok_or(RenderError::UnknownHandle {
                kind: "particle effect",
                index: handle.index(),
                loaded,
            })?;
        *slot = effect;
        self.params_changed();
        Ok(())
    }

    /// The label effect `handle` was uploaded with.
    pub(crate) fn label(&self, handle: ParticleEffectHandle) -> Option<&str> {
        self.effects.get(handle.slot()).map(|e| e.label.as_str())
    }

    /// Lists the live particles of `scene` (handles already checked) for `view`: the emitters
    /// inside `frustum`, their particles by the calendar and the ring pool (ADR-0150), and the
    /// draws farthest first. Nothing in views that do not show particles.
    pub(crate) fn plan(
        &mut self,
        scene: &RenderScene,
        frustum: &Frustum,
        view: DebugView,
    ) -> Result<ParticleCounts, RenderError> {
        let frame = &mut self.frame;
        frame.live.clear();
        frame.slots.clear();
        frame.gpu_draws.clear();
        frame.draws.clear();
        frame.sorted.clear();
        frame.needs_depth = false;
        frame.overdraw = view == DebugView::Overdraw;
        self.groups = None;
        if !matches!(view, DebugView::Final | DebugView::Overdraw) {
            return Ok(ParticleCounts::default());
        }
        let eye = scene.camera.transform.translation;
        for instance in &scene.particles {
            let age = instance.age(scene.time);
            let Some(effect) = self.effects.get(instance.effect.slot()) else {
                continue;
            };
            if age.is_nan() || age < 0.0 {
                continue;
            }
            let stop = instance.stop_time.map(|stop| stop - instance.start_time);
            let origin = instance.transform.transform_point3(Vec3::ZERO);
            let distance = origin.distance(eye);
            for (index, emitter) in effect.emitters.iter().enumerate() {
                let shape = Sphere {
                    center: Vec3::ZERO,
                    radius: emitter.extent,
                }
                .transformed(&instance.transform);
                let bounds = Sphere {
                    radius: shape.radius + emitter.reach,
                    ..shape
                };
                if !frustum.intersects(&bounds) {
                    continue;
                }
                let emitter_index = u32::try_from(index).unwrap_or(u32::MAX);
                let seed = emitter_seed(instance.seed, emitter.file_seed, emitter_index);
                frame.live.clear();
                emitter.schedule.live(
                    age,
                    stop,
                    emitter.pool,
                    emitter.lifetime,
                    seed,
                    &mut frame.live,
                );
                if frame.live.is_empty() {
                    continue;
                }
                let total = frame.slots.len() + frame.live.len();
                if total > MAX_FRAME_PARTICLES {
                    return Err(RenderError::InvalidScene {
                        field: "particles".to_owned(),
                        expected: format!(
                            "at most {MAX_FRAME_PARTICLES} live particles per frame (ADR-0151)"
                        ),
                        found: format!("at least {total}"),
                    });
                }
                let draw = u32::try_from(frame.gpu_draws.len()).unwrap_or(u32::MAX);
                let first = u32::try_from(frame.slots.len()).unwrap_or(u32::MAX);
                let count = u32::try_from(frame.live.len()).unwrap_or(u32::MAX);
                frame
                    .slots
                    .extend(frame.live.iter().map(|particle| GpuParticleSlot {
                        // The random numbers wrap after 2^32 births.
                        index: particle.index as u32,
                        draw,
                        age: particle.age,
                        lifetime: particle.lifetime,
                    }));
                let params = self.first_params.get(instance.effect.slot()).copied();
                frame.gpu_draws.push(GpuEmitterDraw::new(
                    &instance.transform,
                    params.unwrap_or(0) + emitter_index,
                    seed,
                    first,
                    count,
                ));
                frame.draws.push(ParticleDraw {
                    distance,
                    draw,
                    first,
                    count,
                    texture: emitter.texture,
                    mesh: emitter.mesh,
                });
                if emitter.sorted {
                    frame.sorted.push(draw);
                }
                frame.needs_depth |= emitter.needs_depth;
            }
        }
        // Farthest first; the sort is stable, so ties keep the scene and file order.
        frame
            .draws
            .sort_by(|a, b| b.distance.total_cmp(&a.distance));
        Ok(ParticleCounts {
            live: u32::try_from(frame.slots.len()).unwrap_or(u32::MAX),
            draws: u32::try_from(frame.draws.len()).unwrap_or(u32::MAX),
            needs_depth: frame.needs_depth,
        })
    }

    /// Distances of the frame's draws, farthest first (for the transparent order).
    pub(crate) fn distances_into(&self, out: &mut Vec<f32>) {
        out.clear();
        out.extend(self.frame.draws.iter().map(|draw| draw.distance));
    }

    /// Creates the pipelines and texture bind groups the planned frame needs and uploads its
    /// lists; `textures` are the renderer's.
    pub(crate) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layouts: &Layouts,
        textures: &[GpuTexture],
    ) -> Result<(), RenderError> {
        if self.frame.draws.is_empty() {
            return Ok(());
        }
        catch_errors(device, "preparing the particles", || {
            self.upload_inner(device, queue, layouts, textures)
        })?
    }

    fn upload_inner(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layouts: &Layouts,
        textures: &[GpuTexture],
    ) -> Result<(), RenderError> {
        let sort = !self.frame.sorted.is_empty();
        self.pipelines
            .ensure_compute(device, layouts, &self.layouts, sort)?;
        let overdraw = self.frame.overdraw;
        for mesh in [false, true] {
            if self
                .frame
                .draws
                .iter()
                .any(|draw| draw.mesh.is_some() == mesh)
            {
                self.pipelines.ensure_draw(
                    device,
                    layouts,
                    &self.layouts,
                    DrawKey { mesh, overdraw },
                )?;
            }
        }
        let sources = TextureSources {
            layout: &self.layouts.texture,
            sampler: &self.sampler,
            sprite: &self.sprite,
            textures,
        };
        for draw in &self.frame.draws {
            sources.ensure_group(device, &mut self.texture_groups, draw.texture)?;
        }
        if self.params_dirty || self.params_buffer.is_none() {
            // In effect order, as `first_params` counts them.
            let params: Vec<GpuEmitterParams> = self
                .effects
                .iter()
                .flat_map(|effect| effect.emitters.iter().map(|emitter| emitter.params))
                .collect();
            let buffer = buffer(
                device,
                "particle parameters",
                params.len(),
                size_of::<GpuEmitterParams>(),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );
            if !params.is_empty() {
                queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&params));
            }
            self.params_buffer = Some(buffer);
            self.params_dirty = false;
        }
        let frame = &self.frame;
        let (particles, draws) = (frame.slots.len(), frame.gpu_draws.len());
        let buffers = match self.buffers.take() {
            Some(buffers) if buffers.fits(particles, draws) => buffers,
            _ => FrameBuffers::new(device, particles, draws),
        };
        queue.write_buffer(&buffers.slots, 0, bytemuck::cast_slice(&frame.slots));
        queue.write_buffer(&buffers.draws, 0, bytemuck::cast_slice(&frame.gpu_draws));
        if !frame.sorted.is_empty() {
            queue.write_buffer(&buffers.sorted, 0, bytemuck::cast_slice(&frame.sorted));
        }
        let counts = GpuParticleFrame {
            counts: [
                u32::try_from(particles).unwrap_or(u32::MAX),
                u32::try_from(draws).unwrap_or(u32::MAX),
                u32::try_from(frame.sorted.len()).unwrap_or(u32::MAX),
                0,
            ],
        };
        queue.write_buffer(&buffers.counts, 0, bytemuck::bytes_of(&counts));
        self.buffers = Some(buffers);
        Ok(())
    }

    /// Prepares now what drawing the effects `handles` needs (ADR-0193): the simulation
    /// pipeline, the sort pipeline when an emitter blends `Alpha`, the draw pipeline of every
    /// render mode the emitters use (sprites, meshes) for the final image, and the bind groups
    /// of their textures. Returns whether an emitter needs the depth prepass (a soft fade or
    /// collisions); `textures` are the renderer's.
    pub(crate) fn warm_up(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        textures: &[GpuTexture],
        handles: &[ParticleEffectHandle],
    ) -> Result<bool, RenderError> {
        let loaded = self.effects.len();
        let (mut sort, mut sprites, mut meshes, mut needs_depth) = (false, false, false, false);
        for handle in handles {
            let effect = self
                .effects
                .get(handle.slot())
                .ok_or(RenderError::UnknownHandle {
                    kind: "particle effect",
                    index: handle.index(),
                    loaded,
                })?;
            for emitter in &effect.emitters {
                sort |= emitter.sorted;
                needs_depth |= emitter.needs_depth;
                if emitter.mesh.is_some() {
                    meshes = true;
                } else {
                    sprites = true;
                }
            }
        }
        if !(sprites || meshes) {
            return Ok(needs_depth);
        }
        catch_errors(device, "preparing the particle pipelines", || {
            self.pipelines
                .ensure_compute(device, layouts, &self.layouts, sort)?;
            for (mesh, used) in [(false, sprites), (true, meshes)] {
                if used {
                    let key = DrawKey {
                        mesh,
                        overdraw: false,
                    };
                    self.pipelines
                        .ensure_draw(device, layouts, &self.layouts, key)?;
                }
            }
            let sources = TextureSources {
                layout: &self.layouts.texture,
                sampler: &self.sampler,
                sprite: &self.sprite,
                textures,
            };
            for handle in handles {
                let emitters = self
                    .effects
                    .get(handle.slot())
                    .map_or(&[][..], |effect| &effect.emitters[..]);
                for emitter in emitters {
                    sources.ensure_group(device, &mut self.texture_groups, emitter.texture)?;
                }
            }
            Ok::<(), RenderError>(())
        })??;
        Ok(needs_depth)
    }

    /// Number of particle pipelines created so far (ADR-0193).
    pub(crate) fn pipeline_count(&self) -> usize {
        self.pipelines.count()
    }

    /// Creates the frame's bind groups with the prepass of the targets it renders into.
    pub(crate) fn bind(
        &mut self,
        device: &wgpu::Device,
        prepass_depth: &wgpu::TextureView,
        prepass_normals: &wgpu::TextureView,
    ) -> Result<(), RenderError> {
        self.groups = None;
        let (Some(buffers), Some(params)) = (&self.buffers, &self.params_buffer) else {
            return Ok(());
        };
        if self.frame.draws.is_empty() {
            return Ok(());
        }
        let depth = wgpu::BindGroupEntry {
            binding: 6,
            resource: wgpu::BindingResource::TextureView(prepass_depth),
        };
        let groups = catch_errors(device, "binding the particles", || FrameGroups {
            simulate: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("particle simulation"),
                layout: &self.layouts.simulate,
                entries: &[
                    entry(0, params),
                    entry(1, &buffers.draws),
                    entry(2, &buffers.slots),
                    entry(3, &buffers.particles),
                    entry(4, &buffers.order),
                    entry(5, &buffers.sorted),
                    depth.clone(),
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(prepass_normals),
                    },
                    entry(8, &buffers.counts),
                ],
            }),
            draw: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("particle draws"),
                layout: &self.layouts.draw,
                entries: &[
                    entry(0, params),
                    entry(1, &buffers.draws),
                    entry(3, &buffers.particles),
                    entry(4, &buffers.order),
                    depth.clone(),
                ],
            }),
        })?;
        self.groups = Some(groups);
        Ok(())
    }

    /// Records the simulation and the sort of the frame into `pass`; groups 0, 2 and 3 are the
    /// frame uniform, the lighting group (shadow map) and the indirect light.
    pub(crate) fn encode_simulation(
        &self,
        pass: &mut wgpu::ComputePass<'_>,
        frame_group: &wgpu::BindGroup,
        lighting_group: &wgpu::BindGroup,
        indirect_group: &wgpu::BindGroup,
    ) {
        let Some(groups) = &self.groups else {
            return;
        };
        let particles = u32::try_from(self.frame.slots.len()).unwrap_or(u32::MAX);
        pass.set_pipeline(self.pipelines.simulate());
        pass.set_bind_group(0, frame_group, &[]);
        pass.set_bind_group(1, &groups.simulate, &[]);
        pass.set_bind_group(2, lighting_group, &[]);
        pass.set_bind_group(3, indirect_group, &[]);
        pass.dispatch_workgroups(particles.div_ceil(SIMULATE_WORKGROUP), 1, 1);
        if !self.frame.sorted.is_empty() {
            pass.set_pipeline(self.pipelines.sort());
            let sorted = u32::try_from(self.frame.sorted.len()).unwrap_or(u32::MAX);
            pass.dispatch_workgroups(sorted, 1, 1);
        }
    }

    /// Records draw `index` of [`Self::draws`] into `pass` (group 0, the frame, is bound);
    /// returns its draw calls and triangles.
    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        index: usize,
        meshes: &[GpuMesh],
    ) -> (u32, u64) {
        let (Some(groups), Some(draw)) = (&self.groups, self.frame.draws.get(index)) else {
            return (0, 0);
        };
        let Some(texture) = self.texture_groups.get(&draw.texture) else {
            return (0, 0);
        };
        let overdraw = self.frame.overdraw;
        let instances = draw.first..draw.first + draw.count;
        pass.set_bind_group(1, &groups.draw, &[]);
        pass.set_bind_group(2, texture, &[]);
        match draw.mesh.and_then(|mesh| meshes.get(mesh.slot())) {
            Some(mesh) => {
                pass.set_pipeline(self.pipelines.draw(DrawKey {
                    mesh: true,
                    overdraw,
                }));
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, instances);
                (1, u64::from(mesh.triangle_count) * u64::from(draw.count))
            }
            None => {
                pass.set_pipeline(self.pipelines.draw(DrawKey {
                    mesh: false,
                    overdraw,
                }));
                pass.draw(0..6, instances);
                (1, 2 * u64::from(draw.count))
            }
        }
    }

    /// The simulated particles of the last frame, read back (tests).
    #[cfg(test)]
    pub(crate) fn read_particles(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Vec<GpuParticle> {
        let count = self.frame.slots.len();
        let Some(buffers) = &self.buffers else {
            return Vec::new();
        };
        let bytes = read_buffer(
            device,
            queue,
            &buffers.particles,
            count * size_of::<GpuParticle>(),
        );
        bytemuck::pod_collect_to_vec(&bytes)
    }

    /// The draw order of the last frame's particles, read back (tests).
    #[cfg(test)]
    pub(crate) fn read_order(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<u32> {
        let count = self.frame.slots.len();
        let Some(buffers) = &self.buffers else {
            return Vec::new();
        };
        let bytes = read_buffer(device, queue, &buffers.order, count * 4);
        bytemuck::pod_collect_to_vec(&bytes)
    }

    /// The slots of the last frame (tests).
    #[cfg(test)]
    pub(crate) fn slots(&self) -> &[GpuParticleSlot] {
        &self.frame.slots
    }
}

/// What the texture bind groups of the particles are made of: their layout and sampler, the
/// default sprite and the renderer's textures.
struct TextureSources<'a> {
    layout: &'a wgpu::BindGroupLayout,
    sampler: &'a wgpu::Sampler,
    sprite: &'a GpuTexture,
    textures: &'a [GpuTexture],
}

impl TextureSources<'_> {
    /// Creates the bind group of `texture` (the default sprite for `None`) in `groups` if it is
    /// not there; a handle without a texture is left for the frame's checks.
    fn ensure_group(
        &self,
        device: &wgpu::Device,
        groups: &mut BTreeMap<Option<TextureHandle>, wgpu::BindGroup>,
        texture: Option<TextureHandle>,
    ) -> Result<(), RenderError> {
        if groups.contains_key(&texture) {
            return Ok(());
        }
        let view = match texture {
            Some(handle) => match self.textures.get(handle.slot()) {
                Some(texture) => &texture.view,
                None => return Ok(()),
            },
            None => &self.sprite.view,
        };
        // A scope of its own: a group that fails is never cached, so a later frame tries again
        // and reports the error again instead of drawing with an invalid group.
        let group = catch_errors(device, "binding a particle texture", || {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("particle texture"),
                layout: self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(self.sampler),
                    },
                ],
            })
        })?;
        groups.insert(texture, group);
        Ok(())
    }
}

/// The first `size` bytes of `buffer` (tests).
#[cfg(test)]
fn read_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    size: usize,
) -> Vec<u8> {
    let size = (size as u64).max(4);
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("particle readback"),
        size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, size);
    let submission = queue.submit([encoder.finish()]);
    crate::readback::map_read(device, submission, &[("particle readback", &staging)])
        .expect("readback");
    let data = staging.get_mapped_range(..).expect("mapped").to_vec();
    staging.unmap();
    data
}

/// The bind group entry of the whole `buffer` at `binding`.
fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}
