//! `input/bindings.ron`: the actions a game reads and the inputs that drive them (ADR-0050).
//!
//! [`BindingsFile`] is the file as written (names are strings); [`Bindings`] is the validated,
//! canonical form the accumulator uses. Validation reports every problem at once as
//! [`Diagnostic`]s with file, line, field, what was expected and what was found.

mod validate;

use std::fmt;
use std::path::Path;

use ferro_core::{Diagnostic, RonSlice};
use ferro_ecs::Resource;
use schemars::JsonSchema;
use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::xxh3_64;

use crate::device::{GamepadAxis, GamepadButton, GamepadStick, Input, MouseButton, WheelDirection};
use crate::file::{self, FileError};
use crate::key::Key;

/// How an action reports its state to the game.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum ActionKind {
    /// Down or up, with presses and releases (`Fire`, `Jump`).
    Button,
    /// One value in [-1, 1] (`MoveForward`: `KeyW` gives +1, `KeyS` with `scale: -1.0` gives -1).
    Axis1,
    /// Two values: raw mouse counts of the tick (`Look`) or the position of a gamepad stick.
    Axis2,
}

/// `input/bindings.ron` as written: action declarations and bindings that refer to them by name.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename = "Bindings", deny_unknown_fields)]
pub struct BindingsFile {
    /// Every action the game reads.
    pub actions: Vec<ActionDecl>,
    /// Which input drives which action; each input appears at most once.
    pub bindings: Vec<BindingDecl>,
}

/// One action declaration: `(name: "Fire", kind: Button)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionDecl {
    /// Name the game reads (`Fire`): letters, digits and `_`, not starting with a digit.
    pub name: String,
    /// `Button`, `Axis1` or `Axis2`.
    pub kind: ActionKind,
}

/// One binding: `(action: "MoveForward", input: Key("KeyS"), scale: -1.0)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BindingDecl {
    /// The action this input drives.
    pub action: String,
    /// The key, button, motion, wheel direction or gamepad element.
    pub input: InputDecl,
    /// Only for `Axis1` actions: the value of a held button (default 1) or the factor applied
    /// to a gamepad axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
}

/// An input as written in `bindings.ron`. Keys are names (`Key("KeyW")`), checked against
/// [`Key`] after parsing so that every unknown key is reported, with a suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum InputDecl {
    /// A keyboard key by winit `KeyCode` name: `Key("KeyW")`, `Key("Space")`.
    Key(
        #[serde(deserialize_with = "key_name")]
        #[schemars(with = "Key")]
        String,
    ),
    /// A mouse button: `MouseButton(Left)`.
    MouseButton(MouseButton),
    /// Raw mouse motion in counts, for an `Axis2` action such as `Look`.
    MouseMotion,
    /// A wheel direction, for a `Button` action: `Wheel(Down)`.
    Wheel(WheelDirection),
    /// A gamepad button: `GamepadButton(South)`.
    GamepadButton(GamepadButton),
    /// A gamepad axis, for an `Axis1` action: `GamepadAxis(LeftStickY)`.
    GamepadAxis(GamepadAxis),
    /// A gamepad stick, for an `Axis2` action: `GamepadStick(Right)`.
    GamepadStick(GamepadStick),
}

/// Reads the name inside `Key(...)`: a string. A name without quotes (`Key(KeyW)`, the usual
/// RON enum syntax) fails with an error that says to quote it, not ron's bare "Expected string".
fn key_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    struct KeyName;

    impl Visitor<'_> for KeyName {
        type Value = String;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a key name in quotes, e.g. Key(\"KeyW\")")
        }

        fn visit_str<E: de::Error>(self, name: &str) -> Result<String, E> {
            Ok(name.to_owned())
        }

        fn visit_string<E: de::Error>(self, name: String) -> Result<String, E> {
            Ok(name)
        }

        fn visit_unit<E: de::Error>(self) -> Result<String, E> {
            // ron reads a bare identifier here as a unit value.
            Err(E::invalid_type(
                de::Unexpected::Other("a name without quotes"),
                &self,
            ))
        }
    }

    deserializer.deserialize_any(KeyName)
}

impl From<Input> for InputDecl {
    fn from(input: Input) -> Self {
        match input {
            Input::Key(key) => Self::Key(key.name().to_owned()),
            Input::MouseButton(button) => Self::MouseButton(button),
            Input::MouseMotion => Self::MouseMotion,
            Input::Wheel(direction) => Self::Wheel(direction),
            Input::GamepadButton(button) => Self::GamepadButton(button),
            Input::GamepadAxis(axis) => Self::GamepadAxis(axis),
            Input::GamepadStick(stick) => Self::GamepadStick(stick),
        }
    }
}

