//! The quad pipeline: instanced rectangles in pixel coordinates, solid or textured.

use std::borrow::Cow;
use std::mem::size_of;
use std::num::NonZeroU64;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use wgpu::util::{DeviceExt, TextureDataOrder};

use crate::color::Color;
use crate::layout::{PixelRect, ScreenSize};

/// The WGSL source of the quad shader (`shaders/ui/quad.wgsl`).
pub const QUAD_SHADER: &str = include_str!("../../../../shaders/ui/quad.wgsl");

/// One rectangle as the vertex shader reads it (per instance).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct QuadInstance {
    /// `x0, y0, x1, y1` in pixels.
    pub rect: [f32; 4],
    /// `u0, v0, u1, v1`.
    pub uv: [f32; 4],
    /// sRGB-encoded RGBA, straight alpha.
    pub color: [u8; 4],
}

impl QuadInstance {
    /// A quad covering `rect`, showing the whole texture multiplied by `color`.
    pub fn new(rect: PixelRect, color: Color) -> Self {
        Self {
            rect: [
                rect.x0 as f32,
                rect.y0 as f32,
                rect.x1 as f32,
                rect.y1 as f32,
            ],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [color.r, color.g, color.b, color.a],
        }
    }
}

/// Uniforms of the quad shader.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Globals {
    screen_size: [f32; 2],
    encode_srgb: u32,
    pad: u32,
}

const INITIAL_CAPACITY: u64 = 256;

/// Pipeline, bind group layouts and shared bind groups of the quads, for one target format.
pub(crate) struct QuadPipeline {
    pipeline: wgpu::RenderPipeline,
    globals_layout: wgpu::BindGroupLayout,
    image_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::BindGroup,
    encode_srgb: bool,
}

/// The uniforms and instances of one `render` call. Calls recorded before the same submit each
/// have their own, because `Queue::write_buffer` lands before every pass of that submit.
pub(crate) struct QuadBuffers {
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    capacity: u64,
}

impl QuadPipeline {
    /// Creates the pipeline for targets of `format`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ferro_ui quad shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(QUAD_SHADER)),
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ferro_ui globals layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(size_of::<Globals>() as u64),
                },
                count: None,
            }],
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ferro_ui image layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ferro_ui quad pipeline layout"),
            bind_group_layouts: &[Some(&globals_layout), Some(&image_layout)],
            ..Default::default()
        });
        const ATTRIBUTES: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Float32x4,
            2 => Unorm8x4,
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ferro_ui quad pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<QuadInstance>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRIBUTES,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ferro_ui image sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let white_texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("ferro_ui white"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            TextureDataOrder::LayerMajor,
            &[255; 4],
        );
        let white_view = white_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let white = image_bind_group(device, &image_layout, &sampler, &white_view);
        Self {
            pipeline,
            globals_layout,
            image_layout,
            sampler,
            white,
            encode_srgb: !format.is_srgb(),
        }
    }

    /// Uniform and instance buffers for one more `render` call of a frame.
    pub fn buffers(&self, device: &wgpu::Device) -> QuadBuffers {
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ferro_ui globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ferro_ui globals"),
            layout: &self.globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        QuadBuffers {
            globals,
            globals_bind_group,
            instances: create_instance_buffer(device, INITIAL_CAPACITY),
            capacity: INITIAL_CAPACITY,
        }
    }

    /// A bind group drawing `view` with the UI sampler.
    pub fn image_bind_group(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        image_bind_group(device, &self.image_layout, &self.sampler, view)
    }

    /// The bind group of untextured quads (a white texel).
    pub fn white(&self) -> &wgpu::BindGroup {
        &self.white
    }

    /// Uploads into `buffers` the uniforms for `size` and the instances of one call, growing the
    /// instance buffer if needed.
    pub fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffers: &mut QuadBuffers,
        size: ScreenSize,
        instances: &[QuadInstance],
    ) {
        let globals = Globals {
            screen_size: [size.width as f32, size.height as f32],
            encode_srgb: u32::from(self.encode_srgb),
            pad: 0,
        };
        queue.write_buffer(&buffers.globals, 0, bytemuck::bytes_of(&globals));
        let needed = instances.len() as u64;
        if needed > buffers.capacity {
            buffers.capacity = needed.next_power_of_two();
            buffers.instances = create_instance_buffer(device, buffers.capacity);
        }
        if !instances.is_empty() {
            queue.write_buffer(&buffers.instances, 0, bytemuck::cast_slice(instances));
        }
    }

    /// Draws the instances in `range` of `buffers` with `bind_group` as the image.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        buffers: &QuadBuffers,
        bind_group: &wgpu::BindGroup,
        range: Range<u32>,
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &buffers.globals_bind_group, &[]);
        pass.set_bind_group(1, bind_group, &[]);
        pass.set_vertex_buffer(0, buffers.instances.slice(..));
        pass.draw(0..4, range);
    }
}

fn image_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ferro_ui image"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn create_instance_buffer(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ferro_ui quads"),
        size: capacity * size_of::<QuadInstance>() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use wgpu::naga;

    use super::{QUAD_SHADER, QuadInstance};
    use crate::color::Color;
    use crate::layout::PixelRect;

    #[test]
    fn shader_is_valid_wgsl() {
        let module = naga::front::wgsl::parse_str(QUAD_SHADER).expect("WGSL parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("WGSL validates");
        assert!(module.entry_points.iter().any(|e| e.name == "vs_main"));
        assert!(module.entry_points.iter().any(|e| e.name == "fs_main"));
    }

    #[test]
    fn instance_layout_matches_the_shader() {
        assert_eq!(size_of::<QuadInstance>(), 36);
        let quad = QuadInstance::new(PixelRect::new(1, 2, 3, 4), Color::rgba(5, 6, 7, 8));
        assert_eq!(quad.rect, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(quad.color, [5, 6, 7, 8]);
        assert_eq!(bytemuck::bytes_of(&quad).len(), 36);
    }
}
