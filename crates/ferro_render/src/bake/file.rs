//! The baked probe file `content/baked/<scene>.probes` (ADR-0191): a `FERRO-PROBES 1` line, a
//! RON header ended by a NUL byte, then the coefficients as little-endian `f32`.

use std::path::Path;

use ferro_core::{AssetPath, Diagnostic, Hash64};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::probes::{ProbeGrid, ProbeGridError};
use crate::ron_paths;

/// First line of a probe file: the format and its version.
pub const PROBE_FILE_MAGIC: &str = "FERRO-PROBES 1";
/// Extension of probe files.
pub const PROBE_FILE_EXTENSION: &str = "probes";
/// Bytes of one probe in the payload: 9 coefficients × RGB × 4.
const PROBE_BYTES: usize = 9 * 3 * 4;
/// Start of a Git LFS pointer file (a probe file that was never downloaded).
const LFS_POINTER: &[u8] = b"version https://git-lfs.github.com/spec/v1";

/// How a grid was baked: what `ferro validate` compares to tell a stale file (ADR-0191).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BakeRecord {
    /// [`super::input_hash`] of the scene and settings that were baked.
    pub input_hash: Hash64,
    /// Directions traced from every probe.
    pub samples_per_probe: u32,
    /// Reflections per path.
    pub bounces: u32,
    /// Seed of the probes' random numbers.
    pub seed: u64,
    /// Probes found inside geometry and filled from their neighbours.
    pub invalid_probes: u32,
}

/// A probe file: the grid and, when it comes from a bake, how it was baked.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeFile {
    /// The light probes.
    pub grid: ProbeGrid,
    /// How they were baked (`None` for grids made by hand or in tests).
    pub bake: Option<BakeRecord>,
}

/// The RON header of a probe file, between the first line and the NUL byte (ADR-0191): the
/// grid without its coefficients, the hash of the payload and how it was baked. Its JSON Schema
/// is the one `ferro schema probes` prints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProbeHeader {
    /// World position of the first probe ([`ProbeGrid::min`]).
    pub min: [f32; 3],
    /// World position of the last probe ([`ProbeGrid::max`]).
    pub max: [f32; 3],
    /// Probes along x, y and z ([`ProbeGrid::counts`]).
    pub counts: [u32; 3],
    /// XXH3-64 of the payload: 27 little-endian `f32` per probe.
    pub payload_hash: Hash64,
    /// How the grid was baked; absent in grids made by hand or in tests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bake: Option<BakeRecord>,
}

/// The conventional probe file of `scene` (ADR-0191): `scenes/range_a.ron` gives
/// `baked/range_a.probes`, `scenes/maps/b.ron` gives `baked/maps/b.probes`, and a scene outside
/// `scenes/` keeps its whole path (`levels/a.ron` gives `baked/levels/a.probes`).
pub fn probe_path(scene: &AssetPath) -> AssetPath {
    let path = scene.path();
    let inner = path.strip_prefix("scenes/").unwrap_or(path);
    let (folder, name) = match inner.rsplit_once('/') {
        Some((folder, name)) => (Some(folder), name),
        None => (None, inner),
    };
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let stem = if stem.is_empty() { name } else { stem };
    let text = match folder {
        Some(folder) => format!("baked/{folder}/{stem}.{PROBE_FILE_EXTENSION}"),
        None => format!("baked/{stem}.{PROBE_FILE_EXTENSION}"),
    };
    // Segments of a valid path, a fixed prefix and a non-empty stem: always a valid path.
    AssetPath::parse(&text).expect("a probe path built from a valid scene path")
}

fn invalid(file: &str, message: &str) -> Diagnostic {
    Diagnostic::error(message.to_owned()).in_file(file)
}

/// The diagnostic of a grid error, pointing at the header line of its field when it has one.
fn grid_diagnostic(err: ProbeGridError, file: &str, header: Option<&str>) -> Diagnostic {
    let mut diagnostic = invalid(file, "invalid light probe grid")
        .field(err.field.clone())
        .expected(err.expected)
        .found(err.found);
    let key: String = err
        .field
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if let Some((line, column)) = header.and_then(|text| ron_paths::locate(text, &key)) {
        // The header starts on the second line of the file.
        diagnostic = diagnostic.at(line + 1, column);
    }
    diagnostic
}

