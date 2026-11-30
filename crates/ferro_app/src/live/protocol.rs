//! The messages of the live protocol (ADR-0210): JSON-RPC 2.0 requests read from one line,
//! checked (structure, token, method, typed parameters) before anything reaches the session,
//! and the responses.

use std::collections::BTreeMap;

use ferro_core::{Diagnostic, suggest};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::assign::Assignment;
use crate::live::token;
use crate::render::View;

/// Version of the live protocol, in `live.json`, `version` and `handshake`.
pub const PROTOCOL_VERSION: u32 = 1;

/// Longest request line, in bytes (1 MiB).
pub const MAX_LINE: usize = 1 << 20;

/// Most requests in one batch: a batch is served in one frame, which serves at most this many
/// calls.
pub const MAX_BATCH: usize = 64;

/// The methods, in the order of ADR-0210.
pub const METHODS: [&str; 11] = [
    "version",
    "handshake",
    "state.inspect",
    "state.query",
    "state.set",
    "settings.get",
    "settings.set",
    "screenshot",
    "pause",
    "resume",
    "step",
];

/// The settings `settings.set` takes besides the style values (`style.<field path>`): every key
/// of the settings menu without its `settings.` prefix (`crate::session::KEYS`, ADR-0176).
pub const SETTINGS: [&str; 14] = [
    "sensitivity",
    "sensitivity_cs2",
    "invert_y",
    "fov",
    "fov_horizontal",
    "volume",
    "frame_cap",
    "vsync",
    "crosshair_color",
    "crosshair_thickness",
    "crosshair_length",
    "crosshair_gap",
    "crosshair_dot",
    "crosshair_outline",
];

/// Prefix of the style values of `settings.set` (`style.bloom.intensity`).
pub const STYLE_PREFIX: &str = "style.";

/// Most ticks one `step` runs.
pub const MAX_STEP: u64 = 100_000;

/// Largest side of a screenshot, in pixels.
pub const MAX_SHOT_SIDE: u32 = 8192;

/// The error codes of the protocol: JSON-RPC's own and Ferro's (`-32000` to `-32099`).
pub mod code {
    /// The line is not JSON.
    pub const PARSE_ERROR: i64 = -32700;
    /// The JSON is not a request.
    pub const INVALID_REQUEST: i64 = -32600;
    /// No method has that name.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// The parameters do not fit the method.
    pub const INVALID_PARAMS: i64 = -32602;
    /// Something failed inside Ferro.
    pub const INTERNAL_ERROR: i64 = -32603;
    /// Too many connections at once.
    pub const BUSY: i64 = -32000;
    /// The token is missing or wrong.
    pub const UNAUTHORIZED: i64 = -32001;
    /// An entity or a camera does not exist.
    pub const NOT_FOUND: i64 = -32002;
    /// The session cannot do it in its present state.
    pub const REFUSED: i64 = -32003;
    /// The session ended before answering.
    pub const SESSION_ENDED: i64 = -32004;
}

