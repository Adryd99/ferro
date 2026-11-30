//! What a scenario run produced, as handed to the evaluation by the runner (ADR-0072).

use std::collections::BTreeMap;
use std::path::PathBuf;

use ferro_core::Diagnostic;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compare::ImageComparison;
use crate::golden::GoldenStatus;

/// Everything the evaluation looks at.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunRecord {
    /// States at the end of the ticks of `Scenario::snapshot_ticks`.
    #[serde(default)]
    pub snapshots: Vec<Snapshot>,
    /// Game events in emission order (the lines of `events.jsonl`).
    #[serde(default)]
    pub events: Vec<EventRecord>,
    /// Errors logged during the run.
    #[serde(default)]
    pub errors: Vec<RunError>,
    /// Screenshot taken at the end of each tick.
    #[serde(default)]
    pub shots: BTreeMap<u64, PathBuf>,
    /// Ticks of `Scenario::shot_ticks` the runner could not take, with the reason.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skipped_shots: BTreeMap<u64, String>,
    /// Ticks of `Scenario::shot_ticks` whose capture was attempted and failed, with the reason
    /// (a camera that is gone, a content problem, a GPU error; ADR-0200).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failed_shots: BTreeMap<u64, String>,
    /// The comparison of a screenshot with its golden reference, by tick (ADR-0200).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shot_goldens: BTreeMap<u64, ShotGolden>,
    /// Tick at which the run stopped early (a system panicked, the event log or the state hash
    /// failed): that tick and the later ones have no state. The reason is the last error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<u64>,
}

/// The world at the end of a tick: entity name → object of components.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    /// Tick of the state.
    pub tick: u64,
    /// Entity name → `{"<Component>": value}` (the reflection dump of design §4).
    pub entities: BTreeMap<String, Value>,
}

/// One game event (a line of `events.jsonl`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EventRecord {
    /// Tick during which the event was emitted.
    pub tick: u64,
    /// Event kind (`Kill`, `Damage`, ...).
    pub kind: String,
    /// Entity the event concerns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    /// Entity that caused it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Every other field of the line.
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

/// The comparison of a screenshot with its golden reference (ADR-0200): what the scenario
/// report shows, without absolute paths (the full `GoldenReport` is in `target/golden-output`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShotGolden {
    /// Outcome (ADR-0070): `passed`, `failed`, `missing`, `blessed` or `skipped`.
    pub status: GoldenStatus,
    /// The reference image as a content path (`golden/scenario-x/player-eye_16.png`).
    pub reference: String,
    /// What happened and what to do next.
    pub message: String,
    /// The numbers of the comparison, when the images were compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<ImageComparison>,
}

/// An error logged during a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunError {
    /// Tick of the error, if it happened inside the simulation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick: Option<u64>,
    /// What went wrong.
    pub message: String,
}

impl RunRecord {
    /// The snapshot of `tick`, if the runner took one.
    pub fn snapshot(&self, tick: u64) -> Option<&Snapshot> {
        self.snapshots.iter().find(|s| s.tick == tick)
    }

    /// Why the run stopped early, if it did: the last error, at [`RunRecord::stopped_at`].
    pub fn stop(&self) -> Option<RunError> {
        let tick = self.stopped_at?;
        let message = self.errors.last().map_or_else(
            || "the run stopped".to_owned(),
            |error| error.message.clone(),
        );
        Some(RunError {
            tick: Some(tick),
            message,
        })
    }
}

/// Parses `events.jsonl` (one JSON event per line, blank lines ignored); `file` is used in
/// the diagnostic.
pub fn events_from_jsonl(text: &str, file: &str) -> Result<Vec<EventRecord>, Diagnostic> {
    let mut events = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let event = serde_json::from_str(line).map_err(|err| {
            let line_number = u32::try_from(index + 1).unwrap_or(u32::MAX);
            let column = u32::try_from(err.column()).unwrap_or(u32::MAX);
            Diagnostic::error(format!("invalid event: {err}"))
                .in_file(file)
                .at(line_number, column)
                .expected("a JSON object with at least `tick` and `kind`")
        })?;
        events.push(event);
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{EventRecord, RunRecord, events_from_jsonl};

    #[test]
    fn event_lines_keep_extra_fields() {
        let text = "{\"tick\": 12, \"kind\": \"Kill\", \"entity\": \"bot_1\", \"by\": \"player\", \
                    \"weapon\": \"rifle\"}\n\n{\"tick\": 13, \"kind\": \"SoundPlayed\"}\n";
        let events = events_from_jsonl(text, "out/events.jsonl").expect("valid");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].by.as_deref(), Some("player"));
        assert_eq!(events[0].fields["weapon"], json!("rifle"));
        assert_eq!(events[1].entity, None);
        let back: EventRecord =
            serde_json::from_value(serde_json::to_value(&events[0]).expect("json")).expect("back");
        assert_eq!(back, events[0]);
    }

    #[test]
    fn bad_lines_point_at_the_line() {
        let err = events_from_jsonl("{\"tick\": 1, \"kind\": \"A\"}\n{\"tick\": 2}\n", "e.jsonl")
            .expect_err("missing kind");
        assert_eq!(err.file.as_deref(), Some("e.jsonl"));
        assert_eq!(err.line, Some(2));
        assert!(err.message.contains("kind"), "{}", err.message);
    }

    #[test]
    fn records_round_trip_through_json() {
        let record: RunRecord = serde_json::from_value(json!({
            "snapshots": [{"tick": 12, "entities": {"bot_1": {"Health": {"current": 0}}}}],
            "events": [{"tick": 12, "kind": "Kill"}],
            "errors": [{"message": "boom"}],
            "shots": {"12": "out/shots/12.png"},
        }))
        .expect("valid record");
        assert_eq!(record.snapshot(12).map(|s| s.entities.len()), Some(1));
        assert!(record.snapshot(11).is_none());
        assert_eq!(record.shots[&12].to_str(), Some("out/shots/12.png"));
        assert!(serde_json::from_value::<RunRecord>(json!({"snapshot": []})).is_err());
    }
}
