//! The GPU side of the extract (ADR-0110, ADR-0113, ADR-0154, ADR-0192, ADR-0193): the resource
//! uploads it needs and the pipelines it asks for ahead of the first frame, implemented by the
//! renderer, by the CPU backend of the bake input and, in tests, by a recorder without a GPU.

use ferro_assets::{MeshData, TextureData};
use ferro_render::{
    EnvironmentHandle, Lut3d, LutHandle, MaterialDesc, MaterialHandle, MeshHandle, ParticleAssets,
    ParticleEffect, ParticleEffectHandle, ProbeGrid, ProbeGridHandle, RenderError, Renderer,
    TextureHandle,
};

/// Uploads and updates of GPU resources, by handle (ADR-0020). [`Renderer`] implements it; the
/// extract only goes through this trait, so its caching and invalidation are testable without
/// a GPU.
pub trait RenderBackend {
    /// Uploads a mesh; `label` (the asset path) names it in errors.
    fn add_mesh(&mut self, label: &str, mesh: &MeshData) -> Result<MeshHandle, RenderError>;
    /// Uploads a texture with its mip levels.
    fn add_texture(
        &mut self,
        label: &str,
        texture: &TextureData,
    ) -> Result<TextureHandle, RenderError>;
    /// Creates a material.
    fn add_material(
        &mut self,
        label: &str,
        desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError>;
    /// Replaces a material in place (hot reload): instances keep the handle.
    fn update_material(
        &mut self,
        handle: MaterialHandle,
        desc: &MaterialDesc,
    ) -> Result<(), RenderError>;
    /// Bakes an HDR environment from an equirectangular image (the scene's sky image,
    /// ADR-0102).
    fn add_environment(
        &mut self,
        label: &str,
        image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError>;
    /// Uploads a color grading LUT (the style's, ADR-0104, ADR-0105).
    fn add_lut(&mut self, label: &str, lut: &Lut3d) -> Result<LutHandle, RenderError>;
    /// Uploads a particle effect whose texture and mesh paths `assets` maps to uploaded handles
    /// (ADR-0150).
    fn add_particle_effect(
        &mut self,
        label: &str,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError>;
    /// Replaces a particle effect in place (hot reload): instances keep the handle.
    fn update_particle_effect(
        &mut self,
        handle: ParticleEffectHandle,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
    ) -> Result<(), RenderError>;
    /// Uploads a baked light probe grid (the environment's `.probes` file, ADR-0102,
    /// ADR-0192).
    fn add_probe_grid(
        &mut self,
        label: &str,
        grid: &ProbeGrid,
    ) -> Result<ProbeGridHandle, RenderError>;
    /// Creates now the GPU pipelines that drawing the particle effects `effects` needs
    /// (ADR-0193), so that the first frame with their particles compiles none. A backend
    /// without pipelines (the bake input, the fakes of the tests) has nothing to do.
    fn warm_up(&mut self, effects: &[ParticleEffectHandle]) -> Result<(), RenderError> {
        let _ = effects;
        Ok(())
    }
}

impl RenderBackend for Renderer {
    fn add_mesh(&mut self, label: &str, mesh: &MeshData) -> Result<MeshHandle, RenderError> {
        Renderer::add_mesh(self, label, mesh)
    }

    fn add_texture(
        &mut self,
        label: &str,
        texture: &TextureData,
    ) -> Result<TextureHandle, RenderError> {
        Renderer::add_texture(self, label, texture)
    }

    fn add_material(
        &mut self,
        label: &str,
        desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        Renderer::add_material(self, label, desc)
    }

    fn update_material(
        &mut self,
        handle: MaterialHandle,
        desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        Renderer::update_material(self, handle, desc)
    }

    fn add_environment(
        &mut self,
        label: &str,
        image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError> {
        Renderer::add_environment(self, label, image)
    }

    fn add_lut(&mut self, label: &str, lut: &Lut3d) -> Result<LutHandle, RenderError> {
        Renderer::add_lut(self, label, lut)
    }

    fn add_particle_effect(
        &mut self,
        label: &str,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError> {
        Renderer::add_particle_effect(self, label, effect, assets)
    }

    fn update_particle_effect(
        &mut self,
        handle: ParticleEffectHandle,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
    ) -> Result<(), RenderError> {
        Renderer::update_particle_effect(self, handle, effect, assets)
    }

    fn add_probe_grid(
        &mut self,
        label: &str,
        grid: &ProbeGrid,
    ) -> Result<ProbeGridHandle, RenderError> {
        Renderer::add_probe_grid(self, label, grid)
    }

    fn warm_up(&mut self, effects: &[ParticleEffectHandle]) -> Result<(), RenderError> {
        Renderer::warm_up(self, effects).map(drop)
    }
}
