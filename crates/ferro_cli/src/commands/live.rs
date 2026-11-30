//! `ferro live <method> [PARAM...]`: one call of the live protocol (design §9, ADR-0210) to the
//! game played with `ferro run --live`, found through `<out>/live.json`.
//!
//! A PARAM is a JSON object (merged into the parameters) or `name=value`, the value JSON or,
//! when it is not JSON, text (the rule of `--set`). `state.set` takes the assignments of `--set`
//! (`bot_1:BotBrain.reaction_ms=180`) and `state.query` its expression as they are:
//!
//! ```text
//! ferro live handshake
//! ferro live state.inspect entity=bot_1
//! ferro live state.query "Health.current < 50"
//! ferro live state.set bot_1:BotBrain.reaction_ms=180 Environment.sun.intensity=3
//! ferro live settings.set sensitivity=0.35 style.bloom.intensity=0.4
//! ferro live screenshot camera=cam_overview view=albedo
//! ferro live pause && ferro live step ticks=8 && ferro live resume
//! ```

use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use ferro_app::live::{ClientError, LiveClient, RpcError};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::cli::GlobalArgs;
use crate::output::{self, Exit, Failure};

/// Arguments of `ferro live`.
#[derive(Debug, Args)]
pub struct LiveArgs {
    /// The method: version, handshake, state.inspect, state.query, state.set, settings.get,
    /// settings.set, screenshot, pause, resume, step.
    pub method: String,

    /// Parameters: `name=value` (JSON, or text when it is not JSON) or a JSON object; for
    /// state.set each one is an assignment of --set, for state.query the expression.
    #[arg(value_name = "PARAM")]
    pub params: Vec<String>,

    /// The output folder of the live game (the `--out` of `ferro run --live`), with live.json.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,

    /// Seconds to wait for the game to connect and to answer.
    #[arg(long, value_name = "SECONDS", default_value_t = 30.0)]
    pub timeout: f64,
}

/// `data` of the JSON envelope of `ferro live`.
#[derive(Debug, Serialize)]
struct LiveOutput<'a> {
    /// The method called.
    method: &'a str,
    /// Its result.
    result: Value,
}

/// Calls the method on the live game and prints its result.
pub fn run(args: &LiveArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let params = params(&args.method, &args.params)?;
    let timeout = Duration::try_from_secs_f64(args.timeout)
        .ok()
        .filter(|timeout| !timeout.is_zero())
        .ok_or_else(|| {
            Failure::usage(format!(
                "--timeout {}: expected a positive number of seconds",
                args.timeout
            ))
        })?;
    let mut client = LiveClient::open(&args.out, timeout).map_err(failure)?;
    let result = client.call(&args.method, params).map_err(failure)?;
    if global.json {
        output::print_success(
            "live",
            &LiveOutput {
                method: &args.method,
                result,
            },
        )?;
    } else {
        output::print_text(&output::pretty(&result)?)?;
    }
    Ok(Exit::Ok)
}

/// The parameters of `method` from the command line's PARAMs.
fn params(method: &str, args: &[String]) -> Result<Map<String, Value>, Failure> {
    let mut params = Map::new();
    let mut assignments = Vec::new();
    for arg in args {
        if arg.trim_start().starts_with('{') {
            match serde_json::from_str(arg) {
                Ok(Value::Object(object)) => params.extend(object),
                Ok(_) | Err(_) => {
                    return Err(Failure::usage(format!(
                        "`{arg}` is not a JSON object of parameters"
                    )));
                }
            }
            continue;
        }
        match method {
            "state.set" => assignments.push(Value::String(arg.clone())),
            "state.query" if params.contains_key("expression") => {
                return Err(Failure::usage(
                    "state.query takes one expression: quote it as one argument",
                ));
            }
            "state.query" => {
                params.insert("expression".to_owned(), Value::String(arg.clone()));
            }
            _ => {
                let Some((name, value)) = arg.split_once('=') else {
                    return Err(Failure::usage(format!(
                        "`{arg}` is not a parameter: write `name=value` (e.g. `entity=bot_1`) or \
                         a JSON object"
                    )));
                };
                let value =
                    serde_json::from_str(value).unwrap_or_else(|_| Value::String(value.into()));
                params.insert(name.to_owned(), value);
            }
        }
    }
    if !assignments.is_empty() {
        match params.get_mut("assignments") {
            Some(Value::Array(given)) => given.extend(assignments),
            _ => {
                params.insert("assignments".to_owned(), Value::Array(assignments));
            }
        }
    }
    Ok(params)
}

