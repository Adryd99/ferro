//! The files of a run in the output directory (design §9, ADR-0014, ADR-0099): `events.jsonl`,
//! `hashes.jsonl`, `metrics.jsonl`, `run.json` and `snapshot.json` (the state at the end). The
//! line types are public so that tools and the test kit read the files with the same
//! definitions.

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
/// Name of the snapshot of the state at the end of the run (the format of `ferro inspect`).
pub const SNAPSHOT_JSON: &str = "snapshot.json";

/// One line of `events.jsonl` (ADR-0014): a logged event with its tick.
///
/// `entity` and `by` hold entity **names**, the stable references of scene files and
/// scenarios (ADR-0072 matches `Event(kind, entity, by)` against them); `entity_id` and
/// `by_id` hold the handles, also for entities without a name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventLine {
    /// Tick the event belongs to: the one it was sent in, or for an event sent between two
    /// ticks (startup functions, tools) the next one.
    pub tick: Tick,
    /// Order of the world's events: non-decreasing through the file and unique for the world's
    /// events; a sound line carries the number of world events sent before it, so it shares
    /// its `seq` with the next world event (ADR-0014, ADR-0063).
    pub seq: u64,
    /// Event name (`Spawned`, `Kill`, ...).
    pub kind: String,
    /// Name of the entity the event is about (`#[event(entity)]`) when it was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    /// Handle of the entity the event is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<Entity>,
    /// Name of the entity that caused the event (`#[event(by)]`) when it was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Handle of the entity that caused the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_id: Option<Entity>,
    /// The event as JSON.
    pub data: Value,
}

