//! The frame as an explicit list of passes (design §6, ADR-0028): every pass is a module that
//! declares what it reads and writes ([`PassInfo`]) and records its commands; [`FRAME_PASSES`]
//! is the order, checked by a test without a GPU. There is no scheduler.

pub(crate) mod bloom;
pub(crate) mod light_culling;
pub(crate) mod opaque;
pub(crate) mod particles;
pub(crate) mod prepass;
pub(crate) mod shadow;
pub(crate) mod sky;
pub(crate) mod ssao;
pub(crate) mod tonemap;
pub(crate) mod transparent;

use crate::capture::PassMetrics;
use crate::draw::{Batch, FramePlan};
use crate::material::GpuMaterial;
use crate::mesh::GpuMesh;
use crate::particles::{ParticleSystem, TransparentItem};
use crate::pipeline::{EffectKey, PipelineKey, Pipelines};
use crate::resources::FrameResources;
use crate::settings::DebugView;
use crate::target::SceneTargets;
use crate::timing::GpuTimer;

/// A resource of the frame that passes read and write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameResource {
    /// The sun's cascaded shadow map (ADR-0029).
    ShadowMap,
    /// Single-sample depth of the prepass.
    PrepassDepth,
    /// Single-sample world normals of the prepass.
    PrepassNormals,
    /// Light indices per cluster (ADR-0100).
    LightClusters,
    /// Decal indices per cluster (ADR-0153).
    DecalClusters,
    /// Half-resolution screen-space occlusion (ADR-0103).
    AmbientOcclusion,
    /// Multisampled HDR color.
    SceneColor,
    /// Multisampled depth.
    SceneDepth,
    /// Resolved single-sample HDR image.
    HdrImage,
    /// The bloom chain (ADR-0104).
    Bloom,
    /// The simulated particles of the frame and their draw order (ADR-0151).
    Particles,
    /// The sRGB output (capture texture or window frame).
    Output,
}

/// What a pass reads and writes: its declared inputs and outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PassInfo {
    /// Name in the metrics and GPU labels.
    pub name: &'static str,
    /// Resources the pass needs, written by earlier passes.
    pub reads: &'static [FrameResource],
    /// Resources the pass produces or changes.
    pub writes: &'static [FrameResource],
}

/// The passes of a frame in execution order; the position is also the timestamp slot.
pub(crate) const FRAME_PASSES: [PassInfo; 10] = [
    shadow::INFO,
    prepass::INFO,
    light_culling::INFO,
    ssao::INFO,
    opaque::INFO,
    sky::INFO,
    particles::INFO,
    transparent::INFO,
    bloom::INFO,
    tonemap::INFO,
];

/// Slots of the passes in [`FRAME_PASSES`].
pub(crate) const SHADOW: usize = 0;
pub(crate) const PREPASS: usize = 1;
pub(crate) const LIGHT_CULLING: usize = 2;
pub(crate) const SSAO: usize = 3;
pub(crate) const OPAQUE: usize = 4;
pub(crate) const SKY: usize = 5;
pub(crate) const PARTICLES: usize = 6;
pub(crate) const TRANSPARENT: usize = 7;
pub(crate) const BLOOM: usize = 8;
pub(crate) const TONEMAP: usize = 9;

/// Counters of pass `index` before its GPU time is known.
pub(crate) fn pass_counters(index: usize, draw_calls: u32, triangles: u64) -> PassMetrics {
    PassMetrics {
        name: FRAME_PASSES[index].name.to_owned(),
        draw_calls,
        triangles,
        gpu_ms: None,
    }
}

/// Everything the passes of one frame draw with; the frame is planned and its pipelines and
/// buffers are ready.
pub(crate) struct FrameContext<'a> {
    pub plan: &'a FramePlan,
    pub view: DebugView,
    /// Whether the SSAO pass computes occlusion (ADR-0103).
    pub ssao: bool,
    /// Whether the depth prepass draws: for the SSAO or the particles (ADR-0151).
    pub prepass: bool,
    /// The frame's particles, simulated and drawn (ADR-0151).
    pub particles: &'a ParticleSystem,
    /// The draws of the transparent pass, farthest first: mesh batches and emitters.
    pub transparent: &'a [TransparentItem],
    /// Levels of the bloom chain, 0 without bloom (ADR-0104).
    pub bloom_levels: u32,
    pub meshes: &'a [GpuMesh],
    pub materials: &'a [GpuMaterial],
    pub pipelines: &'a Pipelines,
    pub resources: &'a FrameResources,
    pub frame_group: &'a wgpu::BindGroup,
    /// Group 3 of the forward passes: SSAO and indirect light (ADR-0102).
    pub indirect_group: &'a wgpu::BindGroup,
    /// Group 1 of the sky pass: the environment cube.
    pub sky_group: &'a wgpu::BindGroup,
    /// Group 2 of the tonemap pass: the color grading LUT.
    pub lut_group: &'a wgpu::BindGroup,
    pub instances: &'a wgpu::Buffer,
    pub targets: &'a SceneTargets,
    pub timer: Option<&'a GpuTimer>,
}