/// A JSON-RPC error: code, message and `data` with the error kind of the CLI (`usage`,
/// `not_found`, `validation`, `io`, `internal`, `gpu_unavailable`; ADR-0002) and, for
/// `validation`, the diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// The code ([`code`]).
    pub code: i64,
    /// What went wrong and what is valid instead.
    pub message: String,
    /// `{"kind": ..., "diagnostics": [...]}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// An error with `code`, the CLI error `kind` and `message`.
    pub fn new(code: i64, kind: &str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: Some(json!({ "kind": kind })),
        }
    }

    /// The line is not JSON.
    pub fn parse(message: impl Into<String>) -> Self {
        Self::new(code::PARSE_ERROR, "usage", message)
    }

    /// The JSON is not a JSON-RPC 2.0 request.
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(code::INVALID_REQUEST, "usage", message)
    }

    /// No method is called `method`: the message suggests the closest and lists them all.
    pub fn method_not_found(method: &str) -> Self {
        let hint = suggest(method, METHODS.iter().copied())
            .map(|close| format!("did you mean `{close}`? "))
            .unwrap_or_default();
        Self::new(
            code::METHOD_NOT_FOUND,
            "usage",
            format!(
                "unknown method `{method}`; {hint}methods: {}",
                METHODS.join(", ")
            ),
        )
    }

    /// The parameters do not fit `method`.
    pub fn invalid_params(method: &str, message: impl std::fmt::Display) -> Self {
        Self::new(
            code::INVALID_PARAMS,
            "usage",
            format!("invalid parameters of `{method}`: {message}"),
        )
    }

    /// The token is missing or wrong.
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(code::UNAUTHORIZED, "usage", message)
    }

    /// An entity or a camera does not exist.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(code::NOT_FOUND, "not_found", message)
    }

    /// The session cannot do it now (step while playing, an edit while recording).
    pub fn refused(message: impl Into<String>) -> Self {
        Self::new(code::REFUSED, "usage", message)
    }

    /// The session ended before answering.
    pub fn session_ended() -> Self {
        Self::new(
            code::SESSION_ENDED,
            "not_found",
            "the game session ended before answering",
        )
    }

    /// Too many connections at once.
    pub fn busy(connections: usize) -> Self {
        Self::new(
            code::BUSY,
            "io",
            format!("the game serves at most {connections} live connections at once"),
        )
    }

    /// Something failed inside Ferro.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(code::INTERNAL_ERROR, "internal", message)
    }

    /// Content with problems (an expression, a scene that cannot be drawn), as diagnostics.
    pub fn validation(message: impl Into<String>, diagnostics: &[Diagnostic]) -> Self {
        Self {
            code: code::INVALID_PARAMS,
            message: message.into(),
            data: Some(json!({ "kind": "validation", "diagnostics": diagnostics })),
        }
    }

    /// No GPU adapter can render the screenshot.
    pub fn gpu_unavailable(message: impl Into<String>) -> Self {
        Self::new(code::INTERNAL_ERROR, "gpu_unavailable", message)
    }

    /// The CLI error kind of `data`, if there is one.
    pub fn kind(&self) -> Option<&str> {
        self.data.as_ref()?.get("kind")?.as_str()
    }

    /// The diagnostics of `data` (those that parse).
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        self.data
            .as_ref()
            .and_then(|data| data.get("diagnostics"))
            .and_then(|list| serde_json::from_value(list.clone()).ok())
            .unwrap_or_default()
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (live error {})", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

/// What a `screenshot` asks for: the next frame presented (no `camera`, `view`, `width` or
/// `height`) or an offscreen capture of the current state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScreenshotParams {
    /// The camera entity of an offscreen capture (default: the scene's default camera).
    pub camera: Option<String>,
    /// The view of an offscreen capture (default `lit`).
    pub view: Option<View>,
    /// Width of an offscreen capture (default 960).
    pub width: Option<u32>,
    /// Height of an offscreen capture (default 540).
    pub height: Option<u32>,
    /// Whether the frame capture has the HUD and the menus (default true).
    pub ui: Option<bool>,
}

impl ScreenshotParams {
    /// Whether this is an offscreen capture rather than the frame on screen.
    pub fn is_offscreen(&self) -> bool {
        self.camera.is_some()
            || self.view.is_some()
            || self.width.is_some()
            || self.height.is_some()
    }
}

