//! The fixed phases of a tick (design §4, ADR-0013).

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::Phase;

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
}
