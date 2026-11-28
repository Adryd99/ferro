//! The hook through which the caller draws on top of a finished frame before it is submitted:
//! the HUD, pass 9 of design §6 (ADR-0027).

/// A frame after its last pass (tonemap), handed to the overlay of
/// [`crate::Renderer::capture_with`] and [`crate::Renderer::render_to_surface_with`].
///
/// Passes recorded into `encoder` run after the renderer's own and draw into `view`, which
/// already holds the tonemapped image; once the overlay returns, the renderer submits the frame
/// and reads it back or presents it. Buffers written with `queue.write_buffer` are updated
/// before the frame runs (wgpu applies the writes at the next submit). The overlay's passes are
/// not part of the frame metrics.
#[derive(Debug)]
pub struct FrameOutput<'a> {
    /// The renderer's device.
    pub device: &'a wgpu::Device,
    /// The queue the frame is submitted to right after the overlay returns.
    pub queue: &'a wgpu::Queue,
    /// The frame's command encoder, after the renderer's passes.
    pub encoder: &'a mut wgpu::CommandEncoder,
    /// The output image; load it (`LoadOp::Load`) to draw on top of the frame.
    pub view: &'a wgpu::TextureView,
    /// Format of `view`, always an sRGB format: `Rgba8UnormSrgb` for captures, the surface's
    /// format for windows.
    pub format: wgpu::TextureFormat,
    /// Width and height of `view` in pixels.
    pub size: (u32, u32),
}