/// A call the session executes, with its parameters checked by the network thread.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// `handshake`: who is playing what.
    Handshake,
    /// `state.inspect`: the state, or one entity.
    Inspect {
        /// The entity, by full name.
        entity: Option<String>,
    },
    /// `state.query`: the entities whose components satisfy an expression.
    Query {
        /// The expression (ADR-0071).
        expression: String,
    },
    /// `state.set`: assignments of `--set`, all or none.
    Set {
        /// In order.
        assignments: Vec<Assignment>,
    },
    /// `settings.get`.
    SettingsGet,
    /// `settings.set`: settings and style values by key.
    SettingsSet {
        /// Key to value, in key order.
        values: BTreeMap<String, Value>,
    },
    /// `screenshot`.
    Screenshot(ScreenshotParams),
    /// `pause`.
    Pause,
    /// `resume`.
    Resume,
    /// `step`: ticks to run in a paused session.
    Step {
        /// At least 1, at most [`MAX_STEP`].
        ticks: u64,
    },
}

/// The id of a request: none for a notification (no response).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Id {
    /// A notification: executed, never answered.
    Notification,
    /// The id to answer with (a string, a number or `null`).
    Request(Value),
}

/// What a request asks, once read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Action {
    /// `version`: answered by the network thread.
    Version,
    /// A call for the session.
    Call(Call),
    /// A request that cannot be served, answered right away.
    Error(RpcError),
}

/// One request read from a line, or from an element of a batch.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    /// Its id.
    pub(crate) id: Id,
    /// What it asks.
    pub(crate) action: Action,
    /// Whether it carried the right token.
    pub(crate) authorized: bool,
}

/// A line read by the network thread.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Incoming {
    /// One request.
    Single(Entry),
    /// A batch: its requests in order.
    Batch(Vec<Entry>),
}

impl Incoming {
    /// Whether a request of the line carried the right token.
    pub(crate) fn authorized(&self) -> bool {
        match self {
            Self::Single(entry) => entry.authorized,
            Self::Batch(entries) => entries.iter().any(|entry| entry.authorized),
        }
    }
}

/// Reads one request line with the server's `token`.
pub(crate) fn read_line(line: &str, token: &str) -> Incoming {
    let value: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(error) => {
            return Incoming::Single(error_entry(RpcError::parse(format!(
                "the line is not JSON: {error}"
            ))));
        }
    };
    match value {
        Value::Array(items) if items.is_empty() => Incoming::Single(error_entry(
            RpcError::invalid_request("an empty batch: send at least one request"),
        )),
        Value::Array(items) if items.len() > MAX_BATCH => {
            Incoming::Single(error_entry(RpcError::invalid_request(format!(
                "a batch holds at most {MAX_BATCH} requests, found {}: split it",
                items.len()
            ))))
        }
        Value::Array(items) => Incoming::Batch(
            items
                .into_iter()
                .map(|item| read_request(item, token))
                .collect(),
        ),
        other => Incoming::Single(read_request(other, token)),
    }
}

/// An error answered with the id `null` (the id could not be read).
fn error_entry(error: RpcError) -> Entry {
    Entry {
        id: Id::Request(Value::Null),
        action: Action::Error(error),
        authorized: false,
    }
}

/// Reads one request object: structure, then token, then method and parameters. A request
/// that is not a valid request object is answered (with its id, or `null`) even without an
/// id; a valid notification is never answered, not even with an error (JSON-RPC 2.0).
fn read_request(value: Value, token: &str) -> Entry {
    let Value::Object(mut request) = value else {
        return error_entry(RpcError::invalid_request(
            "a request is a JSON object with `jsonrpc`, `method`, `params` and `id`",
        ));
    };
    let id = match request.remove("id") {
        None => None,
        Some(id @ (Value::String(_) | Value::Number(_) | Value::Null)) => Some(id),
        Some(other) => {
            return error_entry(RpcError::invalid_request(format!(
                "`id` must be a string, a number or null, found {other}"
            )));
        }
    };
    let (method, mut params) = match structure(request) {
        Ok(parts) => parts,
        Err(error) => {
            return Entry {
                id: Id::Request(id.unwrap_or(Value::Null)),
                action: Action::Error(error),
                authorized: false,
            };
        }
    };
    let checked = check_token(params.remove("token"), token);
    let authorized = checked.is_ok();
    let action = checked
        .and_then(|()| parse_call(&method, params))
        .unwrap_or_else(Action::Error);
    Entry {
        id: id.map_or(Id::Notification, Id::Request),
        action,
        authorized,
    }
}

