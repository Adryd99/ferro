//! Game files that are prefabs of one component (ADR-0170: the weapon, the difficulty presets,
//! the settings), read outside a scene: `Prefab(components: { "<Name>": (...) })`.

use std::collections::BTreeMap;

use ferro_core::{Diagnostic, RonSlice, suggest};
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};

/// The shape of such a file: a prefab with components and nothing else.
#[derive(Deserialize)]
#[serde(rename = "Prefab", deny_unknown_fields)]
struct OneComponent {
    components: BTreeMap<String, IgnoredAny>,
}

/// Reads the component `name` of the prefab `document`: the value and the slice of its text
/// (to place the problems of its values).
///
/// # Errors
///
/// Every problem with the file, the line, the column and the field: of the syntax, of the
/// prefab's shape (another component, children, none), of the types.
pub(crate) fn component<'a, T: DeserializeOwned>(
    document: &RonSlice<'a>,
    name: &str,
) -> Result<(T, RonSlice<'a>), Vec<Diagnostic>> {
    let shape: OneComponent = document.parse().map_err(|problem| vec![problem])?;
    let others: Vec<Diagnostic> = shape
        .components
        .keys()
        .filter(|other| other.as_str() != name)
        .map(|other| {
            let hint = suggest(other, [name])
                .map(|close| format!("; did you mean `{close}`?"))
                .unwrap_or_default();
            document.place(
                Diagnostic::error(format!(
                    "this file holds only the `{name}` component, not `{other}`{hint}"
                ))
                .expected(format!("`{name}`"))
                .found(format!("`{other}`")),
                &format!("components.{other}"),
            )
        })
        .collect();
    if !others.is_empty() {
        return Err(others);
    }
    let Some(slice) = document.field(&format!("components.{name}")) else {
        return Err(vec![
            document.place(
                Diagnostic::error(format!("the file has no `{name}` component"))
                    .expected(format!("`components: {{ \"{name}\": (...) }}`"))
                    .found(format!("no `{name}`")),
                "components",
            ),
        ]);
    };
    let value = slice.parse().map_err(|problem| vec![problem])?;
    Ok((value, slice))
}

#[cfg(test)]
mod tests {
    use ferro_core::RonSlice;
    use serde::Deserialize;

    use super::component;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Speed {
        value: f32,
    }

    #[test]
    fn one_component_is_read_and_the_rest_explained() {
        let text = "Prefab(components: { \"Speed\": (value: 2.5) })";
        let document = RonSlice::document("speed.ron", text);
        let (speed, _) = component::<Speed>(&document, "Speed").expect("valid");
        assert_eq!(speed, Speed { value: 2.5 });

        let other = "Prefab(components: { \"Sped\": (value: 2.5) })";
        let problems = component::<Speed>(&RonSlice::document("speed.ron", other), "Speed")
            .expect_err("another component");
        assert!(
            problems[0].message.contains("did you mean `Speed`"),
            "{problems:?}"
        );
        assert!(problems[0].line.is_some());

        let none = component::<Speed>(
            &RonSlice::document("s.ron", "Prefab(components: {})"),
            "Speed",
        )
        .expect_err("none");
        assert!(none[0].message.contains("no `Speed`"), "{none:?}");

        let typed = "Prefab(\n    components: { \"Speed\": (value: \"fast\") },\n)";
        let wrong =
            component::<Speed>(&RonSlice::document("s.ron", typed), "Speed").expect_err("a string");
        assert_eq!(wrong[0].line, Some(2), "{wrong:?}");
    }
}
