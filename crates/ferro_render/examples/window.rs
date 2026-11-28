//! Opens a window, renders the demo scene into it with an orbiting camera for a fixed number of
//! frames and exits: the manual check of the window surface path (ADR-0026).
//!
//! ```text
//! cargo run -p ferro_render --example window -- [--frames N] [--size WxH] [--no-vsync]
//!     [--software]
//! ```
//!
//! The adapter follows `WGPU_BACKEND` / `WGPU_ADAPTER_NAME` (ADR-0023). The camera moves one
//! degree per presented frame (no clock), so every run shows the same frames. At the end the
//! example prints the frames presented and skipped and the average frame time.

use std::error::Error;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferro_core::math::Vec3;
use ferro_render::{
    AdapterRequest, Camera, FrameMetrics, Gpu, RenderError, RenderScene, RenderSettings, Renderer,
    WindowSurface, demo,
};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

const USAGE: &str = "usage: window [--frames N] [--size WxH] [--no-vsync] [--software]";
/// Frames without a surface texture (window hidden) after which the example gives up.
const MAX_SKIPPED: u32 = 600;

struct Options {
    frames: u32,
    width: u32,
    height: u32,
    vsync: bool,
    request: AdapterRequest,
}

fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (width, height) = text.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn options() -> Result<Option<Options>, Box<dyn Error>> {
    let mut options = Options {
        frames: 120,
        width: 960,
        height: 540,
        vsync: true,
        request: AdapterRequest::from_env(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--frames" => {
                let value = args.next().unwrap_or_default();
                options.frames = value
                    .parse()
                    .map_err(|_| format!("--frames expects a count, found `{value}`"))?;
            }
            "--size" => {
                let value = args.next().unwrap_or_default();
                (options.width, options.height) = parse_size(&value)
                    .ok_or_else(|| format!("--size expects WIDTHxHEIGHT, found `{value}`"))?;
            }
            "--no-vsync" => options.vsync = false,
            "--software" => options.request = options.request.software(),
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            other => return Err(format!("unknown argument `{other}`; {USAGE}").into()),
        }
    }
    Ok(Some(options))
}

/// What the event loop should do after an event.
enum Flow {
    Continue,
    Exit,
}

/// Everything that exists once the window is open.
struct Running {
    window: Arc<Window>,
    /// `None` only while a lost surface is being replaced.
    surface: Option<WindowSurface<'static>>,
    renderer: Renderer,
    scene: RenderScene,
    vsync: bool,
    presented: u32,
    skipped: u32,
    first_frame: Option<Instant>,
    last_frame: Option<Instant>,
    last_metrics: Option<FrameMetrics>,
}

impl Running {
    fn open(event_loop: &ActiveEventLoop, options: &Options) -> Result<Self, Box<dyn Error>> {
        let attributes = Window::default_attributes()
            .with_title("ferro_render: window example")
            .with_inner_size(PhysicalSize::new(options.width, options.height));
        let window = Arc::new(event_loop.create_window(attributes)?);
        // The device must be able to present to the surface (ADR-0026).
        let instance = Gpu::create_instance(&options.request);
        let surface = instance.create_surface(Arc::clone(&window))?;
        let gpu = Gpu::with_instance(instance, &options.request, Some(&surface))?;
        let size = window.inner_size();
        let surface = WindowSurface::new(&gpu, surface, size.width, size.height, options.vsync)?;
        let info = gpu.info();
        println!(
            "adapter: {} ({:?}, {:?}); surface {:?}, {}x{}, vsync {}",
            info.name,
            info.backend,
            info.device_type,
            surface.format(),
            surface.size().0,
            surface.size().1,
            options.vsync
        );
        let mut renderer = Renderer::new(gpu)?;
        let scene = demo::build(&mut renderer)?;
        Ok(Self {
            window,
            surface: Some(surface),
            renderer,
            scene,
            vsync: options.vsync,
            presented: 0,
            skipped: 0,
            first_frame: None,
            last_frame: None,
            last_metrics: None,
        })
    }

