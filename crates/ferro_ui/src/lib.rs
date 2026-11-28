//! Minimal retained HUD and menus defined in RON: text, rectangles, images, bars and crosshair.
//!
//! Layer 4 of the engine (ADR-0005), sibling of `ferro_render`: it draws with wgpu onto a
//! texture view given by the caller, after post-processing (design §6, pass 9). The model,
//! scaling rule, crosshair geometry, bindings and menus are specified by ADR-0080.
//!
//! A frame goes through two steps:
//!
//! 1. [`layout()`] turns a [`Screen`] (parsed with [`parse_screen`]), the target size and the
//!    game values ([`ValueSource`]) into a [`DrawList`]: pixel-exact quads and anchored texts.
//!    This step is pure and needs no GPU.
//! 2. [`UiRenderer::render`] draws the list onto the caller's texture view; after submitting,
//!    [`UiRenderer::end_frame`] lets the next frame reuse the buffers.
//!
//! ```no_run
//! # fn frame(device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView)
//! #     -> Result<(), Box<dyn std::error::Error>> {
//! use ferro_ui::{FontSource, ScreenSize, UiRenderer, Values};
//!
//! let hud = ferro_ui::parse_screen(ferro_ui::builtin::HUD, "ui/hud.ron")?;
//! let mut ui = UiRenderer::new(device, queue, wgpu::TextureFormat::Bgra8UnormSrgb, &FontSource::System)?;
//! let values = Values::new().with("stats.accuracy", 72.5).with("player.health", 100);
//! let draw = ferro_ui::layout(&hud, ScreenSize::new(1920, 1080), &values, None);
//! let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
//! ui.render(device, queue, &mut encoder, view, &draw, None)?;
//! queue.submit([encoder.finish()]);
//! ui.end_frame();
//! # Ok(()) }
//! ```
//!
//! The UI only reads game values: it never writes simulated state (ADR-0007).

pub mod builtin;
pub mod color;
pub mod crosshair;
pub mod draw;
pub mod format;
pub mod headless;
pub mod layout;
pub mod menu;
pub mod model;
pub mod render;
mod source;
pub mod validate;
pub mod value;

pub use color::{Color, ColorError};
pub use crosshair::{CrosshairGeometry, crosshair_geometry};
pub use draw::{DrawItem, DrawList, Quad, SizeMismatch, TextItem};
pub use format::{Format, FormatError, MISSING_VALUE};
pub use headless::{HeadlessError, HeadlessGpu, OffscreenTarget};
pub use layout::{
    Frame, MAX_PIXEL, PixelRect, REFERENCE_HEIGHT, REFERENCE_WIDTH, ScreenSize, bar_fill, fraction,
    layout,
};
pub use menu::{
    ChoiceOption, Menu, MenuAction, MenuEvent, MenuGeometry, MenuInput, MenuItem, MenuStack,
    MenuState, MenuStyle,
};
pub use model::{Anchor, BarDirection, CrosshairOutline, CrosshairStyle, Node, Screen, TextSource};
pub use render::{FontSource, MAX_RENDERS_PER_FRAME, RenderStats, UiError, UiRenderer};
pub use validate::{MAX_EXTENT, MAX_FONT_SIZE, ScreenError, parse_screen};
pub use value::{NoValues, Value, ValueSource, Values};
