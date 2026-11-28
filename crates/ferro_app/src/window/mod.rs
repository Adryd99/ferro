//! The window of `ferro run` (ADR-0112, feature `window`): a winit 0.30 `ApplicationHandler`
//! around a [`Session`].
//!
//! It opens the window, the surface and the renderer the way `ferro_render`'s `window` example
//! does (ADR-0026), stamps every winit event with the real clock and hands it to the session
//! (`ferro_input::window` turns keys, buttons, wheel and raw mouse motion into `RawInput`),
//! draws each frame with `Renderer::render_to_surface_with` and the session's draw list as the
//! UI overlay (ADR-0027), captures the cursor while the player plays, follows resizes, replaces
//! a lost surface (or one whose vsync changed) after dropping the old one, and waits for the
//! frame cap. The logic it drives lives in the session and is tested there; this adapter opens
//! a real window and is checked by hand (`docs/milestones/M3.md`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferro_render::{
    AdapterInfo, AdapterRequest, FrameOutput, Gpu, RenderError, RenderScene, Renderer,
    WindowSurface,
};
use ferro_ui::{DrawList, FontSource, ScreenSize, UiError, UiRenderer};
use thiserror::Error;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{DeviceEvent, DeviceId, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowId};

use crate::session::{FrameTimings, Session, SessionError, SessionInput, SessionReport};

/// How the window opens.
#[derive(Debug, Clone)]
pub struct WindowOptions {
    /// Title bar text.
    pub title: String,
    /// Inner size in physical pixels.
    pub size: (u32, u32),
    /// Borderless fullscreen on the current monitor.
    pub fullscreen: bool,
    /// Which GPU renders (ADR-0023).
    pub adapter: AdapterRequest,
}

impl Default for WindowOptions {
    /// `Ferro`, 1280 x 720, windowed, the adapter chosen by the environment.
    fn default() -> Self {
        Self {
            title: "Ferro".to_owned(),
            size: (1280, 720),
            fullscreen: false,
            adapter: AdapterRequest::from_env(),
        }
    }
}

/// Why the window stopped before the session ended normally.
#[derive(Debug, Error)]
pub enum WindowError {
    /// The event loop could not be created or failed.
    #[error("the window's event loop failed: {0}")]
    EventLoop(String),
    /// The window or its surface could not be created.
    #[error("cannot open the window: {0}")]
    Window(String),
    /// The GPU could not be opened or failed (`RenderError::is_no_adapter` without a usable
    /// adapter).
    #[error(transparent)]
    Render(RenderError),
    /// The session stopped (a system panicked, a run file cannot be written).
    #[error(transparent)]
    Session(SessionError),
}

/// How a window session ended.
#[derive(Debug)]
pub struct WindowOutcome {
    /// The end of the session: run files and recording written (also after a window error).
    pub report: Result<SessionReport, SessionError>,
    /// The adapter that rendered, once the window opened.
    pub adapter: Option<AdapterInfo>,
    /// What stopped the window early, if anything.
    pub error: Option<WindowError>,
}

/// Plays `session` in a window until it ends (quit from the menu, window closed, `--ticks` or
/// `--frames` reached, or an error), then finishes it: the run files and the recording are
/// written in every case.
pub fn run(session: Session, options: WindowOptions) -> WindowOutcome {
    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            return WindowOutcome {
                report: session.finish(),
                adapter: None,
                error: Some(WindowError::EventLoop(error.to_string())),
            };
        }
    };
    let mut runner = Runner {
        session,
        options,
        running: None,
        error: None,
        adapter: None,
        clock: Instant::now(),
        warned_grab: false,
        warned_ui: false,
        idle: false,
    };
    let looped = event_loop.run_app(&mut runner);
    let Runner {
        session,
        adapter,
        mut error,
        running,
        ..
    } = runner;
    // The GPU and the window go before the session writes its files.
    drop(running);
    if let (Err(failed), None) = (looped, &error) {
        error = Some(WindowError::EventLoop(failed.to_string()));
    }
    WindowOutcome {
        report: session.finish(),
        adapter,
        error,
    }
}

/// The event handler.
struct Runner {
    session: Session,
    options: WindowOptions,
    running: Option<Running>,
    error: Option<WindowError>,
    adapter: Option<AdapterInfo>,
    /// The session clock: time since the runner started.
    clock: Instant,
    warned_grab: bool,
    warned_ui: bool,
    /// The last frame could not be presented (minimized or occluded window): wait a little
    /// before the next one instead of spinning.
    idle: bool,
}

