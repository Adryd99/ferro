//! The files of a run in the output directory (design §9, ADR-0014): `events.jsonl`,
//! `hashes.jsonl`, `metrics.jsonl` and `run.json`. The line types are public so that tools
//! and the test kit read the files with the same definitions.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};

use ferro_core::{Hash64, Tick};
use ferro_ecs::{Entity, EventRecord};
use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::app::TickProfile;
use crate::headless::RunReport;
use crate::schedule::SystemInfo;

/// Name of the run summary file.
pub const RUN_JSON: &str = "run.json";
/// Name of the event log.
pub const EVENTS_JSONL: &str = "events.jsonl";
/// Name of the per-tick metrics file.
pub const METRICS_JSONL: &str = "metrics.jsonl";
/// Name of the state hash file.
pub const HASHES_JSONL: &str = "hashes.jsonl";

/// One line of `events.jsonl`: a logged event with the tick it was sent in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventLine {
    /// Tick the event was sent in.
    pub tick: Tick,
    /// World-wide send order, increasing through the whole file.
    pub seq: u64,
    /// Event name (`Spawned`, `Hit`, ...).
    pub kind: String,
    /// The entity the event is about, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<Entity>,
    /// Name of that entity when the event was sent, if it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The event as JSON.
    pub data: Value,
}

impl EventLine {
    /// The line of `record`, sent during `tick`.
    pub fn new(tick: Tick, record: EventRecord) -> Self {
        Self {
            tick,
            seq: record.seq,
            kind: record.kind.to_owned(),
            entity: record.entity,
            name: record.name,
            data: record.data,
        }
    }
}

/// One line of `hashes.jsonl`: the hash of the state at tick `tick` (after the tick).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TickHash {
    /// The tick.
    pub tick: Tick,
    /// State hash after that tick.
    pub hash: Hash64,
}

/// One line of `metrics.jsonl`: real time spent by one tick (nanoseconds) and counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MetricsLine {
    /// The tick.
    pub tick: Tick,
    /// Duration of the tick (systems and commands).
    pub tick_ns: u64,
    /// Duration of the state hash, on the ticks where it was computed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash_ns: Option<u64>,
    /// Live entities after the tick.
    pub entities: u64,
    /// Logged events of the tick.
    pub events: u64,
    /// Duration of each system that ran, in execution order.
    #[schemars(with = "std::collections::BTreeMap<String, u64>")]
    pub systems: IndexMap<String, u64>,
}

impl MetricsLine {
    /// The metrics of one tick from its profile; `systems` lists the schedule entries in the
    /// order of `profile.systems`.
    pub fn new(
        tick: Tick,
        profile: &TickProfile,
        systems: &[SystemInfo],
        hash_ns: Option<u64>,
        entities: u64,
        events: u64,
    ) -> Self {
        let systems = systems
            .iter()
            .zip(&profile.systems)
            .filter_map(|(info, time)| time.map(|time| (info.name.clone(), nanos(time))))
            .collect();
        Self {
            tick,
            tick_ns: nanos(profile.total),
            hash_ns,
            entities,
            events,
            systems,
        }
    }
}

/// A duration in whole nanoseconds (saturating).
pub(crate) fn nanos(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// A run output file that cannot be created or written.
#[derive(Debug, Error)]
pub enum OutputError {
    /// The output directory cannot be created.
    #[error("cannot create the output directory `{}`: {source}", path.display())]
    CreateDir {
        /// The directory.
        path: PathBuf,
        /// The I/O error.
        source: io::Error,
    },
    /// A file cannot be created or written.
    #[error("cannot write `{}`: {source}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// The I/O error.
        source: io::Error,
    },
}

/// A JSON Lines file being written.
struct Lines {
    path: PathBuf,
    out: BufWriter<File>,
}

impl Lines {
    fn create(dir: &Path, name: &str) -> Result<Self, OutputError> {
        let path = dir.join(name);
        let file = File::create(&path).map_err(|source| OutputError::Write {
            path: path.clone(),
            source,
        })?;
        Ok(Self {
            path,
            out: BufWriter::new(file),
        })
    }

    fn write<T: Serialize>(&mut self, line: &T) -> Result<(), OutputError> {
        serde_json::to_writer(&mut self.out, line)
            .map_err(io::Error::from)
            .and_then(|()| self.out.write_all(b"\n"))
            .map_err(|source| OutputError::Write {
                path: self.path.clone(),
                source,
            })
    }

    fn finish(mut self) -> Result<(), OutputError> {
        self.out.flush().map_err(|source| OutputError::Write {
            path: self.path,
            source,
        })
    }
}

