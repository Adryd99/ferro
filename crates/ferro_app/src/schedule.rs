//! The schedule: every system of the app in execution order, by phase and then in the order
//! the systems were added (ADR-0013). Nothing is inferred.

use ferro_ecs::World;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::phase::Phase;

/// Name of the built-in step of the `Commands` phase; no system may use it.
pub const APPLY_COMMANDS: &str = "apply_commands";

/// A system as stored by the app: any `FnMut(&mut World)`, including a plain `fn`.
pub(crate) type BoxedSystem = Box<dyn FnMut(&mut World) + Send>;

/// What a schedule entry runs.
pub(crate) enum Run {
    /// A system added by the game or a subsystem.
    System(BoxedSystem),
    /// The built-in `Commands` step: `World::apply_commands`.
    ApplyCommands,
}

/// One entry of the schedule.
pub(crate) struct Entry {
    pub(crate) info: SystemInfo,
    pub(crate) run: Run,
}

/// Phase and name of a scheduled system, as listed in metrics and `run.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SystemInfo {
    /// Phase the system runs in.
    pub phase: Phase,
    /// Unique name of the system.
    pub name: String,
}

/// The systems in execution order.
pub(crate) struct Schedule {
    entries: Vec<Entry>,
}

impl Schedule {
    /// Orders `systems` (given in declaration order) by phase, keeping the declaration order
    /// inside each phase, and adds the built-in `apply_commands` step. Names must already be
    /// valid and unique, and no system may be in [`Phase::Commands`].
    pub(crate) fn new(systems: Vec<(SystemInfo, BoxedSystem)>) -> Self {
        let mut entries: Vec<Entry> = systems
            .into_iter()
            .map(|(info, system)| Entry {
                info,
                run: Run::System(system),
            })
            .collect();
        entries.push(Entry {
            info: SystemInfo {
                phase: Phase::Commands,
                name: APPLY_COMMANDS.to_owned(),
            },
            run: Run::ApplyCommands,
        });
        // A stable sort keeps the declaration order inside a phase.
        entries.sort_by_key(|entry| entry.info.phase);
        Self { entries }
    }

    /// Number of entries, `apply_commands` included.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// The entries in execution order.
    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The entries in execution order, to run them.
    pub(crate) fn entries_mut(&mut self) -> &mut [Entry] {
        &mut self.entries
    }
}

/// Whether `name` can name a system: `[A-Za-z_][A-Za-z0-9_]*`, like component names.
pub(crate) fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::{APPLY_COMMANDS, BoxedSystem, Schedule, SystemInfo, is_valid_name};
    use crate::phase::Phase;

    fn system(phase: Phase, name: &str) -> (SystemInfo, BoxedSystem) {
        (
            SystemInfo {
                phase,
                name: name.to_owned(),
            },
            Box::new(|_| {}),
        )
    }

    #[test]
    fn entries_are_ordered_by_phase_then_declaration() {
        let schedule = Schedule::new(vec![
            system(Phase::Gameplay, "b"),
            system(Phase::Extract, "draw"),
            system(Phase::Input, "read"),
            system(Phase::Gameplay, "a"),
            system(Phase::PostUpdate, "late"),
        ]);
        let order: Vec<(Phase, &str)> = schedule
            .entries()
            .iter()
            .map(|e| (e.info.phase, e.info.name.as_str()))
            .collect();
        assert_eq!(
            order,
            [
                (Phase::Input, "read"),
                (Phase::Gameplay, "b"),
                (Phase::Gameplay, "a"),
                (Phase::PostUpdate, "late"),
                (Phase::Commands, APPLY_COMMANDS),
                (Phase::Extract, "draw"),
            ]
        );
        assert_eq!(schedule.len(), 6);
    }

    #[test]
    fn system_names_follow_the_type_name_rules() {
        assert!(is_valid_name("spawn_units"));
        assert!(is_valid_name("_private2"));
        assert!(!is_valid_name(""));
        assert!(!is_valid_name("2fast"));
        assert!(!is_valid_name("physics.step"));
        assert!(!is_valid_name("with space"));
    }
}
