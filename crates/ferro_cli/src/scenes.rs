//! The scenes the CLI can run. In M1 only scenes written in code (`builtin:<name>`); scene
//! files arrive in M2.

use ferro_app::{BUILTIN_PREFIX, BuiltinScene, demo, find_builtin};

use crate::output::Failure;

/// Every builtin scene: the engine demos (games will add theirs here).
pub fn builtins() -> &'static [BuiltinScene] {
    &demo::SCENES
}

/// The scene called `id`, or a `not_found` failure that lists the builtin scenes.
pub fn find(id: &str) -> Result<&'static BuiltinScene, Failure> {
    find_builtin(builtins(), id).ok_or_else(|| {
        let known: Vec<String> = builtins().iter().map(BuiltinScene::id).collect();
        let hint = if id.starts_with(BUILTIN_PREFIX) {
            ""
        } else {
            " (scene files arrive in M2; use builtin:<name>)"
        };
        Failure::not_found(format!(
            "unknown scene `{id}`{hint}; builtin scenes: {}",
            known.join(", ")
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn builtin_scenes_are_found_and_unknown_ones_listed() {
        assert_eq!(find("builtin:arena").map(|s| s.name).ok(), Some("arena"));
        let failure = find("builtin:nope").err().map(|f| f.message);
        assert_eq!(
            failure.as_deref(),
            Some("unknown scene `builtin:nope`; builtin scenes: builtin:arena, builtin:empty")
        );
        let file = find("scenes/range.ron").err().map(|f| f.message);
        assert!(file.is_some_and(|m| m.contains("scene files arrive in M2")));
    }
}
