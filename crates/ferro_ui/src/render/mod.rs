//! Drawing a [`DrawList`] with wgpu onto a texture view owned by the caller: the UI pass of the
//! frame (design §6, pass 9), after post-processing and unaffected by it.
//!
//! Quads and texts are drawn in list order: consecutive quads with the same image share one
//! instanced draw, consecutive texts share one glyphon batch.
//!
//! wgpu applies `Queue::write_buffer` at the next `Queue::submit`, before every command buffer
//! of that submit. So each [`UiRenderer::render`] call of a frame writes into its own buffers
//! (quad instances and uniforms, glyphon vertices and viewport), and the glyph atlas evicts
//! nothing until [`UiRenderer::end_frame`]: any number of lists, on one target or several, can
//! be recorded before one submit. The buffers of a frame are reused by the calls of the next
//! frame, in the same order.

mod image;
mod quad;
mod text;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;

use ferro_assets::{TextureData, TextureError};
use ferro_core::AssetPath;
use serde::Serialize;
use thiserror::Error;

use crate::color::Color;
use crate::draw::{DrawItem, DrawList, TextItem};

pub use quad::QUAD_SHADER;
pub use text::{FontSource, LINE_HEIGHT, SYSTEM_FAMILIES};

use self::image::GpuImage;
use self::quad::{QuadBuffers, QuadInstance, QuadPipeline};
use self::text::{TextBatches, TextSystem};

/// Most [`UiRenderer::render`] calls between two [`UiRenderer::end_frame`] calls: more means
/// `end_frame` is missing, which would otherwise grow the per-call buffers without bound.
pub const MAX_RENDERS_PER_FRAME: usize = 16;

/// Why the UI could not load a resource or draw a frame.
#[derive(Debug, Error)]
pub enum UiError {
    /// The font file could not be read.
    #[error("cannot read font file `{}`: {source}", path.display())]
    FontFile {
        /// The file.
        path: PathBuf,
        /// The I/O error.
        source: std::io::Error,
    },
    /// The font file or data holds no font face fontdb can use.
    #[error("{what} contains no usable font face (expected a TTF, OTF, TTC or OTC font)")]
    NoFontFace {
        /// What was loaded.
        what: String,
    },
    /// The image breaks the invariants of [`TextureData`].
    #[error("image `{path}` is invalid: {source}")]
    InvalidImage {
        /// The image.
        path: AssetPath,
        /// What is wrong with it.
        source: TextureError,
    },
    /// The image cannot be drawn by the UI on this device.
    #[error("image `{path}` cannot be drawn: {reason}")]
    UnsupportedImage {
        /// The image.
        path: AssetPath,
        /// Why, and what to do instead.
        reason: String,
    },
    /// wgpu refused to create the texture of the image.
    #[error("image `{path}` cannot be uploaded: {message}")]
    ImageUpload {
        /// The image.
        path: AssetPath,
        /// The wgpu error.
        message: String,
    },
    /// The target view does not have the size the draw list was laid out for.
    #[error(
        "the draw list was laid out for {expected_width}x{expected_height} but the target is \
         {found_width}x{found_height}: call `layout` again after a resize"
    )]
    TargetSize {
        /// Width of the draw list.
        expected_width: u32,
        /// Height of the draw list.
        expected_height: u32,
        /// Width of the target.
        found_width: u32,
        /// Height of the target.
        found_height: u32,
    },
    /// `render` was called too many times without `end_frame`.
    #[error(
        "{renders} draw lists were rendered since the last `end_frame`: call \
         `UiRenderer::end_frame` once per frame, after `Queue::submit`"
    )]
    FrameNotEnded {
        /// Calls since the last `end_frame`.
        renders: usize,
    },
    /// Glyphon could not fit the glyphs of this frame in its atlas.
    #[error("text glyphs do not fit in the atlas: {0}")]
    TextPrepare(#[from] glyphon::PrepareError),
    /// Glyphon could not draw prepared text.
    #[error("cannot draw text: {0}")]
    TextRender(#[from] glyphon::RenderError),
}

/// What one call to [`UiRenderer::render`] drew.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct RenderStats {
    /// Quads drawn.
    pub quads: u32,
    /// Texts drawn.
    pub texts: u32,
    /// Texts not drawn because no font is available.
    pub skipped_texts: u32,
    /// Draw commands issued (instanced quad draws and text batches).
    pub draw_calls: u32,
    /// Images used by the list but not registered: drawn magenta. Sorted.
    pub missing_images: Vec<AssetPath>,
}

