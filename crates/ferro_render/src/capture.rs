//! Captured frames: the RGBA8 image, its PNG encoding and the JSON sidecar with camera,
//! settings, adapter and metrics (design §6).

use std::fs;
use std::path::{Path, PathBuf};

use ferro_core::Tick;
use image::ImageEncoder;
use serde::{Deserialize, Serialize};

use crate::error::RenderError;
use crate::gpu::{AdapterInfo, GpuFeatures};
use crate::scene::Camera;
use crate::settings::RenderSettings;

/// An RGBA8 image: sRGB-encoded bytes, rows from top to bottom, no padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Image {
    /// Wraps `pixels` (`width * height * 4` bytes), or `None` if the length does not match.
    pub fn from_rgba8(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        (pixels.len() == width as usize * height as usize * 4).then_some(Self {
            width,
            height,
            pixels,
        })
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// All pixels, row-major RGBA8.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The pixel at column `x`, row `y` (0, 0 is the top-left corner).
    ///
    /// # Panics
    ///
    /// If the coordinates are outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) is outside the image"
        );
        let start = (y as usize * self.width as usize + x as usize) * 4;
        let mut rgba = [0; 4];
        rgba.copy_from_slice(&self.pixels[start..start + 4]);
        rgba
    }

    /// The image as PNG bytes (deterministic: same pixels, same bytes).
    pub fn encode_png(&self) -> Result<Vec<u8>, RenderError> {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &self.pixels,
                self.width,
                self.height,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(RenderError::Png)?;
        Ok(png)
    }

    /// Writes the image as a PNG file, creating missing parent folders.
    pub fn write_png(&self, path: impl AsRef<Path>) -> Result<(), RenderError> {
        write_file(path.as_ref(), &self.encode_png()?)
    }
}

/// Counters and GPU time of one pass.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PassMetrics {
    /// Pass name (`shadow`, `depth_prepass`, `light_culling`, `opaque`, `sky`, `transparent`,
    /// `tonemap`).
    pub name: String,
    /// Draw calls issued by the pass (0 for compute passes).
    pub draw_calls: u32,
    /// Triangles submitted by the pass (a fullscreen pass submits one).
    pub triangles: u64,
    /// GPU time in milliseconds, `null` without timestamp queries (and for window frames).
    pub gpu_ms: Option<f64>,
}

/// Frame counters that do not come from the passes (ADR-0028).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FrameCounters {
    pub instances: u32,
    pub culled_instances: u32,
    pub visible_lights: u32,
    pub texture_bytes: u64,
    pub target_bytes: u64,
}

/// Counters and timings of one frame (design §6, "Prestazioni e metriche"; ADR-0028).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameMetrics {
    /// Draw calls issued by all passes (one per batch of equal mesh and material, one per
    /// fullscreen pass).
    pub draw_calls: u32,
    /// Mesh instances drawn by the camera (opaque and transparent).
    pub instances: u32,
    /// Instances outside the camera frustum, not drawn by the camera passes.
    pub culled_instances: u32,
    /// Local lights in the camera frustum, sent to the light culling.
    pub visible_lights: u32,
    /// Triangles submitted by all passes.
    pub triangles: u64,
    /// GPU memory of the textures uploaded to the renderer, in bytes.
    pub texture_bytes: u64,
    /// GPU memory of the frame's render targets and shadow maps, in bytes.
    pub target_bytes: u64,
    /// Passes in execution order.
    pub passes: Vec<PassMetrics>,
}

impl FrameMetrics {
    /// Metrics of `passes` with the frame totals summed from them.
    pub(crate) fn from_passes(counters: FrameCounters, passes: Vec<PassMetrics>) -> Self {
        Self {
            draw_calls: passes.iter().map(|pass| pass.draw_calls).sum(),
            instances: counters.instances,
            culled_instances: counters.culled_instances,
            visible_lights: counters.visible_lights,
            triangles: passes.iter().map(|pass| pass.triangles).sum(),
            texture_bytes: counters.texture_bytes,
            target_bytes: counters.target_bytes,
            passes,
        }
    }

    /// The metrics of pass `name`, if the frame ran it.
    pub fn pass(&self, name: &str) -> Option<&PassMetrics> {
        self.passes.iter().find(|pass| pass.name == name)
    }
}

/// The JSON sidecar written next to every capture (design §6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureInfo {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Simulation tick of the frame, if the caller knows it.
    pub tick: Option<Tick>,
    /// Camera of the frame.
    pub camera: Camera,
    /// Settings of the frame.
    pub settings: RenderSettings,
    /// Adapter that rendered the frame.
    pub adapter: AdapterInfo,
    /// Optional device features in use.
    pub gpu_features: GpuFeatures,
    /// Counters and timings.
    pub metrics: FrameMetrics,
}

/// A rendered frame read back from the GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    /// The pixels.
    pub image: Image,
    /// What the sidecar contains.
    pub info: CaptureInfo,
}

impl Capture {
    /// The same capture labeled with simulation tick `tick`.
    pub fn with_tick(mut self, tick: Tick) -> Self {
        self.info.tick = Some(tick);
        self
    }

