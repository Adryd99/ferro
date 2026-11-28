//! Presenting frames on a window surface created by the caller (ADR-0026).

use crate::error::RenderError;
use crate::gpu::{Gpu, catch_errors};

/// Frames the presentation engine may queue ahead of the display (ADR-0026: tuned in M9).
const FRAME_LATENCY: u32 = 2;

/// Formats the renderer uses on a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SurfaceFormats {
    /// Format of the surface textures.
    pub texture: wgpu::TextureFormat,
    /// sRGB format the tonemap pass renders through: the texture format or its sRGB view.
    pub view: wgpu::TextureFormat,
}

/// The first sRGB format among `formats`, else the first format with an sRGB view, else `None`
/// (ADR-0026).
pub(crate) fn choose_formats(formats: &[wgpu::TextureFormat]) -> Option<SurfaceFormats> {
    if let Some(&format) = formats.iter().find(|format| format.is_srgb()) {
        return Some(SurfaceFormats {
            texture: format,
            view: format,
        });
    }
    formats.iter().find_map(|&format| {
        let view = format.add_srgb_suffix();
        (view != format).then_some(SurfaceFormats {
            texture: format,
            view,
        })
    })
}

/// A texture acquired from the surface for one frame.
pub(crate) struct AcquiredTexture {
    pub texture: wgpu::SurfaceTexture,
    /// The surface no longer matches the window: configure it again after presenting.
    pub suboptimal: bool,
}

/// A window surface configured for the renderer. The caller creates the `wgpu::Surface` from
/// [`Gpu::instance`], resizes this with the window and draws with
/// [`crate::Renderer::render_to_surface`].
#[derive(Debug)]
pub struct WindowSurface<'window> {
    surface: wgpu::Surface<'window>,
    config: wgpu::SurfaceConfiguration,
    formats: SurfaceFormats,
}

impl<'window> WindowSurface<'window> {
    /// Configures `surface` for frames of `width` x `height` pixels, presented with vertical
    /// sync if `vsync`. The device must come from [`Gpu::with_instance`] with this surface, so
    /// that the adapter can present to it.
    pub fn new(
        gpu: &Gpu,
        surface: wgpu::Surface<'window>,
        width: u32,
        height: u32,
        vsync: bool,
    ) -> Result<Self, RenderError> {
        let unsupported = |reason: String| RenderError::SurfaceUnsupported {
            adapter: gpu.info().name.clone(),
            reason,
        };
        if !gpu.adapter().is_surface_supported(&surface) {
            return Err(unsupported(
                "the adapter cannot present to it; open the device with Gpu::with_instance and \
                 this surface"
                    .to_owned(),
            ));
        }
        let capabilities = surface.get_capabilities(gpu.adapter());
        let formats = choose_formats(&capabilities.formats).ok_or_else(|| {
            unsupported(format!(
                "none of its formats {:?} has an sRGB variant",
                capabilities.formats
            ))
        })?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: formats.texture,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: width.max(1),
            height: height.max(1),
            desired_maximum_frame_latency: FRAME_LATENCY,
            present_mode: if vsync {
                wgpu::PresentMode::AutoVsync
            } else {
                wgpu::PresentMode::AutoNoVsync
            },
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: if formats.view == formats.texture {
                Vec::new()
            } else {
                vec![formats.view]
            },
        };
        let window_surface = Self {
            surface,
            config,
            formats,
        };
        window_surface.configure(gpu.device())?;
        Ok(window_surface)
    }

    /// Follows a window resize. A zero size (minimized window) is ignored: the surface keeps
    /// its last size until the window has an area again.
    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) -> Result<(), RenderError> {
        if width == 0 || height == 0 || (width, height) == self.size() {
            return Ok(());
        }
        self.config.width = width;
        self.config.height = height;
        self.configure(gpu.device())
    }

    /// Size of the frames in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Format the frames are rendered in (always sRGB).
    pub fn format(&self) -> wgpu::TextureFormat {
        self.formats.view
    }

    /// The wgpu surface.
    pub fn surface(&self) -> &wgpu::Surface<'window> {
        &self.surface
    }

    /// Applies the configuration; sizes beyond the device limit are an error, not a panic.
    pub(crate) fn configure(&self, device: &wgpu::Device) -> Result<(), RenderError> {
        let max = device.limits().max_texture_dimension_2d;
        let (width, height) = self.size();
        if width > max || height > max {
            return Err(RenderError::InvalidSize { width, height, max });
        }
        catch_errors(device, "configuring the window surface", || {
            self.surface.configure(device, &self.config);
        })
    }

    /// The texture of the next frame, or `None` if this frame must be skipped (ADR-0026).
    pub(crate) fn acquire(
        &self,
        device: &wgpu::Device,
    ) -> Result<Option<AcquiredTexture>, RenderError> {
        for attempt in 0..2 {
            let current = catch_errors(device, "acquiring a window surface texture", || {
                self.surface.get_current_texture()
            })?;
            let (texture, suboptimal) = match current {
                wgpu::CurrentSurfaceTexture::Success(texture) => (texture, false),
                wgpu::CurrentSurfaceTexture::Suboptimal(texture) => (texture, true),
                wgpu::CurrentSurfaceTexture::Timeout => {
                    tracing::debug!("window frame skipped: timeout");
                    return Ok(None);
                }
                wgpu::CurrentSurfaceTexture::Occluded => {
                    tracing::debug!("window frame skipped: the window is occluded");
                    return Ok(None);
                }
                wgpu::CurrentSurfaceTexture::Outdated if attempt == 0 => {
                    self.configure(device)?;
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Outdated => {
                    tracing::debug!("window surface still outdated after a reconfigure");
                    return Ok(None);
                }
                wgpu::CurrentSurfaceTexture::Lost => return Err(RenderError::SurfaceLost),
                wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(RenderError::Gpu {
                        operation: "acquiring a window surface texture",
                        message: "wgpu reported a validation error".to_owned(),
                    });
                }
            };
            return Ok(Some(AcquiredTexture {
                texture,
                suboptimal,
            }));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use wgpu::TextureFormat;

    use super::{SurfaceFormats, choose_formats};

    #[test]
    fn srgb_formats_are_preferred() {
        let formats = [
            TextureFormat::Rgba16Float,
            TextureFormat::Bgra8Unorm,
            TextureFormat::Bgra8UnormSrgb,
        ];
        assert_eq!(
            choose_formats(&formats),
            Some(SurfaceFormats {
                texture: TextureFormat::Bgra8UnormSrgb,
                view: TextureFormat::Bgra8UnormSrgb,
            })
        );
    }

    #[test]
    fn linear_formats_render_through_an_srgb_view() {
        let formats = [TextureFormat::Rgba16Float, TextureFormat::Rgba8Unorm];
        assert_eq!(
            choose_formats(&formats),
            Some(SurfaceFormats {
                texture: TextureFormat::Rgba8Unorm,
                view: TextureFormat::Rgba8UnormSrgb,
            })
        );
        assert_eq!(choose_formats(&[TextureFormat::Rgb10a2Unorm]), None);
        assert_eq!(choose_formats(&[]), None);
    }
}
