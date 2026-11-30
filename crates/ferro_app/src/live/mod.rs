//! The live protocol (design §9 «Modalità live», ADR-0210): a game played in a window serves
//! JSON-RPC 2.0 on `127.0.0.1`, one message per line, so the agent reads the state, changes a
//! parameter and takes a screenshot while the user plays.
//!
//! This module is the transport, without the world: the [`LiveServer`] (listener, one thread
//! per connection, the token of every request checked, `live.json` written and removed), the
//! messages ([`Call`], [`RpcError`], the [`code`]s), and the [`LiveClient`] of `ferro live`.
//! The session (`crate::session`) takes the queued calls between two ticks and executes them;
//! no thread of the server ever touches the world.
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use ferro_app::live::LiveClient;
//!
//! let mut client = LiveClient::open("out".as_ref(), Duration::from_secs(30))?;
//! let state = client.call("state.inspect", serde_json::Map::new())?;
//! println!("{}", state["hash"]);
//! # Ok::<(), ferro_app::live::ClientError>(())
//! ```

mod client;
mod info;
mod protocol;
mod server;
mod token;

use ferro_core::Diagnostic;
use ferro_ecs::Snapshot;
use serde_json::Value;

pub use self::client::{ClientError, LiveClient};
pub use self::info::{InfoError, LIVE_JSON, LiveInfo};
pub use self::protocol::{
    Call, MAX_BATCH, MAX_LINE, MAX_SHOT_SIDE, MAX_STEP, METHODS, PROTOCOL_VERSION, RpcError,
    SETTINGS, STYLE_PREFIX, ScreenshotParams, code,
};
pub use self::server::{AUTH_WAIT, Job, JobCall, LiveServer, MAX_CONNECTIONS, Reply, ServerError};

/// The `kind` of the `events.jsonl` line of a live edit (ADR-0210).
pub const LIVE_EDIT: &str = "LiveEdit";

/// The folder of the output folder that holds the live screenshots.
pub const SHOTS_FOLDER: &str = "live";

/// Evaluates a `state.query` expression on the snapshot of the state (the evaluator of
/// `ferro query`, ADR-0071, which lives above this crate): the result object of the method,
/// without `scene` and `tick`.
pub type QueryFn = Box<dyn Fn(&Snapshot, &str) -> Result<Value, QueryFailure>>;

/// Why a query expression cannot be evaluated: a syntax or type error, with diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryFailure {
    /// What is wrong, with the column.
    pub message: String,
    /// The problems, with the column of the expression.
    pub diagnostics: Vec<Diagnostic>,
}

/// What a session serves through the live protocol (`SessionOptions::live`): the server, which
/// the caller starts before the session (so `live.json` exists before the window opens), and
/// the evaluator of `state.query` (without one the method answers that it is not available).
pub struct LiveOptions {
    /// The running server.
    pub server: LiveServer,
    /// The evaluator of `state.query`.
    pub query: Option<QueryFn>,
}

impl std::fmt::Debug for LiveOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveOptions")
            .field("server", &self.server)
            .field("query", &self.query.is_some())
            .finish()
    }
}