/// The output directory of a run, with its JSON Lines files open.
pub(crate) struct RunFiles {
    dir: PathBuf,
    events: Lines,
    hashes: Lines,
    metrics: Lines,
}

impl RunFiles {
    /// The files every run writes, in the order listed in `run.json`.
    pub(crate) const NAMES: [&'static str; 4] =
        [EVENTS_JSONL, HASHES_JSONL, METRICS_JSONL, RUN_JSON];

    /// Creates `dir` if needed and truncates the files of a previous run.
    pub(crate) fn create(dir: &Path) -> Result<Self, OutputError> {
        fs::create_dir_all(dir).map_err(|source| OutputError::CreateDir {
            path: dir.to_path_buf(),
            source,
        })?;
        Ok(Self {
            dir: dir.to_path_buf(),
            events: Lines::create(dir, EVENTS_JSONL)?,
            hashes: Lines::create(dir, HASHES_JSONL)?,
            metrics: Lines::create(dir, METRICS_JSONL)?,
        })
    }

    /// Appends a line to `events.jsonl`.
    pub(crate) fn event(&mut self, line: &EventLine) -> Result<(), OutputError> {
        self.events.write(line)
    }

    /// Appends a line to `hashes.jsonl`.
    pub(crate) fn hash(&mut self, line: &TickHash) -> Result<(), OutputError> {
        self.hashes.write(line)
    }

    /// Appends a line to `metrics.jsonl`.
    pub(crate) fn metrics(&mut self, line: &MetricsLine) -> Result<(), OutputError> {
        self.metrics.write(line)
    }

    /// Flushes the JSON Lines files and writes `run.json`.
    pub(crate) fn finish(self, report: &RunReport) -> Result<(), OutputError> {
        self.events.finish()?;
        self.hashes.finish()?;
        self.metrics.finish()?;
        let path = self.dir.join(RUN_JSON);
        let mut text = serde_json::to_string_pretty(report).map_err(|err| OutputError::Write {
            path: path.clone(),
            source: io::Error::from(err),
        })?;
        text.push('\n');
        fs::write(&path, text).map_err(|source| OutputError::Write { path, source })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ferro_core::{Hash64, Tick};
    use ferro_ecs::{Entity, EventRecord};
    use serde_json::json;

    use super::{EventLine, MetricsLine, TickHash};
    use crate::app::TickProfile;
    use crate::phase::Phase;
    use crate::schedule::SystemInfo;

    #[test]
    fn event_lines_put_the_tick_first_and_skip_missing_entities() {
        let record = EventRecord {
            seq: 7,
            kind: "Hit",
            entity: Some(Entity::from_raw(3, 1)),
            name: Some("bot_1".to_owned()),
            data: json!({"amount": 5}),
        };
        let line = EventLine::new(Tick(12), record);
        assert_eq!(
            serde_json::to_string(&line).expect("json"),
            r#"{"tick":12,"seq":7,"kind":"Hit","entity":"3v1","name":"bot_1","data":{"amount":5}}"#
        );
        let bare = EventLine {
            entity: None,
            name: None,
            ..line.clone()
        };
        let text = serde_json::to_string(&bare).expect("json");
        assert_eq!(
            text,
            r#"{"tick":12,"seq":7,"kind":"Hit","data":{"amount":5}}"#
        );
        let back: EventLine = serde_json::from_str(&text).expect("parse");
        assert_eq!(back, bare);
    }

    #[test]
    fn hash_and_metrics_lines() {
        let hash = TickHash {
            tick: Tick(99),
            hash: Hash64(0xab),
        };
        assert_eq!(
            serde_json::to_string(&hash).expect("json"),
            r#"{"tick":99,"hash":"00000000000000ab"}"#
        );
        let systems = [
            SystemInfo {
                phase: Phase::Gameplay,
                name: "zeta".to_owned(),
            },
            SystemInfo {
                phase: Phase::Commands,
                name: "apply_commands".to_owned(),
            },
            SystemInfo {
                phase: Phase::Extract,
                name: "draw".to_owned(),
            },
        ];
        let profile = TickProfile {
            systems: vec![
                Some(Duration::from_nanos(1500)),
                Some(Duration::from_nanos(200)),
                None,
            ],
            total: Duration::from_micros(2),
        };
        let line = MetricsLine::new(Tick(4), &profile, &systems, None, 10, 3);
        // Systems keep the execution order (not sorted) and skip those that did not run.
        assert_eq!(
            serde_json::to_string(&line).expect("json"),
            r#"{"tick":4,"tick_ns":2000,"entities":10,"events":3,"systems":{"zeta":1500,"apply_commands":200}}"#
        );
    }
}
