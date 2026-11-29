//! The scenario example of design §9 parses verbatim, validates, and evaluates to a report
//! that names the failed assertion, the actual value, the tick and the screenshot.

use std::path::PathBuf;

use ferro_testkit::scenario::{
    ActionName, ErrorSource, EventRecord, Expectation, Outcome, RunError, RunRecord, Scenario,
    ScenarioInput, Snapshot, evaluate,
};
use serde_json::json;

/// Copied byte for byte from design §9 (checked against the document below).
const DESIGN_EXAMPLE: &str = r#"// scenarios/bot_dies_to_headshot.ron
Scenario(
    scene: "scenes/range_a.ron",
    seed: 7,
    input: Script([
        (tick: 0,  look_at: "bot_1/head"),
        (tick: 10, action: Fire),
    ]),
    run_ticks: 60,
    expect: [
        At(tick: 12, entity: "bot_1", check: "Health.current == 0"),
        Event(kind: "Kill", by: "player", within_ticks: (10, 14)),
        NoErrors,
    ],
    shots: [12],
)
"#;

const FILE: &str = "scenarios/bot_dies_to_headshot.ron";

fn example() -> Scenario {
    Scenario::parse(DESIGN_EXAMPLE, FILE).expect("the design example parses")
}

fn event(tick: u64, kind: &str, by: Option<&str>, entity: Option<&str>) -> EventRecord {
    EventRecord {
        tick,
        kind: kind.to_owned(),
        entity: entity.map(str::to_owned),
        by: by.map(str::to_owned),
        fields: Default::default(),
    }
}

fn record(bot_health: i64, kill_tick: u64) -> RunRecord {
    RunRecord {
        snapshots: vec![Snapshot {
            tick: 12,
            entities: [
                (
                    "bot_1".to_owned(),
                    json!({"Health": {"current": bot_health, "max": 150}}),
                ),
                ("player".to_owned(), json!({"Health": {"current": 100}})),
            ]
            .into_iter()
            .collect(),
        }],
        events: vec![
            event(10, "Shot", Some("player"), None),
            event(kill_tick, "Kill", Some("player"), Some("bot_1")),
        ],
        errors: Vec::new(),
        shots: [(12, PathBuf::from("out/shots/12.png"))]
            .into_iter()
            .collect(),
        ..RunRecord::default()
    }
}

#[test]
fn the_example_is_the_one_in_the_design() {
    let design = include_str!("../../../docs/design.md");
    let block = DESIGN_EXAMPLE.trim_end();
    assert!(
        design.contains(block),
        "design §9 example changed: update DESIGN_EXAMPLE"
    );
}

#[test]
fn the_design_example_parses_into_the_expected_structure() {
    let scenario = example();
    assert_eq!(scenario.scene.path(), "scenes/range_a.ron");
    assert_eq!(scenario.seed, 7);
    assert_eq!(scenario.run_ticks, 60);
    assert_eq!(scenario.shots, [12]);
    let ScenarioInput::Script(steps) = &scenario.input else {
        panic!("expected a script, found {:?}", scenario.input);
    };
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].tick, 0);
    let target = steps[0].look_at.as_ref().expect("look_at");
    assert_eq!((target.entity(), target.part()), ("bot_1", Some("head")));
    assert_eq!(steps[1].tick, 10);
    assert_eq!(
        steps[1].action,
        Some(ActionName::new("Fire").expect("valid"))
    );
    assert_eq!(steps[1].held_ticks(), 1);
    assert_eq!(scenario.expect.len(), 3);
    assert!(matches!(
        &scenario.expect[0],
        Expectation::At { tick: 12, entity, check }
            if entity == "bot_1" && check.source() == "Health.current == 0"
    ));
    assert_eq!(
        scenario.expect[1],
        Expectation::Event {
            kind: "Kill".to_owned(),
            by: Some("player".to_owned()),
            entity: None,
            within_ticks: Some((10, 14)),
        }
    );
    assert_eq!(scenario.expect[2], Expectation::NoErrors);
    assert!(scenario.validate(FILE).is_empty());
    assert_eq!(
        scenario.snapshot_ticks().into_iter().collect::<Vec<_>>(),
        [12]
    );
    assert_eq!(scenario.shot_ticks().into_iter().collect::<Vec<_>>(), [12]);
    assert_eq!(
        scenario.expect[1].to_string(),
        "Event(kind: \"Kill\", by: \"player\", within_ticks: (10, 14))"
    );
}

#[test]
fn a_run_that_matches_passes() {
    let report = evaluate(&example(), &record(0, 12));
    report.assert_passed();
    assert_eq!(report.counts.passed, 3);
    let kill = &report.expectations[1];
    assert_eq!(kill.tick, Some(12));
    assert_eq!(kill.screenshot, Some(PathBuf::from("out/shots/12.png")));
}