/// The method and the parameters of a request object without its `id`, or why it is not a
/// JSON-RPC 2.0 request.
fn structure(mut request: Map<String, Value>) -> Result<(String, Map<String, Value>), RpcError> {
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(RpcError::invalid_request(
            "a JSON-RPC 2.0 request has `\"jsonrpc\": \"2.0\"`",
        ));
    }
    request.remove("jsonrpc");
    let method = match request.remove("method") {
        Some(Value::String(method)) => method,
        _ => {
            return Err(RpcError::invalid_request("a request has a `method` string"));
        }
    };
    let params = match request.remove("params") {
        None => Map::new(),
        Some(Value::Object(params)) => params,
        Some(Value::Array(_)) => {
            return Err(RpcError::invalid_params(
                &method,
                "the parameters are an object by name, with the `token`",
            ));
        }
        Some(other) => {
            return Err(RpcError::invalid_request(format!(
                "`params` must be an object, found {other}"
            )));
        }
    };
    if let Some(member) = request.keys().next() {
        let hint = if member == "token" {
            ": the token goes in `params`"
        } else {
            ""
        };
        return Err(RpcError::invalid_request(format!(
            "unknown member `{member}`{hint}; a request has `jsonrpc`, `method`, `params` and \
             `id`"
        )));
    }
    Ok((method, params))
}

/// Checks the token of a request.
fn check_token(given: Option<Value>, token: &str) -> Result<(), RpcError> {
    match given {
        None => Err(RpcError::unauthorized(
            "missing token: every request carries `params.token`, the token of `live.json` \
             in the output folder of the game",
        )),
        Some(Value::String(given)) if token::same(&given, token) => Ok(()),
        Some(_) => Err(RpcError::unauthorized(
            "wrong token: use the token of the `live.json` this game wrote (it changes at \
             every run)",
        )),
    }
}

/// The call of `method` with `params` (without the token).
fn parse_call(method: &str, params: Map<String, Value>) -> Result<Action, RpcError> {
    let call = match method {
        "version" => {
            no_params(method, &params)?;
            return Ok(Action::Version);
        }
        "handshake" => no_params(method, &params).map(|()| Call::Handshake)?,
        "state.inspect" => {
            let params: InspectParams = typed(method, params)?;
            Call::Inspect {
                entity: params.entity,
            }
        }
        "state.query" => {
            let params: QueryParams = typed(method, params)?;
            Call::Query {
                expression: params.expression,
            }
        }
        "state.set" => {
            let params: SetParams = typed(method, params)?;
            if params.assignments.is_empty() {
                return Err(RpcError::invalid_params(
                    method,
                    "no assignments: give `assignments`, the texts of `--set`",
                ));
            }
            let assignments = params
                .assignments
                .iter()
                .map(|text| text.parse::<Assignment>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| RpcError::invalid_params(method, error))?;
            Call::Set { assignments }
        }
        "settings.get" => no_params(method, &params).map(|()| Call::SettingsGet)?,
        "settings.set" => Call::SettingsSet {
            values: settings_values(method, params)?,
        },
        "screenshot" => Call::Screenshot(screenshot(method, params)?),
        "pause" => no_params(method, &params).map(|()| Call::Pause)?,
        "resume" => no_params(method, &params).map(|()| Call::Resume)?,
        "step" => {
            let params: StepParams = typed(method, params)?;
            let ticks = params.ticks.unwrap_or(1);
            if !(1..=MAX_STEP).contains(&ticks) {
                return Err(RpcError::invalid_params(
                    method,
                    format!("`ticks` is from 1 to {MAX_STEP}, found {ticks}"),
                ));
            }
            Call::Step { ticks }
        }
        other => return Err(RpcError::method_not_found(other)),
    };
    Ok(Action::Call(call))
}

