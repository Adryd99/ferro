//! The live protocol in a session (ADR-0210): the calls the server queued, executed between two
//! ticks ([`Session::serve_live`], at the start of every frame), and the screenshots, taken after
//! a frame with the window's renderer ([`Session::capture_live`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ferro_core::field_path::{self, PathSegment};
use ferro_core::{Diagnostic, Tick, suggest};
use ferro_ecs::{EntitySnapshot, Snapshot};
use ferro_render::{RenderError, RenderScene, RenderSettings, Renderer, Style};
use ferro_ui::DrawList;
use serde_json::{Value, json};

use super::{Session, SettingChange, TickOutcome};
use crate::assign::{self, Assignment};
use crate::live::{
    Call, JobCall, LIVE_EDIT, LiveOptions, LiveServer, METHODS, PROTOCOL_VERSION, QueryFn, Reply,
    RpcError, SHOTS_FOLDER, STYLE_PREFIX, ScreenshotParams, code,
};
use crate::output::EventLine;
use crate::render::{
    CameraChoice, DEFAULT_SIZE, ExtractError, ExtractIssue, FrameRequest, Shot, ShotSidecar,
    UiOverlay, View, shot_stem,
};

/// Request lines served in one frame at most: a client that floods the game cannot stop its
/// frames (the rest waits for the next frame).
const MAX_JOBS_PER_FRAME: usize = 64;

/// The frame just presented, for the screenshots of the frame on screen
/// ([`Session::capture_live`]).
#[derive(Debug, Clone, Copy)]
pub struct FrameView<'a> {
    /// What the frame drew.
    pub scene: &'a RenderScene,
    /// The settings it was drawn with ([`Session::render_settings`]).
    pub settings: &'a RenderSettings,
    /// The HUD, notices and menus over it ([`Session::overlay`]).
    pub ui: &'a DrawList,
    /// Its size in pixels.
    pub size: (u32, u32),
    /// The name of its camera.
    pub camera: &'a str,
}

/// What the live protocol did in a session (`SessionReport::live`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveSummary {
    /// Where the server listened (`127.0.0.1:<port>`).
    pub address: String,
    /// Calls served (notifications included).
    pub calls: u64,
    /// Assignments `state.set` applied.
    pub edits: u64,
    /// Screenshots written, relative to the output folder.
    pub screenshots: Vec<String>,
}

/// The live side of a session: the server, the screenshots waiting for a frame and the style
/// values set live.
pub(super) struct LiveLink {
    server: Option<LiveServer>,
    query: Option<QueryFn>,
    folder: PathBuf,
    /// Screenshots waiting for the next frame, with their answer.
    shots: Vec<(ScreenshotParams, Reply)>,
    /// Style values set live: field path (`bloom.intensity`) to value.
    style: BTreeMap<String, Value>,
    /// Draws the UI of frame captures (one for the capture format).
    ui: UiOverlay,
    /// Screenshot names used, for the `-2`, `-3` of a name taken.
    names: BTreeSet<String>,
    summary: LiveSummary,
}

impl LiveLink {
    /// The live side of a session served by `options.server`.
    pub(super) fn new(options: LiveOptions) -> Self {
        let summary = LiveSummary {
            address: options.server.info().address.clone(),
            ..LiveSummary::default()
        };
        Self {
            folder: options.server.folder().to_path_buf(),
            server: Some(options.server),
            query: options.query,
            shots: Vec::new(),
            style: BTreeMap::new(),
            ui: UiOverlay::new(),
            names: BTreeSet::new(),
            summary,
        }
    }

    /// The style values set live, by field path.
    pub(super) fn style_overrides(&self) -> &BTreeMap<String, Value> {
        &self.style
    }

    /// Ends the protocol: the screenshots still waiting are answered as ended, then the server
    /// stops and removes `live.json`. Returns what it did.
    pub(super) fn close(mut self) -> LiveSummary {
        self.end();
        std::mem::take(&mut self.summary)
    }

    fn end(&mut self) {
        // Their connections wait for these answers: they go first (`LiveServer::shutdown`).
        for (_, reply) in self.shots.drain(..) {
            reply.send(Err(RpcError::session_ended()));
        }
        if let Some(server) = self.server.take() {
            server.shutdown();
        }
    }
}

impl Drop for LiveLink {
    fn drop(&mut self) {
        self.end();
    }
}

