//! `ferro schema [type]`: the content formats and the registered types of the game, or the JSON
//! Schema of one of them (design §5, §9, ADR-0099).

use clap::Args;
use ferro_core::suggest;
use ferro_ecs::Registry;
use schemars::Schema;
use serde::Serialize;
use serde_json::Value;

use crate::cli::GlobalArgs;
use crate::formats::Format;
use crate::games::Project;
use crate::output::{self, Exit, Failure};

/// Arguments of `ferro schema`.
#[derive(Debug, Args)]
pub struct SchemaArgs {
    /// A format (`scene`, `prefab`, `material`, `particles`, `bindings`, `input_recording`,
    /// `sound`, `screen`, `scenario`, `asset_meta`, `collision`, `import_config`,
    /// `golden_manifest`, `style`, `snapshot`, `probes`) or a component, resource or event
    /// (`Health`); without it, list them all.
    #[arg(value_name = "TYPE")]
    pub name: Option<String>,
}

/// What a type is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Format,
    Component,
    Resource,
    Event,
}

impl Kind {
    fn heading(self) -> &'static str {
        match self {
            Self::Format => "formats",
            Self::Component => "components",
            Self::Resource => "resources",
            Self::Event => "events",
        }
    }
}

/// One type `ferro schema` knows.
#[derive(Debug, Clone, Serialize)]
struct TypeInfo {
    name: String,
    kind: Kind,
    description: String,
}

/// `data` of `ferro schema <type>`.
#[derive(Debug, Serialize)]
struct SchemaOutput<'a> {
    name: &'a str,
    kind: Kind,
    schema: &'a Schema,
}

/// `data` of `ferro schema` without a type.
#[derive(Debug, Serialize)]
struct ListOutput<'a> {
    game: &'a str,
    types: &'a [TypeInfo],
}

/// Lists the types, or prints the schema of one.
pub fn run(args: &SchemaArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let registry = project.game.registry();
    let types = types(&registry);
    let Some(name) = args.name.as_deref() else {
        if global.json {
            output::print_success(
                "schema",
                &ListOutput {
                    game: project.game.name,
                    types: &types,
                },
            )?;
        } else {
            output::print_text(&listing(&types, project.game.name))?;
        }
        return Ok(Exit::Ok);
    };
    let (kind, schema) = lookup(&registry, name).ok_or_else(|| unknown(name, &types))?;
    if global.json {
        output::print_success(
            "schema",
            &SchemaOutput {
                name,
                kind,
                schema: &schema,
            },
        )?;
    } else {
        output::print_text(&output::pretty(&schema)?)?;
    }
    Ok(Exit::Ok)
}

/// Every format, then the components, resources and events of `registry`, sorted by name.
fn types(registry: &Registry) -> Vec<TypeInfo> {
    let mut types: Vec<TypeInfo> = Format::ALL
        .into_iter()
        .map(|format| TypeInfo {
            name: format.name().to_owned(),
            kind: Kind::Format,
            description: format.description().to_owned(),
        })
        .collect();
    let registered = [
        (Kind::Component, registry.names()),
        (Kind::Resource, registry.resource_names()),
        (Kind::Event, registry.event_names()),
    ];
    for (kind, names) in registered {
        for name in names {
            let description = registered_schema(registry, kind, name)
                .and_then(|schema| {
                    schema
                        .as_value()
                        .get("description")
                        .and_then(Value::as_str)
                        .map(first_sentence)
                })
                .unwrap_or_default();
            types.push(TypeInfo {
                name: name.to_owned(),
                kind,
                description,
            });
        }
    }
    types
}

/// The first sentence of a doc comment, on one line.
fn first_sentence(text: &str) -> String {
    let paragraph = text.split("\n\n").next().unwrap_or_default();
    let line = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.find(". ") {
        Some(end) => line[..=end].to_owned(),
        None => line,
    }
}

/// The schema of the registered type `name` of `kind`.
fn registered_schema(registry: &Registry, kind: Kind, name: &str) -> Option<Schema> {
    match kind {
        Kind::Format => None,
        Kind::Component => registry.schema(name).ok(),
        Kind::Resource => registry.resource_schema(name).ok(),
        Kind::Event => registry.event_schema(name).ok(),
    }
}

/// The type called `name`: a format, then a component, a resource or an event.
fn lookup(registry: &Registry, name: &str) -> Option<(Kind, Schema)> {
    if let Some(format) = Format::from_name(name) {
        return Some((Kind::Format, format.schema()));
    }
    [Kind::Component, Kind::Resource, Kind::Event]
        .into_iter()
        .find_map(|kind| registered_schema(registry, kind, name).map(|schema| (kind, schema)))
}

/// `not_found` for an unknown type, with the closest name and every name.
fn unknown(name: &str, types: &[TypeInfo]) -> Failure {
    let names: Vec<&str> = types.iter().map(|info| info.name.as_str()).collect();
    let hint = suggest(name, names.iter().copied())
        .map(|close| format!("did you mean `{close}`? "))
        .unwrap_or_default();
    Failure::not_found(format!(
        "unknown type `{name}`; {hint}types: {}",
        names.join(", ")
    ))
}

/// The human listing: one section per kind, a name and a description per line.
fn listing(types: &[TypeInfo], game: &str) -> String {
    let width = types.iter().map(|info| info.name.len()).max().unwrap_or(0);
    let mut lines = Vec::new();
    for kind in [Kind::Format, Kind::Component, Kind::Resource, Kind::Event] {
        let of_kind: Vec<&TypeInfo> = types.iter().filter(|info| info.kind == kind).collect();
        if of_kind.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        let owner = if kind == Kind::Format {
            String::new()
        } else {
            format!(" (game {game})")
        };
        lines.push(format!("{}{owner}:", kind.heading()));
        for info in of_kind {
            let line = format!("  {:width$}  {}", info.name, info.description);
            lines.push(line.trim_end().to_owned());
        }
    }
    lines.push(String::new());
    lines.push("ferro schema <type> prints the JSON Schema of one of them".to_owned());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{Kind, first_sentence, lookup, types};

    #[test]
    fn descriptions_are_the_first_sentence_on_one_line() {
        assert_eq!(
            first_sentence("Hit points: `(max: 150)`. `current` stays\n`None` until hit."),
            "Hit points: `(max: 150)`."
        );
        assert_eq!(
            first_sentence("Attaches an entity to a\nparent\n\nDetails."),
            "Attaches an entity to a parent"
        );
        assert_eq!(first_sentence(""), "");
    }

    #[test]
    fn formats_come_first_then_the_registered_types() {
        let registry = angle_trainer::GAME.registry();
        let all = types(&registry);
        assert_eq!(all[0].name, "scene");
        assert!(
            all.iter()
                .any(|t| t.name == "Health" && t.kind == Kind::Component)
        );
        assert!(
            all.iter()
                .any(|t| t.name == "Environment" && t.kind == Kind::Resource)
        );
        assert!(
            all.iter()
                .any(|t| t.name == "Spawned" && t.kind == Kind::Event)
        );
        let (kind, schema) = lookup(&registry, "Health").expect("a component");
        assert_eq!(kind, Kind::Component);
        assert!(schema.as_value()["properties"]["max"].is_object());
        assert_eq!(
            lookup(&registry, "scene").map(|(k, _)| k),
            Some(Kind::Format)
        );
        assert!(lookup(&registry, "Nothing").is_none());
    }
}