/// Methods without parameters accept none (but the token).
fn no_params(method: &str, params: &Map<String, Value>) -> Result<(), RpcError> {
    match params.keys().next() {
        None => Ok(()),
        Some(name) => Err(RpcError::invalid_params(
            method,
            format!("`{method}` takes no parameters besides the token, found `{name}`"),
        )),
    }
}

/// The parameters as `T` (unknown fields and wrong types are named).
fn typed<T: DeserializeOwned>(method: &str, params: Map<String, Value>) -> Result<T, RpcError> {
    serde_json::from_value(Value::Object(params))
        .map_err(|error| RpcError::invalid_params(method, error))
}

/// The keys of `settings.set`: a setting or a style value, with their values.
fn settings_values(
    method: &str,
    params: Map<String, Value>,
) -> Result<BTreeMap<String, Value>, RpcError> {
    if params.is_empty() {
        return Err(RpcError::invalid_params(
            method,
            format!(
                "nothing to set: give {} or `style.<field>`",
                SETTINGS.join(", ")
            ),
        ));
    }
    for key in params.keys() {
        let style = key
            .strip_prefix(STYLE_PREFIX)
            .is_some_and(|field| !field.is_empty());
        if !style && !SETTINGS.contains(&key.as_str()) {
            let hint = suggest(key, SETTINGS.iter().copied())
                .map(|close| format!("did you mean `{close}`? "))
                .unwrap_or_default();
            return Err(RpcError::invalid_params(
                method,
                format!(
                    "unknown setting `{key}`; {hint}settings: {}, or a style value \
                     `style.<field>` (`style.bloom.intensity`)",
                    SETTINGS.join(", ")
                ),
            ));
        }
    }
    Ok(params.into_iter().collect())
}

/// The parameters of `screenshot`, checked.
fn screenshot(method: &str, params: Map<String, Value>) -> Result<ScreenshotParams, RpcError> {
    let params: ShotParams = typed(method, params)?;
    let view = params
        .view
        .as_deref()
        .map(str::parse::<View>)
        .transpose()
        .map_err(|error| RpcError::invalid_params(method, error))?;
    for (name, side) in [("width", params.width), ("height", params.height)] {
        if let Some(side) = side
            && !(1..=MAX_SHOT_SIDE).contains(&side)
        {
            return Err(RpcError::invalid_params(
                method,
                format!("`{name}` is from 1 to {MAX_SHOT_SIDE} pixels, found {side}"),
            ));
        }
    }
    let shot = ScreenshotParams {
        camera: params.camera,
        view,
        width: params.width,
        height: params.height,
        ui: params.ui,
    };
    if shot.is_offscreen() && shot.ui.is_some() {
        return Err(RpcError::invalid_params(
            method,
            "`ui` is for the frame on screen; an offscreen capture (`camera`, `view`, `width`, \
             `height`) draws no UI",
        ));
    }
    Ok(shot)
}

/// Parameters of `state.inspect`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectParams {
    entity: Option<String>,
}

/// Parameters of `state.query`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QueryParams {
    expression: String,
}

/// Parameters of `state.set`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetParams {
    assignments: Vec<String>,
}

/// Parameters of `screenshot`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShotParams {
    camera: Option<String>,
    view: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    ui: Option<bool>,
}

/// Parameters of `step`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StepParams {
    ticks: Option<u64>,
}

/// The response object to a request with `id`.
pub(crate) fn response(id: &Value, outcome: Result<Value, RpcError>) -> Value {
    match outcome {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    }
}