#[test]
fn a_failed_run_reports_assertion_actual_value_tick_and_screenshot() {
    let mut run = record(150, 22);
    run.errors.push(RunError {
        tick: Some(11),
        message: "missing material `materials/bot_red.ron`".to_owned(),
    });
    let report = evaluate(&example(), &run);
    assert!(!report.passed);
    assert_eq!(
        (
            report.counts.passed,
            report.counts.failed,
            report.counts.errors
        ),
        (0, 3, 0)
    );

    let health = &report.expectations[0];
    assert_eq!(health.outcome, Outcome::Failed);
    assert_eq!(health.tick, Some(12));
    assert_eq!(health.actual, Some(json!({"Health.current": 150})));
    assert_eq!(health.screenshot, Some(PathBuf::from("out/shots/12.png")));
    assert_eq!(
        health.message,
        "`Health.current == 0` is false for `bot_1` at tick 12 (Health.current = 150)"
    );

    let kill = &report.expectations[1];
    assert_eq!(kill.outcome, Outcome::Failed);
    assert_eq!(
        kill.message,
        "no `Kill` event by `player` within ticks 10..=14; `Kill` events: tick 22 (by \
         `player`, on `bot_1`)"
    );
    assert_eq!(kill.tick, Some(10));
    assert_eq!(kill.screenshot, Some(PathBuf::from("out/shots/12.png")));
    assert_eq!(
        kill.actual.as_ref().map(|a| a[0]["tick"].clone()),
        Some(json!(22))
    );

    let errors = &report.expectations[2];
    assert_eq!(errors.tick, Some(11));
    assert!(
        errors.message.contains("missing material"),
        "{}",
        errors.message
    );

    let text = report.to_string();
    assert!(text.starts_with("0 passed, 3 failed, 0 errors"), "{text}");
    assert!(
        text.contains("[0] FAILED At(tick: 12, entity: \"bot_1\", check: \"Health.current == 0\")"),
        "{text}"
    );
    assert!(text.contains("screenshot: out/shots/12.png"), "{text}");

    let json = serde_json::to_value(&report).expect("report serializes");
    assert_eq!(json["expectations"][0]["outcome"], "failed");
    assert_eq!(json["expectations"][0]["expectation"]["At"]["tick"], 12);
}

#[test]
fn missing_entities_and_snapshots_are_explained() {
    let mut despawned = record(0, 12);
    despawned.snapshots[0].entities.remove("bot_1");
    let report = evaluate(&example(), &despawned);
    let at = &report.expectations[0];
    assert_eq!(at.outcome, Outcome::Failed);
    assert_eq!(
        at.message,
        "entity `bot_1` does not exist at tick 12 (entities: player)"
    );

    let mut not_captured = record(0, 12);
    not_captured.snapshots.clear();
    let report = evaluate(&example(), &not_captured);
    assert_eq!(report.expectations[0].outcome, Outcome::Error);
    assert_eq!(
        report.expectations[0].error_source,
        Some(ErrorSource::Runner)
    );
    assert_eq!(report.counts.errors, 1);
    assert!(!report.passed);

    let mut renamed = record(0, 12);
    renamed.snapshots[0]
        .entities
        .insert("bot_1".to_owned(), json!({"Hp": {"current": 0}}));
    let at = &evaluate(&example(), &renamed).expectations[0];
    assert_eq!(at.outcome, Outcome::Failed);
    assert!(
        at.message
            .ends_with("column 1: no component `Health` (components: Hp)"),
        "{}",
        at.message
    );

    // A check of the wrong type is a mistake in the scenario, not a gameplay failure.
    let mut text = record(0, 12);
    text.snapshots[0]
        .entities
        .insert("bot_1".to_owned(), json!({"Health": {"current": "zero"}}));
    let at = &evaluate(&example(), &text).expectations[0];
    assert_eq!(at.outcome, Outcome::Error);
    assert_eq!(at.error_source, Some(ErrorSource::Scenario));
    assert_eq!(at.actual, Some(json!({"Health.current": "zero"})));
    assert!(
        at.message
            .ends_with("`==` cannot compare string \"zero\" with number 0"),
        "{}",
        at.message
    );
}

#[test]
fn round_trips_through_ron_and_json() {
    let scenario = example();
    let ron = ferro_core::to_ron(&scenario).expect("to RON");
    assert_eq!(
        Scenario::parse(&ron, FILE).expect("back from RON"),
        scenario
    );
    let json = serde_json::to_value(&scenario).expect("to JSON");
    assert_eq!(json["input"]["Script"][1]["action"], "Fire");
    let back: Scenario = serde_json::from_value(json).expect("back from JSON");
    assert_eq!(back, scenario);
}

#[test]
fn json_schema_describes_the_format() {
    let schema = serde_json::to_value(schemars::schema_for!(Scenario)).expect("schema");
    let text = schema.to_string();
    for name in [
        "run_ticks",
        "within_ticks",
        "look_at",
        "hold_ticks",
        "NoErrors",
        "Recording",
    ] {
        assert!(text.contains(name), "schema lacks {name}");
    }
    assert_eq!(schema["additionalProperties"], json!(false));
}
