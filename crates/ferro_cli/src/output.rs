//! Output contract of the CLI (ADR-0002, ADR-0099): exit codes and the JSON envelope printed
//! with `--json`.
//!
//! Success: `{"ok": true, "command": "...", "data": {...}}`.
//! Failure: `{"ok": false, "command": "..."|null, "error": {"kind": "...", "exit_code": N,
//! "message": "...", "diagnostics": [...]}}`, where `diagnostics` is there for `validation`
//! errors; a failed check may add its result as `data`.
//!
//! Failure kinds: `usage` (1), `not_found` (1), `io` (1), `validation` (1), `tool` (1, ADR-0131),
//! `test_failed` (2), `internal` (3), `gpu_unavailable` (3: no usable GPU adapter for a render,
//! ADR-0111).

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use ferro_core::Diagnostic;
use serde::Serialize;
use serde_json::Value;

/// Exit status of a `ferro` invocation; the numeric values are part of the public contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Everything went fine.
    Ok = 0,
    /// Wrong command line, invalid content or failed validation: the user can fix it.
    UserError = 1,
    /// A test, scenario or golden comparison ran and failed.
    TestFailed = 2,
    /// A bug or an unexpected environment problem inside Ferro.
    Internal = 3,
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> Self {
        Self::from(exit as u8)
    }
}

/// A command that did not complete; rendered on stderr, or as the JSON envelope with `--json`.
#[derive(Debug)]
pub struct Failure {
    /// Exit status to return.
    pub exit: Exit,
    /// Stable machine-readable category (`usage`, `internal`, ...).
    pub kind: &'static str,
    /// What went wrong and, when possible, what was expected instead.
    pub message: String,
    /// The problems found in content (`validation`), each with file, line and field.
    pub diagnostics: Vec<Diagnostic>,
    /// The result of a check that failed (`test_failed`), as `data` of the envelope.
    pub data: Option<Value>,
}

impl Failure {
    fn new(exit: Exit, kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            exit,
            kind,
            message: message.into(),
            diagnostics: Vec::new(),
            data: None,
        }
    }

    /// A command-line mistake the user can fix.
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Exit::UserError, "usage", message)
    }

    /// Something the user named (a scene, a file, a type) does not exist.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(Exit::UserError, "not_found", message)
    }

    /// An output file or directory cannot be written (e.g. a `--out` that is a file).
    pub fn io(message: impl Into<String>) -> Self {
        Self::new(Exit::UserError, "io", message)
    }

    /// Content with problems: every one of them, as diagnostics.
    pub fn validation(message: impl Into<String>, diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            diagnostics,
            ..Self::new(Exit::UserError, "validation", message)
        }
    }

    /// An external tool the command needs (Blender) is missing or failed (ADR-0131).
    pub fn tool(message: impl Into<String>) -> Self {
        Self::new(Exit::UserError, "tool", message)
    }

    /// A check that ran and failed (`ferro diff --check`); `data` is its result.
    pub fn test_failed(message: impl Into<String>, data: Option<Value>) -> Self {
        Self {
            data,
            ..Self::new(Exit::TestFailed, "test_failed", message)
        }
    }

    /// A problem inside Ferro.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(Exit::Internal, "internal", message)
    }

    /// No GPU adapter can render on this machine (ADR-0023, ADR-0111): the message lists the
    /// adapters found and what to install or set.
    pub fn gpu_unavailable(message: impl Into<String>) -> Self {
        Self::new(Exit::Internal, "gpu_unavailable", message)
    }
}

#[derive(Serialize)]
struct Envelope<'a, T: Serialize> {
    ok: bool,
    command: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ErrorBody<'a>>,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    kind: &'a str,
    exit_code: u8,
    message: &'a str,
    #[serde(skip_serializing_if = "<[Diagnostic]>::is_empty")]
    diagnostics: &'a [Diagnostic],
}

/// Version information returned by `ferro --version --json`.
#[derive(Debug, Serialize)]
pub struct VersionInfo {
    /// Binary name.
    pub name: &'static str,
    /// Crate version (semver).
    pub version: &'static str,
    /// Operating system the binary was built for.
    pub target_os: &'static str,
    /// CPU architecture the binary was built for.
    pub target_arch: &'static str,
    /// `debug` or `release`.
    pub profile: &'static str,
    /// Enabled cargo features of the CLI.
    pub features: Vec<&'static str>,
}