impl Session {
    /// Serves the calls queued since the last frame, in order, at the boundary between two
    /// ticks: reads see the state after the last tick, changes count from the next one
    /// (ADR-0210). [`Session::advance`] calls it first; screenshots wait for
    /// [`Session::capture_live`].
    pub(super) fn serve_live(&mut self, now: Duration) {
        for _ in 0..MAX_JOBS_PER_FRAME {
            let Some(job) = self
                .live
                .as_ref()
                .and_then(|live| live.server.as_ref())
                .and_then(LiveServer::try_job)
            else {
                return;
            };
            for call in job.calls {
                self.live_call(now, call);
            }
        }
    }

    /// Executes one call and answers it, or keeps a screenshot for the next frame.
    fn live_call(&mut self, now: Duration, JobCall { call, reply }: JobCall) {
        if let Some(live) = self.live.as_mut() {
            live.summary.calls += 1;
        }
        let outcome = match call {
            Call::Handshake => Ok(self.live_handshake()),
            Call::Inspect { entity } => self.live_inspect(entity.as_deref()),
            Call::Query { expression } => self.live_query(&expression),
            Call::Set { assignments } => self.live_set(&assignments),
            Call::SettingsGet => Ok(self.live_settings()),
            Call::SettingsSet { values } => self.live_settings_set(&values),
            Call::Screenshot(params) => {
                if let Some(live) = self.live.as_mut() {
                    live.shots.push((params, reply));
                }
                return;
            }
            Call::Pause => {
                self.pause(now);
                Ok(self.live_paused())
            }
            Call::Resume => {
                if self.is_paused() {
                    self.resume(now);
                }
                Ok(self.live_paused())
            }
            Call::Step { ticks } => self.live_step(ticks),
        };
        reply.send(outcome);
    }

    /// The last tick completed (`None` before tick 0) and the next one.
    fn live_ticks(&self) -> (Option<u64>, u64) {
        let next = self.app.current_tick().0;
        (next.checked_sub(1), next)
    }

    /// The tick whose state is shown, for screenshot names (`None`: right after loading).
    fn shown_tick(&self) -> Option<Tick> {
        self.live_ticks().0.map(Tick)
    }

    fn live_handshake(&self) -> Value {
        let (tick, next) = self.live_ticks();
        let folder = self
            .live
            .as_ref()
            .map(|live| live.folder.display().to_string());
        json!({
            "protocol": PROTOCOL_VERSION,
            "ferro": env!("CARGO_PKG_VERSION"),
            "game": self.game.name,
            "scene": self.scene.to_string(),
            "tick": tick,
            "next_tick": next,
            "paused": self.is_paused(),
            "recording": self.is_recording(),
            "out_dir": folder,
            "methods": METHODS,
        })
    }

    fn live_paused(&self) -> Value {
        let (tick, next) = self.live_ticks();
        json!({ "paused": self.is_paused(), "tick": tick, "next_tick": next })
    }

    /// The snapshot of the state now.
    fn live_snapshot(&self) -> Result<Snapshot, RpcError> {
        self.app
            .world()
            .snapshot()
            .map_err(|error| RpcError::internal(format!("cannot snapshot the state: {error}")))
    }

    /// `state.inspect`: the data of `ferro inspect --json` for the state now.
    fn live_inspect(&self, entity: Option<&str>) -> Result<Value, RpcError> {
        let snapshot = self.live_snapshot()?;
        let (tick, next) = self.live_ticks();
        let mut result = json!({
            "scene": self.scene.to_string(),
            "tick": tick,
            "next_tick": next,
            "hash": snapshot.hash(),
            "entities": snapshot.entities.len(),
        });
        let (key, value) = match entity {
            None => ("snapshot", serde_json::to_value(&snapshot)),
            Some(name) => (
                "entity",
                serde_json::to_value(find_entity(&snapshot, name)?),
            ),
        };
        result[key] = value.map_err(|error| RpcError::internal(error.to_string()))?;
        Ok(result)
    }

