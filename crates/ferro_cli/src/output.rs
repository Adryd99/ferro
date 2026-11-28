//! Output contract of the CLI (ADR-0002): exit codes and the JSON envelope printed with `--json`.
//!
//! Success: `{"ok": true, "command": "...", "data": {...}}`.
//! Failure: `{"ok": false, "command": "..."|null, "error": {"kind": "...", "exit_code": N, "message": "..."}}`.
//!
//! Failure kinds: `usage` (1), `not_found` (1), `io` (1), `internal` (3); `validation` (1)
//! arrives in M2.

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use serde::Serialize;

/// Exit status of a `ferro` invocation; the numeric values are part of the public contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Everything went fine.
    Ok = 0,
    /// Wrong command line, invalid content or failed validation: the user can fix it.
    UserError = 1,
    /// A test, scenario or golden comparison ran and failed.
    #[allow(dead_code)] // Used from M2 on (`ferro scenario`, `ferro golden`).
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
}

impl Failure {
    /// A command-line mistake the user can fix.
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            exit: Exit::UserError,
            kind: "usage",
            message: message.into(),
        }
    }

    /// Something the user named (a scene, later a file) does not exist.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            exit: Exit::UserError,
            kind: "not_found",
            message: message.into(),
        }
    }

    /// An output file or directory cannot be written (e.g. a `--out` that is a file).
    pub fn io(message: impl Into<String>) -> Self {
        Self {
            exit: Exit::UserError,
            kind: "io",
            message: message.into(),
        }
    }

    /// A problem inside Ferro.
    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            exit: Exit::Internal,
            kind: "internal",
            message: message.into(),
        }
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

/// Reports a failure of `command` (`None` before a command is known) on stderr (human) or as
/// the JSON envelope on stdout, and returns its status.
pub fn report_failure(failure: &Failure, command: Option<&str>, json: bool) -> ExitCode {
    if json {
        let envelope = Envelope::<()> {
            ok: false,
            command,
            data: None,
            error: Some(ErrorBody {
                kind: failure.kind,
                exit_code: failure.exit as u8,
                message: &failure.message,
            }),
        };
        match serde_json::to_string(&envelope) {
            Ok(text) => {
                let _ = print_line(&text);
            }
            Err(err) => eprintln!("error: cannot serialize the failure: {err}"),
        }
    } else {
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