/// Draw calls and triangles of a list of batches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DrawCounts {
    pub draw_calls: u32,
    pub triangles: u64,
}

impl DrawCounts {
    fn add(&mut self, other: Self) {
        self.draw_calls += other.draw_calls;
        self.triangles += other.triangles;
    }
}

impl FrameContext<'_> {
    /// Draws `batches` with the pipeline `key_of` gives; `material_group` says whether a batch
    /// binds its material at group 1. Vertex buffers are mesh (slot 0) and instances (slot 1).
    pub(crate) fn draw_batches(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[Batch],
        key_of: impl Fn(&Batch) -> PipelineKey,
        material_group: impl Fn(&Batch) -> bool,
    ) -> DrawCounts {
        let mut counts = DrawCounts::default();
        pass.set_vertex_buffer(1, self.instances.slice(..));
        let mut bound_key = None;
        let mut bound_material = None;
        let mut bound_mesh = None;
        for batch in batches {
            let key = key_of(batch);
            let mesh = &self.meshes[batch.mesh.slot()];
            if bound_key != Some(key) {
                pass.set_pipeline(self.pipelines.mesh(key));
                bound_key = Some(key);
            }
            if material_group(batch) && bound_material != Some(batch.material) {
                pass.set_bind_group(1, &self.materials[batch.material.slot()].bind_group, &[]);
                bound_material = Some(batch.material);
            }
            if bound_mesh != Some(batch.mesh) {
                pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                bound_mesh = Some(batch.mesh);
            }
            pass.draw_indexed(0..mesh.index_count, 0, batch.instances.clone());
            counts.add(batch_counts(mesh, batch));
        }
        counts
    }

    /// Draws `batches` as wireframes: the mesh is read as storage (group 1) and drawn without
    /// indices, the instances are vertex slot 0 (ADR-0101).
    pub(crate) fn draw_wireframes(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &[Batch],
    ) -> DrawCounts {
        let mut counts = DrawCounts::default();
        pass.set_vertex_buffer(0, self.instances.slice(..));
        for batch in batches {
            let mesh = &self.meshes[batch.mesh.slot()];
            let key = wireframe_pipeline(batch);
            pass.set_pipeline(self.pipelines.mesh(key));
            pass.set_bind_group(1, &mesh.wireframe_group, &[]);
            pass.draw(0..mesh.index_count, batch.instances.clone());
            counts.add(batch_counts(mesh, batch));
        }
        counts
    }
}

/// The wireframe pipeline of `batch`: it draws the faces the other passes draw.
fn wireframe_pipeline(batch: &Batch) -> PipelineKey {
    PipelineKey::Wireframe {
        alpha_tested: batch.model.is_alpha_tested(),
        mirrored: batch.mirrored,
    }
}

fn batch_counts(mesh: &GpuMesh, batch: &Batch) -> DrawCounts {
    DrawCounts {
        draw_calls: 1,
        triangles: u64::from(mesh.triangle_count)
            * u64::from(batch.instances.end - batch.instances.start),
    }
}