    /// `state.query`: the data of `ferro query --json` for the state now, from the evaluator
    /// the session was given.
    fn live_query(&self, expression: &str) -> Result<Value, RpcError> {
        let Some(query) = self.live.as_ref().and_then(|live| live.query.as_ref()) else {
            return Err(RpcError::new(
                code::REFUSED,
                "internal",
                "`state.query` needs the expression evaluator of `ferro query`, which this \
                 session was not given (LiveOptions::query)",
            ));
        };
        let snapshot = self.live_snapshot()?;
        let mut result = query(&snapshot, expression)
            .map_err(|failure| RpcError::validation(failure.message, &failure.diagnostics))?;
        if let Value::Object(fields) = &mut result {
            fields.insert("scene".to_owned(), json!(self.scene.to_string()));
            fields.insert("tick".to_owned(), json!(self.live_ticks().0));
        }
        Ok(result)
    }

    /// `state.set`: the assignments of `--set`, all or none, each logged in `events.jsonl` as a
    /// live edit of the next tick.
    fn live_set(&mut self, assignments: &[Assignment]) -> Result<Value, RpcError> {
        if self.is_recording() {
            return Err(RpcError::refused(
                "the input of this session is being recorded (--record): a live edit would not \
                 be in the recording, which would no longer replay the session; play without \
                 --record to edit the state",
            ));
        }
        let changed = assign::apply_all(self.app.world_mut(), assignments)
            .map_err(|error| RpcError::invalid_params("state.set", error))?;
        let next = self.app.current_tick();
        // Like a sound line, the line takes the number of the world's events sent before it.
        let seq = self.app.world().event_seq();
        let mut applied = Vec::with_capacity(assignments.len());
        for (assignment, entities) in assignments.iter().zip(changed) {
            let world = self.app.world();
            let names: Vec<String> = entities
                .iter()
                .map(|&entity| {
                    world
                        .name_of(entity)
                        .map_or_else(|| entity.to_string(), str::to_owned)
                })
                .collect();
            let edit = json!({ "assignment": assignment.text, "entities": names });
            let line = EventLine {
                tick: next,
                seq,
                kind: LIVE_EDIT.to_owned(),
                entity: None,
                entity_id: None,
                by: None,
                by_id: None,
                data: edit.clone(),
            };
            if let Some(recorder) = self.recorder.as_mut() {
                recorder.log_line(&line).map_err(|error| {
                    RpcError::internal(format!("the edit was applied, but {error}"))
                })?;
            }
            tracing::info!(tick = next.0, assignment = %assignment, "live edit");
            applied.push(edit);
        }
        if let Some(live) = self.live.as_mut() {
            live.summary.edits += applied.len() as u64;
        }
        Ok(json!({ "next_tick": next.0, "applied": applied }))
    }

    /// `settings.get`: the player's settings and the style in use.
    fn live_settings(&self) -> Value {
        let overrides = self
            .live
            .as_ref()
            .map(|live| live.style.clone())
            .unwrap_or_default();
        let style = apply_overrides(&self.look.style, &overrides)
            .unwrap_or_else(|_| self.look.style.clone());
        let file = self
            .app
            .world()
            .get_resource::<ferro_scene::Style>()
            .map(|style| style.file.to_string());
        json!({
            "sensitivity": self.settings.sensitivity.valorant_sens(),
            "fov": f64::from(self.settings.fov.unwrap_or_else(|| self.camera_fov())),
            "fov_setting": self.settings.fov,
            "volume": self.settings.volume,
            "frame_cap": self.settings.frame_cap,
            "vsync": self.settings.vsync,
            "style": {
                "file": file,
                "values": serde_json::to_value(&style).unwrap_or(Value::Null),
                "overrides": overrides,
            },
        })
    }