impl EventLine {
    /// The line of `record`, which belongs to `tick`.
    pub fn new(tick: Tick, record: EventRecord) -> Self {
        Self {
            tick,
            seq: record.seq,
            kind: record.kind.to_owned(),
            entity: record.entity_name,
            entity_id: record.entity,
            by: record.by_name,
            by_id: record.by,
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

/// One frame line of `metrics.jsonl` in a run with a window (ADR-0112): written after the tick
/// lines of the frame, for every presented frame. Times are real nanoseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameLine {
    /// Index of the presented frame, from 0.
    pub frame: u64,
    /// The next tick to simulate when the frame was drawn (`SimTime.tick`): the frame showed
    /// the states after ticks `tick - 2` and `tick - 1` blended by `alpha`.
    pub tick: Tick,
    /// Ticks run in this frame.
    pub ticks: u32,
    /// Whole ticks of time dropped by the catch-up limit in this frame.
    pub dropped: u64,
    /// Interpolation factor the frame was drawn with.
    pub alpha: f32,
    /// Real time since the previous frame started.
    pub frame_ns: u64,
    /// Time of the ticks of this frame.
    pub update_ns: u64,
    /// Time of the extract.
    pub extract_ns: u64,
    /// Time of rendering, the UI overlay and presenting.
    pub render_ns: u64,
    /// Draw calls of the renderer's passes.
    pub draw_calls: u32,
    /// Mesh instances drawn.
    pub instances: u32,
    /// Triangles submitted.
    pub triangles: u64,
}

/// A line of `metrics.jsonl`: a tick, or a frame of a run with a window (which has `frame`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MetricsEntry {
    /// A presented frame.
    Frame(FrameLine),
    /// A tick.
    Tick(MetricsLine),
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
    /// The files every run writes, in the order listed in `run.json`; `snapshot.json` is
    /// written unless the final state cannot be serialized.
    pub(crate) const NAMES: [&'static str; 5] = [
        EVENTS_JSONL,
        HASHES_JSONL,
        METRICS_JSONL,
        RUN_JSON,
        SNAPSHOT_JSON,
    ];

    /// Creates `dir` if needed, truncates the files of a previous run and removes its
    /// snapshot, so that no file of another run is left.
    pub(crate) fn create(dir: &Path) -> Result<Self, OutputError> {
        fs::create_dir_all(dir).map_err(|source| OutputError::CreateDir {
            path: dir.to_path_buf(),
            source,
        })?;
        let snapshot = dir.join(SNAPSHOT_JSON);
        match fs::remove_file(&snapshot) {
            Err(source) if source.kind() != io::ErrorKind::NotFound => {
                return Err(OutputError::Write {
                    path: snapshot,
                    source,
                });
            }
            _ => {}
        }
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

    /// Appends a frame line to `metrics.jsonl`.
    pub(crate) fn frame(&mut self, line: &FrameLine) -> Result<(), OutputError> {
        self.metrics.write(line)
    }

    /// Flushes the JSON Lines files and writes `snapshot.json` (if `snapshot` is given: the
    /// final state as indented JSON) and `run.json`.
    pub(crate) fn finish(
        self,
        report: &RunReport,
        snapshot: Option<&str>,
    ) -> Result<(), OutputError> {
        self.events.finish()?;
        self.hashes.finish()?;
        self.metrics.finish()?;
        if let Some(snapshot) = snapshot {
            let path = self.dir.join(SNAPSHOT_JSON);
            fs::write(&path, snapshot).map_err(|source| OutputError::Write { path, source })?;
        }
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
    use std::collections::BTreeMap;
    use std::time::Duration;

    use ferro_core::{Hash64, Tick};
    use ferro_ecs::{Entity, EventRecord};
    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::{EventLine, FrameLine, MetricsEntry, MetricsLine, TickHash};
    use crate::app::TickProfile;
    use crate::phase::Phase;
    use crate::schedule::SystemInfo;

    fn kill() -> EventLine {
        EventLine::new(
            Tick(12),
            EventRecord {
                seq: 7,
                kind: "Kill",
                entity: Some(Entity::from_raw(3, 1)),
                entity_name: Some("bot_1".to_owned()),
                by: Some(Entity::from_raw(0, 0)),
                by_name: Some("player".to_owned()),
                data: json!({"by": "0v0", "victim": "3v1"}),
            },
        )
    }

    #[test]
    fn event_lines_put_the_tick_first_and_skip_missing_entities() {
        let line = kill();
        assert_eq!(
            serde_json::to_string(&line).expect("json"),
            concat!(
                r#"{"tick":12,"seq":7,"kind":"Kill","entity":"bot_1","entity_id":"3v1","#,
                r#""by":"player","by_id":"0v0","data":{"by":"0v0","victim":"3v1"}}"#
            )
        );
        let unnamed = EventLine {
            entity: None,
            by: None,
            by_id: None,
            ..line.clone()
        };
        let text = serde_json::to_string(&unnamed).expect("json");
        assert_eq!(
            text,
            r#"{"tick":12,"seq":7,"kind":"Kill","entity_id":"3v1","data":{"by":"0v0","victim":"3v1"}}"#
        );
        let back: EventLine = serde_json::from_str(&text).expect("parse");
        assert_eq!(back, unnamed);
    }

    /// The event record of the test kit (`ferro_testkit::scenario::EventRecord`, ADR-0072),
    /// copied field by field: scenarios read `events.jsonl` lines with it.
    #[derive(Debug, Deserialize)]
    struct TestKitEvent {
        tick: u64,
        kind: String,
        #[serde(default)]
        entity: Option<String>,
        #[serde(default)]
        by: Option<String>,
        #[serde(flatten)]
        fields: BTreeMap<String, Value>,
    }

    #[test]
    fn the_test_kit_reads_entity_and_by_as_names() {
        let text = serde_json::to_string(&kill()).expect("json");
        let event: TestKitEvent = serde_json::from_str(&text).expect("a test kit event");
        // What `Event(kind: "Kill", by: "player", entity: "bot_1", within_ticks: (10, 14))`
        // compares.
        assert_eq!((event.tick, event.kind.as_str()), (12, "Kill"));
        assert_eq!(event.entity.as_deref(), Some("bot_1"));
        assert_eq!(event.by.as_deref(), Some("player"));
        let extra: Vec<&str> = event.fields.keys().map(String::as_str).collect();
        assert_eq!(extra, ["by_id", "data", "entity_id", "seq"]);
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

    #[test]
    fn frame_lines_and_tick_lines_share_metrics_jsonl() {
        let frame = FrameLine {
            frame: 3,
            tick: Tick(10),
            ticks: 2,
            dropped: 0,
            alpha: 0.25,
            frame_ns: 4_000_000,
            update_ns: 30_000,
            extract_ns: 20_000,
            render_ns: 900_000,
            draw_calls: 6,
            instances: 4,
            triangles: 2236,
        };
        let text = serde_json::to_string(&frame).expect("json");
        assert!(
            text.starts_with(r#"{"frame":3,"tick":10,"ticks":2,"#),
            "{text}"
        );
        let tick = r#"{"tick":4,"tick_ns":2000,"entities":10,"events":3,"systems":{}}"#;
        let entries: Vec<MetricsEntry> = [text.as_str(), tick]
            .iter()
            .map(|line| serde_json::from_str(line).expect("a metrics line"))
            .collect();
        assert_eq!(entries[0], MetricsEntry::Frame(frame));
        assert!(matches!(&entries[1], MetricsEntry::Tick(line) if line.tick == Tick(4)));
    }
}