/// The mesh pipelines a frame of `plan` in `view` draws with, once per batch that uses them
/// (repeats included: creating a pipeline that exists is a lookup); `prepass` says whether the
/// depth prepass draws (for the SSAO or the particles).
pub(crate) fn required_pipelines(
    plan: &FramePlan,
    view: DebugView,
    prepass: bool,
) -> impl Iterator<Item = PipelineKey> + '_ {
    let shadows = plan.shadows.iter().flatten().map(shadow::pipeline);
    let prepass = plan
        .opaque
        .iter()
        .filter(move |_| prepass)
        .map(prepass::pipeline);
    let camera = plan.opaque.iter().chain(&plan.transparent);
    let wireframe = camera
        .clone()
        .filter(move |_| view == DebugView::Wireframe)
        .map(wireframe_pipeline);
    let overdraw = camera
        .clone()
        .filter(move |_| view == DebugView::Overdraw)
        .map(|batch| PipelineKey::Overdraw {
            model: batch.model,
            mirrored: batch.mirrored,
        });
    let forward = camera
        .filter(move |_| !matches!(view, DebugView::Wireframe | DebugView::Overdraw))
        .map(|batch| PipelineKey::Forward {
            model: batch.model,
            mirrored: batch.mirrored,
        });
    let outlines = plan
        .outlines
        .iter()
        .filter(move |_| view == DebugView::Final)
        .map(|batch| PipelineKey::Outline {
            mirrored: batch.mirrored,
        });
    shadows
        .chain(prepass)
        .chain(wireframe)
        .chain(overdraw)
        .chain(forward)
        .chain(outlines)
}

/// The effect pipelines a frame draws with: the SSAO chain when it computes occlusion, the
/// bloom chain when it has bloom levels.
pub(crate) fn required_effects(ssao: bool, bloom_levels: u32) -> impl Iterator<Item = EffectKey> {
    let ssao = EffectKey::SSAO.into_iter().filter(move |_| ssao);
    let bloom = EffectKey::BLOOM
        .into_iter()
        .filter(move |_| bloom_levels > 0);
    ssao.chain(bloom)
}

