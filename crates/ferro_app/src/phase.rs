//! The fixed phases of a tick (design §4, ADR-0013).

use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A phase of the tick. Phases always run in the order of [`Phase::ALL`]; inside a phase the
/// systems run in the order they were added.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum Phase {
    /// The input of the tick (real, recorded or scripted) becomes a list of actions.
    Input,
    /// Scheduled spawns and timers.
    PreUpdate,
    /// Game systems.
    Gameplay,
    /// The physics step and the copy of the results into the ECS.
    Physics,
    /// Collision events, damage, deaths.
    PostUpdate,
    /// Reserved: the app applies the command buffer here (`apply_commands`).
    Commands,
    /// Copy of the visual data for the renderer; runs only when the app renders.
    Extract,
}

impl Phase {
    /// Every phase, in execution order.
    pub const ALL: [Self; 7] = [
        Self::Input,
        Self::PreUpdate,
        Self::Gameplay,
        Self::Physics,
        Self::PostUpdate,
        Self::Commands,
        Self::Extract,
    ];

    /// The name of the phase as written in logs, metrics and `run.json`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::PreUpdate => "PreUpdate",
            Self::Gameplay => "Gameplay",
            Self::Physics => "Physics",
            Self::PostUpdate => "PostUpdate",
            Self::Commands => "Commands",
            Self::Extract => "Extract",
        }
    }

    /// The phase called `name` ([`Phase::name`], case-sensitive): how the system lists of the
    /// subsystem crates, which do not know this type (ADR-0005), name their phase.
    ///
    /// # Errors
    ///
    /// [`UnknownPhase`] for any other name; its message lists the phases.
    pub fn from_name(name: &str) -> Result<Self, UnknownPhase> {
        Self::ALL
            .into_iter()
            .find(|phase| phase.name() == name)
            .ok_or_else(|| UnknownPhase {
                name: name.to_owned(),
            })
    }
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Phase {
    type Err = UnknownPhase;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::from_name(name)
    }
}

/// A name that is not the name of a [`Phase`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown phase `{name}`{}; the phases are {}", hint(name), list())]
pub struct UnknownPhase {
    /// The name as given.
    pub name: String,
}

/// ` (did you mean `X`?)` when a phase name is close to `name`.
fn hint(name: &str) -> String {
    ferro_core::suggest(name, Phase::ALL.iter().map(|phase| phase.name()))
        .map(|close| format!(" (did you mean `{close}`?)"))
        .unwrap_or_default()
}

/// Every phase name, in execution order.
fn list() -> String {
    let names: Vec<&str> = Phase::ALL.iter().map(|phase| phase.name()).collect();
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::{Phase, UnknownPhase};

    #[test]
    fn phases_are_ordered_as_in_the_design() {
        let mut sorted = Phase::ALL;
        sorted.sort();
        assert_eq!(sorted, Phase::ALL, "Ord follows the execution order");
        let names: Vec<&str> = Phase::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(
            names,
            [
                "Input",
                "PreUpdate",
                "Gameplay",
                "Physics",
                "PostUpdate",
                "Commands",
                "Extract"
            ]
        );
        for phase in Phase::ALL {
            let json = serde_json::to_string(&phase).expect("serialize");
            assert_eq!(json, format!("\"{phase}\""), "serde uses the same names");
        }
    }

    #[test]
    fn phases_are_found_by_name() {
        for phase in Phase::ALL {
            assert_eq!(Phase::from_name(phase.name()), Ok(phase));
            assert_eq!(phase.name().parse::<Phase>(), Ok(phase));
        }
        // The names the subsystem crates use for their systems.
        assert_eq!(Phase::from_name("Input"), Ok(Phase::Input));
        assert_eq!(Phase::from_name("Physics"), Ok(Phase::Physics));
        assert_eq!(Phase::from_name("PostUpdate"), Ok(Phase::PostUpdate));
        assert_eq!(Phase::from_name("Extract"), Ok(Phase::Extract));
    }

    #[test]
    fn an_unknown_phase_lists_the_phases() {
        let error = Phase::from_name("Physic").expect_err("a typo");
        assert_eq!(
            error,
            UnknownPhase {
                name: "Physic".to_owned()
            }
        );
        assert_eq!(
            error.to_string(),
            "unknown phase `Physic` (did you mean `Physics`?); the phases are Input, PreUpdate, \
             Gameplay, Physics, PostUpdate, Commands, Extract"
        );
        let error = "input"
            .parse::<Phase>()
            .expect_err("names are case-sensitive");
        assert!(
            error
                .to_string()
                .starts_with("unknown phase `input` (did you mean `Input`?)"),
            "{error}"
        );
        assert_eq!(
            Phase::from_name("Render").map_err(|e| e.to_string()),
            Err(
                "unknown phase `Render`; the phases are Input, PreUpdate, Gameplay, Physics, \
                 PostUpdate, Commands, Extract"
                    .to_owned()
            )
        );
    }
}
