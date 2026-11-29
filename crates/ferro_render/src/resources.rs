//! GPU resources of the frame that do not depend on the output size: the local light buffers
//! (ADR-0100), the sun's shadow map with its cascade bind groups (ADR-0029) and the lighting
//! bind group of the forward passes that reads them.

use crate::passes::light_culling::LightBuffers;
use crate::passes::shadow::{CascadeGroups, ShadowMap};
use crate::pipeline::Layouts;

/// Shared by the frames of a renderer; the shadow map follows the shadow settings.
#[derive(Debug)]
pub(crate) struct FrameResources {
    pub lights: LightBuffers,
    pub shadow_map: ShadowMap,
    shadow_sampler: wgpu::Sampler,
    pub cascade_groups: CascadeGroups,
    /// Group 2 of the forward passes: shadow map, its sampler, lights and clusters.
    pub lighting_group: wgpu::BindGroup,
}

impl FrameResources {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, layouts: &Layouts) -> Self {
        let lights = LightBuffers::new(device, layouts);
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
        let lighting_group = lighting_group(device, layouts, &shadow_map, &shadow_sampler, &lights);
        Self {
            cascade_groups: CascadeGroups::new(device, queue, layouts),
            lights,
            shadow_map,
            shadow_sampler,
            lighting_group,
        }
    }

    /// Makes the shadow map `resolution` texels wide with `layers` layers, rebuilding the
    /// lighting bind group when it changes.
    pub(crate) fn ensure_shadow_map(
        &mut self,
        device: &wgpu::Device,
        layouts: &Layouts,
        resolution: u32,
        layers: u32,
    ) {
        let map = &self.shadow_map;
        if (map.resolution, map.layers()) == (resolution, layers) {
            return;
        }
        self.shadow_map = ShadowMap::new(device, resolution, layers);
        self.lighting_group = lighting_group(
            device,
            layouts,
            &self.shadow_map,
            &self.shadow_sampler,
            &self.lights,
        );
    }
}

fn lighting_group(
    device: &wgpu::Device,
    layouts: &Layouts,
    shadow_map: &ShadowMap,
    sampler: &wgpu::Sampler,
    lights: &LightBuffers,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lighting"),
        layout: &layouts.lighting,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&shadow_map.array_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: lights.lights.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: lights.clusters.as_entire_binding(),
            },
        ],
    })
}
