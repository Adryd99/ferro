//! Validation of a parsed bindings file: every problem becomes a [`Diagnostic`].

use std::collections::BTreeMap;

use ferro_core::Diagnostic;

use super::{Action, ActionKind, Binding, Bindings, BindingsFile, InputDecl};
use crate::device::Input;
use crate::key::Key;
use crate::locate::FieldIndex;
use crate::suggest;

/// Checks `file` and builds the canonical [`Bindings`], or returns every problem found.
/// `index` (the field positions of the source text) adds line and column to diagnostics.
pub(super) fn validate(
    file: &BindingsFile,
    path: &str,
    index: Option<&FieldIndex>,
) -> Result<Bindings, Vec<Diagnostic>> {
    let mut report = Report {
        path,
        index,
        diagnostics: Vec::new(),
    };
    let kinds = declared_actions(file, &mut report);
    let bindings = checked_bindings(file, &kinds, &mut report);
    if report.diagnostics.is_empty() {
        let actions = kinds
            .into_iter()
            .map(|(name, (kind, _))| Action {
                name: name.to_owned(),
                kind,
            })
            .collect();
        Ok(Bindings::from_parts(actions, bindings))
    } else {
        Err(report.diagnostics)
    }
}

/// Adds the field path to a parse error of a bindings file when ron did not give one: the
/// field written last before the error's position (`bindings[3].input` for `Key(KeyW)`).
pub(super) fn locate_parse_error(diagnostic: Diagnostic, index: &FieldIndex) -> Diagnostic {
    if diagnostic.field.is_some() {
        return diagnostic;
    }
    let (Some(line), Some(column)) = (diagnostic.line, diagnostic.column) else {
        return diagnostic;
    };
    let path = match index.field_before(line, column) {
        Some((name @ ("action" | "input" | "scale"), i)) => format!("bindings[{i}].{name}"),
        Some((name @ ("name" | "kind"), i)) => format!("actions[{i}].{name}"),
        _ => return diagnostic,
    };
    diagnostic.field(path)
}

/// Collects diagnostics, adding the file and the position of the offending field.
struct Report<'a> {
    path: &'a str,
    index: Option<&'a FieldIndex>,
    diagnostics: Vec<Diagnostic>,
}

impl Report<'_> {
    /// Records `diagnostic`, located at the `occurrence`-th field called `field_name`.
    fn push(&mut self, diagnostic: Diagnostic, field_name: &str, occurrence: usize) {
        let position = self
            .index
            .and_then(|index| index.find(field_name, occurrence));
        self.push_at(diagnostic, position);
    }

    /// Records a diagnostic about the optional field `field_name` of `bindings[i]`.
    fn push_binding_field(&mut self, diagnostic: Diagnostic, field_name: &str, i: usize) {
        let position = self
            .index
            .and_then(|index| index.find_sibling(field_name, "action", i));
        self.push_at(diagnostic, position);
    }

    fn push_at(&mut self, diagnostic: Diagnostic, position: Option<(u32, u32)>) {
        let mut diagnostic = diagnostic.in_file(self.path);
        if let Some((line, column)) = position {
            diagnostic = diagnostic.at(line, column);
        }
        self.diagnostics.push(diagnostic);
    }
}

/// Valid action names: letters, digits and `_`, not starting with a digit.
fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The declared actions by name, with their kind and declaration index.
fn declared_actions<'f>(
    file: &'f BindingsFile,
    report: &mut Report<'_>,
) -> BTreeMap<&'f str, (ActionKind, usize)> {
    let mut kinds = BTreeMap::new();
    for (i, decl) in file.actions.iter().enumerate() {
        let field = format!("actions[{i}].name");
        let found = format!("\"{}\"", decl.name);
        if !is_valid_name(&decl.name) {
            let diagnostic = Diagnostic::error(format!("invalid action name `{}`", decl.name))
                .field(field)
                .expected("letters, digits and `_`, not starting with a digit (e.g. `MoveForward`)")
                .found(found);
            report.push(diagnostic, "name", i);
        } else if let Some((_, first)) = kinds.get(decl.name.as_str()) {
            let diagnostic = Diagnostic::error(format!(
                "action `{}` is declared twice (first at actions[{first}])",
                decl.name
            ))
            .field(field)
            .expected("each action declared once")
            .found(found);
            report.push(diagnostic, "name", i);
        } else {
            kinds.insert(decl.name.as_str(), (decl.kind, i));
        }
    }
    kinds
}