/// A declared action.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Action {
    /// Name the game reads.
    pub name: String,
    /// How the action reports its state.
    pub kind: ActionKind,
}

/// A validated binding.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// The declared action this input drives.
    pub action: String,
    /// The input, compatible with the action's kind.
    pub input: Input,
    /// Contribution factor (1 unless an `Axis1` binding says otherwise).
    pub scale: f32,
}

/// Validated bindings in canonical order: actions sorted by name, bindings by (action, input).
/// The order of the file changes neither the behavior nor [`Bindings::hash`].
///
/// In a world it is a resource that is not simulated state (ADR-0052): frames hold actions, not
/// keys, so a remap leaves the state hashes alone; the hash goes into recordings instead.
#[derive(Debug, Clone, PartialEq, Default, Resource)]
pub struct Bindings {
    actions: Vec<Action>,
    bindings: Vec<Binding>,
}

impl Bindings {
    /// Parses and validates the text of a bindings file; `file` names it in diagnostics, which
    /// have the line, the column and the field path (`bindings[3].input`, ADR-0093).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let text = file::without_bom(text);
        let document = RonSlice::document(file, text);
        let parsed: BindingsFile = document.parse().map_err(|diagnostic| vec![diagnostic])?;
        validate::validate(&parsed, file, Some(&document))
    }

    /// Reads, parses and validates a bindings file.
    pub fn load(path: &Path) -> Result<Self, FileError> {
        let text = file::read(path)?;
        Self::from_ron(&text, &file::label(path)).map_err(|diagnostics| FileError::Invalid {
            path: path.to_owned(),
            diagnostics,
        })
    }

    /// Builds the canonical form from already validated parts.
    fn from_parts(mut actions: Vec<Action>, mut bindings: Vec<Binding>) -> Self {
        actions.sort();
        bindings.sort_by(|a, b| a.action.cmp(&b.action).then(a.input.cmp(&b.input)));
        Self { actions, bindings }
    }

    /// Every action, sorted by name.
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    /// The action called `name`.
    pub fn action(&self, name: &str) -> Option<&Action> {
        self.actions
            .binary_search_by(|action| action.name.as_str().cmp(name))
            .ok()
            .map(|index| &self.actions[index])
    }

    /// The kind of the action called `name`.
    pub fn kind(&self, name: &str) -> Option<ActionKind> {
        self.action(name).map(|action| action.kind)
    }

    /// Every binding, sorted by (action, input).
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// The bindings of one action, sorted by input.
    pub fn bindings_of(&self, action: &str) -> &[Binding] {
        let start = self
            .bindings
            .partition_point(|binding| binding.action.as_str() < action);
        let end = self
            .bindings
            .partition_point(|binding| binding.action.as_str() <= action);
        &self.bindings[start..end]
    }

    /// The `Axis2` action bound to `MouseMotion` (`Look`), if any: there is at most one, since
    /// an input drives at most one action. Its value in a frame is the tick's mouse motion.
    pub fn mouse_motion_action(&self) -> Option<&str> {
        self.bindings
            .iter()
            .find(|binding| binding.input == Input::MouseMotion)
            .map(|binding| binding.action.as_str())
    }

    /// The canonical file form (`scale` written only where it is not 1).
    pub fn to_file(&self) -> BindingsFile {
        BindingsFile {
            actions: self
                .actions
                .iter()
                .map(|action| ActionDecl {
                    name: action.name.clone(),
                    kind: action.kind,
                })
                .collect(),
            bindings: self
                .bindings
                .iter()
                .map(|binding| BindingDecl {
                    action: binding.action.clone(),
                    input: binding.input.into(),
                    // 1.0 is the exact default, written back as "no scale".
                    scale: (binding.scale != 1.0).then_some(binding.scale),
                })
                .collect(),
        }
    }

    /// The canonical file as RON text, one action or binding per line.
    pub fn to_ron(&self) -> Result<String, Diagnostic> {
        crate::ron_text::write(&self.to_file(), "Bindings", 2)
    }

    /// Hash of the canonical form (xxh3-64 as 16 hex digits), written in recordings to tell
    /// which bindings they were made with. Independent of order, comments and formatting.
    pub fn hash(&self) -> String {
        let mut lines = Vec::with_capacity(self.actions.len() + self.bindings.len());
        for action in &self.actions {
            lines.push(format!("action {} {:?}", action.name, action.kind));
        }
        for binding in &self.bindings {
            lines.push(format!(
                "binding {} {} {:?}",
                binding.action, binding.input, binding.scale
            ));
        }
        format!("{:016x}", xxh3_64(lines.join("\n").as_bytes()))
    }
}

