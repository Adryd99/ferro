//! `live.json` (ADR-0210): where a live game listens and its token, in the output folder of the
//! run, written whole when the server starts and removed when it stops.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::live::protocol::PROTOCOL_VERSION;

/// Name of the file in the output folder of the run.
pub const LIVE_JSON: &str = "live.json";

/// The content of `live.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveInfo {
    /// Version of the protocol the game speaks.
    pub protocol: u32,
    /// `127.0.0.1:<port>`.
    pub address: String,
    /// The port.
    pub port: u16,
    /// The token every request carries in `params.token`.
    pub token: String,
    /// The game's process.
    pub pid: u32,
    /// The game (`--game`).
    pub game: String,
    /// The scene the game started with (`ferro run <scene>`). The file is not written again:
    /// after `Play` on the game's start menu builds another scene (`start.scene`, ADR-0176),
    /// `handshake` gives the scene played now.
    pub scene: String,
}

/// Why `live.json` cannot be used.
#[derive(Debug, Error)]
pub enum InfoError {
    /// No live game wrote the file in this folder.
    #[error(
        "no live game in `{}`: start one with `ferro run <scene> --live` (the same `--out`)",
        folder.display()
    )]
    Missing {
        /// The output folder.
        folder: PathBuf,
    },
    /// The file cannot be read.
    #[error("cannot read `{}`: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the system said.
        source: io::Error,
    },
    /// The file is not a `live.json`.
    #[error("`{}` is not the live.json of a game: {message}", path.display())]
    Invalid {
        /// The file.
        path: PathBuf,
        /// What does not parse.
        message: String,
    },
    /// The game speaks another version of the protocol.
    #[error(
        "the game of `{}` speaks the live protocol {found}, this ferro speaks {PROTOCOL_VERSION}: \
         use the same build for the game and the command",
        path.display()
    )]
    Protocol {
        /// The file.
        path: PathBuf,
        /// The version of the file.
        found: u32,
    },
}

impl LiveInfo {
    /// The path of `live.json` in the output folder `folder`.
    pub fn path(folder: &Path) -> PathBuf {
        folder.join(LIVE_JSON)
    }

    /// Reads the `live.json` of the output folder `folder`.
    ///
    /// # Errors
    ///
    /// A missing, unreadable or invalid file, or one of another protocol version.
    pub fn read(folder: &Path) -> Result<Self, InfoError> {
        let path = Self::path(folder);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(InfoError::Missing {
                    folder: folder.to_path_buf(),
                });
            }
            Err(source) => return Err(InfoError::Read { path, source }),
        };
        let info: Self = serde_json::from_str(&text).map_err(|error| InfoError::Invalid {
            path: path.clone(),
            message: error.to_string(),
        })?;
        if info.protocol != PROTOCOL_VERSION {
            return Err(InfoError::Protocol {
                path,
                found: info.protocol,
            });
        }
        Ok(info)
    }

    /// Writes the file into `folder` whole: a temporary file renamed over it, so a reader never
    /// sees half of it; only its owner can read it on Unix.
    pub(crate) fn write(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        let temporary = folder.join(format!(".{LIVE_JSON}.{}", self.pid));
        let mut text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        text.push('\n');
        fs::write(&temporary, text)?;
        owner_only(&temporary)?;
        fs::rename(&temporary, Self::path(folder))
    }

    /// Removes the file of `folder` if it is still this server's (another game may have
    /// started in the same folder since).
    pub(crate) fn remove(&self, folder: &Path) {
        let path = Self::path(folder);
        let ours = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Self>(&text).ok())
            .is_some_and(|written| written.token == self.token);
        if ours && let Err(error) = fs::remove_file(&path) {
            tracing::warn!("cannot remove `{}`: {error}", path.display());
        }
    }
}

/// Lets only the owner read and write `path` (Unix; elsewhere the folder's rights apply).
#[cfg(unix)]
fn owner_only(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

/// Lets only the owner read and write `path` (Unix; elsewhere the folder's rights apply).
#[cfg(not(unix))]
fn owner_only(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{InfoError, LiveInfo, PROTOCOL_VERSION};

    fn info() -> LiveInfo {
        LiveInfo {
            protocol: PROTOCOL_VERSION,
            address: "127.0.0.1:4000".to_owned(),
            port: 4000,
            token: "0123456789abcdef0123456789abcdef".to_owned(),
            pid: 7,
            game: "demo".to_owned(),
            scene: "scenes/a.ron".to_owned(),
        }
    }

    #[test]
    fn the_file_round_trips_and_is_removed_only_by_its_server() {
        let dir = tempfile::tempdir().expect("folder");
        let folder = dir.path().join("out");
        assert!(matches!(
            LiveInfo::read(&folder),
            Err(InfoError::Missing { .. })
        ));
        let written = info();
        written.write(&folder).expect("write");
        assert_eq!(LiveInfo::read(&folder).expect("read"), written);
        let other = LiveInfo {
            token: "ffffffffffffffffffffffffffffffff".to_owned(),
            ..info()
        };
        other.remove(&folder);
        assert!(
            LiveInfo::path(&folder).exists(),
            "not the other server's file"
        );
        written.remove(&folder);
        assert!(!LiveInfo::path(&folder).exists());
    }

    #[test]
    fn another_protocol_or_another_file_is_refused() {
        let dir = tempfile::tempdir().expect("folder");
        LiveInfo {
            protocol: PROTOCOL_VERSION + 1,
            ..info()
        }
        .write(dir.path())
        .expect("write");
        let error = LiveInfo::read(dir.path()).expect_err("another protocol");
        assert!(
            matches!(error, InfoError::Protocol { found, .. } if found == PROTOCOL_VERSION + 1),
            "{error}"
        );
        std::fs::write(LiveInfo::path(dir.path()), "{}").expect("write");
        assert!(matches!(
            LiveInfo::read(dir.path()),
            Err(InfoError::Invalid { .. })
        ));
    }
}
