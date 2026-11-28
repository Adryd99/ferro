//! The GPU side of the extract (ADR-0110): the resource uploads it needs, implemented by the
//! renderer and, in tests, by a recorder without a GPU.

use ferro_assets::{MeshData, TextureData};
use ferro_render::{
    MaterialDesc, MaterialHandle, MeshHandle, RenderError, Renderer, TextureHandle,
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
}