    /// `settings.set`: every key is checked as the menu (or a reloaded style file) checks it,
    /// then all of them are applied with their effects, or none.
    fn live_settings_set(&mut self, values: &BTreeMap<String, Value>) -> Result<Value, RpcError> {
        const METHOD: &str = "settings.set";
        let mut settings = self.settings;
        let mut changes = Vec::new();
        let mut style = self
            .live
            .as_ref()
            .map(|live| live.style.clone())
            .unwrap_or_default();
        for (key, value) in values {
            if let Some(field) = key.strip_prefix(STYLE_PREFIX) {
                if field_path::segments(field)
                    .and_then(|segments| segments.into_iter().next())
                    .is_some_and(|first| matches!(first, PathSegment::Key(key) if key == "lut"))
                {
                    return Err(RpcError::invalid_params(
                        METHOD,
                        "`style.lut` is a file the renderer loads: change it in the style file, \
                         which hot reload applies",
                    ));
                }
                if value.is_null() {
                    style.remove(field);
                } else {
                    style.insert(field.to_owned(), value.clone());
                }
                continue;
            }
            let change = if key == "fov" && value.is_null() {
                settings.fov = None;
                SettingChange::Fov
            } else {
                let menu_value = ui_value(value).ok_or_else(|| {
                    RpcError::invalid_params(
                        METHOD,
                        format!("`{key}` expects a number or a boolean, found {value}"),
                    )
                })?;
                settings
                    .apply(&format!("settings.{key}"), &menu_value)
                    .map_err(|message| RpcError::invalid_params(METHOD, message))?
            };
            changes.push(change);
        }
        apply_overrides(&self.look.style, &style)
            .and_then(|style| check_style(&style))
            .map_err(|message| RpcError::invalid_params(METHOD, message))?;
        self.settings = settings;
        if let Some(live) = self.live.as_mut() {
            live.style = style;
        }
        for change in changes {
            self.setting_changed(change);
        }
        tracing::info!(
            keys = %values.keys().cloned().collect::<Vec<_>>().join(", "),
            "settings changed live"
        );
        Ok(self.live_settings())
    }

    /// `step`: runs `ticks` ticks of a paused session right away (as `advance` would, with the
    /// input accumulated); the game clock does not move.
    fn live_step(&mut self, ticks: u64) -> Result<Value, RpcError> {
        if !self.is_paused() {
            return Err(RpcError::refused(
                "`step` runs the ticks of a paused session: call `pause` first",
            ));
        }
        let mut ran = 0_u64;
        for _ in 0..ticks {
            match self.run_tick(Vec::new()) {
                Ok(TickOutcome::Ran) => ran += 1,
                Ok(TickOutcome::Limit) => {
                    self.quit = true;
                    break;
                }
                Ok(TickOutcome::Stopped(issue)) => {
                    let why = issue.map_or_else(
                        || "the run is over".to_owned(),
                        |issue| super::SessionError::Stopped(issue).to_string(),
                    );
                    return Err(RpcError::internal(format!(
                        "{why} (after {ran} of {ticks} ticks)"
                    )));
                }
                Err(error) => {
                    self.quit = true;
                    return Err(RpcError::internal(error.to_string()));
                }
            }
        }
        self.watch_recording();
        let (tick, next) = self.live_ticks();
        Ok(json!({ "ran": ran, "tick": tick, "next_tick": next }))
    }

    /// The render settings with the style values set live, or `None` without any: the look of
    /// the frame with them ([`Session::render_settings`]).
    pub(super) fn live_render_settings(&self) -> Option<RenderSettings> {
        let overrides = self.live.as_ref()?.style_overrides();
        if overrides.is_empty() {
            return None;
        }
        let style = apply_overrides(&self.look.style, overrides).ok()?;
        Some(style.apply(RenderSettings::default(), self.look.lut))
    }

    /// How many screenshots of the live protocol wait for [`Session::capture_live`].
    pub fn live_waiting(&self) -> usize {
        self.live.as_ref().map_or(0, |live| live.shots.len())
    }

