//! The decal atlas of a frame in the renderer (ADR-0153): the check of its textures and the
//! views the lighting group binds.

use super::Renderer;
use super::upload::DefaultTextures;
use crate::decals::DecalAtlas;
use crate::error::RenderError;
use crate::handle::TextureHandle;
use crate::material::TextureSlot;
use crate::resources::AtlasViews;
use crate::texture::GpuTexture;

/// The views of `atlas` among `textures`, or the default white albedo and flat normals for
/// what it leaves out (handles already checked).
pub(super) fn atlas_views<'a>(
    atlas: Option<DecalAtlas>,
    textures: &'a [GpuTexture],
    defaults: &'a DefaultTextures,
) -> AtlasViews<'a> {
    let view = |handle: Option<TextureHandle>, default: &'a GpuTexture| {
        &handle
            .and_then(|handle| textures.get(handle.slot()))
            .unwrap_or(default)
            .view
    };
    AtlasViews {
        atlas,
        albedo: view(atlas.map(|atlas| atlas.albedo), &defaults.albedo),
        normal: view(atlas.and_then(|atlas| atlas.normal), &defaults.normal),
    }
}

impl Renderer {
    /// Fails if the scene's decal atlas names a texture this renderer does not have, or one
    /// that does not fit its slot (an sRGB albedo, linear normals: the material rules).
    pub(super) fn check_decal_atlas(&self, atlas: Option<DecalAtlas>) -> Result<(), RenderError> {
        let Some(atlas) = atlas else {
            return Ok(());
        };
        let slots = [
            (
                "decal_atlas.albedo",
                Some(atlas.albedo),
                TextureSlot::Albedo,
            ),
            ("decal_atlas.normal", atlas.normal, TextureSlot::Normal),
        ];
        for (field, handle, slot) in slots {
            let Some(handle) = handle else {
                continue;
            };
            let invalid = |expected: String, found: String| RenderError::InvalidScene {
                field: field.to_owned(),
                expected,
                found,
            };
            let texture = self.textures.get(handle.slot()).ok_or_else(|| {
                invalid(
                    format!("a texture handle below {}", self.textures.len()),
                    handle.index().to_string(),
                )
            })?;
            slot.check(&texture.info)
                .map_err(|error| invalid(error.expected, error.found))?;
        }
        Ok(())
    }
}

#[cfg(test)]
impl Renderer {
    /// The decal records of every cluster after the last frame, read back (tests).
    pub(crate) fn read_decal_clusters(&self) -> Vec<u32> {
        let (device, queue) = (self.gpu.device(), self.gpu.queue());
        let source = &self.resources.decals.clusters;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("decal cluster readback"),
            size: source.size(),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_buffer_to_buffer(source, 0, &staging, 0, source.size());
        let submission = queue.submit([encoder.finish()]);
        crate::readback::map_read(device, submission, &[("decal clusters", &staging)])
            .expect("readback");
        let bytes = staging.get_mapped_range(..).expect("mapped").to_vec();
        staging.unmap();
        bytemuck::pod_collect_to_vec(&bytes)
    }

    /// The view-space boxes of the last frame's decals, in drawing order (tests).
    pub(crate) fn frame_decal_bounds(&self) -> &[crate::decals::gpu::GpuDecalBounds] {
        &self.scratch.decals.bounds
    }
}
