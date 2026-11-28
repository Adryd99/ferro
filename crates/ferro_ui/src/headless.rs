//! A GPU device without a window and offscreen targets read back as RGBA8 bytes, for tests,
//! tools and screenshots. A game passes its own device to [`crate::UiRenderer`] instead.
//!
//! The adapter honors the usual wgpu variables: `WGPU_BACKEND` (e.g. `vulkan`),
//! `WGPU_ADAPTER_NAME` (a substring, e.g. `llvmpipe` for Mesa lavapipe) and `WGPU_POWER_PREF`.

use std::sync::mpsc;

use thiserror::Error;

use crate::color::Color;
use crate::layout::ScreenSize;

/// A device and queue on the default (or selected) adapter, with no surface.
pub struct HeadlessGpu {
    /// The device.
    pub device: wgpu::Device,
    /// Its queue.
    pub queue: wgpu::Queue,
    /// Name, backend and driver of the adapter.
    pub adapter: wgpu::AdapterInfo,
}

/// Why no headless device or readback is available.
#[derive(Debug, Error)]
pub enum HeadlessError {
    /// No adapter is available at all (no driver, no software renderer).
    #[error("no GPU adapter is available ({0}); install a Vulkan driver or Mesa lavapipe")]
    NoAdapter(String),
    /// `WGPU_ADAPTER_NAME` is set but matches no adapter.
    #[error("WGPU_ADAPTER_NAME=`{wanted}` matches no adapter; available: {available}")]
    AdapterNotFound {
        /// The requested name.
        wanted: String,
        /// The adapters found, comma-separated.
        available: String,
    },
    /// The adapter refused to create a device.
    #[error("cannot create a GPU device: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
    /// Copying or mapping the texture failed.
    #[error("cannot read back the texture: {0}")]
    Readback(String),
    /// The texture format is not an 8-bit RGBA or BGRA format.
    #[error(
        "texture format {0:?} cannot be read back as RGBA8; use Rgba8Unorm(Srgb) or Bgra8Unorm(Srgb)"
    )]
    Format(wgpu::TextureFormat),
}

impl HeadlessGpu {
    /// Opens a device on the adapter chosen by the wgpu environment variables, or the default.
    pub fn new() -> Result<Self, HeadlessError> {
        pollster::block_on(Self::request())
    }

    async fn request() -> Result<Self, HeadlessError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = match std::env::var("WGPU_ADAPTER_NAME") {
            Ok(wanted) if !wanted.is_empty() => {
                let adapters = instance.enumerate_adapters(wgpu::Backends::all()).await;
                let names: Vec<String> = adapters.iter().map(|a| a.get_info().name).collect();
                let needle = wanted.to_lowercase();
                adapters
                    .into_iter()
                    .find(|a| a.get_info().name.to_lowercase().contains(&needle))
                    .ok_or_else(|| HeadlessError::AdapterNotFound {
                        wanted,
                        available: names.join(", "),
                    })?
            }
            _ => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::from_env().unwrap_or_default(),
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    ..Default::default()
                })
                .await
                .map_err(|err| HeadlessError::NoAdapter(err.to_string()))?,
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("ferro_ui headless"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await?;
        Ok(Self {
            device,
            queue,
            adapter: adapter.get_info(),
        })
    }
}

/// A texture to render into and read back, of an 8-bit RGBA or BGRA format.
pub struct OffscreenTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: ScreenSize,
    format: wgpu::TextureFormat,
}

impl OffscreenTarget {
    /// A target of `size` pixels and `format`.
    pub fn new(device: &wgpu::Device, size: ScreenSize, format: wgpu::TextureFormat) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ferro_ui offscreen target"),
            size: wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            texture,
            view,
            size,
            format,
        }
    }

    /// The view to render into.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The texture.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// Size in pixels.
    pub fn size(&self) -> ScreenSize {
        self.size
    }

    /// Pixel format.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Fills the target with `color` (sRGB, like every UI color) and waits for the GPU.
    pub fn clear(&self, device: &wgpu::Device, queue: &wgpu::Queue, color: Color) {
        let [r, g, b, a] = if self.format.is_srgb() {
            color.to_linear()
        } else {
            color.to_encoded()
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ferro_ui clear"),
        });
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ferro_ui clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        queue.submit([encoder.finish()]);
    }

    /// Copies the target to the CPU as tightly packed RGBA8 rows, top row first (BGRA formats
    /// are swizzled). Waits for all submitted work.
    pub fn read_rgba8(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Vec<u8>, HeadlessError> {
        let bgra = match self.format {
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
            other => return Err(HeadlessError::Format(other)),
        };
        let (width, height) = (self.size.width, self.size.height);
        let row = width * 4;
        let padded =
            row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ferro_ui readback"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ferro_ui readback"),
        });
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                // The receiver waits below; a send error only means it already gave up.
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|err| HeadlessError::Readback(err.to_string()))?;
        receiver
            .recv()
            .map_err(|err| HeadlessError::Readback(err.to_string()))?
            .map_err(|err| HeadlessError::Readback(err.to_string()))?;
        let mut pixels = Vec::with_capacity(row as usize * height as usize);
        {
            let data = buffer
                .slice(..)
                .get_mapped_range()
                .map_err(|err| HeadlessError::Readback(err.to_string()))?;
            for line in data.chunks(padded as usize) {
                pixels.extend_from_slice(&line[..row as usize]);
            }
        }
        buffer.unmap();
        if bgra {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        Ok(pixels)
    }
}