    /// Takes the screenshots the live protocol waits for (ADR-0210) with `renderer`, the
    /// window's (an offscreen one in tests): offscreen captures of the current state, and, when
    /// `frame` is the frame just presented, captures of that frame. The window calls it after
    /// every frame (`None` for a frame it could not present); without screenshots waiting it
    /// does nothing.
    pub fn capture_live(&mut self, renderer: &mut Renderer, frame: Option<FrameView<'_>>) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        if live.shots.is_empty() {
            return;
        }
        let shots = std::mem::take(&mut live.shots);
        let mut waiting = Vec::new();
        for (params, reply) in shots {
            let outcome = if params.is_offscreen() {
                self.shot_offscreen(renderer, &params)
            } else if let Some(frame) = &frame {
                self.shot_frame(renderer, frame, params.ui.unwrap_or(true))
            } else {
                waiting.push((params, reply));
                continue;
            };
            if let Err(error) = &outcome {
                tracing::warn!("live screenshot failed: {}", error.message);
            }
            reply.send(outcome);
        }
        if let Some(live) = self.live.as_mut() {
            live.shots.extend(waiting);
        }
    }

    /// An offscreen capture of the current state, as `ferro shot` takes it (ADR-0111), with the
    /// session's extract and the style values set live.
    fn shot_offscreen(
        &mut self,
        renderer: &mut Renderer,
        params: &ScreenshotParams,
    ) -> Result<Value, RpcError> {
        let view = params.view.unwrap_or(View::LIT);
        let width = params.width.unwrap_or(DEFAULT_SIZE.0);
        let height = params.height.unwrap_or(DEFAULT_SIZE.1);
        let started = Instant::now();
        let request = FrameRequest {
            camera: CameraChoice::from_name(params.camera.as_deref()),
            ..FrameRequest::default()
        };
        let frame = self
            .extract
            .extract(self.app.world(), renderer, &request)
            .map_err(|error| camera_error(&error))?;
        let (errors, warnings): (Vec<ExtractIssue>, Vec<ExtractIssue>) =
            frame.issues.into_iter().partition(ExtractIssue::is_error);
        if let Some(first) = errors.first() {
            let diagnostics: Vec<Diagnostic> = errors
                .iter()
                .flat_map(ExtractIssue::to_diagnostics)
                .collect();
            return Err(RpcError::validation(
                format!(
                    "{} problem(s) in the scene, nothing was captured; first: {first}",
                    errors.len()
                ),
                &diagnostics,
            ));
        }
        let extract_ms = millis(started);
        let overrides = self
            .live
            .as_ref()
            .map(|live| live.style.clone())
            .unwrap_or_default();
        let style = apply_overrides(&frame.look.style, &overrides)
            .unwrap_or_else(|_| frame.look.style.clone());
        let settings = style.apply(RenderSettings::with_view(view.debug_view()), frame.look.lut);
        let started = Instant::now();
        let capture = renderer
            .capture(&frame.scene, &settings, width, height)
            .map_err(|error| render_error(&error))?;
        let shot = Shot {
            capture,
            camera: frame.camera_name,
            view,
            warnings,
            extract_ms,
            capture_ms: millis(started),
        };
        let stem = shot_stem(&shot.camera, self.shown_tick(), view);
        self.write_shot(&shot, "offscreen", &stem)
    }

    /// The frame just presented, drawn again offscreen with the same scene, settings and UI.
    fn shot_frame(
        &mut self,
        renderer: &mut Renderer,
        frame: &FrameView<'_>,
        ui: bool,
    ) -> Result<Value, RpcError> {
        let (width, height) = frame.size;
        let started = Instant::now();
        let capture = match (ui, self.live.as_mut()) {
            (true, Some(live)) => {
                let overlay = &mut live.ui;
                let mut drawn = Ok(());
                let capture =
                    renderer.capture_with(frame.scene, frame.settings, width, height, |mut out| {
                        drawn = overlay.draw(&mut out, frame.ui).map(drop);
                    });
                overlay.end_frame();
                let capture = capture.map_err(|error| render_error(&error))?;
                drawn.map_err(|error| {
                    RpcError::internal(format!("the UI cannot be drawn over the capture: {error}"))
                })?;
                capture
            }
            _ => renderer
                .capture(frame.scene, frame.settings, width, height)
                .map_err(|error| render_error(&error))?,
        };
        let shot = Shot {
            capture,
            camera: frame.camera.to_owned(),
            view: View::LIT,
            warnings: Vec::new(),
            extract_ms: 0.0,
            capture_ms: millis(started),
        };
        let tick = self
            .shown_tick()
            .map_or_else(|| "loaded".to_owned(), |tick| tick.0.to_string());
        self.write_shot(&shot, "frame", &format!("frame_{tick}"))
    }

    /// Writes `shot` into the screenshot folder as `<stem>.png` (or `<stem>-2.png`, ... when the
    /// name was used in this session) with its JSON sidecar (ADR-0111), lists both in
    /// `run.json`, and returns the answer.
    fn write_shot(&mut self, shot: &Shot, source: &str, stem: &str) -> Result<Value, RpcError> {
        let tick = self.shown_tick();
        let hash = self
            .app
            .world()
            .state_hash()
            .map_err(|error| RpcError::internal(format!("cannot hash the state: {error}")))?;
        let sidecar = ShotSidecar::new(&self.scene.to_string(), tick, hash, shot)
            .to_json()
            .map_err(|error| RpcError::internal(error.to_string()))?;
        let Some(live) = self.live.as_mut() else {
            return Err(RpcError::session_ended());
        };
        let name = unique_name(&mut live.names, stem);
        let folder = live.folder.join(SHOTS_FOLDER);
        let io = |path: &std::path::Path, error: &dyn std::fmt::Display| {
            RpcError::new(
                code::INTERNAL_ERROR,
                "io",
                format!("cannot write `{}`: {error}", path.display()),
            )
        };
        fs::create_dir_all(&folder).map_err(|error| io(&folder, &error))?;
        let png = folder.join(format!("{name}.png"));
        shot.capture
            .image
            .write_png(&png)
            .map_err(|error| io(&png, &error))?;
        let json_file = folder.join(format!("{name}.json"));
        fs::write(&json_file, sidecar).map_err(|error| io(&json_file, &error))?;
        let file = format!("{SHOTS_FOLDER}/{name}.png");
        let sidecar_file = format!("{SHOTS_FOLDER}/{name}.json");
        live.summary.screenshots.push(file.clone());
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.add_file(file.clone());
            recorder.add_file(sidecar_file.clone());
        }
        let path = std::path::absolute(&png).unwrap_or(png);
        tracing::info!(file = %path.display(), source, "live screenshot");
        Ok(json!({
            "path": path.display().to_string(),
            "file": file,
            "sidecar": sidecar_file,
            "source": source,
            "camera": shot.camera,
            "view": shot.view.name(),
            "width": shot.capture.info.width,
            "height": shot.capture.info.height,
            "tick": tick.map(|tick| tick.0),
        }))
    }
}