/// Everything that exists once the window is open.
struct Running {
    window: Arc<Window>,
    /// `None` only while a surface is being replaced.
    surface: Option<WindowSurface<'static>>,
    renderer: Renderer,
    /// Created at the first frame, for the surface's format.
    ui: Option<UiRenderer>,
    vsync: bool,
    /// Whether the cursor is captured now.
    grabbed: bool,
}

impl Running {
    /// Opens the window, its surface and a renderer that can present to it (ADR-0026).
    fn open(
        event_loop: &ActiveEventLoop,
        options: &WindowOptions,
        vsync: bool,
    ) -> Result<Self, WindowError> {
        let (width, height) = options.size;
        let mut attributes = Window::default_attributes()
            .with_title(options.title.clone())
            .with_inner_size(PhysicalSize::new(width, height));
        if options.fullscreen {
            attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(|error| WindowError::Window(error.to_string()))?,
        );
        let instance = Gpu::create_instance(&options.adapter);
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|error| WindowError::Window(format!("no surface: {error}")))?;
        let gpu = Gpu::with_instance(instance, &options.adapter, Some(&surface))
            .map_err(WindowError::Render)?;
        let size = window.inner_size();
        let surface = WindowSurface::new(&gpu, surface, size.width, size.height, vsync)
            .map_err(WindowError::Render)?;
        let info = gpu.info();
        tracing::info!(
            adapter = %info.name,
            backend = ?info.backend,
            format = ?surface.format(),
            width = surface.size().0,
            height = surface.size().1,
            vsync,
            "window open"
        );
        let renderer = Renderer::new(gpu).map_err(WindowError::Render)?;
        Ok(Self {
            window,
            surface: Some(surface),
            renderer,
            ui: None,
            vsync,
            grabbed: false,
        })
    }

    /// Replaces the surface with a new one from the same window, dropping the old one first
    /// (Vulkan and DXGI refuse a second swapchain on a window, ADR-0026).
    fn recreate_surface(&mut self) -> Result<(), WindowError> {
        drop(self.surface.take());
        let gpu = self.renderer.gpu();
        let surface = gpu
            .instance()
            .create_surface(Arc::clone(&self.window))
            .map_err(|error| WindowError::Window(format!("no surface: {error}")))?;
        let size = self.window.inner_size();
        let surface = WindowSurface::new(gpu, surface, size.width, size.height, self.vsync)
            .map_err(WindowError::Render)?;
        self.surface = Some(surface);
        tracing::info!(vsync = self.vsync, "window surface created again");
        Ok(())
    }
}

impl Runner {
    /// Stops the window with `error`.
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: WindowError) {
        tracing::error!("{error}");
        if self.error.is_none() {
            self.error = Some(error);
        }
        self.session.quit();
        event_loop.exit();
    }

    /// Time on the session clock.
    fn now(&self) -> Duration {
        self.clock.elapsed()
    }

    /// Captures and hides the cursor while the player plays, frees it otherwise.
    fn update_cursor(&mut self) {
        let want = self.session.wants_cursor_grab();
        let Some(running) = self.running.as_mut() else {
            return;
        };
        if running.grabbed == want {
            return;
        }
        if want {
            let grabbed = running
                .window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| running.window.set_cursor_grab(CursorGrabMode::Confined));
            if let Err(error) = grabbed
                && !self.warned_grab
            {
                tracing::warn!("cannot capture the cursor: {error}");
                self.warned_grab = true;
            }
            running.window.set_cursor_visible(false);
        } else {
            if let Err(error) = running.window.set_cursor_grab(CursorGrabMode::None) {
                tracing::debug!("cannot free the cursor: {error}");
            }
            running.window.set_cursor_visible(true);
        }
        running.grabbed = want;
    }

    /// One frame: hot reload, the ticks due, the extract, rendering with the UI overlay.
    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let now = self.now();
        let Some(running) = self.running.as_mut() else {
            return;
        };
        if let Some(vsync) = self.session.take_vsync_change() {
            running.vsync = vsync;
            if let Err(error) = running.recreate_surface() {
                self.fail(event_loop, error);
                return;
            }
        }
        self.session.poll_content(now, &mut running.renderer);
        if let Err(error) = self.session.advance(now) {
            self.fail(event_loop, WindowError::Session(error));
            return;
        }
        let Some((width, height)) = running.surface.as_ref().map(WindowSurface::size) else {
            return;
        };
        let started = Instant::now();
        let frame = self.session.extract(&mut running.renderer);
        let extract = started.elapsed();
        let draw = self.session.overlay(ScreenSize::new(width, height));
        let settings = self.session.render_settings();
        let fallback = RenderScene::default();
        let scene = frame.as_ref().map_or(&fallback, |frame| &frame.scene);

        let started = Instant::now();
        let Running {
            surface,
            renderer,
            ui,
            ..
        } = running;
        let Some(surface) = surface.as_ref() else {
            return;
        };
        let mut drawn: Result<(), UiError> = Ok(());
        let result = renderer.render_to_surface_with(surface, scene, &settings, |mut output| {
            drawn = draw_ui(ui, &mut output, &draw);
        });
        let render = started.elapsed();
        if let Some(ui) = ui.as_mut() {
            ui.end_frame();
        }
        if let Err(error) = drawn
            && !self.warned_ui
        {
            tracing::warn!("the UI cannot be drawn: {error}");
            self.warned_ui = true;
        }
        match result {
            Ok(Some(metrics)) => {
                self.idle = false;
                let timings = FrameTimings { extract, render };
                if let Err(error) = self.session.presented(timings, Some(&metrics)) {
                    self.fail(event_loop, WindowError::Session(error));
                }
            }
            Ok(None) => {
                self.idle = true;
                self.session.skipped();
            }
            Err(RenderError::SurfaceLost) => {
                tracing::warn!("the window surface was lost: creating a new one");
                self.session.skipped();
                if let Some(running) = self.running.as_mut()
                    && let Err(error) = running.recreate_surface()
                {
                    self.fail(event_loop, error);
                }
            }
            Err(error) => self.fail(event_loop, WindowError::Render(error)),
        }
    }
}