    /// Renders the next frame and decides whether to go on.
    fn redraw(&mut self, frames: u32) -> Result<Flow, Box<dyn Error>> {
        let angle = (self.presented as f32).to_radians();
        let eye = Vec3::new(6.5 * angle.sin(), 2.4, 6.5 * angle.cos());
        self.scene.camera = Camera {
            fov_y_degrees: 55.0,
            ..Camera::look_at(eye, Vec3::new(0.0, 0.8, 0.0))
        };
        let settings = RenderSettings::default();
        let surface = self.surface.as_ref().ok_or("the window has no surface")?;
        match self
            .renderer
            .render_to_surface(surface, &self.scene, &settings)
        {
            Ok(Some(metrics)) => {
                let now = Instant::now();
                self.first_frame.get_or_insert(now);
                self.last_frame = Some(now);
                self.presented += 1;
                self.last_metrics = Some(metrics);
            }
            Ok(None) => self.skipped += 1,
            Err(RenderError::SurfaceLost) => self.recreate_surface()?,
            Err(error) => return Err(error.into()),
        }
        if self.presented >= frames {
            return Ok(Flow::Exit);
        }
        if self.skipped > MAX_SKIPPED {
            return Err(format!("{} frames skipped: is the window visible?", self.skipped).into());
        }
        self.window.request_redraw();
        Ok(Flow::Continue)
    }

    /// Replaces a lost surface with a new one from the same window (ADR-0026). The old surface
    /// is dropped first: Vulkan and DXGI refuse a second swapchain on a window that still has
    /// one.
    fn recreate_surface(&mut self) -> Result<(), Box<dyn Error>> {
        drop(self.surface.take());
        let gpu = self.renderer.gpu();
        let surface = gpu.instance().create_surface(Arc::clone(&self.window))?;
        let size = self.window.inner_size();
        let surface = WindowSurface::new(gpu, surface, size.width, size.height, self.vsync)?;
        self.surface = Some(surface);
        Ok(())
    }

    fn resize(&mut self, size: PhysicalSize<u32>) -> Result<Flow, Box<dyn Error>> {
        if let Some(surface) = &mut self.surface {
            surface.resize(self.renderer.gpu(), size.width, size.height)?;
        }
        Ok(Flow::Continue)
    }

    fn summary(&self) -> String {
        let average = match (self.first_frame, self.last_frame) {
            (Some(first), Some(last)) if self.presented > 1 => {
                let frames = f64::from(self.presented - 1);
                let ms = last.duration_since(first).as_secs_f64() * 1000.0 / frames;
                format!("{ms:.3} ms per frame ({:.0} fps)", 1000.0 / ms.max(1e-6))
            }
            _ => "n/a".to_owned(),
        };
        let (draw_calls, triangles) = self
            .last_metrics
            .as_ref()
            .map_or((0, 0), |m| (m.draw_calls, m.triangles));
        format!(
            "{} frames presented, {} skipped, {average}; last frame: {draw_calls} draw calls, \
             {triangles} triangles",
            self.presented, self.skipped
        )
    }
}

struct App {
    options: Options,
    running: Option<Running>,
    error: Option<Box<dyn Error>>,
    started: Instant,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.error = Some(error);
        event_loop.exit();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        match Running::open(event_loop, &self.options) {
            Ok(running) => {
                running.window.request_redraw();
                self.running = Some(running);
            }
            Err(error) => self.fail(event_loop, error),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let outcome = match (&mut self.running, event) {
            (_, WindowEvent::CloseRequested) => Ok(Flow::Exit),
            (Some(running), WindowEvent::Resized(size)) => running.resize(size),
            (Some(running), WindowEvent::RedrawRequested) => running.redraw(self.options.frames),
            _ => Ok(Flow::Continue),
        };
        match outcome {
            Ok(Flow::Continue) => {}
            Ok(Flow::Exit) => event_loop.exit(),
            Err(error) => self.fail(event_loop, error),
        }
    }
}

fn main() -> ExitCode {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(options) = options()? else {
        return Ok(());
    };
    let event_loop = EventLoop::new()?;
    let mut app = App {
        options,
        running: None,
        error: None,
        started: Instant::now(),
    };
    event_loop.run_app(&mut app)?;
    if let Some(error) = app.error {
        return Err(error);
    }
    if let Some(running) = &app.running {
        println!("{}", running.summary());
    }
    let total: Duration = app.started.elapsed();
    println!("total time: {:.2} s", total.as_secs_f64());
    Ok(())
}