impl VersionInfo {
    /// Describes the running binary.
    pub fn current() -> Self {
        let mut features = Vec::new();
        if cfg!(feature = "window") {
            features.push("window");
        }
        if cfg!(feature = "audio-device") {
            features.push("audio-device");
        }
        Self {
            name: "ferro",
            version: env!("CARGO_PKG_VERSION"),
            target_os: std::env::consts::OS,
            target_arch: std::env::consts::ARCH,
            profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            features,
        }
    }
}

/// Returns true if `--json` appears among the arguments before a `--` separator.
///
/// Used only to render command-line parse errors, which happen before clap sees the flag.
pub fn json_requested(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter()
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json")
}

/// Prints the version of the running binary.
pub fn print_version(json: bool) -> Result<(), Failure> {
    let info = VersionInfo::current();
    if json {
        print_success("version", &info)
    } else {
        print_line(&format!("{} {}", info.name, info.version))
    }
}

/// Prints the success envelope for `command` on stdout.
pub fn print_success<T: Serialize>(command: &str, data: &T) -> Result<(), Failure> {
    let envelope = Envelope {
        ok: true,
        command: Some(command),
        data: Some(data),
        error: None,
    };
    let text = serde_json::to_string(&envelope)
        .map_err(|err| Failure::internal(format!("cannot serialize the output: {err}")))?;
    print_line(&text)
}

/// Prints the human-readable result of a command on stdout.
pub fn print_text(text: &str) -> Result<(), Failure> {
    print_line(text)
}

/// Reports a failure of `command` (`None` before a command is known) on stderr (human: the
/// diagnostics about files, one per line, then `error: <message>`) or as the JSON envelope on
/// stdout, and returns its status.
pub fn report_failure(failure: &Failure, command: Option<&str>, json: bool) -> ExitCode {
    if json {
        let envelope = Envelope {
            ok: false,
            command,
            data: failure.data.as_ref(),
            error: Some(ErrorBody {
                kind: failure.kind,
                exit_code: failure.exit as u8,
                message: &failure.message,
                diagnostics: &failure.diagnostics,
            }),
        };
        match serde_json::to_string(&envelope) {
            Ok(text) => {
                let _ = print_line(&text);
            }
            Err(err) => eprintln!("error: cannot serialize the failure: {err}"),
        }
    } else {
        // A diagnostic without a file (an expression on the command line) is what the
        // message already says.
        for diagnostic in failure.diagnostics.iter().filter(|d| d.file.is_some()) {
            eprintln!("{diagnostic}");
        }
        eprintln!("error: {}", failure.message);
    }
    failure.exit.into()
}

/// Handles a command-line parse error: help and version requests succeed, the rest is exit 1.
///
/// clap would exit with status 2 on usage errors, which in Ferro means "test failed".
pub fn report_clap_error(err: &clap::Error, json: bool) -> ExitCode {
    use clap::error::ErrorKind;

    if matches!(
        err.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        let _ = err.print();
        return Exit::Ok.into();
    }
    if json {
        let message = err.render().to_string();
        report_failure(&Failure::usage(message.trim_end()), None, true)
    } else {
        let _ = err.print();
        Exit::UserError.into()
    }
}

fn print_line(text: &str) -> Result<(), Failure> {
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "{text}")
        .and_then(|()| stdout.flush())
        .map_err(|err| Failure::internal(format!("cannot write to stdout: {err}")))
}

/// Pretty JSON of `value` for human output (the JSON of state, schemas and entities).
pub fn pretty<T: Serialize>(value: &T) -> Result<String, Failure> {
    serde_json::to_string_pretty(value)
        .map_err(|err| Failure::internal(format!("cannot serialize the output: {err}")))
}

/// `value` as a JSON value, for the `data` of a failed check.
pub fn to_value<T: Serialize>(value: &T) -> Result<Value, Failure> {
    serde_json::to_value(value)
        .map_err(|err| Failure::internal(format!("cannot serialize the output: {err}")))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::{Exit, json_requested};

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn exit_codes_match_the_contract() {
        assert_eq!(Exit::Ok as u8, 0);
        assert_eq!(Exit::UserError as u8, 1);
        assert_eq!(Exit::TestFailed as u8, 2);
        assert_eq!(Exit::Internal as u8, 3);
    }

    #[test]
    fn json_flag_is_detected_before_the_separator_only() {
        assert!(json_requested(args(&["--bogus", "--json"])));
        assert!(!json_requested(args(&["--bogus"])));
        assert!(!json_requested(args(&["--", "--json"])));
        assert!(!json_requested(args(&["--jsonx"])));
    }
}