impl BindingsFile {
    /// Validates bindings built in code; diagnostics carry `file` but no line numbers.
    pub fn validate(&self, file: &str) -> Result<Bindings, Vec<Diagnostic>> {
        validate::validate(self, file, None)
    }
}

#[cfg(test)]
mod tests {
    use super::{ActionKind, Bindings, BindingsFile, InputDecl};
    use crate::device::{Input, MouseButton, WheelDirection};
    use crate::key::Key;

    pub(crate) const SAMPLE: &str = r#"
// input/bindings.ron of a small FPS.
Bindings(
    actions: [
        (name: "Fire", kind: Button),
        (name: "Jump", kind: Button),
        (name: "MoveForward", kind: Axis1),
        (name: "MoveRight", kind: Axis1),
        (name: "Look", kind: Axis2),
    ],
    bindings: [
        (action: "Fire", input: MouseButton(Left)),
        (action: "Jump", input: Key("Space")),
        (action: "Jump", input: Wheel(Down)),
        (action: "MoveForward", input: Key("KeyW")),
        (action: "MoveForward", input: Key("KeyS"), scale: -1.0),
        (action: "MoveRight", input: Key("KeyD")),
        (action: "MoveRight", input: Key("KeyA"), scale: -1.0),
        (action: "Look", input: MouseMotion),
    ],
)
"#;

    #[test]
    fn parses_into_canonical_order() {
        let bindings = Bindings::from_ron(SAMPLE, "input/bindings.ron").expect("valid");
        let names: Vec<&str> = bindings.actions().iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Fire", "Jump", "Look", "MoveForward", "MoveRight"]);
        assert_eq!(bindings.kind("Look"), Some(ActionKind::Axis2));
        assert_eq!(bindings.kind("Crouch"), None);
        let forward: Vec<(Input, f32)> = bindings
            .bindings_of("MoveForward")
            .iter()
            .map(|b| (b.input, b.scale))
            .collect();
        assert_eq!(
            forward,
            [(Input::Key(Key::KeyS), -1.0), (Input::Key(Key::KeyW), 1.0)],
            "sorted by input (KeyS before KeyW in winit's order)"
        );
        assert_eq!(
            bindings.bindings_of("Jump").len(),
            2,
            "Space and the wheel both jump"
        );
        assert!(bindings.bindings_of("Crouch").is_empty());
    }

