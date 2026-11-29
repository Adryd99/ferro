//! The UI over a finished frame (ADR-0027, ADR-0112): a `ferro_ui` draw list (HUD, notices,
//! menus) drawn by a `UiRenderer` inside the renderer's overlay, the same way for the window and
//! for offscreen captures.

use ferro_render::FrameOutput;
use ferro_ui::{DrawList, FontSource, RenderStats, UiError, UiRenderer};

/// Draws draw lists over finished frames; the UI renderer is created for the frame's format the
/// first time (and again if the format changes, e.g. from a capture to a window).
#[derive(Default)]
pub struct UiOverlay {
    ui: Option<UiRenderer>,
}

impl std::fmt::Debug for UiOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiOverlay")
            .field("format", &self.ui.as_ref().map(UiRenderer::format))
            .finish()
    }
}

impl UiOverlay {
    /// A UI overlay that has drawn nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws `list` over the frame `output` (call it from the renderer's overlay closure); then
    /// call [`UiOverlay::end_frame`] once the frame is submitted.
    ///
    /// # Errors
    ///
    /// If the UI renderer cannot be created or drawing fails (`UiError`): the frame is still
    /// presented, without the UI.
    pub fn draw(
        &mut self,
        output: &mut FrameOutput<'_>,
        list: &DrawList,
    ) -> Result<RenderStats, UiError> {
        let ui = match &mut self.ui {
            Some(ui) if ui.format() == output.format => ui,
            slot => slot.insert(UiRenderer::new(
                output.device,
                output.queue,
                output.format,
                &FontSource::System,
            )?),
        };
        ui.render(
            output.device,
            output.queue,
            output.encoder,
            output.view,
            list,
            None,
        )
    }

    /// Ends the frame of the UI renderer (`UiRenderer::end_frame`), after the frame is
    /// submitted.
    pub fn end_frame(&mut self) {
        if let Some(ui) = self.ui.as_mut() {
            ui.end_frame();
        }
    }

    /// Whether texts can be drawn (a system font was found); `None` before the first frame.
    pub fn has_font(&self) -> Option<bool> {
        self.ui.as_ref().map(UiRenderer::has_font)
    }
}
