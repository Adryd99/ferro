//! GPU resources of the frame that do not depend on the output size: the local light buffers
//! (ADR-0100), the decal buffers (ADR-0153), the sun's shadow map with its cascade bind groups
//! (ADR-0029), the bind group of the light culling and the lighting bind group of the forward
//! passes that reads them all, with the frame's decal atlas.

use crate::decals::{DecalAtlas, DecalBuffers};
use crate::passes::light_culling::LightBuffers;
use crate::passes::shadow::{CascadeGroups, ShadowMap};
use crate::pipeline::Layouts;

/// Coarsest mip the decal sampler reads: the atlas cells keep a transparent margin down to it
/// (ADR-0153).
const DECAL_LOD_MAX: f32 = 4.0;

/// The decal atlas of a frame as the lighting group binds it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AtlasViews<'a> {
    /// The atlas of the scene; `None` for the default white and flat textures.
    pub atlas: Option<DecalAtlas>,
    pub albedo: &'a wgpu::TextureView,
    pub normal: &'a wgpu::TextureView,
}

/// Shared by the frames of a renderer; the shadow map follows the shadow settings and the
/// lighting group the decal atlas of the scene.
#[derive(Debug)]
pub(crate) struct FrameResources {
    pub lights: LightBuffers,
    pub decals: DecalBuffers,
    pub shadow_map: ShadowMap,
    shadow_sampler: wgpu::Sampler,
    decal_sampler: wgpu::Sampler,
    pub cascade_groups: CascadeGroups,
    /// Group 1 of the light culling pass: light and decal bounds, and the cluster records it
    /// writes.
    pub culling_group: wgpu::BindGroup,
    /// Group 2 of the forward passes: shadow map, its sampler, lights, decals, their clusters,
    /// the decal atlas and its sampler.
    pub lighting_group: wgpu::BindGroup,
    /// The atlas `lighting_group` binds.
    bound_atlas: Option<DecalAtlas>,
}

impl FrameResources {
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layouts: &Layouts,
        atlas: AtlasViews<'_>,
    ) -> Self {
        let lights = LightBuffers::new(device);
        let decals = DecalBuffers::new(device);
        // Until a frame asks for shadows: one texel, one layer.
        let shadow_map = ShadowMap::new(device, 1, 1);
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            compare: Some(wgpu::CompareFunction::GreaterEqual),
            ..Default::default()
        });
        let decal_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("decal sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            lod_max_clamp: DECAL_LOD_MAX,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let culling_group = culling_group(device, layouts, &lights, &decals);
        let lighting_group = lighting_group(
            device,
            layouts,
            &LightingInputs {
                shadow_map: &shadow_map,
                shadow_sampler: &shadow_sampler,
                lights: &lights,
                decals: &decals,
                decal_sampler: &decal_sampler,
                atlas,
            },
        );
        Self {
            cascade_groups: CascadeGroups::new(device, queue, layouts),
            lights,
            decals,
            shadow_map,
            shadow_sampler,
            decal_sampler,
            culling_group,
            lighting_group,
            bound_atlas: atlas.atlas,
        }
    }

    /// Makes the shadow map `resolution` texels wide with `layers` layers and binds `atlas`,
    /// rebuilding the lighting bind group when either changes.
    pub(crate) fn ensure(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        (resolution, layers): (u32, u32),
        atlas: AtlasViews<'_>,
    ) {
        let map = &self.shadow_map;
        let same_map = (map.resolution, map.layers()) == (resolution, layers);
        if same_map && self.bound_atlas == atlas.atlas {
            return;
        }
        if !same_map {
            self.shadow_map = ShadowMap::new(device, resolution, layers);
        }
        self.lighting_group = lighting_group(
            device,
            layouts,
            &LightingInputs {
                shadow_map: &self.shadow_map,
                shadow_sampler: &self.shadow_sampler,
                lights: &self.lights,
                decals: &self.decals,
                decal_sampler: &self.decal_sampler,
                atlas,
            },
        );
        self.bound_atlas = atlas.atlas;
    }
}

fn culling_group(
    device: &wgpu::Device,
    layouts: &Layouts,
    lights: &LightBuffers,
    decals: &DecalBuffers,
) -> wgpu::BindGroup {
    let buffers = [
        &lights.bounds,
        &lights.clusters,
        &decals.bounds,
        &decals.clusters,
    ];
    let entries: Vec<wgpu::BindGroupEntry<'_>> = (0..)
        .zip(buffers)
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("light culling"),
        layout: &layouts.culling,
        entries: &entries,
    })
}

/// Everything the lighting group binds.
struct LightingInputs<'a> {
    shadow_map: &'a ShadowMap,
    shadow_sampler: &'a wgpu::Sampler,
    lights: &'a LightBuffers,
    decals: &'a DecalBuffers,
    decal_sampler: &'a wgpu::Sampler,
    atlas: AtlasViews<'a>,
}

fn lighting_group(
    device: &wgpu::Device,
    layouts: &Layouts,
    inputs: &LightingInputs<'_>,
) -> wgpu::BindGroup {
    use wgpu::BindingResource as Resource;
    let resources = [
        Resource::TextureView(&inputs.shadow_map.array_view),
        Resource::Sampler(inputs.shadow_sampler),
        inputs.lights.lights.as_entire_binding(),
        inputs.lights.clusters.as_entire_binding(),
        inputs.decals.clusters.as_entire_binding(),
        inputs.decals.decals.as_entire_binding(),
        Resource::TextureView(inputs.atlas.albedo),
        Resource::TextureView(inputs.atlas.normal),
        Resource::Sampler(inputs.decal_sampler),
    ];
    let entries: Vec<wgpu::BindGroupEntry<'_>> = (0..)
        .zip(resources)
        .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lighting"),
        layout: &layouts.lighting,
        entries: &entries,
    })
}
