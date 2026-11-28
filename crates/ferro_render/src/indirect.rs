//! Group 3 of the forward passes (ADR-0102, ADR-0103): the screen-space occlusion of the frame's
//! targets and the indirect light of the scene (environment maps, BRDF LUT, probe grid). The
//! group lives with the targets and is rebuilt only when the environment or the probes change.

use crate::handle::{EnvironmentHandle, ProbeGridHandle};
use crate::ibl::EnvironmentMaps;
use crate::probes::GpuProbeGrid;

/// What a frame's group 3 binds besides the targets: the scene's environment and probe grid
/// (`None` for the procedural sky and for no probes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IndirectKey {
    pub environment: Option<EnvironmentHandle>,
    pub probes: Option<ProbeGridHandle>,
}

/// The resources of group 3.
pub(crate) struct IndirectResources<'a> {
    /// The targets' blurred half-resolution occlusion.
    pub ao: &'a wgpu::TextureView,
    pub maps: &'a EnvironmentMaps,
    pub brdf_lut: &'a wgpu::TextureView,
    /// Linear filtering, clamped.
    pub sampler: &'a wgpu::Sampler,
    pub probes: &'a GpuProbeGrid,
}

/// The group-3 bind group of `resources`.
pub(crate) fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    resources: &IndirectResources<'_>,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("indirect light"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(resources.ao),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&resources.maps.specular_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(resources.brdf_lut),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(resources.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: resources.maps.sh.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: resources.probes.uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: resources.probes.coefficients.as_entire_binding(),
            },
        ],
    })
}
