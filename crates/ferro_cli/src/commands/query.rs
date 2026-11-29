//! `ferro query <scene> [--tick N] "<expression>"`: the entities whose components satisfy an
//! assertion expression (design §9, ADR-0071, ADR-0099).

use std::collections::BTreeMap;

use clap::Args;
use ferro_app::live::QueryFailure;
use ferro_core::Diagnostic;
use ferro_ecs::{Entity, Snapshot, canonical_json};
use ferro_testkit::expr::{EvalError, EvalErrorKind, Expr, ParseError};
use serde::Serialize;
use serde_json::Value;

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};
use crate::scenes;
use crate::set::Assignment;
use crate::state;

/// Arguments of `ferro query`.
#[derive(Debug, Args)]
pub struct QueryArgs {
    /// Scene: a scene file in the content folder (`scenes/range_a.ron`) or `builtin:<name>`.
    pub scene: String,

    /// The expression, e.g. "Health.max >= 150 && Transform.translation.y > 0" (ADR-0071).
    pub expression: String,

    /// The state at tick N: after the Commands phase of tick N (N + 1 ticks run); without it,
    /// the state right after loading.
    #[arg(long, value_name = "N")]
    pub tick: Option<u64>,

    /// Seed of the world RNG (default: the seed of the scene).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Change a field after loading: `[entity:]Component.field=value` or
    /// `Resource.field=value`. Repeatable.
    #[arg(long = "set", value_name = "[ENTITY:]PATH=VALUE")]
    pub set: Vec<Assignment>,
}

/// One entity that satisfies the expression.
#[derive(Debug, Serialize)]
struct Match {
    name: Option<String>,
    id: Entity,
    /// The value of every path of the expression that the entity has.
    values: BTreeMap<String, Value>,
}

/// `data` of the JSON envelope of `ferro query`.
#[derive(Debug, Serialize)]
struct QueryOutput<'a> {
    scene: &'a str,
    tick: Option<u64>,
    expression: &'a str,
    paths: Vec<String>,
    entities: usize,
    count: usize,
    matches: Vec<Match>,
}

/// Parses the expression, loads the scene, runs it to the tick and lists the matches.
pub fn run(args: &QueryArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let expr =
        Expr::parse(&args.expression).map_err(|error| parse_failure(&args.expression, &error))?;
    let project = Project::select(global)?;
    let mut loaded = scenes::load_with(&project, &args.scene, args.seed, &args.set)?;
    let snapshot = state::snapshot_at(&mut loaded.app, args.tick, &loaded.id)?;
    let matches = matches(&expr, &snapshot)?;
    let data = QueryOutput {
        scene: &loaded.id,
        tick: args.tick,
        expression: expr.source(),
        paths: expr.paths(),
        entities: snapshot.entities.len(),
        count: matches.len(),
        matches,
    };
    if global.json {
        output::print_success("query", &data)?;
    } else {
        output::print_text(&human(&data, args.tick))?;
    }
    Ok(Exit::Ok)
}

/// The evaluator of `state.query` in a live session (ADR-0210): the result of `ferro query`
/// (`expression`, `paths`, `entities`, `count`, `matches`) on the snapshot of the state, with
/// the same rules and diagnostics.
// Only the windowed `ferro run --live` serves the protocol; a headless build has no window.
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub(crate) fn live_query(snapshot: &Snapshot, expression: &str) -> Result<Value, QueryFailure> {
    let into = |failure: Failure| QueryFailure {
        message: failure.message,
        diagnostics: failure.diagnostics,
    };
    let expr = Expr::parse(expression).map_err(|error| into(parse_failure(expression, &error)))?;
    let matches = matches(&expr, snapshot).map_err(into)?;
    Ok(serde_json::json!({
        "expression": expr.source(),
        "paths": expr.paths(),
        "entities": snapshot.entities.len(),
        "count": matches.len(),
        "matches": matches,
    }))
}

/// Whether `error` means the entity simply does not match: missing data (a component, field or
/// index the entity does not have, a step into `null`, `EvalError::is_missing`) or an ordering
/// comparison with `null`, an optional value that is not set (`Health.current < 50` on a bot
/// at full health).
fn no_match(error: &EvalError) -> bool {
    error.is_missing()
        || matches!(
            &error.kind,
            EvalErrorKind::NotNumbers { left, right, .. } if left == "null" || right == "null"
        )
}

/// Every entity of `snapshot`, in entity order, whose components satisfy `expr`. Data the
/// entity does not have means no match ([`no_match`]); any other evaluation error is a mistake
/// in the expression.
fn matches(expr: &Expr, snapshot: &Snapshot) -> Result<Vec<Match>, Failure> {
    let mut found = Vec::new();
    for entity in &snapshot.entities {
        let data = Value::Object(
            entity
                .components
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
        );
        match expr.check(&data) {
            Ok(true) => found.push(Match {
                name: entity.name.clone(),
                id: entity.id,
                values: expr.path_values(&data),
            }),
            Ok(false) => {}
            Err(error) if no_match(&error) => {}
            Err(error) => {
                let who = entity
                    .name
                    .as_deref()
                    .map_or_else(|| entity.id.to_string(), |name| format!("`{name}`"));
                return Err(eval_failure(expr.source(), &error, &who));
            }
        }
    }
    Ok(found)
}