    /// The sidecar as pretty JSON, with a final newline.
    pub fn sidecar_json(&self) -> Result<String, RenderError> {
        let mut json = serde_json::to_string_pretty(&self.info).map_err(RenderError::Json)?;
        json.push('\n');
        Ok(json)
    }

    /// Writes the PNG to `png_path` and the sidecar next to it (same name, `.json`), creating
    /// missing folders. Returns the sidecar path.
    pub fn write(&self, png_path: impl AsRef<Path>) -> Result<PathBuf, RenderError> {
        let png_path = png_path.as_ref();
        self.image.write_png(png_path)?;
        let sidecar = png_path.with_extension("json");
        write_file(&sidecar, self.sidecar_json()?.as_bytes())?;
        Ok(sidecar)
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), RenderError> {
    let io = |source| RenderError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(io)?;
    }
    fs::write(path, bytes).map_err(io)
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;

    use super::{Capture, CaptureInfo, FrameCounters, FrameMetrics, Image, PassMetrics};
    use crate::gpu::{AdapterInfo, GpuBackend, GpuDeviceType, GpuFeatures};
    use crate::scene::Camera;
    use crate::settings::RenderSettings;

    fn capture() -> Capture {
        let pixels = (0..2 * 3 * 4).map(|v| v as u8).collect();
        Capture {
            image: Image::from_rgba8(2, 3, pixels).expect("size matches"),
            info: CaptureInfo {
                width: 2,
                height: 3,
                tick: None,
                camera: Camera::default(),
                settings: RenderSettings::default(),
                adapter: AdapterInfo {
                    name: "llvmpipe".to_owned(),
                    backend: GpuBackend::Vulkan,
                    device_type: GpuDeviceType::Cpu,
                    vendor: 0x10005,
                    device: 0,
                    driver: "llvmpipe".to_owned(),
                    driver_info: "Mesa 25.2.8".to_owned(),
                },
                gpu_features: GpuFeatures::default(),
                metrics: FrameMetrics::from_passes(
                    FrameCounters {
                        instances: 2,
                        culled_instances: 1,
                        visible_lights: 3,
                        texture_bytes: 4096,
                        target_bytes: 8192,
                    },
                    vec![
                        PassMetrics {
                            name: "opaque".to_owned(),
                            draw_calls: 1,
                            triangles: 24,
                            gpu_ms: None,
                        },
                        PassMetrics {
                            name: "tonemap".to_owned(),
                            draw_calls: 1,
                            triangles: 1,
                            gpu_ms: Some(0.25),
                        },
                    ],
                ),
            },
        }
    }

    #[test]
    fn frame_totals_sum_the_passes() {
        let metrics = capture().info.metrics;
        assert_eq!(
            (metrics.draw_calls, metrics.instances, metrics.triangles),
            (2, 2, 25)
        );
        assert_eq!(metrics.pass("tonemap").map(|p| p.gpu_ms), Some(Some(0.25)));
        assert!(metrics.pass("sky").is_none());
        assert_eq!((metrics.culled_instances, metrics.visible_lights), (1, 3));
        assert_eq!((metrics.texture_bytes, metrics.target_bytes), (4096, 8192));
        // Sidecars written before the M4 counters still parse.
        let old: FrameMetrics =
            serde_json::from_str(r#"{"draw_calls":1,"instances":1,"triangles":2,"passes":[]}"#)
                .expect("old metrics");
        assert_eq!(old.visible_lights, 0);
    }

    #[test]
    fn pixels_are_addressed_from_the_top_left() {
        let image = capture().image;
        assert_eq!(image.pixel(0, 0), [0, 1, 2, 3]);
        assert_eq!(image.pixel(1, 2), [20, 21, 22, 23]);
        assert!(Image::from_rgba8(2, 2, vec![0; 15]).is_none());
    }

    #[test]
    fn png_encoding_is_deterministic_and_decodable() {
        let image = capture().image;
        let png = image.encode_png().expect("encode");
        assert_eq!(png, image.encode_png().expect("encode again"));
        let decoded = image::load_from_memory(&png).expect("decode").to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 3));
        assert_eq!(decoded.as_raw().as_slice(), image.pixels());
    }

    #[test]
    fn write_creates_the_png_and_the_sidecar() {
        let dir = tempfile::tempdir().expect("tempdir");
        let png = dir.path().join("shots/frame.png");
        let capture = capture().with_tick(Tick(12));
        let sidecar = capture.write(&png).expect("write");
        assert_eq!(sidecar, dir.path().join("shots/frame.json"));
        assert!(png.is_file());
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&sidecar).expect("read")).expect("json");
        assert_eq!(json["tick"], 12);
        assert_eq!(json["adapter"]["name"], "llvmpipe");
        assert_eq!(json["metrics"]["draw_calls"], 2);
        assert_eq!(json["metrics"]["passes"][0]["triangles"], 24);
        assert_eq!(
            json["metrics"]["passes"][0]["gpu_ms"],
            serde_json::Value::Null
        );
        assert_eq!(json["settings"]["debug_view"], "final");
        assert_eq!(json["settings"]["tonemapper"], "agx");
        let back: CaptureInfo = serde_json::from_value(json).expect("round trip");
        assert_eq!(back, capture.info);
    }
}