    #[test]
    fn hash_ignores_order_comments_and_formatting() {
        let bindings = Bindings::from_ron(SAMPLE, "a.ron").expect("valid");
        let shuffled = r#"Bindings(bindings: [
            (action: "Look", input: MouseMotion),
            (action: "MoveRight", input: Key("KeyA"), scale: -1.0),
            (action: "Jump", input: Wheel(Down)),
            (action: "MoveForward", input: Key("KeyS"), scale: -1.0),
            (action: "Fire", input: MouseButton(Left)),
            (action: "MoveRight", input: Key("KeyD"), scale: 1.0),
            (action: "Jump", input: Key("Space")),
            (action: "MoveForward", input: Key("KeyW")),
        ], actions: [
            (name: "Look", kind: Axis2), (name: "MoveRight", kind: Axis1), (name: "Jump", kind: Button),
            (name: "MoveForward", kind: Axis1), (name: "Fire", kind: Button),
        ])"#;
        let other = Bindings::from_ron(shuffled, "b.ron").expect("valid");
        assert_eq!(other, bindings);
        assert_eq!(other.hash(), bindings.hash());
        assert_eq!(bindings.hash().len(), 16);

        let mut file = bindings.to_file();
        file.bindings[0].input = InputDecl::MouseButton(MouseButton::Right);
        let changed = file.validate("code").expect("valid");
        assert_ne!(changed.hash(), bindings.hash(), "a rebind changes the hash");
    }

    #[test]
    fn canonical_text_round_trips() {
        let bindings = Bindings::from_ron(SAMPLE, "a.ron").expect("valid");
        let text = bindings.to_ron().expect("serialize");
        assert!(text.starts_with("Bindings(\n"), "{text}");
        assert!(
            text.contains(
                "        (action: \"MoveForward\", input: Key(\"KeyS\"), scale: -1.0),\n"
            ),
            "one binding per line, scale only where it is not 1:\n{text}"
        );
        assert!(
            text.contains("(action: \"Jump\", input: Wheel(Down)),"),
            "{text}"
        );
        assert_eq!(
            Bindings::from_ron(&text, "a.ron").expect("parse back"),
            bindings
        );
    }

    #[test]
    fn json_schemas_describe_the_formats() {
        let schema = serde_json::to_value(schemars::schema_for!(BindingsFile)).expect("json");
        let text = schema.to_string();
        for expected in [
            "\"KeyW\"",
            "\"ShiftLeft\"",
            "\"F35\"",
            "\"Axis2\"",
            "\"Wheel\"",
            "\"scale\"",
        ] {
            assert!(text.contains(expected), "schema mentions {expected}");
        }
        let recording =
            serde_json::to_value(schemars::schema_for!(crate::recording::InputRecording))
                .expect("json")
                .to_string();
        for expected in [
            "\"bindings_hash\"",
            "\"mouse_motion_action\"",
            "\"look\"",
            "\"sensitivity\"",
            "\"presses\"",
            "\"ticks_behind\"",
            "\"alpha\"",
            "\"axes2\"",
        ] {
            assert!(recording.contains(expected), "schema mentions {expected}");
        }
        let settings = serde_json::to_value(schemars::schema_for!(
            crate::sensitivity::SensitivitySetting
        ))
        .expect("json")
        .to_string();
        assert!(settings.contains("\"CmPer360\""));
    }

    #[test]
    fn the_mouse_drives_at_most_one_action() {
        let bindings = Bindings::from_ron(SAMPLE, "a.ron").expect("valid");
        assert_eq!(bindings.mouse_motion_action(), Some("Look"));
        let none = Bindings::from_ron(
            "Bindings(actions: [(name: \"Fire\", kind: Button)], bindings: [])",
            "a.ron",
        )
        .expect("valid");
        assert_eq!(none.mouse_motion_action(), None);
    }

    #[test]
    fn unquoted_keys_and_byte_order_marks() {
        let text = "Bindings(\n    actions: [(name: \"Fire\", kind: Button)],\n    bindings: [\n        (action: \"Fire\", input: MouseButton(Left)),\n        (action: \"Fire\", input: Key(KeyW)),\n    ],\n)";
        let errors = Bindings::from_ron(text, "input/bindings.ron").expect_err("unquoted");
        assert_eq!(errors.len(), 1);
        let error = &errors[0];
        assert_eq!(error.line, Some(5), "{error}");
        assert_eq!(error.field.as_deref(), Some("bindings[1].input"), "{error}");
        assert_eq!(
            error.expected.as_deref(),
            Some("a key name in quotes, e.g. Key(\"KeyW\")")
        );
        assert_eq!(error.found.as_deref(), Some("a name without quotes"));
        let errors = Bindings::from_ron(
            "Bindings(actions: [], bindings: [(action: \"Fire\", input: Key(5))])",
            "a.ron",
        )
        .expect_err("a number");
        assert_eq!(
            errors[0].expected.as_deref(),
            Some("a key name in quotes, e.g. Key(\"KeyW\")")
        );

        let with_bom = format!("\u{feff}{SAMPLE}");
        assert_eq!(
            Bindings::from_ron(&with_bom, "a.ron").expect("a BOM is ignored"),
            Bindings::from_ron(SAMPLE, "a.ron").expect("valid")
        );
        let errors = Bindings::from_ron(
            "\u{feff}Bindings(actions: [(name: \"Fire\", kind: Buton)], bindings: [])",
            "a.ron",
        )
        .expect_err("bad kind");
        assert_eq!(
            errors[0].column,
            Some(41),
            "columns count from the first visible character"
        );
    }

    #[test]
    fn code_built_bindings_validate_too() {
        let file = BindingsFile {
            actions: vec![super::ActionDecl {
                name: "Jump".into(),
                kind: ActionKind::Button,
            }],
            bindings: vec![super::BindingDecl {
                action: "Jump".into(),
                input: InputDecl::Wheel(WheelDirection::Down),
                scale: None,
            }],
        };
        let bindings = file.validate("<code>").expect("valid");
        assert_eq!(bindings.to_file(), file);
    }
}