/// Which family of inputs an `Axis2` action listens to (their units differ).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis2Source {
    Mouse,
    Stick,
}

/// The physical elements an input reads: a gamepad stick is its two axes, any other input is
/// itself. Two bindings that share an element would let one input drive two actions.
fn elements(input: Input) -> impl Iterator<Item = Input> {
    let (first, second) = match input {
        Input::GamepadStick(stick) => {
            let (x, y) = stick.axes();
            (Input::GamepadAxis(x), Some(Input::GamepadAxis(y)))
        }
        other => (other, None),
    };
    std::iter::once(first).chain(second)
}

/// The valid bindings of `file`; problems go to `report`.
fn checked_bindings(
    file: &BindingsFile,
    kinds: &BTreeMap<&str, (ActionKind, usize)>,
    report: &mut Report<'_>,
) -> Vec<Binding> {
    // Every element already read by a binding: the binding's index and its input.
    let mut used: BTreeMap<Input, (usize, Input)> = BTreeMap::new();
    let mut axis2_sources: BTreeMap<&str, (Axis2Source, usize)> = BTreeMap::new();
    let mut bindings = Vec::new();
    for (i, decl) in file.bindings.iter().enumerate() {
        let kind = kinds.get(decl.action.as_str()).map(|(kind, _)| *kind);
        if kind.is_none() {
            report.push(unknown_action(i, &decl.action, kinds), "action", i);
        }
        let input = match resolve(&decl.input) {
            Ok(input) => Some(input),
            Err(name) => {
                report.push(unknown_key(i, name), "input", i);
                None
            }
        };
        let (Some(kind), Some(input)) = (kind, input) else {
            continue;
        };
        let clash = elements(input).find_map(|element| {
            used.get(&element)
                .map(|&(first, other)| (element, first, other))
        });
        if let Some((element, first, other)) = clash {
            report.push(duplicate(i, input, element, first, other, file), "input", i);
            continue;
        }
        for element in elements(input) {
            used.insert(element, (i, input));
        }
        if !accepts(kind, input) {
            report.push(incompatible(i, &decl.action, kind, input), "input", i);
            continue;
        }
        if kind == ActionKind::Axis2 {
            let source = if input == Input::MouseMotion {
                Axis2Source::Mouse
            } else {
                Axis2Source::Stick
            };
            match axis2_sources.get(decl.action.as_str()) {
                Some(&(other, first)) if other != source => {
                    let diagnostic = Diagnostic::error(format!(
                        "action `{}` mixes mouse motion and a gamepad stick (also bound at \
                         bindings[{first}]): mouse counts and stick positions have different units",
                        decl.action
                    ))
                    .field(format!("bindings[{i}].input"))
                    .expected("only MouseMotion or only GamepadStick inputs on one Axis2 action")
                    .found(input.to_string());
                    report.push(diagnostic, "input", i);
                    continue;
                }
                Some(_) => {}
                None => {
                    axis2_sources.insert(decl.action.as_str(), (source, i));
                }
            }
        }
        let scale = match (kind, decl.scale) {
            (_, None) => 1.0,
            (ActionKind::Axis1, Some(scale)) if scale.is_finite() && scale != 0.0 => scale,
            (ActionKind::Axis1, Some(scale)) => {
                let diagnostic = Diagnostic::error("`scale` must be a finite number other than 0")
                    .field(format!("bindings[{i}].scale"))
                    .expected("a number such as 1.0 or -1.0")
                    .found(format!("{scale:?}"));
                report.push_binding_field(diagnostic, "scale", i);
                continue;
            }
            (_, Some(scale)) => {
                let diagnostic = Diagnostic::error(format!(
                    "`scale` only applies to Axis1 actions; `{}` is {kind:?}",
                    decl.action
                ))
                .field(format!("bindings[{i}].scale"))
                .expected("no `scale`")
                .found(format!("{scale:?}"));
                report.push_binding_field(diagnostic, "scale", i);
                continue;
            }
        };
        bindings.push(Binding {
            action: decl.action.clone(),
            input,
            scale,
        });
    }
    bindings
}