/// The failure of a call that got no result (ADR-0210): no game to talk to is `not_found`, no
/// answer in time is `io`, an error of the game is its kind.
fn failure(error: ClientError) -> Failure {
    match error {
        ClientError::Info(_) | ClientError::Connect { .. } => Failure::not_found(error.to_string()),
        ClientError::Timeout { .. } | ClientError::Io(_) | ClientError::Closed => {
            Failure::io(error.to_string())
        }
        ClientError::BadResponse(_) => Failure::internal(error.to_string()),
        ClientError::Rpc(error) => rpc_failure(&error),
    }
}

/// The failure of an error of the game, by its `data.kind`.
fn rpc_failure(error: &RpcError) -> Failure {
    let message = error.to_string();
    match error.kind() {
        Some("usage") => Failure::usage(message),
        Some("not_found") => Failure::not_found(message),
        Some("validation") => Failure::validation(message, error.diagnostics()),
        Some("io") => Failure::io(message),
        Some("gpu_unavailable") => Failure::gpu_unavailable(message),
        _ => Failure::internal(message),
    }
}

#[cfg(test)]
mod tests {
    use ferro_app::live::{ClientError, RpcError, code};
    use ferro_core::Diagnostic;
    use serde_json::{Value, json};

    use super::{failure, params};

    fn of(method: &str, args: &[&str]) -> Value {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        Value::Object(params(method, &args).expect("valid parameters"))
    }

    #[test]
    fn params_are_names_with_json_values_or_objects() {
        assert_eq!(
            of(
                "screenshot",
                &["camera=cam_overview", "width=480", "ui=false"]
            ),
            json!({"camera": "cam_overview", "width": 480, "ui": false})
        );
        assert_eq!(of("settings.set", &["fov=null"]), json!({"fov": null}));
        assert_eq!(
            of(
                "settings.set",
                &["style.tonemapper=aces_fitted", r#"{"volume": 50}"#]
            ),
            json!({"style.tonemapper": "aces_fitted", "volume": 50})
        );
        assert_eq!(of("handshake", &[]), json!({}));
        assert!(params("step", &["ticks".to_owned()]).is_err());
        assert!(params("step", &["{3}".to_owned()]).is_err());
    }

    #[test]
    fn set_takes_assignments_and_query_its_expression() {
        assert_eq!(
            of(
                "state.set",
                &["bot_1:BotBrain.reaction_ms=180", "BotBrain.peek=Hold"]
            ),
            json!({"assignments": ["bot_1:BotBrain.reaction_ms=180", "BotBrain.peek=Hold"]})
        );
        assert_eq!(
            of("state.set", &[r#"{"assignments": ["A.b=1"]}"#, "C.d=2"]),
            json!({"assignments": ["A.b=1", "C.d=2"]})
        );
        assert_eq!(
            of("state.query", &["Health.current == 50"]),
            json!({"expression": "Health.current == 50"})
        );
        let two = ["A.b > 1".to_owned(), "C.d < 2".to_owned()];
        assert!(params("state.query", &two).is_err());
    }

    #[test]
    fn errors_of_the_game_keep_their_kind() {
        let missing = failure(ClientError::Rpc(RpcError::not_found(
            "no entity is called x",
        )));
        assert_eq!(
            (missing.kind, missing.message.as_str()),
            ("not_found", "no entity is called x (live error -32002)")
        );
        let bad = RpcError::validation("bad expression", &[Diagnostic::error("bad")]);
        let bad = failure(ClientError::Rpc(bad));
        assert_eq!((bad.kind, bad.diagnostics.len()), ("validation", 1));
        assert_eq!(
            failure(ClientError::Rpc(RpcError::refused("pause first"))).kind,
            "usage"
        );
        assert_eq!(
            failure(ClientError::Rpc(RpcError::internal("boom"))).kind,
            "internal"
        );
        assert_eq!(
            failure(ClientError::Rpc(RpcError::session_ended())).kind,
            "not_found"
        );
        let timeout = failure(ClientError::Timeout { seconds: 30.0 });
        assert_eq!(timeout.kind, "io");
        assert_eq!(failure(ClientError::Closed).kind, "io");
        let unknown = RpcError::method_not_found("nope");
        assert_eq!(unknown.code, code::METHOD_NOT_FOUND);
        assert_eq!(failure(ClientError::Rpc(unknown)).kind, "usage");
    }
}
