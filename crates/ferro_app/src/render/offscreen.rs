//! Offscreen captures of a world (ADR-0111): a renderer and its extract, one image per call,
//! with the file names and the JSON sidecar of `ferro render`, `ferro shot` and `ferro sheet`.

use std::time::Instant;

use ferro_core::{ContentRoot, Hash64, Tick};
use ferro_ecs::World;
use ferro_render::{
    AdapterInfo, AdapterRequest, Capture, CaptureInfo, Gpu, RenderError, RenderScene,
    RenderSettings, Renderer,
};
use ferro_ui::{DrawList, UiError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::render::camera::CameraChoice;
use crate::render::error::{ExtractError, ExtractIssue};
use crate::render::extract::{FrameRequest, RenderExtract};
use crate::render::overlay::UiOverlay;
use crate::render::preload::Preload;
use crate::render::view::View;

/// Default image size of `ferro render` and `ferro shot`: the size of the golden images.
pub const DEFAULT_SIZE: (u32, u32) = (960, 540);

/// What to capture.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotSpec {
    /// The camera.
    pub camera: CameraChoice,
    /// What the image shows.
    pub view: View,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl Default for ShotSpec {
    /// The default camera, `lit`, 960 x 540.
    fn default() -> Self {
        Self {
            camera: CameraChoice::Default,
            view: View::LIT,
            width: DEFAULT_SIZE.0,
            height: DEFAULT_SIZE.1,
        }
    }
}

/// One captured image.
#[derive(Debug, Clone)]
pub struct Shot {
    /// The image and the renderer's description of the frame.
    pub capture: Capture,
    /// The camera entity's name.
    pub camera: String,
    /// What the frame showed.
    pub view: View,
    /// Warnings of the extract (things this build does not draw as written).
    pub warnings: Vec<ExtractIssue>,
    /// Real time of the extract, in milliseconds.
    pub extract_ms: f64,
    /// Real time of the capture (rendering and readback), in milliseconds.
    pub capture_ms: f64,
}

/// Why a shot was not taken.
#[derive(Debug, Error)]
pub enum ShotError {
    /// No usable camera.
    #[error(transparent)]
    Camera(#[from] ExtractError),
    /// Entities or resources with problems (missing or invalid assets): nothing was rendered.
    #[error("{} problem(s) in the scene; first: {}", .0.len(), first(.0))]
    Content(Vec<ExtractIssue>),
    /// The renderer failed.
    #[error(transparent)]
    Render(#[from] RenderError),
    /// The UI drawn over the frame failed.
    #[error("the UI cannot be drawn over the frame: {0}")]
    Ui(#[from] UiError),
}

fn first(issues: &[ExtractIssue]) -> String {
    issues.first().map_or_else(String::new, ToString::to_string)
}

/// A renderer with its extract, for captures without a window.
#[derive(Debug)]
pub struct Offscreen {
    renderer: Renderer,
    extract: RenderExtract,
    ui: UiOverlay,
}

impl Offscreen {
    /// Opens the GPU chosen by `request` (ADR-0023) and prepares to render the content folder
    /// `content`. Without a usable adapter the error says so (`RenderError::is_no_adapter`).
    pub fn new(request: &AdapterRequest, content: ContentRoot) -> Result<Self, RenderError> {
        let renderer = Renderer::new(Gpu::new(request)?)?;
        Ok(Self::with_renderer(renderer, content))
    }

    /// Captures with an existing renderer.
    pub fn with_renderer(renderer: Renderer, content: ContentRoot) -> Self {
        Self {
            renderer,
            extract: RenderExtract::new(content),
            ui: UiOverlay::new(),
        }
    }

    /// The adapter that renders.
    pub fn adapter(&self) -> &AdapterInfo {
        self.renderer.adapter_info()
    }

    /// The renderer.
    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// The extract (reload, cached resources).
    pub fn extract_mut(&mut self) -> &mut RenderExtract {
        &mut self.extract
    }

    /// The renderer, to upload what another extract needs (a window session's, ADR-0112).
    pub fn renderer_mut(&mut self) -> &mut Renderer {
        &mut self.renderer
    }

    /// Loads what `world` can draw with and creates the pipelines of its effects
    /// ([`RenderExtract::preload`], ADR-0193): an offscreen command calls it once the app is
    /// built (or after [`RenderExtract::world_rebuilt`]), before its first capture, so that no
    /// capture pays for it. Problems are logged; the frames that use a broken file report it.
    pub fn preload(&mut self, world: &World) -> Preload {
        self.extract.preload(world, &mut self.renderer)
    }

    /// Renders `scene`, extracted by the caller, at `width` x `height` with `list` drawn over it
    /// the way the window draws its HUD and menus (ADR-0027, ADR-0112): the frame of a window
    /// session, offscreen.
    pub fn capture_with_ui(
        &mut self,
        scene: &RenderScene,
        settings: &RenderSettings,
        (width, height): (u32, u32),
        list: &DrawList,
    ) -> Result<Capture, ShotError> {
        let mut drawn = Ok(());
        let ui = &mut self.ui;
        let capture = self
            .renderer
            .capture_with(scene, settings, width, height, |mut output| {
                drawn = ui.draw(&mut output, list).map(drop);
            });
        self.ui.end_frame();
        let capture = capture?;
        drawn?;
        Ok(capture)
    }

    /// Renders the current state of `world` (no interpolation) as `spec` asks, with the scene's
    /// look (its style file, ADR-0113) on the settings of the view. Any error of the extract
    /// fails the shot (a picture with missing entities or a wrong look would mislead); warnings
    /// come with the image.
    pub fn capture(&mut self, world: &World, spec: &ShotSpec) -> Result<Shot, ShotError> {
        let started = Instant::now();
        let request = FrameRequest {
            camera: spec.camera.clone(),
            ..FrameRequest::default()
        };
        let frame = self.extract.extract(world, &mut self.renderer, &request)?;
        let (errors, warnings): (Vec<ExtractIssue>, Vec<ExtractIssue>) =
            frame.issues.into_iter().partition(ExtractIssue::is_error);
        if !errors.is_empty() {
            return Err(ShotError::Content(errors));
        }
        let extract_ms = millis(started);
        let started = Instant::now();
        let settings = frame
            .look
            .settings(RenderSettings::with_view(spec.view.debug_view()));
        let capture = self
            .renderer
            .capture(&frame.scene, &settings, spec.width, spec.height)?;
        Ok(Shot {
            capture,
            camera: frame.camera_name,
            view: spec.view,
            warnings,
            extract_ms,
            capture_ms: millis(started),
        })
    }
}

/// Milliseconds since `start`, rounded to the microsecond.
fn millis(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 1e6).round() / 1e3
}

/// The file name (without extension) of a shot (ADR-0111): `<camera>_<tick>` for `lit`,
/// `<camera>_<tick>_<view>` otherwise; the tick is `loaded` for the state right after loading
/// and the `/` of hierarchical names becomes `-` (`player-camera_12_albedo`).
pub fn shot_stem(camera: &str, tick: Option<Tick>, view: View) -> String {
    let camera = camera.replace('/', "-");
    let tick = tick.map_or_else(|| "loaded".to_owned(), |tick| tick.0.to_string());
    if view == View::LIT {
        format!("{camera}_{tick}")
    } else {
        format!("{camera}_{tick}_{view}")
    }
}

/// The file name (without extension) of a contact sheet: `sheet_<tick>`.
pub fn sheet_stem(tick: Option<Tick>) -> String {
    let tick = tick.map_or_else(|| "loaded".to_owned(), |tick| tick.0.to_string());
    format!("sheet_{tick}")
}

/// Real times of a shot, in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotTimings {
    /// The extract (CPU).
    pub extract_ms: f64,
    /// Rendering and readback (CPU wall time).
    pub capture_ms: f64,
    /// Sum of the GPU times of the passes, `null` without timestamp queries.
    pub gpu_ms: Option<f64>,
}

/// The JSON written next to every shot PNG (ADR-0111).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotSidecar {
    /// The scene (`scenes/range_a.ron`).
    pub scene: String,
    /// The tick whose state is shown (after that tick); `null` right after loading.
    pub tick: Option<Tick>,
    /// The camera entity.
    pub camera: String,
    /// The view (`lit`, `albedo`, ...).
    pub view: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Hash of the state shown.
    pub state_hash: Hash64,
    /// The adapter that rendered.
    pub adapter: AdapterInfo,
    /// Real times.
    pub timings: ShotTimings,
    /// Warnings of the extract (`target: message`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// The renderer's description of the frame: camera, settings, features, metrics per pass,
    /// labeled with the same tick.
    pub frame: CaptureInfo,
}

impl ShotSidecar {
    /// The sidecar of `shot`, taken of `scene` at `tick` in a state of hash `state_hash`.
    pub fn new(scene: &str, tick: Option<Tick>, state_hash: Hash64, shot: &Shot) -> Self {
        let info = &shot.capture.info;
        let gpu: Option<Vec<f64>> = info.metrics.passes.iter().map(|pass| pass.gpu_ms).collect();
        let frame = CaptureInfo {
            tick,
            ..info.clone()
        };
        Self {
            scene: scene.to_owned(),
            tick,
            camera: shot.camera.clone(),
            view: shot.view.name().to_owned(),
            width: info.width,
            height: info.height,
            state_hash,
            adapter: info.adapter.clone(),
            timings: ShotTimings {
                extract_ms: shot.extract_ms,
                capture_ms: shot.capture_ms,
                // Rounded to the nanosecond: the sum of the passes, without float noise.
                gpu_ms: gpu.map(|times| (times.iter().sum::<f64>() * 1e6).round() / 1e6),
            },
            warnings: shot.warnings.iter().map(ToString::to_string).collect(),
            frame,
        }
    }

    /// The sidecar as pretty JSON with a final newline.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        Ok(json)
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;

    use super::{View, sheet_stem, shot_stem};

    #[test]
    fn shot_names_follow_the_golden_convention() {
        let albedo: View = "albedo".parse().expect("a view");
        assert_eq!(
            shot_stem("cam_overview", Some(Tick(12)), View::LIT),
            "cam_overview_12"
        );
        assert_eq!(
            shot_stem("cam_overview", Some(Tick(12)), albedo),
            "cam_overview_12_albedo"
        );
        assert_eq!(
            shot_stem("player/camera", None, View::LIT),
            "player-camera_loaded"
        );
        assert_eq!(sheet_stem(Some(Tick(0))), "sheet_0");
        assert_eq!(sheet_stem(None), "sheet_loaded");
    }
}