/// Draws the session's draw list over the finished frame, creating the UI renderer for the
/// frame's format the first time (and again if the format changes).
fn draw_ui(
    ui: &mut Option<UiRenderer>,
    output: &mut FrameOutput<'_>,
    draw: &DrawList,
) -> Result<(), UiError> {
    let renderer = match ui {
        Some(renderer) if renderer.format() == output.format => renderer,
        slot => slot.insert(UiRenderer::new(
            output.device,
            output.queue,
            output.format,
            &FontSource::System,
        )?),
    };
    renderer
        .render(
            output.device,
            output.queue,
            output.encoder,
            output.view,
            draw,
            None,
        )
        .map(drop)
}

impl ApplicationHandler for Runner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let vsync = self.session.settings().vsync;
        match Running::open(event_loop, &self.options, vsync) {
            Ok(running) => {
                self.adapter = Some(running.renderer.adapter_info().clone());
                running.window.request_redraw();
                self.running = Some(running);
                self.update_cursor();
            }
            Err(error) => self.fail(event_loop, error),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let now = self.now();
        match &event {
            WindowEvent::CloseRequested => self.session.input(now, SessionInput::Close),
            WindowEvent::Resized(size) => {
                if let Some(running) = self.running.as_mut()
                    && let Some(surface) = running.surface.as_mut()
                    && let Err(error) =
                        surface.resize(running.renderer.gpu(), size.width, size.height)
                {
                    self.fail(event_loop, WindowError::Render(error));
                }
            }
            WindowEvent::Focused(focused) => {
                self.session.input(now, SessionInput::Focus(*focused));
            }
            WindowEvent::CursorMoved { position, .. } => self.session.input(
                now,
                SessionInput::Pointer {
                    x: position.x as f32,
                    y: position.y as f32,
                },
            ),
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            other => {
                if let Some(raw) = ferro_input::window::from_window_event(other) {
                    self.session.input(now, SessionInput::Raw(raw));
                }
            }
        }
        self.update_cursor();
        if self.session.should_quit() {
            event_loop.exit();
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        // Raw mouse motion only while the cursor is captured (ADR-0050).
        if !self.running.as_ref().is_some_and(|running| running.grabbed) {
            return;
        }
        if let Some(raw) = ferro_input::window::from_device_event(&event) {
            let now = self.now();
            self.session.input(now, SessionInput::Raw(raw));
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.session.should_quit() {
            event_loop.exit();
            return;
        }
        let Some(running) = self.running.as_ref() else {
            return;
        };
        let wait = self.session.frame_limiter().wait_after(
            self.session.last_frame_start(),
            self.now(),
            self.idle,
        );
        if wait.is_zero() {
            event_loop.set_control_flow(ControlFlow::Poll);
            running.window.request_redraw();
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + wait));
        }
    }
}