/// The failure for an expression that does not parse: the column, what was expected and found.
fn parse_failure(source: &str, error: &ParseError) -> Failure {
    let column = u32::try_from(error.column).unwrap_or(u32::MAX);
    let diagnostic = Diagnostic::error(format!("invalid expression `{source}`"))
        .at(1, column)
        .field("expression")
        .expected(error.expected.clone())
        .found(error.found.clone());
    Failure::validation(
        format!("invalid expression `{source}` at {error}"),
        vec![diagnostic],
    )
}

/// The failure for an expression that cannot be evaluated (wrong types, not a check).
fn eval_failure(source: &str, error: &EvalError, entity: &str) -> Failure {
    let column = u32::try_from(error.column).unwrap_or(u32::MAX);
    let diagnostic = Diagnostic::error(format!(
        "the expression `{source}` cannot be evaluated on entity {entity}: {}",
        error.kind
    ))
    .at(1, column)
    .field("expression");
    Failure::validation(
        format!("the expression `{source}` cannot be evaluated on entity {entity} at {error}"),
        vec![diagnostic],
    )
}

/// One line per match (`bot_1 (1v0): Health.max = 150`) and a count.
fn human(data: &QueryOutput<'_>, tick: Option<u64>) -> String {
    let mut lines: Vec<String> = data
        .matches
        .iter()
        .map(|found| {
            let name = found.name.as_deref().unwrap_or("(unnamed)");
            let values: Vec<String> = found
                .values
                .iter()
                .map(|(path, value)| format!("{path} = {}", canonical_json(value)))
                .collect();
            format!("{name} ({}): {}", found.id, values.join(", "))
        })
        .collect();
    let verb = if data.count == 1 { "matches" } else { "match" };
    lines.push(format!(
        "{} of {} entities {verb} `{}` in {} {}",
        data.count,
        data.entities,
        data.expression,
        data.scene,
        state::describe(tick)
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use ferro_ecs::{Component, Name, World};
    use ferro_testkit::expr::Expr;
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::{matches, parse_failure};

    #[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Debug)]
    struct Health {
        max: u32,
        current: Option<u32>,
    }

    fn snapshot() -> ferro_ecs::Snapshot {
        let mut world = World::new();
        world.register::<Health>().expect("register");
        world
            .spawn((
                Name::new("bot_1"),
                Health {
                    max: 150,
                    current: None,
                },
            ))
            .expect("spawn");
        world
            .spawn((
                Name::new("bot_2"),
                Health {
                    max: 100,
                    current: Some(20),
                },
            ))
            .expect("spawn");
        world.spawn(Name::new("floor")).expect("spawn");
        world.snapshot().expect("snapshot")
    }

    fn names(source: &str) -> Vec<String> {
        let expr = Expr::parse(source).expect("valid");
        matches(&expr, &snapshot())
            .expect("evaluates")
            .into_iter()
            .filter_map(|m| m.name)
            .collect()
    }

    #[test]
    fn missing_data_does_not_match() {
        assert_eq!(names("Health.max >= 100"), ["bot_1", "bot_2"]);
        assert_eq!(names("Health.max > 100"), ["bot_1"]);
        assert_eq!(names("Health.current < 50"), ["bot_2"], "null is missing");
        assert!(names("Weapon.ammo > 0").is_empty());
        let expr = Expr::parse("Health.max == 150").expect("valid");
        let found = matches(&expr, &snapshot()).expect("evaluates");
        assert_eq!(found[0].values["Health.max"], json!(150));
        assert_eq!(found[0].id.to_string(), "0v0");
    }

    #[test]
    fn the_live_evaluator_answers_like_ferro_query() {
        let found = super::live_query(&snapshot(), "Health.max >= 100").expect("evaluates");
        assert_eq!(found["count"], 2);
        assert_eq!(found["entities"], 3);
        assert_eq!(found["paths"], json!(["Health.max"]));
        assert_eq!(found["matches"][0]["name"], "bot_1");
        assert_eq!(found["matches"][1]["values"]["Health.max"], 100);
        let syntax = super::live_query(&snapshot(), "Health.max <").expect_err("incomplete");
        assert!(syntax.message.contains("column 13"), "{}", syntax.message);
        assert_eq!(syntax.diagnostics[0].column, Some(13));
        let types = super::live_query(&snapshot(), "Health.max == 'a'").expect_err("types");
        assert!(
            types.message.contains("entity `bot_1`"),
            "{}",
            types.message
        );
    }

    #[test]
    fn type_errors_and_syntax_errors_carry_the_column() {
        let expr = Expr::parse("Health.max == 'a'").expect("valid");
        let failure = matches(&expr, &snapshot()).expect_err("number vs string");
        assert_eq!(failure.kind, "validation");
        assert_eq!(failure.diagnostics[0].column, Some(12));
        assert!(
            failure.message.contains("entity `bot_1` at column 12"),
            "{}",
            failure.message
        );
        let error = Expr::parse("Health.max <").expect_err("incomplete");
        let failure = parse_failure("Health.max <", &error);
        assert_eq!(
            failure.message,
            "invalid expression `Health.max <` at column 13: expected a number or a path \
             after `<`, found end of input"
        );
        let diagnostic = &failure.diagnostics[0];
        assert_eq!((diagnostic.line, diagnostic.column), (Some(1), Some(13)));
        assert_eq!(diagnostic.found.as_deref(), Some("end of input"));
    }
}