/// The result of `version`: the protocol and the engine version.
pub(crate) fn version() -> Value {
    json!({ "protocol": PROTOCOL_VERSION, "ferro": env!("CARGO_PKG_VERSION") })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        Action, Call, Entry, Id, Incoming, MAX_BATCH, RpcError, SETTINGS, code, read_line,
    };
    use crate::render::View;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn single(line: &str) -> Entry {
        match read_line(line, TOKEN) {
            Incoming::Single(entry) => entry,
            Incoming::Batch(_) => panic!("a single request"),
        }
    }

    fn error(line: &str) -> RpcError {
        match single(line).action {
            Action::Error(error) => error,
            other => panic!("an error, found {other:?}"),
        }
    }

    fn call(method: &str, params: Value) -> Result<Call, RpcError> {
        let mut params = params;
        params["token"] = json!(TOKEN);
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        match single(&line.to_string()).action {
            Action::Call(call) => Ok(call),
            Action::Error(error) => Err(error),
            Action::Version => panic!("not version"),
        }
    }

    #[test]
    fn requests_are_checked_before_the_token_and_the_token_before_the_method() {
        let parse = error("{\"jsonrpc\": ");
        assert_eq!(parse.code, code::PARSE_ERROR);
        assert_eq!(single("{").id, Id::Request(Value::Null));
        assert_eq!(error("[]").code, code::INVALID_REQUEST);
        assert_eq!(error("42").code, code::INVALID_REQUEST);
        assert_eq!(
            error(r#"{"jsonrpc": "1.0", "id": 1, "method": "pause"}"#).code,
            code::INVALID_REQUEST
        );
        let misplaced = error(&format!(
            r#"{{"jsonrpc": "2.0", "id": 1, "method": "pause", "token": "{TOKEN}"}}"#
        ));
        assert!(
            misplaced.message.contains("the token goes in `params`"),
            "{}",
            misplaced.message
        );
        let missing = error(r#"{"jsonrpc": "2.0", "id": 1, "method": "nope"}"#);
        assert_eq!(missing.code, code::UNAUTHORIZED, "the token comes first");
        assert!(missing.message.contains("missing token"));
        let wrong =
            error(r#"{"jsonrpc": "2.0", "id": 1, "method": "pause", "params": {"token": "abc"}}"#);
        assert_eq!(
            (wrong.code, wrong.kind()),
            (code::UNAUTHORIZED, Some("usage"))
        );
        let unknown = call("state.inspec", json!({})).expect_err("unknown");
        assert_eq!(unknown.code, code::METHOD_NOT_FOUND);
        assert!(
            unknown.message.contains("did you mean `state.inspect`?"),
            "{}",
            unknown.message
        );
        let notification = single(&format!(
            r#"{{"jsonrpc": "2.0", "method": "pause", "params": {{"token": "{TOKEN}"}}}}"#
        ));
        assert_eq!(notification.id, Id::Notification);
        assert_eq!(notification.action, Action::Call(Call::Pause));
    }

    #[test]
    fn parameters_are_typed_and_named_in_errors() {
        assert_eq!(
            call("state.inspect", json!({"entity": "bot_1"})),
            Ok(Call::Inspect {
                entity: Some("bot_1".to_owned())
            })
        );
        let typo = call("state.inspect", json!({"entiy": "bot_1"})).expect_err("typo");
        assert_eq!(typo.code, code::INVALID_PARAMS);
        assert!(
            typo.message.contains("unknown field `entiy`"),
            "{}",
            typo.message
        );
        assert!(call("pause", json!({"now": true})).is_err());
        let Ok(Call::Set { assignments }) = call(
            "state.set",
            json!({"assignments": ["bot_1:Health.max=200", "Environment.sun.intensity=3"]}),
        ) else {
            panic!("a set");
        };
        assert_eq!(assignments[0].entity.as_deref(), Some("bot_1"));
        assert_eq!(assignments[1].value, json!(3));
        assert!(call("state.set", json!({"assignments": []})).is_err());
        assert!(call("state.set", json!({"assignments": ["Health.max"]})).is_err());
        let setting = call("settings.set", json!({"sensitivty": 0.3})).expect_err("typo");
        assert!(setting.message.contains("did you mean `sensitivity`?"));
        assert!(
            call(
                "settings.set",
                json!({"style.bloom.intensity": 0.3, "fov": 90})
            )
            .is_ok()
        );
        assert!(call("settings.set", json!({"style.": 1})).is_err());
        assert_eq!(call("step", json!({})), Ok(Call::Step { ticks: 1 }));
        assert!(call("step", json!({"ticks": 0})).is_err());
        let Ok(Call::Screenshot(shot)) =
            call("screenshot", json!({"camera": "cam", "view": "albedo"}))
        else {
            panic!("a screenshot");
        };
        assert!(shot.is_offscreen());
        assert_eq!(shot.view, Some("albedo".parse::<View>().expect("a view")));
        let Ok(Call::Screenshot(frame)) = call("screenshot", json!({"ui": false})) else {
            panic!("a screenshot");
        };
        assert!(!frame.is_offscreen());
        assert!(call("screenshot", json!({"view": "shiny"})).is_err());
        assert!(call("screenshot", json!({"width": 0})).is_err());
        assert!(call("screenshot", json!({"camera": "cam", "ui": true})).is_err());
    }

    #[test]
    fn the_settings_are_those_of_the_menu() {
        let menu: Vec<&str> = crate::session::KEYS
            .iter()
            .map(|key| key.strip_prefix("settings.").unwrap_or(key))
            .collect();
        assert_eq!(
            SETTINGS.to_vec(),
            menu,
            "settings.set takes every key of the menu"
        );
        assert!(
            call(
                "settings.set",
                json!({"crosshair_gap": 3, "invert_y": true})
            )
            .is_ok()
        );
    }

    #[test]
    fn batches_keep_every_request_in_order() {
        let line = format!(
            r#"[{{"jsonrpc": "2.0", "id": "a", "method": "version", "params": {{"token": "{TOKEN}"}}}},
                {{"jsonrpc": "2.0", "id": "b", "method": "pause"}},
                7]"#
        );
        let incoming = read_line(&line, TOKEN);
        assert!(incoming.authorized(), "the first request has the token");
        let Incoming::Batch(entries) = incoming else {
            panic!("a batch");
        };
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].action, Action::Version);
        assert!(entries[0].authorized);
        assert!(
            matches!(&entries[1].action, Action::Error(error) if error.code == code::UNAUTHORIZED)
        );
        assert!(!entries[1].authorized && !entries[2].authorized);
        assert_eq!(entries[2].id, Id::Request(Value::Null));
    }

    #[test]
    fn a_batch_holds_at_most_max_batch_requests() {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "handshake",
                             "params": {"token": TOKEN}});
        let full = Value::Array(vec![request.clone(); MAX_BATCH]).to_string();
        assert!(
            matches!(read_line(&full, TOKEN), Incoming::Batch(entries) if entries.len() == MAX_BATCH)
        );
        let over = Value::Array(vec![request; MAX_BATCH + 1]).to_string();
        let error = error(&over);
        assert_eq!(error.code, code::INVALID_REQUEST);
        assert!(
            error.message.contains("at most 64 requests, found 65"),
            "{}",
            error.message
        );
        assert!(!read_line(&over, TOKEN).authorized());
    }

    #[test]
    fn only_requests_with_the_token_are_authorized() {
        assert!(!single("{").authorized);
        assert!(!single(r#"{"jsonrpc": "2.0", "id": 1, "method": "pause"}"#).authorized);
        let unknown = format!(
            r#"{{"jsonrpc": "2.0", "id": 1, "method": "nope", "params": {{"token": "{TOKEN}"}}}}"#
        );
        let entry = single(&unknown);
        assert!(
            entry.authorized,
            "an unknown method still carried the token"
        );
        assert!(
            matches!(entry.action, Action::Error(error) if error.code == code::METHOD_NOT_FOUND)
        );
    }
}
