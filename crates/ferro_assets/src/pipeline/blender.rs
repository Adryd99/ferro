//! Blender headless (ADR-0032): finding the executable and running the pipeline scripts of
//! `tools/blender/`, which are compiled into this crate so the script always matches the code
//! that calls it. Jobs and results travel as JSON files.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

/// Environment variable naming the Blender executable.
pub const BLENDER_ENV: &str = "FERRO_BLENDER";

/// Where Blender is looked for when neither `FERRO_BLENDER` nor `PATH` has it.
pub const DEFAULT_BLENDER: &str = if cfg!(windows) {
    r"C:\Program Files\Blender Foundation\Blender 5.2\blender.exe"
} else {
    "/usr/bin/blender"
};

/// Oldest Blender major version the scripts are written for.
pub const MIN_MAJOR_VERSION: u32 = 5;

/// A pipeline script of `tools/blender/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// `clean.py`: cleanup and decimation.
    Clean,
    /// `bake.py`: normal and AO bake.
    Bake,
}

impl Script {
    /// The file name in `tools/blender/`.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Clean => "clean.py",
            Self::Bake => "bake.py",
        }
    }

    /// The script's source, as compiled into this crate.
    pub fn source(self) -> &'static str {
        match self {
            Self::Clean => include_str!("../../../../tools/blender/clean.py"),
            Self::Bake => include_str!("../../../../tools/blender/bake.py"),
        }
    }
}

/// Why Blender cannot be found or a script failed.
#[derive(Debug, Error)]
pub enum BlenderError {
    /// No Blender executable was found.
    #[error(
        "Blender not found (looked in {}); install Blender {MIN_MAJOR_VERSION}.x or set \
         {BLENDER_ENV} to its executable",
        .searched.join(", ")
    )]
    NotFound {
        /// The places looked in, in order.
        searched: Vec<String>,
    },
    /// The executable does not run or does not report a version.
    #[error("`{}` does not run as Blender: {reason}", .executable.display())]
    NotBlender {
        /// The executable.
        executable: PathBuf,
        /// What went wrong.
        reason: String,
    },
    /// Blender is older than the scripts need.
    #[error(
        "{version} is too old; the pipeline scripts need Blender {MIN_MAJOR_VERSION}.x or newer"
    )]
    TooOld {
        /// The version found.
        version: String,
    },
    /// A script exited with an error.
    #[error(
        "Blender script `{script}` failed ({status}); job `{}`; last output:\n{output}",
        .job.display()
    )]
    Failed {
        /// The script's file name.
        script: &'static str,
        /// The exit status.
        status: String,
        /// The job file, to rerun the step by hand.
        job: PathBuf,
        /// The end of Blender's output.
        output: String,
    },
    /// A job or result file could not be written or read.
    #[error("Blender job file `{}`: {reason}", .path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        reason: String,
    },
}

/// A Blender installation that runs the pipeline scripts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blender {
    executable: PathBuf,
    version: String,
}

impl Blender {
    /// Finds Blender: `FERRO_BLENDER`, then `blender` on `PATH`, then [`DEFAULT_BLENDER`].
    pub fn locate() -> Result<Self, BlenderError> {
        let env = std::env::var_os(BLENDER_ENV).filter(|value| !value.is_empty());
        if let Some(explicit) = &env {
            // An explicit choice that does not exist is a mistake, not a reason to look elsewhere.
            let explicit = PathBuf::from(explicit);
            if !explicit.is_file() {
                return Err(BlenderError::NotBlender {
                    reason: format!("{BLENDER_ENV} names a file that does not exist"),
                    executable: explicit,
                });
            }
            return Self::at(explicit);
        }
        let env_note = format!("{BLENDER_ENV} (not set)");
        for candidate in candidates(env, std::env::var_os("PATH")) {
            if candidate.is_file() {
                return Self::at(candidate);
            }
        }
        Err(BlenderError::NotFound {
            searched: vec![
                env_note,
                "`blender` on PATH".to_owned(),
                DEFAULT_BLENDER.to_owned(),
            ],
        })
    }

    /// The Blender at `executable`, after checking its version.
    pub fn at(executable: impl Into<PathBuf>) -> Result<Self, BlenderError> {
        let executable = executable.into();
        let output = Command::new(&executable)
            .arg("--version")
            .output()
            .map_err(|error| BlenderError::NotBlender {
                executable: executable.clone(),
                reason: error.to_string(),
            })?;
        let text = String::from_utf8_lossy(&output.stdout);
        let version = parse_version(&text).ok_or_else(|| BlenderError::NotBlender {
            executable: executable.clone(),
            reason: format!("unexpected `--version` output: {}", text.trim()),
        })?;
        if major(&version).is_none_or(|major| major < MIN_MAJOR_VERSION) {
            return Err(BlenderError::TooOld { version });
        }
        Ok(Self {
            executable,
            version,
        })
    }

