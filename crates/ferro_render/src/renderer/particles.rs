//! Particle effects uploaded to a [`Renderer`] (ADR-0150) and the binding of the frame's
//! particles to its render targets (ADR-0151).

use super::Renderer;
use crate::error::RenderError;
use crate::handle::ParticleEffectHandle;
use crate::particles::{LoadedEffect, ParticleAssets, ParticleEffect};
use crate::target::SceneTargets;

impl Renderer {
    /// Uploads a particle effect (ADR-0150) for [`crate::RenderScene::particles`]. `assets`
    /// gives the handles of the textures and meshes its emitters name by path
    /// ([`ParticleEffect::asset_paths`]); `label` (usually the asset path) names the effect in
    /// errors. Every problem of the effect is reported at once, with its field.
    pub fn add_particle_effect(
        &mut self,
        label: &str,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError> {
        let loaded = LoadedEffect::new(label, effect, assets, &self.textures, &self.meshes)?;
        self.particles.add(loaded)
    }

    /// Replaces particle effect `handle` with `effect` (hot reload): instances keep the handle
    /// and follow the new definition from the next frame.
    pub fn update_particle_effect(
        &mut self,
        handle: ParticleEffectHandle,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
    ) -> Result<(), RenderError> {
        let label = self
            .particles
            .label(handle)
            .ok_or(RenderError::UnknownHandle {
                kind: "particle effect",
                index: handle.index(),
                loaded: self.particles.effect_count(),
            })?
            .to_owned();
        let loaded = LoadedEffect::new(&label, effect, assets, &self.textures, &self.meshes)?;
        self.particles.replace(handle, loaded)
    }

    /// Creates now the GPU pipelines that drawing the particle effects `effects` needs
    /// (ADR-0193), so that the first frame with their particles compiles none: the simulation
    /// pipeline, the sort pipeline when an emitter blends `Alpha`, the draw pipeline of each
    /// render mode the emitters use (sprites, meshes) for the final image, and the bind groups
    /// of their textures. When an emitter reads the depth (a soft fade or collisions), the
    /// following frames also create the depth prepass pipelines of their opaque batches before
    /// the prepass has to draw them. Pipelines that exist are kept; nothing is drawn. Returns
    /// the number of pipelines created.
    ///
    /// # Errors
    ///
    /// [`RenderError::UnknownHandle`] for a handle this renderer did not upload, or a GPU error
    /// creating a pipeline.
    pub fn warm_up(&mut self, effects: &[ParticleEffectHandle]) -> Result<usize, RenderError> {
        let before = self.pipeline_count();
        let device = self.gpu.device().clone();
        let needs_depth =
            self.particles
                .warm_up(&device, &self.layouts, &self.textures, effects)?;
        self.warm_depth |= needs_depth;
        Ok(self.pipeline_count().saturating_sub(before))
    }

    /// Number of GPU pipelines this renderer created so far, the fixed ones included: a frame
    /// that leaves it unchanged compiled no pipeline (ADR-0193).
    pub fn pipeline_count(&self) -> usize {
        self.pipelines.count() + self.particles.pipeline_count() + self.baker.pipeline_count()
    }

    /// The particles of the renderer, to read the last frame's back (tests).
    #[cfg(test)]
    pub(crate) fn particle_system(&self) -> &crate::particles::ParticleSystem {
        &self.particles
    }

    /// Binds the frame's particles to the depth prepass of `targets`.
    pub(super) fn bind_particles(&mut self, targets: &SceneTargets) -> Result<(), RenderError> {
        self.particles.bind(
            self.gpu.device(),
            &targets.prepass_depth_view,
            &targets.prepass_normals_view,
        )
    }
}