/// Draws UI draw lists onto render targets of one texture format.
///
/// Per frame: any number of [`UiRenderer::render`] calls (up to [`MAX_RENDERS_PER_FRAME`]),
/// `Queue::submit` of their encoders, then [`UiRenderer::end_frame`].
pub struct UiRenderer {
    format: wgpu::TextureFormat,
    quads: QuadPipeline,
    text: TextSystem,
    images: BTreeMap<AssetPath, GpuImage>,
    instances: Vec<QuadInstance>,
    /// GPU resources of each `render` call of a frame, in call order, kept for the next frames.
    calls: Vec<CallResources>,
    /// Calls made since the last `end_frame`.
    used: usize,
}

/// The buffers one `render` call writes; no other call of the same frame touches them.
struct CallResources {
    quads: QuadBuffers,
    text: TextBatches,
}

enum Command<'a> {
    Quads {
        image: Option<&'a AssetPath>,
        range: Range<u32>,
    },
    Text {
        batch: usize,
    },
}

impl UiRenderer {
    /// A renderer for targets of `format`, with text in the font from `font`. Without any
    /// usable system font, texts are skipped and counted in [`RenderStats::skipped_texts`].
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        font: &FontSource,
    ) -> Result<Self, UiError> {
        Ok(Self {
            format,
            quads: QuadPipeline::new(device, queue, format),
            text: TextSystem::new(device, queue, format, font)?,
            images: BTreeMap::new(),
            instances: Vec::new(),
            calls: Vec::new(),
            used: 0,
        })
    }

    /// The target format this renderer draws to.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// The font family used for text, or `None` if no font is available.
    pub fn font_family(&self) -> Option<&str> {
        self.text.family()
    }

    /// True if texts can be drawn.
    pub fn has_font(&self) -> bool {
        self.text.family().is_some()
    }

    /// Uploads `data` as the image drawn by `Image` nodes with `image: path`, replacing any
    /// previous one. Images wgpu cannot create are refused with an error, never a panic.
    pub fn set_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: AssetPath,
        data: &TextureData,
    ) -> Result<(), UiError> {
        let image = image::upload(device, queue, &self.quads, &path, data)?;
        self.images.insert(path, image);
        Ok(())
    }

    /// Forgets the image `path`; false if it was not registered.
    pub fn remove_image(&mut self, path: &AssetPath) -> bool {
        self.images.remove(path).is_some()
    }

    /// True if the image `path` is registered.
    pub fn has_image(&self, path: &AssetPath) -> bool {
        self.images.contains_key(path)
    }

    /// Number of `render` calls since the last [`UiRenderer::end_frame`].
    pub fn renders_in_frame(&self) -> usize {
        self.used
    }

    /// Records the drawing of `draw` onto `target` in `encoder`, keeping what the target holds
    /// (or clearing it to `clear`). The caller submits the encoder, then calls
    /// [`UiRenderer::end_frame`]. Several calls may be recorded before one submit, into one
    /// encoder or several: each uses its own buffers.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        draw: &DrawList,
        clear: Option<Color>,
    ) -> Result<RenderStats, UiError> {
        if self.used >= MAX_RENDERS_PER_FRAME {
            return Err(UiError::FrameNotEnded { renders: self.used });
        }
        let texture = target.texture();
        if (texture.width(), texture.height()) != (draw.size.width, draw.size.height) {
            return Err(UiError::TargetSize {
                expected_width: draw.size.width,
                expected_height: draw.size.height,
                found_width: texture.width(),
                found_height: texture.height(),
            });
        }
        let Plan {
            commands,
            batches,
            mut stats,
        } = self.plan(draw);
        if self.calls.len() == self.used {
            self.calls.push(CallResources {
                quads: self.quads.buffers(device),
                text: self.text.batches(device),
            });
        }
        let call = &mut self.calls[self.used];
        self.quads
            .upload(device, queue, &mut call.quads, draw.size, &self.instances);
        self.text
            .prepare(device, queue, &mut call.text, draw.size, &batches)?;
        let call = &self.calls[self.used];

        let load = match clear {
            Some(color) => wgpu::LoadOp::Clear(clear_value(color, self.format)),
            None => wgpu::LoadOp::Load,
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ferro_ui"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        for command in &commands {
            match command {
                Command::Quads { image, range } => {
                    let bind_group = image
                        .and_then(|path| self.images.get(path))
                        .map_or(self.quads.white(), |image| &image.bind_group);
                    self.quads
                        .draw(&mut pass, &call.quads, bind_group, range.clone());
                }
                Command::Text { batch } => self.text.render(&call.text, *batch, &mut pass)?,
            }
            stats.draw_calls += 1;
        }
        drop(pass);
        self.used += 1;
        Ok(stats)
    }

    /// Ends the frame: the next `render` calls reuse the buffers of this frame's calls, and the
    /// glyph atlas may evict glyphs they used. Call it once per frame, after `Queue::submit` of
    /// every encoder passed to `render` since the previous `end_frame`.
    pub fn end_frame(&mut self) {
        self.used = 0;
        self.text.trim();
    }

    /// Turns the items of `draw` into quad instances (left in `self.instances`), instanced quad
    /// draws merged by image, and text batches.
    fn plan<'d>(&mut self, draw: &'d DrawList) -> Plan<'d> {
        let mut plan = Plan {
            commands: Vec::new(),
            batches: Vec::new(),
            stats: RenderStats::default(),
        };
        let mut missing = BTreeSet::new();
        let has_font = self.has_font();
        self.instances.clear();
        for item in &draw.items {
            match item {
                DrawItem::Quad(quad) => {
                    let (image, color) = match &quad.image {
                        Some(path) if self.images.contains_key(path) => (Some(path), quad.color),
                        Some(path) => {
                            missing.insert(path.clone());
                            (None, Color::MISSING)
                        }
                        None => (None, quad.color),
                    };
                    let index = self.instances.len() as u32;
                    self.instances.push(QuadInstance::new(quad.rect, color));
                    match plan.commands.last_mut() {
                        Some(Command::Quads { image: last, range }) if *last == image => {
                            range.end = index + 1;
                        }
                        _ => plan.commands.push(Command::Quads {
                            image,
                            range: index..index + 1,
                        }),
                    }
                    plan.stats.quads += 1;
                }
                DrawItem::Text(_) if !has_font => plan.stats.skipped_texts += 1,
                DrawItem::Text(text) => {
                    match plan.commands.last() {
                        Some(Command::Text { batch }) => plan.batches[*batch].push(text),
                        _ => {
                            plan.commands.push(Command::Text {
                                batch: plan.batches.len(),
                            });
                            plan.batches.push(vec![text]);
                        }
                    }
                    plan.stats.texts += 1;
                }
            }
        }
        plan.stats.missing_images = missing.into_iter().collect();
        plan
    }
}

/// The draw commands of one frame, in paint order.
struct Plan<'d> {
    commands: Vec<Command<'d>>,
    batches: Vec<Vec<&'d TextItem>>,
    stats: RenderStats,
}

/// The clear value storing `color` in a target of `format` (linear for sRGB formats).
fn clear_value(color: Color, format: wgpu::TextureFormat) -> wgpu::Color {
    let [r, g, b, a] = if format.is_srgb() {
        color.to_linear()
    } else {
        color.to_encoded()
    };
    wgpu::Color { r, g, b, a }
}

#[cfg(test)]
mod tests {
    use super::clear_value;
    use crate::color::Color;

    #[test]
    fn clear_values_depend_on_the_target_encoding() {
        let gray = Color::rgb(128, 128, 128);
        let srgb = clear_value(gray, wgpu::TextureFormat::Rgba8UnormSrgb);
        let unorm = clear_value(gray, wgpu::TextureFormat::Rgba8Unorm);
        assert!((srgb.r - 0.2158605).abs() < 1e-6, "{}", srgb.r);
        assert!((unorm.r - 128.0 / 255.0).abs() < 1e-12);
        assert_eq!((srgb.a, unorm.a), (1.0, 1.0));
    }
}