/// The typed input, or the unknown key name.
fn resolve(decl: &InputDecl) -> Result<Input, &str> {
    Ok(match decl {
        InputDecl::Key(name) => Input::Key(Key::from_name(name).ok_or(name.as_str())?),
        InputDecl::MouseButton(button) => Input::MouseButton(*button),
        InputDecl::MouseMotion => Input::MouseMotion,
        InputDecl::Wheel(direction) => Input::Wheel(*direction),
        InputDecl::GamepadButton(button) => Input::GamepadButton(*button),
        InputDecl::GamepadAxis(axis) => Input::GamepadAxis(*axis),
        InputDecl::GamepadStick(stick) => Input::GamepadStick(*stick),
    })
}

/// Whether `input` can drive an action of `kind` (ADR-0050).
fn accepts(kind: ActionKind, input: Input) -> bool {
    match kind {
        ActionKind::Button => matches!(
            input,
            Input::Key(_) | Input::MouseButton(_) | Input::Wheel(_) | Input::GamepadButton(_)
        ),
        ActionKind::Axis1 => matches!(
            input,
            Input::Key(_) | Input::MouseButton(_) | Input::GamepadButton(_) | Input::GamepadAxis(_)
        ),
        ActionKind::Axis2 => matches!(input, Input::MouseMotion | Input::GamepadStick(_)),
    }
}

fn unknown_action(i: usize, name: &str, kinds: &BTreeMap<&str, (ActionKind, usize)>) -> Diagnostic {
    let declared: Vec<&str> = kinds.keys().copied().collect();
    let message = match suggest::closest(name, declared.iter().copied()) {
        Some(close) => format!("unknown action `{name}` (did you mean `{close}`?)"),
        None => format!("unknown action `{name}`"),
    };
    let expected = if declared.is_empty() {
        "an action declared in `actions`".to_owned()
    } else {
        let list: Vec<String> = declared.iter().map(|n| format!("`{n}`")).collect();
        format!("one of the declared actions: {}", list.join(", "))
    };
    Diagnostic::error(message)
        .field(format!("bindings[{i}].action"))
        .expected(expected)
        .found(format!("\"{name}\""))
}

/// Binding `i` (`input`) reads `element`, which binding `first` (`other`) already reads.
fn duplicate(
    i: usize,
    input: Input,
    element: Input,
    first: usize,
    other: Input,
    file: &BindingsFile,
) -> Diagnostic {
    let action = &file.bindings[first].action;
    let message = if other == input {
        format!(
            "duplicate binding: {input} is already bound at bindings[{first}] (action `{action}`)"
        )
    } else if element == input {
        // An axis that a stick bound earlier already reads.
        format!(
            "duplicate binding: {input} is already read by {other} at bindings[{first}] \
             (action `{action}`)"
        )
    } else {
        // A stick whose axis was bound earlier on its own.
        format!(
            "duplicate binding: {input} reads {element}, already bound at bindings[{first}] \
             (action `{action}`)"
        )
    };
    Diagnostic::error(message)
        .field(format!("bindings[{i}].input"))
        .expected(
            "each input bound to at most one action (a GamepadStick counts as its two \
             GamepadAxis)",
        )
        .found(input.to_string())
}

fn unknown_key(i: usize, name: &str) -> Diagnostic {
    let message = match Key::suggest(name) {
        Some(key) => format!("unknown key `{name}` (did you mean `{key}`?)"),
        None => format!("unknown key `{name}`"),
    };
    Diagnostic::error(message)
        .field(format!("bindings[{i}].input"))
        .expected(
            "a winit KeyCode name such as \"KeyW\", \"Space\", \"ShiftLeft\", \"Digit1\" or \"F1\"",
        )
        .found(format!("\"{name}\""))
}