impl ProbeFile {
    /// A file for `grid` without a bake record.
    pub fn new(grid: ProbeGrid) -> Self {
        Self { grid, bake: None }
    }

    /// The bytes of the file; fails with the offending field if the grid is invalid.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Diagnostic> {
        self.grid
            .validate()
            .map_err(|err| grid_diagnostic(err, "<probe grid>", None))?;
        let payload: Vec<u8> = self
            .grid
            .coefficients
            .iter()
            .flat_map(|probe| probe.as_flattened().iter().flat_map(|c| c.to_le_bytes()))
            .collect();
        let header = ProbeHeader {
            min: self.grid.min,
            max: self.grid.max,
            counts: self.grid.counts,
            payload_hash: Hash64::of(&payload),
            bake: self.bake,
        };
        let text = ferro_core::to_ron(&header)?;
        let mut bytes = Vec::with_capacity(PROBE_FILE_MAGIC.len() + text.len() + 3 + payload.len());
        bytes.extend_from_slice(PROBE_FILE_MAGIC.as_bytes());
        bytes.push(b'\n');
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\n\0");
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    /// Parses the bytes of a probe file; `file` (its path inside the content folder) names it
    /// in the diagnostic, with the line and field of header errors.
    pub fn parse(bytes: &[u8], file: &str) -> Result<Self, Diagnostic> {
        if bytes.starts_with(LFS_POINTER) {
            return Err(invalid(file, "the probe file is a Git LFS pointer")
                .at(1, 1)
                .expected("the baked probes (run `git lfs pull`)")
                .found("a Git LFS pointer"));
        }
        let first_line_end = bytes.iter().position(|&b| b == b'\n');
        let first_line = &bytes[..first_line_end.unwrap_or(bytes.len().min(32))];
        if first_line != PROBE_FILE_MAGIC.as_bytes() {
            // At most 32 bytes of whatever the file starts with.
            let shown = &first_line[..first_line.len().min(32)];
            let found = String::from_utf8_lossy(shown).into_owned();
            let message = if found.starts_with("FERRO-PROBES ") {
                "unsupported probe file version"
            } else {
                "not a probe file"
            };
            return Err(invalid(file, message)
                .at(1, 1)
                .expected(format!("a first line `{PROBE_FILE_MAGIC}`"))
                .found(format!("`{}`", found.escape_debug())));
        }
        let header_start = first_line.len() + 1;
        let header_length = bytes
            .get(header_start..)
            .and_then(|rest| rest.iter().position(|&b| b == 0));
        let Some(header_length) = header_length else {
            return Err(invalid(file, "the probe file header does not end")
                .expected("a RON header ended by a NUL byte")
                .found("no NUL byte"));
        };
        let header_bytes = &bytes[header_start..header_start + header_length];
        let Ok(text) = std::str::from_utf8(header_bytes) else {
            return Err(invalid(file, "the probe file header is not UTF-8")
                .at(2, 1)
                .expected("a RON header in UTF-8")
                .found("other bytes"));
        };
        let header: ProbeHeader = ferro_core::from_ron(text, file).map_err(|mut diagnostic| {
            diagnostic.line = diagnostic.line.map(|line| line + 1);
            diagnostic
        })?;
        let payload_start = header_start + header_length + 1;
        let payload = &bytes[payload_start..];
        let probes = ProbeGrid::filled(header.min, header.max, header.counts, Default::default());
        probes
            .validate()
            .map_err(|err| grid_diagnostic(err, file, Some(text)))?;
        let expected = probes.coefficients.len() * PROBE_BYTES;
        if payload.len() != expected {
            return Err(invalid(file, "the probe file has the wrong size")
                .field("payload")
                .expected(format!(
                    "{expected} bytes after the header ({} probes of {PROBE_BYTES} bytes)",
                    probes.coefficients.len()
                ))
                .found(format!("{} bytes", payload.len())));
        }
        let hash = Hash64::of(payload);
        if hash != header.payload_hash {
            let mut diagnostic = invalid(file, "the probe file is damaged")
                .field("payload_hash")
                .expected(format!("the hash of the payload, {hash}"))
                .found(header.payload_hash.to_string());
            if let Some((line, column)) = ron_paths::locate(text, "payload_hash") {
                diagnostic = diagnostic.at(line + 1, column);
            }
            return Err(diagnostic);
        }
        let values: Vec<f32> = payload
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        let coefficients = values
            .as_chunks::<27>()
            .0
            .iter()
            .map(|probe| {
                std::array::from_fn(|k| [probe[3 * k], probe[3 * k + 1], probe[3 * k + 2]])
            })
            .collect();
        let grid = ProbeGrid {
            coefficients,
            ..probes
        };
        grid.validate().map_err(|err| {
            let at = err
                .field
                .strip_prefix("coefficients[")
                .and_then(|rest| rest.split(']').next())
                .and_then(|probe| probe.parse::<usize>().ok())
                .map(|probe| payload_start + probe * PROBE_BYTES);
            let diagnostic = grid_diagnostic(err, file, None);
            match at {
                Some(offset) => Diagnostic {
                    message: format!("{} (probe at byte {offset})", diagnostic.message),
                    ..diagnostic
                },
                None => diagnostic,
            }
        })?;
        Ok(Self {
            grid,
            bake: header.bake,
        })
    }

