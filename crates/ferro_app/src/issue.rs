//! The errors of a run (`errors` in `run.json`, ADR-0014): what kind of problem, where and why,
//! with the two hashes of a divergence from a reference (ADR-0122, ADR-0194).
//!
//! In JSON an issue is flat: `{"tick": 412, "kind": "diverged", "expected": "...", "found":
//! "...", "message": "..."}`; only a `diverged` issue has `expected` and `found`.

use ferro_core::{Hash64, Tick};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What went wrong during a run (`errors[].kind` in `run.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    /// A command could not be applied; the run continues.
    Command,
    /// A system panicked; the run stops.
    Panic,
    /// The events of a tick could not be serialized; the run stops.
    EventLog,
    /// The state could not be hashed; the run stops.
    Hash,
    /// The caller finished a [`crate::HeadlessRun`] before every requested tick ran, or stopped
    /// it with its own reason ([`crate::HeadlessRun::stop_with`]: a scenario input that cannot
    /// be applied, ADR-0211).
    Unfinished,
    /// The caller compared the state after the issue's tick with a reference and found another
    /// hash (`ferro replay --check`, ADR-0122): it stopped the run there (ADR-0194).
    Diverged {
        /// The reference's hash of the state.
        expected: Hash64,
        /// The hash of the state the run reached.
        found: Hash64,
    },
}

impl IssueKind {
    /// The kind's name in `run.json` (`command`, `diverged`, ...).
    pub fn name(&self) -> &'static str {
        KindName::of(self).name()
    }
}

/// One error of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(into = "IssueRecord", try_from = "IssueRecord")]
pub struct RunIssue {
    /// Tick it happened in (none for the hash of the initial state).
    pub tick: Option<Tick>,
    /// What kind of error.
    pub kind: IssueKind,
    /// The system involved, when known.
    pub system: Option<String>,
    /// What happened.
    pub message: String,
}

/// The name of an [`IssueKind`], as `run.json` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum KindName {
    Command,
    Panic,
    EventLog,
    Hash,
    Unfinished,
    Diverged,
}

impl KindName {
    fn of(kind: &IssueKind) -> Self {
        match kind {
            IssueKind::Command => Self::Command,
            IssueKind::Panic => Self::Panic,
            IssueKind::EventLog => Self::EventLog,
            IssueKind::Hash => Self::Hash,
            IssueKind::Unfinished => Self::Unfinished,
            IssueKind::Diverged { .. } => Self::Diverged,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Panic => "panic",
            Self::EventLog => "event_log",
            Self::Hash => "hash",
            Self::Unfinished => "unfinished",
            Self::Diverged => "diverged",
        }
    }
}

/// A [`RunIssue`] as `run.json` writes it: the kind by name, and the two hashes of a
/// divergence next to it.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct IssueRecord {
    /// Tick it happened in (none for the hash of the initial state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tick: Option<Tick>,
    /// What kind of error.
    kind: KindName,
    /// For `diverged`: the reference's hash of the state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected: Option<Hash64>,
    /// For `diverged`: the hash of the state the run reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    found: Option<Hash64>,
    /// The system involved, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    /// What happened.
    message: String,
}

impl From<RunIssue> for IssueRecord {
    fn from(issue: RunIssue) -> Self {
        let (expected, found) = match issue.kind {
            IssueKind::Diverged { expected, found } => (Some(expected), Some(found)),
            _ => (None, None),
        };
        Self {
            tick: issue.tick,
            kind: KindName::of(&issue.kind),
            expected,
            found,
            system: issue.system,
            message: issue.message,
        }
    }
}

impl TryFrom<IssueRecord> for RunIssue {
    type Error = String;

    fn try_from(record: IssueRecord) -> Result<Self, String> {
        let hashes = record.expected.is_some() || record.found.is_some();
        let kind = match record.kind {
            KindName::Diverged => match (record.expected, record.found) {
                (Some(expected), Some(found)) => IssueKind::Diverged { expected, found },
                _ => {
                    return Err(
                        "a `diverged` issue needs `expected` and `found`, the hashes of \
                                the reference and of the run"
                            .to_owned(),
                    );
                }
            },
            other if hashes => {
                return Err(format!(
                    "only a `diverged` issue has `expected` and `found`, not a `{}` one",
                    other.name()
                ));
            }
            KindName::Command => IssueKind::Command,
            KindName::Panic => IssueKind::Panic,
            KindName::EventLog => IssueKind::EventLog,
            KindName::Hash => IssueKind::Hash,
            KindName::Unfinished => IssueKind::Unfinished,
        };
        Ok(Self {
            tick: record.tick,
            kind,
            system: record.system,
            message: record.message,
        })
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::{Hash64, Tick};
    use serde_json::json;

    use super::{IssueKind, RunIssue};

    fn issue(kind: IssueKind) -> RunIssue {
        RunIssue {
            tick: Some(Tick(412)),
            kind,
            system: None,
            message: "why".to_owned(),
        }
    }

    #[test]
    fn issues_are_flat_in_json_and_round_trip() {
        let diverged = issue(IssueKind::Diverged {
            expected: Hash64(0x0123_4567_89ab_cdef),
            found: Hash64(0xfedc_ba98_7654_3210),
        });
        let value = serde_json::to_value(&diverged).expect("json");
        assert_eq!(
            value,
            json!({
                "tick": 412,
                "kind": "diverged",
                "expected": "0123456789abcdef",
                "found": "fedcba9876543210",
                "message": "why",
            })
        );
        let back: RunIssue = serde_json::from_value(value).expect("read back");
        assert_eq!(back, diverged);
        let panic = RunIssue {
            tick: None,
            system: Some("fire".to_owned()),
            ..issue(IssueKind::Panic)
        };
        let value = serde_json::to_value(&panic).expect("json");
        assert_eq!(
            value,
            json!({"kind": "panic", "system": "fire", "message": "why"}),
            "the other kinds keep the shape they always had"
        );
        assert_eq!(
            serde_json::from_value::<RunIssue>(value).expect("read back"),
            panic
        );
        for kind in [
            IssueKind::Command,
            IssueKind::EventLog,
            IssueKind::Hash,
            IssueKind::Unfinished,
        ] {
            let value = serde_json::to_value(issue(kind)).expect("json");
            assert_eq!(value["kind"], kind.name());
            assert_eq!(
                serde_json::from_value::<RunIssue>(value).expect("read back"),
                issue(kind)
            );
        }
    }

    #[test]
    fn the_hashes_belong_to_divergences_only() {
        let missing = json!({"tick": 3, "kind": "diverged", "expected": "0000000000000001",
                             "message": "m"});
        let error = serde_json::from_value::<RunIssue>(missing).expect_err("no `found`");
        assert!(
            error.to_string().contains("`expected` and `found`"),
            "{error}"
        );
        let extra = json!({"kind": "hash", "found": "0000000000000001", "message": "m"});
        let error = serde_json::from_value::<RunIssue>(extra).expect_err("not a divergence");
        assert!(error.to_string().contains("not a `hash` one"), "{error}");
        let unknown = json!({"kind": "panic", "message": "m", "seen": 1});
        assert!(
            serde_json::from_value::<RunIssue>(unknown).is_err(),
            "unknown field"
        );
    }

    #[test]
    fn the_schema_names_the_kinds_and_the_hashes() {
        let schema = serde_json::to_string(&schemars::schema_for!(RunIssue)).expect("schema");
        for word in ["diverged", "unfinished", "expected", "found", "message"] {
            assert!(schema.contains(word), "{word} in {schema}");
        }
    }
}