fn incompatible(i: usize, action: &str, kind: ActionKind, input: Input) -> Diagnostic {
    let expected = match kind {
        ActionKind::Button => "for a Button action: Key, MouseButton, Wheel or GamepadButton",
        ActionKind::Axis1 => "for an Axis1 action: Key, MouseButton, GamepadButton or GamepadAxis",
        ActionKind::Axis2 => {
            "for an Axis2 action: MouseMotion or GamepadStick (keys drive two Axis1 actions, \
             e.g. MoveForward and MoveRight)"
        }
    };
    Diagnostic::error(format!(
        "{input} cannot drive the {kind:?} action `{action}`"
    ))
    .field(format!("bindings[{i}].input"))
    .expected(expected)
    .found(input.to_string())
}

#[cfg(test)]
mod tests {
    use crate::bindings::Bindings;

    fn errors(text: &str) -> Vec<ferro_core::Diagnostic> {
        Bindings::from_ron(text, "input/bindings.ron").expect_err("invalid")
    }

    #[test]
    fn reports_every_problem_with_position_and_suggestion() {
        let text = r#"Bindings(
    actions: [
        (name: "Fire", kind: Button),
        (name: "Look", kind: Axis2),
        (name: "Fire", kind: Axis1),
        (name: "2Fast", kind: Button),
    ],
    bindings: [
        (action: "Fier", input: MouseButton(Left)),
        (action: "Fire", input: Key("W")),
        (action: "Fire", input: Key("Space")),
        (action: "Look", input: Key("Space")),
        (action: "Fire", input: MouseMotion),
        (action: "Fire", input: MouseButton(Right), scale: 2.0),
    ],
)"#;
        let errors = errors(text);
        let summary: Vec<(Option<u32>, Option<&str>, &str)> = errors
            .iter()
            .map(|d| (d.line, d.field.as_deref(), d.message.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (
                    Some(5),
                    Some("actions[2].name"),
                    "action `Fire` is declared twice (first at actions[0])"
                ),
                (
                    Some(6),
                    Some("actions[3].name"),
                    "invalid action name `2Fast`"
                ),
                (
                    Some(9),
                    Some("bindings[0].action"),
                    "unknown action `Fier` (did you mean `Fire`?)"
                ),
                (
                    Some(10),
                    Some("bindings[1].input"),
                    "unknown key `W` (did you mean `KeyW`?)"
                ),
                (
                    Some(12),
                    Some("bindings[3].input"),
                    "duplicate binding: Key(\"Space\") is already bound at bindings[2] (action `Fire`)"
                ),
                (
                    Some(13),
                    Some("bindings[4].input"),
                    "MouseMotion cannot drive the Button action `Fire`"
                ),
                (
                    Some(14),
                    Some("bindings[5].scale"),
                    "`scale` only applies to Axis1 actions; `Fire` is Button"
                ),
            ]
        );
        assert!(errors.iter().all(|d| d.is_error()));
        assert!(
            errors
                .iter()
                .all(|d| d.file.as_deref() == Some("input/bindings.ron"))
        );
        assert_eq!(errors[3].found.as_deref(), Some("\"W\""));
        assert_eq!(
            errors[2].expected.as_deref(),
            Some("one of the declared actions: `Fire`, `Look`")
        );
        assert_eq!(errors[6].column, Some(53), "points at the `scale` field");
    }

    #[test]
    fn axis_rules() {
        let text = r#"Bindings(
    actions: [(name: "Move", kind: Axis1), (name: "Look", kind: Axis2)],
    bindings: [
        (action: "Move", input: Key("KeyW"), scale: 0.0),
        (action: "Move", input: GamepadAxis(LeftStickY), scale: -1.0),
        (action: "Look", input: MouseMotion),
        (action: "Look", input: GamepadStick(Right)),
        (action: "Look", input: Key("KeyQ")),
        (action: "Move", input: Wheel(Up)),
    ],
)"#;
        let errors = errors(text);
        let summary: Vec<(Option<u32>, &str)> = errors
            .iter()
            .map(|d| (d.line, d.field.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            summary,
            [
                (Some(4), "bindings[0].scale"),
                (Some(7), "bindings[3].input"),
                (Some(8), "bindings[4].input"),
                (Some(9), "bindings[5].input"),
            ]
        );
        assert!(
            errors[1]
                .message
                .contains("mixes mouse motion and a gamepad stick")
        );
        assert!(
            errors[2]
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("keys drive two Axis1 actions")),
            "{:?}",
            errors[2]
        );
    }

    #[test]
    fn scale_errors_point_at_their_own_binding() {
        // An explicit `scale: None` writes the field but has no value: the error of the next
        // binding must still point at the next binding's line.
        let text = r#"Bindings(
    actions: [(name: "Move", kind: Axis1), (name: "Fire", kind: Button)],
    bindings: [
        (action: "Move", input: Key("KeyW"), scale: None),
        (action: "Fire", input: MouseButton(Left), scale: 2.0),
        (scale: 0.0, action: "Move", input: Key("KeyS")),
    ],
)"#;
        let errors = errors(text);
        let summary: Vec<(Option<u32>, Option<u32>, Option<&str>)> = errors
            .iter()
            .map(|d| (d.line, d.column, d.field.as_deref()))
            .collect();
        assert_eq!(
            summary,
            [
                (Some(5), Some(52), Some("bindings[1].scale")),
                (Some(6), Some(10), Some("bindings[2].scale")),
            ]
        );
    }

    #[test]
    fn a_stick_and_one_of_its_axes_are_the_same_input() {
        let text = r#"Bindings(
    actions: [
        (name: "Look", kind: Axis2),
        (name: "Turn", kind: Axis1),
        (name: "Aim", kind: Axis2),
    ],
    bindings: [
        (action: "Look", input: GamepadStick(Left)),
        (action: "Turn", input: GamepadAxis(LeftStickX)),
        (action: "Turn", input: GamepadAxis(RightStickY)),
        (action: "Aim", input: GamepadStick(Right)),
        (action: "Aim", input: GamepadStick(Left)),
    ],
)"#;
        let errors = errors(text);
        let summary: Vec<(Option<u32>, &str)> = errors
            .iter()
            .map(|d| (d.line, d.message.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (
                    Some(9),
                    "duplicate binding: GamepadAxis(LeftStickX) is already read by \
                     GamepadStick(Left) at bindings[0] (action `Look`)"
                ),
                (
                    Some(11),
                    "duplicate binding: GamepadStick(Right) reads GamepadAxis(RightStickY), \
                     already bound at bindings[2] (action `Turn`)"
                ),
                (
                    Some(12),
                    "duplicate binding: GamepadStick(Left) is already bound at bindings[0] \
                     (action `Look`)"
                ),
            ]
        );
        assert!(
            errors[0]
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("a GamepadStick counts as its two GamepadAxis"))
        );
    }

    #[test]
    fn syntax_errors_come_from_ron() {
        let errors =
            errors("Bindings(actions: [], bindings: [(action: \"X\", inptu: MouseMotion)])");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].line, Some(1));
        assert_eq!(errors[0].found.as_deref(), Some("`inptu`"));
        let errors = Bindings::from_ron(
            "Bindings(actions: [(name: \"X\", kind: Trigger)], bindings: [])",
            "a.ron",
        )
        .expect_err("bad kind");
        assert_eq!(
            errors[0].expected.as_deref(),
            Some("one of `Button`, `Axis1`, `Axis2`")
        );
    }

    #[test]
    fn empty_bindings_are_valid() {
        let bindings =
            Bindings::from_ron("Bindings(actions: [], bindings: [])", "a.ron").expect("valid");
        assert!(bindings.actions().is_empty());
        assert!(bindings.bindings().is_empty());
    }
}