    /// Reads and parses the probe file at `path`; `file` names it in the diagnostic.
    pub fn read(path: &Path, file: &str) -> Result<Self, Diagnostic> {
        let bytes = std::fs::read(path)
            .map_err(|err| invalid(file, &format!("cannot read the probe file: {err}")))?;
        Self::parse(&bytes, file)
    }

    /// Writes the file at `path`, creating its folder. The bytes go to a hidden file next to it
    /// (`.<name>.tmp`, which content watchers ignore) that is then renamed (ADR-0192): a game
    /// that reloads the probes while they are baked never reads half a file.
    pub fn write(&self, path: &Path) -> Result<(), Diagnostic> {
        let file = path.display().to_string();
        let bytes = self.to_bytes().map_err(|d| Diagnostic {
            file: Some(file.clone()),
            ..d
        })?;
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        if let Some(folder) = folder {
            std::fs::create_dir_all(folder).map_err(|err| {
                invalid(
                    &file,
                    &format!("cannot create the folder of the probe file: {err}"),
                )
            })?;
        }
        let name = path.file_name().map_or_else(
            || PROBE_FILE_EXTENSION.into(),
            |name| name.to_string_lossy(),
        );
        let temporary = folder.map_or_else(
            || Path::new(&format!(".{name}.tmp")).to_path_buf(),
            |folder| folder.join(format!(".{name}.tmp")),
        );
        let written = std::fs::write(&temporary, bytes)
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(|err| invalid(&file, &format!("cannot write the probe file: {err}")));
        if written.is_err() {
            // Nothing useful is left in the temporary file; it may not even exist.
            let _ = std::fs::remove_file(&temporary);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{AssetPath, Hash64};

    use super::{BakeRecord, PROBE_FILE_MAGIC, ProbeFile, probe_path};
    use crate::probes::ProbeGrid;
    use crate::sh;

    fn grid() -> ProbeGrid {
        let mut grid = ProbeGrid::filled(
            [-1.0, 0.25, -2.0],
            [1.0, 2.25, 2.0],
            [3, 2, 2],
            sh::uniform([0.5, 0.25, 0.125]),
        );
        for (index, probe) in grid.coefficients.iter_mut().enumerate() {
            probe[4][1] = index as f32 * 0.1 - 0.3;
            probe[8][2] = -1.0e-7 * index as f32;
        }
        grid
    }

    fn baked() -> ProbeFile {
        ProbeFile {
            grid: grid(),
            bake: Some(BakeRecord {
                input_hash: Hash64(0x0123_4567_89ab_cdef),
                samples_per_probe: 256,
                bounces: 3,
                seed: u64::MAX,
                invalid_probes: 2,
            }),
        }
    }

    #[test]
    fn files_round_trip_bit_for_bit() {
        for file in [baked(), ProbeFile::new(grid())] {
            let bytes = file.to_bytes().expect("valid grid");
            assert!(bytes.starts_with(b"FERRO-PROBES 1\nProbeHeader(\n"));
            let back = ProbeFile::parse(&bytes, "baked/test.probes").expect("parse");
            assert_eq!(back, file);
            assert_eq!(
                back.to_bytes().expect("again"),
                bytes,
                "byte-identical rewrite"
            );
            let payload = 12 * 108;
            let nul = bytes.len() - payload - 1;
            assert_eq!(bytes[nul], 0, "a NUL byte ends the header");
            let header = std::str::from_utf8(&bytes[..nul]).expect("text header");
            assert!(!header.contains('\r'), "LF only");
        }
        let header =
            String::from_utf8_lossy(&baked().to_bytes().expect("bytes")[..400]).into_owned();
        assert!(header.contains("payload_hash: \""), "{header}");
        assert!(header.contains("bake: BakeRecord("), "{header}");
        assert!(header.contains("seed: 18446744073709551615"), "{header}");
    }

    #[test]
    fn the_format_is_pinned() {
        // The bytes of a small file are part of the format (ADR-0191): any change to the
        // layout, the header or the float encoding shows up here.
        let bytes = baked().to_bytes().expect("bytes");
        // First line, RON header, LF and NUL, 12 probes of 108 bytes.
        assert_eq!(bytes.len(), 15 + 315 + 2 + 12 * 108);
        assert_eq!(Hash64::of(&bytes), Hash64(0x50a3_c3c4_4eec_3bc7));
    }

    fn diagnostic(bytes: &[u8]) -> ferro_core::Diagnostic {
        ProbeFile::parse(bytes, "baked/range_a.probes").expect_err("invalid file")
    }

    #[test]
    fn broken_files_report_where_and_what() {
        let good = baked().to_bytes().expect("bytes");
        let lfs = b"version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 1234\n";
        let d = diagnostic(lfs);
        assert!(
            d.expected.as_deref().unwrap_or("").contains("git lfs pull"),
            "{d}"
        );
        assert_eq!(d.file.as_deref(), Some("baked/range_a.probes"));

        let d = diagnostic(b"P3\n1 1\n255\n");
        assert_eq!(d.message, "not a probe file");
        assert_eq!(d.line, Some(1));
        let mut long = vec![b'x'; 5000];
        long.push(b'\n');
        let d = diagnostic(&long);
        assert_eq!(
            d.found.as_deref(),
            Some(format!("`{}`", "x".repeat(32)).as_str())
        );
        let mut newer = good.clone();
        newer[13] = b'2';
        let d = diagnostic(&newer);
        assert_eq!(d.message, "unsupported probe file version");
        assert!(d.to_string().contains(PROBE_FILE_MAGIC), "{d}");

        let no_nul: Vec<u8> = good.iter().copied().take_while(|&b| b != 0).collect();
        assert_eq!(
            diagnostic(&no_nul).expected.as_deref(),
            Some("a RON header ended by a NUL byte")
        );

        let text = String::from_utf8_lossy(&good).into_owned();
        let typo = text.replacen("counts:", "cuonts:", 1).into_bytes();
        let d = diagnostic(&typo);
        assert_eq!(d.field.as_deref(), Some("ProbeHeader.cuonts"), "{d}");
        assert_eq!(
            d.line,
            Some(5),
            "the line in the file, after the first line: {d}"
        );

        let zero = text
            .replacen("counts: (3, 2, 2)", "counts: (3, 0, 2)", 1)
            .into_bytes();
        let d = diagnostic(&zero);
        assert_eq!(d.field.as_deref(), Some("counts[1]"), "{d}");
        assert_eq!(d.line, Some(5), "{d}");

        let mut short = good.clone();
        short.truncate(good.len() - 5);
        let d = diagnostic(&short);
        assert_eq!(d.field.as_deref(), Some("payload"), "{d}");
        assert!(
            d.found.as_deref().unwrap_or("").starts_with("1291 bytes"),
            "{d}"
        );

        let mut damaged = good.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 0x40;
        let d = diagnostic(&damaged);
        assert_eq!(d.field.as_deref(), Some("payload_hash"), "{d}");
        assert!(d.line.is_some(), "{d}");
    }

    #[test]
    fn non_finite_coefficients_are_found_in_the_payload() {
        let file = baked();
        let mut bytes = file.to_bytes().expect("bytes");
        let payload_start = bytes.len() - 12 * 108;
        // Probe 5, coefficient 2, green: a NaN, with a matching hash so only the value is wrong.
        let at = payload_start + 5 * 108 + (2 * 3 + 1) * 4;
        bytes[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        let payload_hash = Hash64::of(&bytes[payload_start..]);
        let text = String::from_utf8_lossy(&bytes[..payload_start]).into_owned();
        let old_hash = Hash64::of(&file.to_bytes().expect("bytes")[payload_start..]);
        let fixed = text.replacen(&old_hash.to_string(), &payload_hash.to_string(), 1);
        let mut patched = fixed.into_bytes();
        patched.extend_from_slice(&bytes[payload_start..]);
        let d = diagnostic(&patched);
        assert_eq!(d.field.as_deref(), Some("coefficients[5][2]"), "{d}");
        assert!(
            d.message
                .contains(&format!("byte {}", payload_start + 5 * 108)),
            "{d}"
        );
        // The writer refuses such a grid in the first place.
        let mut broken = file.clone();
        broken.grid.coefficients[5][2][1] = f32::INFINITY;
        assert_eq!(
            broken.to_bytes().expect_err("not finite").field.as_deref(),
            Some("coefficients[5][2]")
        );
    }

    #[test]
    fn files_are_written_and_read_from_disk() {
        let folder = tempfile::tempdir().expect("temp dir");
        let path = folder.path().join("baked").join("maps").join("a.probes");
        ProbeFile::new(grid()).write(&path).expect("write");
        // A second bake replaces the file, through a hidden temporary file that is gone after.
        baked().write(&path).expect("write again");
        let back = ProbeFile::read(&path, "baked/maps/a.probes").expect("read");
        assert_eq!(back, baked());
        let left: Vec<String> = std::fs::read_dir(path.parent().expect("folder"))
            .expect("listing")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(left, ["a.probes"], "no temporary file is left");
        let missing = ProbeFile::read(&folder.path().join("none.probes"), "baked/none.probes");
        let d = missing.expect_err("no file");
        assert_eq!(d.file.as_deref(), Some("baked/none.probes"));
        // A folder in the way is an error naming the file, and leaves nothing behind.
        let blocked = folder.path().join("blocked.probes");
        std::fs::create_dir_all(blocked.join("inside")).expect("a folder");
        let d = baked().write(&blocked).expect_err("a folder is in the way");
        assert!(d.message.starts_with("cannot write the probe file"), "{d}");
        assert!(!folder.path().join(".blocked.probes.tmp").exists());
    }

    #[test]
    fn the_header_has_a_json_schema() {
        let schema = schemars::schema_for!(super::ProbeHeader);
        let value = schema.as_value();
        assert_eq!(value["title"], "ProbeHeader");
        let properties = value["properties"].as_object().expect("properties");
        let mut names: Vec<&str> = properties.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["bake", "counts", "max", "min", "payload_hash"]);
    }

    #[test]
    fn probe_paths_follow_the_scene_paths() {
        let path = |scene: &str| probe_path(&AssetPath::parse(scene).expect("path")).to_string();
        assert_eq!(path("scenes/range_a.ron"), "baked/range_a.probes");
        assert_eq!(path("scenes/maps/b.ron"), "baked/maps/b.probes");
        assert_eq!(path("levels/a.ron"), "baked/levels/a.probes");
        assert_eq!(path("scenes/plain"), "baked/plain.probes");
        assert_eq!(path("scenes/range_a.ron#main"), "baked/range_a.probes");
    }
}