/// The entity called `name` in `snapshot`, or `not_found` with the closest name.
fn find_entity<'a>(snapshot: &'a Snapshot, name: &str) -> Result<&'a EntitySnapshot, RpcError> {
    snapshot.entity(name).ok_or_else(|| {
        let names: Vec<&str> = snapshot
            .entities
            .iter()
            .filter_map(|entity| entity.name.as_deref())
            .collect();
        let hint = suggest(name, names.iter().copied())
            .map(|close| format!("did you mean `{close}`? "))
            .unwrap_or_default();
        RpcError::not_found(format!(
            "no entity is called `{name}`; {hint}entities: {}",
            names.join(", ")
        ))
    })
}

/// A JSON value as a value of the settings menu: numbers, booleans and texts.
fn ui_value(value: &Value) -> Option<ferro_ui::Value> {
    match value {
        Value::Number(number) => number.as_f64().map(ferro_ui::Value::Number),
        Value::Bool(flag) => Some(ferro_ui::Value::Bool(*flag)),
        Value::String(text) => Some(ferro_ui::Value::Text(text.clone())),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

/// `base` with the style values set live (field path to value). Fields must exist: an unknown
/// one names the fields there are and the closest.
fn apply_overrides(base: &Style, overrides: &BTreeMap<String, Value>) -> Result<Style, String> {
    if overrides.is_empty() {
        return Ok(base.clone());
    }
    let mut json = serde_json::to_value(base).map_err(|error| error.to_string())?;
    for (field, value) in overrides {
        set_field(&mut json, field, value.clone())
            .map_err(|message| format!("`{STYLE_PREFIX}{field}`: {message}"))?;
    }
    serde_json::from_value(json)
        .map_err(|error| format!("the style values do not fit the style: {error}"))
}

/// Checks `style` as a style file is checked when hot reload reads it (`Style::parse`: field
/// types and ranges).
fn check_style(style: &Style) -> Result<(), String> {
    let text = ferro_core::to_ron(style).map_err(|diagnostic| diagnostic.message)?;
    Style::parse(&text, "settings.set")
        .map(drop)
        .map_err(|diagnostic| {
            let field = diagnostic
                .field
                .as_deref()
                .map(|field| field.strip_prefix("Style.").unwrap_or(field))
                .map_or_else(String::new, |field| format!(" `{STYLE_PREFIX}{field}`"));
            let expected = diagnostic
                .expected
                .as_deref()
                .map_or_else(String::new, |expected| format!(": expected {expected}"));
            let found = diagnostic
                .found
                .as_deref()
                .map_or_else(String::new, |found| format!(", found {found}"));
            format!("{}{field}{expected}{found}", diagnostic.message)
        })
}

/// Sets the field at `path` (`bloom.intensity`, `shadows.color[1]`) of `json` to `value`.
fn set_field(json: &mut Value, path: &str, value: Value) -> Result<(), String> {
    let segments = field_path::segments(path).ok_or_else(|| {
        "not a field path: write fields with `.` and list elements with `[n]`".to_owned()
    })?;
    let mut current = json;
    for segment in segments {
        current = match (current, segment) {
            (Value::Object(fields), PathSegment::Key(key)) => {
                let known: Vec<String> = fields.keys().cloned().collect();
                fields.get_mut(key.as_ref()).ok_or_else(|| {
                    let hint = suggest(&key, known.iter().map(String::as_str))
                        .map(|close| format!("did you mean `{close}`? "))
                        .unwrap_or_default();
                    format!(
                        "the style has no field `{key}`; {hint}fields: {}",
                        known.join(", ")
                    )
                })?
            }
            (Value::Array(items), PathSegment::Index(index)) => {
                let length = items.len();
                items.get_mut(index).ok_or_else(|| {
                    format!("index {index} is past the {length} elements of the list")
                })?
            }
            (other, segment) => {
                return Err(format!(
                    "`{}` cannot be read from {other}",
                    match segment {
                        PathSegment::Key(key) => key.into_owned(),
                        PathSegment::Index(index) => format!("[{index}]"),
                    }
                ));
            }
        };
    }
    *current = value;
    Ok(())
}

/// `stem`, or `stem-2`, `stem-3`, ... if taken; the name is then taken.
fn unique_name(names: &mut BTreeSet<String>, stem: &str) -> String {
    let mut name = stem.to_owned();
    let mut number = 2;
    while names.contains(&name) {
        name = format!("{stem}-{number}");
        number += 1;
    }
    names.insert(name.clone());
    name
}

/// The error of a camera that cannot be used.
fn camera_error(error: &ExtractError) -> RpcError {
    RpcError::not_found(error.to_string())
}

/// The error of a render that failed.
fn render_error(error: &RenderError) -> RpcError {
    if error.is_no_adapter() {
        RpcError::gpu_unavailable(error.to_string())
    } else {
        RpcError::internal(format!("the screenshot cannot be rendered: {error}"))
    }
}

/// Milliseconds since `start`, rounded to the microsecond.
fn millis(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 1e6).round() / 1e3
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use ferro_render::{Style, Tonemapper};
    use serde_json::json;

    use super::{apply_overrides, check_style, unique_name};

    #[test]
    fn style_values_change_fields_and_are_checked_like_a_style_file() {
        let base = Style::default();
        let overrides = BTreeMap::from([
            ("bloom.intensity".to_owned(), json!(0.5)),
            ("tonemapper".to_owned(), json!("aces_fitted")),
            ("shadows.color[2]".to_owned(), json!(0.25)),
        ]);
        let style = apply_overrides(&base, &overrides).expect("valid fields");
        assert_eq!(style.bloom.intensity, 0.5);
        assert_eq!(style.tonemapper, Tonemapper::AcesFitted);
        assert_eq!(style.shadows.color[2], 0.25);
        assert_eq!(style.vignette, base.vignette, "the rest stays");
        assert!(check_style(&style).is_ok());

        let typo = BTreeMap::from([("blom.intensity".to_owned(), json!(0.5))]);
        let error = apply_overrides(&base, &typo).expect_err("no such field");
        assert!(error.contains("did you mean `bloom`?"), "{error}");
        let wrong = BTreeMap::from([("bloom.intensity".to_owned(), json!("much"))]);
        assert!(apply_overrides(&base, &wrong).is_err());
        let out_of_range = BTreeMap::from([("bloom.intensity".to_owned(), json!(99.0))]);
        let style = apply_overrides(&base, &out_of_range).expect("the type fits");
        let error = check_style(&style).expect_err("out of range");
        assert!(error.contains("`style.bloom.intensity`"), "{error}");
    }

    #[test]
    fn taken_names_get_a_number() {
        let mut names = BTreeSet::new();
        assert_eq!(unique_name(&mut names, "frame_12"), "frame_12");
        assert_eq!(unique_name(&mut names, "frame_12"), "frame_12-2");
        assert_eq!(unique_name(&mut names, "frame_12"), "frame_12-3");
        assert_eq!(unique_name(&mut names, "frame_13"), "frame_13");
    }
}