    /// The executable.
    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// The version line, e.g. `Blender 5.2.1 LTS`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Runs `script` in `work` with `job`, optionally opening `blend` first, and parses its
    /// result. The script, job and result files stay in `work` for inspection.
    pub fn run<J: Serialize, R: DeserializeOwned>(
        &self,
        script: Script,
        blend: Option<&Path>,
        job: &J,
        work: &Path,
    ) -> Result<R, BlenderError> {
        let stem = script.file_name().trim_end_matches(".py");
        let script_path = work.join(script.file_name());
        let job_path = work.join(format!("{stem}_job.json"));
        let result_path = work.join(format!("{stem}_result.json"));
        write(&script_path, script.source().as_bytes())?;
        let job_text = serde_json::to_vec_pretty(job).map_err(|error| BlenderError::Io {
            path: job_path.clone(),
            reason: error.to_string(),
        })?;
        write(&job_path, &job_text)?;
        let _ = fs::remove_file(&result_path);

        let mut command = Command::new(&self.executable);
        command.args([
            "-b",
            "--factory-startup",
            "-noaudio",
            "--python-exit-code",
            "1",
        ]);
        if let Some(blend) = blend {
            command.arg(blend);
        }
        command
            .arg("-P")
            .arg(&script_path)
            .arg("--")
            .arg(&job_path)
            .arg(&result_path);
        let output = command.output().map_err(|error| BlenderError::NotBlender {
            executable: self.executable.clone(),
            reason: error.to_string(),
        })?;
        let log = [output.stdout.as_slice(), b"\n", output.stderr.as_slice()].concat();
        write(&work.join(format!("{stem}.log")), &log)?;
        if !output.status.success() || !result_path.is_file() {
            return Err(BlenderError::Failed {
                script: script.file_name(),
                status: output.status.to_string(),
                job: job_path,
                output: tail(&String::from_utf8_lossy(&log), 25),
            });
        }
        let result = fs::read(&result_path).map_err(|error| BlenderError::Io {
            path: result_path.clone(),
            reason: error.to_string(),
        })?;
        serde_json::from_slice(&result).map_err(|error| BlenderError::Io {
            path: result_path,
            reason: format!("unexpected result: {error}"),
        })
    }
}

/// The executables to try, in order: `FERRO_BLENDER`, `blender` in each `PATH` folder, then
/// the default install.
fn candidates(env: Option<OsString>, path: Option<OsString>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(explicit) = env.filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(explicit));
    }
    let name = if cfg!(windows) {
        "blender.exe"
    } else {
        "blender"
    };
    if let Some(path) = path {
        candidates.extend(std::env::split_paths(&path).map(|dir| dir.join(name)));
    }
    candidates.push(PathBuf::from(DEFAULT_BLENDER));
    candidates
}

/// The first line that starts with `Blender `, trimmed.
fn parse_version(output: &str) -> Option<String> {
    output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Blender ") && line.len() > "Blender ".len())
        .map(str::to_owned)
}

/// The major version of `Blender 5.2.1 LTS`.
fn major(version: &str) -> Option<u32> {
    version
        .strip_prefix("Blender ")?
        .split(['.', ' '])
        .next()?
        .parse()
        .ok()
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), BlenderError> {
    fs::write(path, bytes).map_err(|error| BlenderError::Io {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })
}

/// The last `lines` lines of `text`.
fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::{BlenderError, DEFAULT_BLENDER, Script, candidates, major, parse_version, tail};

    #[test]
    fn search_order_is_env_path_default() {
        let path = std::env::join_paths([PathBuf::from("a"), PathBuf::from("b")]).expect("join");
        let found = candidates(Some(OsString::from("custom/blender")), Some(path));
        let name = if cfg!(windows) {
            "blender.exe"
        } else {
            "blender"
        };
        assert_eq!(
            found,
            [
                PathBuf::from("custom/blender"),
                PathBuf::from("a").join(name),
                PathBuf::from("b").join(name),
                PathBuf::from(DEFAULT_BLENDER),
            ]
        );
        assert_eq!(
            candidates(Some(OsString::new()), None),
            [PathBuf::from(DEFAULT_BLENDER)],
            "an empty variable is ignored"
        );
    }

    #[test]
    fn versions_parse_from_the_banner() {
        let banner = "Blender 5.2.1 LTS\n\tbuild date: 2026-08-25\n";
        let version = parse_version(banner).expect("version");
        assert_eq!(version, "Blender 5.2.1 LTS");
        assert_eq!(major(&version), Some(5));
        assert_eq!(major("Blender 4.5.3"), Some(4));
        assert_eq!(parse_version("Python 3.13"), None);
        assert_eq!(major("Blender x"), None);
    }

    #[test]
    fn scripts_are_compiled_in() {
        for script in [Script::Clean, Script::Bake] {
            let source = script.source();
            assert!(source.contains("import bpy"), "{}", script.file_name());
            assert!(source.contains("def main():"), "{}", script.file_name());
        }
    }

    #[test]
    fn errors_say_how_to_fix_them() {
        let error = BlenderError::NotFound {
            searched: vec!["x".to_owned()],
        };
        assert!(error.to_string().contains("FERRO_BLENDER"), "{error}");
        assert_eq!(tail("a\n\nb\nc\n", 2), "b\nc");
    }
}