/// Records the passes of one frame, in the order of [`FRAME_PASSES`]; the tonemap pass writes
/// into `output`. Returns the counters of every pass.
pub(crate) fn encode_frame(
    ctx: &FrameContext<'_>,
    encoder: &mut wgpu::CommandEncoder,
    output: &tonemap::Output<'_>,
) -> Vec<PassMetrics> {
    vec![
        shadow::encode(ctx, encoder),
        prepass::encode(ctx, encoder),
        light_culling::encode(ctx, encoder),
        ssao::encode(ctx, encoder),
        opaque::encode(ctx, encoder),
        sky::encode(ctx, encoder),
        particles::encode(ctx, encoder),
        transparent::encode(ctx, encoder),
        bloom::encode(ctx, encoder),
        tonemap::encode(ctx, encoder, output),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        BLOOM, FRAME_PASSES, FrameResource, LIGHT_CULLING, OPAQUE, PARTICLES, PREPASS, SHADOW, SKY,
        SSAO, TONEMAP, TRANSPARENT, pass_counters, required_effects, required_pipelines,
    };
    use crate::draw::{Batch, FramePlan};
    use crate::handle::{MaterialHandle, MeshHandle};
    use crate::material::MaterialModel;
    use crate::pipeline::{EffectKey, PipelineKey};
    use crate::settings::DebugView;

    #[test]
    fn passes_run_in_the_order_of_adr_0028_and_adr_0151() {
        let names: Vec<_> = FRAME_PASSES.iter().map(|pass| pass.name).collect();
        assert_eq!(
            names,
            [
                "shadow",
                "depth_prepass",
                "light_culling",
                "ssao",
                "opaque",
                "sky",
                "particles",
                "transparent",
                "bloom",
                "tonemap"
            ]
        );
        let slots = [
            SHADOW,
            PREPASS,
            LIGHT_CULLING,
            SSAO,
            OPAQUE,
            SKY,
            PARTICLES,
            TRANSPARENT,
            BLOOM,
            TONEMAP,
        ];
        assert_eq!(slots, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let pass = pass_counters(SKY, 1, 1);
        assert_eq!((pass.name.as_str(), pass.gpu_ms), ("sky", None));
    }

    #[test]
    fn effects_compile_only_for_the_chains_that_run() {
        assert_eq!(required_effects(false, 0).count(), 0);
        assert_eq!(
            required_effects(true, 0).collect::<Vec<_>>(),
            EffectKey::SSAO
        );
        let both: Vec<_> = required_effects(true, 6).collect();
        assert!(both.contains(&EffectKey::BloomUp) && both.contains(&EffectKey::Gtao));
        let bloom: Vec<_> = required_effects(false, 6).collect();
        assert_eq!(bloom, EffectKey::BLOOM);
    }

    #[test]
    fn every_pass_reads_what_earlier_passes_wrote() {
        let mut written: Vec<FrameResource> = Vec::new();
        for pass in FRAME_PASSES {
            for resource in pass.reads {
                assert!(
                    written.contains(resource),
                    "`{}` reads {resource:?} before any pass writes it",
                    pass.name
                );
            }
            assert!(!pass.writes.is_empty(), "`{}` writes nothing", pass.name);
            written.extend(pass.writes);
        }
        // The frame ends in the output; the opaque pass sees shadows, clusters and SSAO, the
        // tonemap pass the bloom.
        assert!(written.contains(&FrameResource::Output));
        let opaque = FRAME_PASSES[OPAQUE];
        assert!(opaque.reads.contains(&FrameResource::ShadowMap));
        assert!(opaque.reads.contains(&FrameResource::LightClusters));
        // The light culling assigns the decals too; the opaque pass applies them (ADR-0153).
        assert!(opaque.reads.contains(&FrameResource::DecalClusters));
        assert!(
            FRAME_PASSES[LIGHT_CULLING]
                .writes
                .contains(&FrameResource::DecalClusters)
        );
        assert!(opaque.reads.contains(&FrameResource::AmbientOcclusion));
        assert!(FRAME_PASSES[TONEMAP].reads.contains(&FrameResource::Bloom));
        // The transparent pass draws the simulated particles, soft against the prepass depth.
        let transparent = FRAME_PASSES[TRANSPARENT];
        assert!(transparent.reads.contains(&FrameResource::Particles));
        assert!(transparent.reads.contains(&FrameResource::PrepassDepth));
        let mut names: Vec<_> = FRAME_PASSES.iter().map(|pass| pass.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), FRAME_PASSES.len(), "names are unique");
    }

    fn batch(model: MaterialModel, mirrored: bool) -> Batch {
        Batch {
            model,
            mirrored,
            material: MaterialHandle::new(0),
            mesh: MeshHandle::new(0),
            instances: 0..1,
        }
    }

    /// The distinct pipelines of a frame.
    fn pipeline_set(plan: &FramePlan, view: DebugView, ssao: bool) -> BTreeSet<PipelineKey> {
        required_pipelines(plan, view, ssao).collect()
    }

    #[test]
    fn views_choose_their_pipelines() {
        let plan = FramePlan {
            opaque: vec![
                batch(MaterialModel::StandardPbr, false),
                batch(MaterialModel::Foliage, true),
            ],
            transparent: vec![batch(MaterialModel::Transparent, false)],
            outlines: vec![batch(MaterialModel::StandardPbr, false)],
            shadows: vec![vec![batch(MaterialModel::Foliage, false)]],
            ..FramePlan::default()
        };
        let final_view = pipeline_set(&plan, DebugView::Final, true);
        assert!(final_view.contains(&PipelineKey::Outline { mirrored: false }));
        assert!(final_view.contains(&PipelineKey::Forward {
            model: MaterialModel::Transparent,
            mirrored: false
        }));
        assert!(final_view.contains(&PipelineKey::Prepass {
            alpha_tested: true,
            mirrored: true
        }));
        assert!(final_view.contains(&PipelineKey::Shadow {
            alpha_tested: true,
            mirrored: false
        }));
        let albedo = pipeline_set(&plan, DebugView::Albedo, false);
        assert!(
            !albedo.contains(&PipelineKey::Outline { mirrored: false }),
            "final view only"
        );
        assert!(
            !albedo
                .iter()
                .any(|key| matches!(key, PipelineKey::Prepass { .. })),
            "no prepass without SSAO"
        );
        let wireframe = pipeline_set(&plan, DebugView::Wireframe, false);
        // The foliage batch keeps both faces in the wireframe, as in every other pass.
        assert!(wireframe.contains(&PipelineKey::Wireframe {
            alpha_tested: true,
            mirrored: true
        }));
        assert!(wireframe.contains(&PipelineKey::Wireframe {
            alpha_tested: false,
            mirrored: false
        }));
        assert!(
            !wireframe
                .iter()
                .any(|key| matches!(key, PipelineKey::Forward { .. }))
        );
        let overdraw = pipeline_set(&plan, DebugView::Overdraw, false);
        assert!(overdraw.contains(&PipelineKey::Overdraw {
            model: MaterialModel::Transparent,
            mirrored: false
        }));
    }
}
