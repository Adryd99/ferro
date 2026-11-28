//! A structured diagnostic for an invalid `check` in a scenario file (principle 6).
//!
//! An expression that does not parse fails the deserialization of the scenario with a plain
//! message at the position of its string. To report it like every other content error, a
//! second, lenient pass reads only the checks: it finds which expectation failed, then the
//! diagnostic gets its field (`expect[i].check`), what was expected, what was found and,
//! when the file holds the expression verbatim (no escapes), the column of the problem;
//! otherwise it keeps the position the RON parser reported, inside the string.

use ferro_core::Diagnostic;
use serde::Deserialize;

use crate::expr::{Expr, ParseError, invalid_check_message};

/// The `check` strings of a scenario file; every other field is skipped.
#[derive(Deserialize)]
#[serde(rename = "Scenario")]
struct CheckSources {
    #[serde(default)]
    expect: Vec<CheckSource>,
}

/// One expectation, reduced to its check (the variants of `Expectation`).
#[derive(Deserialize)]
enum CheckSource {
    At { check: String },
    Event {},
    NoErrors,
}

/// Adds field, expected, found and the exact column to `diagnostic` when it reports an
/// invalid check of `text`; any other diagnostic is returned unchanged.
pub(super) fn locate(diagnostic: Diagnostic, text: &str, file: &str) -> Diagnostic {
    let Ok(sources) = ferro_core::from_ron::<CheckSources>(text, file) else {
        return diagnostic;
    };
    // Expectations are read in file order, so the first invalid check is the one the strict
    // parse stopped at, unless it stopped earlier for another reason (the message differs).
    let first_invalid = sources
        .expect
        .iter()
        .enumerate()
        .find_map(|(index, expectation)| match expectation {
            CheckSource::At { check } => Expr::parse(check).err().map(|err| (index, check, err)),
            CheckSource::Event {} | CheckSource::NoErrors => None,
        });
    let Some((index, source, err)) = first_invalid else {
        return diagnostic;
    };
    if diagnostic.message != invalid_check_message(source, &err) {
        return diagnostic;
    }
    let column = diagnostic
        .line
        .zip(diagnostic.column)
        .and_then(|(line, column)| problem_column(text, line, column, source, &err));
    let mut located = diagnostic.field(format!("expect[{index}].check"));
    located.message = format!(
        "invalid check `{source}` at column {} of the check",
        err.column
    );
    if column.is_some() {
        located.column = column;
    }
    located.expected(err.expected).found(err.found)
}

/// The file column of the problem, when the string at `line`:`column` (the first character
/// after the opening quote, where the RON parser reports it) is `source` written verbatim.
fn problem_column(
    text: &str,
    line: u32,
    column: u32,
    source: &str,
    err: &ParseError,
) -> Option<u32> {
    let line_text = text
        .lines()
        .nth(usize::try_from(line).ok()?.checked_sub(1)?)?;
    let start = usize::try_from(column).ok()?.checked_sub(1)?;
    let mut chars = line_text.chars().skip(start.checked_sub(1)?);
    let quote = chars.next()?;
    let rest: String = chars.collect();
    if quote != '"' || !rest.starts_with(source) {
        return None;
    }
    column.checked_add(u32::try_from(err.column.checked_sub(1)?).ok()?)
}

#[cfg(test)]
mod tests {
    use ferro_core::Diagnostic;

    use crate::scenario::Scenario;

    const FILE: &str = "scenarios/check.ron";

    fn error(text: &str) -> Diagnostic {
        Scenario::parse(text, FILE).expect_err("invalid check")
    }

    /// The character of `text` at the diagnostic's line and column.
    fn pointed_at(text: &str, err: &Diagnostic) -> Option<char> {
        let line = usize::try_from(err.line?).ok()?;
        let column = usize::try_from(err.column?).ok()?;
        text.lines().nth(line - 1)?.chars().nth(column - 1)
    }

    #[test]
    fn an_invalid_check_names_its_field_and_points_at_the_problem() {
        let text = "Scenario(\n    scene: \"scenes/a.ron\",\n    seed: 1,\n    \
                    input: Script([(tick: 0, look_at: \"bot_1/head\"), (tick: 1, action: Fire)]),\n    \
                    run_ticks: 10,\n    expect: [\n        NoErrors,\n        \
                    Event(kind: \"Kill\", by: \"player\", within_ticks: (1, 5)),\n        \
                    At(tick: 1, entity: \"bot_1\", check: \"Health.current = 0\"),\n    ],\n)\n";
        let err = error(text);
        assert_eq!(err.file.as_deref(), Some(FILE));
        // The check starts at column 46 of line 9; its `=` is column 16 of the check.
        assert_eq!((err.line, err.column), (Some(9), Some(46 + 16 - 1)));
        assert_eq!(pointed_at(text, &err), Some('='));
        assert_eq!(err.field.as_deref(), Some("expect[2].check"));
        assert_eq!(
            err.expected.as_deref(),
            Some("`==` (a single `=` is not an operator)")
        );
        assert_eq!(err.found.as_deref(), Some("`=`"));
        assert_eq!(
            err.to_string(),
            "scenarios/check.ron:9:61: error: invalid check `Health.current = 0` at column 16 \
             of the check (field `expect[2].check`, expected `==` (a single `=` is not an \
             operator), found `=`)"
        );
    }

    #[test]
    fn raw_strings_point_at_the_problem_too() {
        let text = "(scene: \"scenes/a.ron\", seed: 1, \
                    input: Recording(\"recordings/peek.input.ron\"), run_ticks: 5, shots: [1], \
                    expect: [At(tick: 1, entity: \"a\", check: r#\"Name.value == \"x\" # 1\"#)])";
        let err = error(text);
        assert_eq!(err.field.as_deref(), Some("expect[0].check"));
        assert_eq!(pointed_at(text, &err), Some('#'));
    }

    #[test]
    fn escaped_strings_keep_the_position_of_the_string() {
        let text = "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 5, \
                    expect: [At(tick: 1, entity: \"a\", check: \"Name.value == \\\"x\\\" &&\")])";
        let err = error(text);
        assert_eq!(err.field.as_deref(), Some("expect[0].check"));
        assert_eq!(err.expected.as_deref(), Some("an expression after `&&`"));
        assert_eq!(err.found.as_deref(), Some("end of input"));
        assert_eq!(err.line, Some(1));
        let column = err.column.expect("a column");
        let string_start =
            u32::try_from(text.find("Name.value").expect("check") + 1).expect("short line");
        assert!(column >= string_start, "{column} is inside the string");
    }

    #[test]
    fn other_errors_are_left_alone() {
        // The unknown field comes first, so it is what the strict parse reports.
        let err = error(
            "(scene: \"scenes/a.ron\", seed: 1, run_ticks: 5, \
             expect: [Event(kind: \"Kill\", whithin: (1, 2)), \
             At(tick: 1, entity: \"a\", check: \"A.b = 1\")])",
        );
        assert_eq!(err.found.as_deref(), Some("`whithin`"));
        assert_eq!(err.field.as_deref(), Some("Event.whithin"));
    }
}
