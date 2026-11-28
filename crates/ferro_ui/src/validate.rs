//! Loading and checking UI screens: RON syntax errors and semantic errors, all as
//! [`Diagnostic`]s with file, field path, what was expected and what was found.

use std::collections::BTreeSet;
use std::fmt;

use ferro_core::Diagnostic;
use thiserror::Error;

use crate::crosshair::{MAX_GAP, MAX_LENGTH, MAX_OUTLINE, MAX_THICKNESS};
use crate::format::Format;
use crate::menu::{Menu, MenuItem};
use crate::model::{CrosshairStyle, Node, Screen, TextSource};

/// A screen file that cannot be used, with every problem found.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub struct ScreenError {
    /// The problems, in file order.
    pub diagnostics: Vec<Diagnostic>,
}

impl fmt::Display for ScreenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for diagnostic in &self.diagnostics {
            if !first {
                writeln!(f)?;
            }
            first = false;
            write!(f, "{diagnostic}")?;
        }
        Ok(())
    }
}

/// Parses and validates the RON text of a screen; `file` is used in diagnostics.
pub fn parse_screen(text: &str, file: &str) -> Result<Screen, ScreenError> {
    let screen: Screen = ferro_core::from_ron(text, file).map_err(|diagnostic| ScreenError {
        diagnostics: vec![diagnostic],
    })?;
    let diagnostics = screen.validate(file);
    if diagnostics.iter().any(Diagnostic::is_error) {
        return Err(ScreenError { diagnostics });
    }
    Ok(screen)
}

impl Screen {
    /// Checks everything the RON syntax cannot: formats, ranges, sizes, unique ids, keys.
    pub fn validate(&self, file: &str) -> Vec<Diagnostic> {
        let mut checker = Checker {
            file,
            diagnostics: Vec::new(),
        };
        let mut ids = BTreeSet::new();
        for (i, node) in self.nodes.iter().enumerate() {
            let path = format!("nodes[{i}]");
            if let Some(id) = node.id() {
                checker.non_empty(&format!("{path}.id"), id, "a non-empty id");
                if !ids.insert(id.to_owned()) {
                    checker.error(
                        &format!("{path}.id"),
                        "duplicate node id",
                        "a unique id",
                        format!("`{id}` again"),
                    );
                }
            }
            if let Some(key) = node.visible_key() {
                checker.key(&format!("{path}.visible"), key);
            }
            checker.node(&path, node);
        }
        if let Some(menu) = &self.menu {
            checker.menu(menu);
        }
        checker.diagnostics
    }
}

struct Checker<'a> {
    file: &'a str,
    diagnostics: Vec<Diagnostic>,
}

impl Checker<'_> {
    fn error(&mut self, field: &str, message: &str, expected: &str, found: String) {
        self.diagnostics.push(
            Diagnostic::error(message)
                .in_file(self.file)
                .field(field)
                .expected(expected)
                .found(found),
        );
    }

    fn non_empty(&mut self, field: &str, text: &str, expected: &str) {
        if text.trim().is_empty() {
            self.error(field, "empty text", expected, "an empty string".to_owned());
        }
    }

    fn key(&mut self, field: &str, key: &str) {
        let valid = !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
        if !valid {
            self.error(
                field,
                "invalid value key",
                "a key of letters, digits, `_`, `-` and `.` (e.g. `stats.accuracy`)",
                format!("`{key}`"),
            );
        }
    }

    fn format(&mut self, field: &str, format: &str) {
        if let Err(err) = Format::parse(format) {
            self.error(
                field,
                &err.to_string(),
                "exactly one `{}` or `{:.N}` placeholder",
                format!("`{format}`"),
            );
        }
    }

    fn finite_at_least(&mut self, field: &str, value: f32, min: f32, max: f32, strict: bool) {
        let ok =
            value.is_finite() && value <= max && if strict { value > min } else { value >= min };
        if !ok {
            let bound = if strict { "greater than" } else { "at least" };
            self.error(
                field,
                "value out of range",
                &format!("a number {bound} {min} and at most {max}"),
                value.to_string(),
            );
        }
    }

    fn size(&mut self, field: &str, size: [f32; 2]) {
        if !size.iter().all(|v| v.is_finite() && *v >= 0.0) {
            self.error(
                field,
                "invalid size",
                "two finite numbers at least 0 (reference pixels)",
                format!("({}, {})", size[0], size[1]),
            );
        }
    }

    fn offset(&mut self, field: &str, offset: [f32; 2]) {
        if !offset.iter().all(|v| v.is_finite()) {
            self.error(
                field,
                "invalid offset",
                "two finite numbers (reference pixels)",
                format!("({}, {})", offset[0], offset[1]),
            );
        }
    }

    fn node(&mut self, path: &str, node: &Node) {
        match node {
            Node::Text {
                offset,
                text,
                font_size,
                ..
            } => {
                self.offset(&format!("{path}.offset"), *offset);
                self.finite_at_least(&format!("{path}.font_size"), *font_size, 0.0, 1000.0, true);
                if let TextSource::Bind { key, format } = text {
                    self.key(&format!("{path}.text.key"), key);
                    self.format(&format!("{path}.text.format"), format);
                }
            }
            Node::Rect { offset, size, .. } | Node::Image { offset, size, .. } => {
                self.offset(&format!("{path}.offset"), *offset);
                if let Some(size) = size {
                    self.size(&format!("{path}.size"), *size);
                }
            }
            Node::Bar {
                offset,
                size,
                value,
                min,
                max,
                ..
            } => {
                self.offset(&format!("{path}.offset"), *offset);
                self.size(&format!("{path}.size"), *size);
                self.key(&format!("{path}.value"), value);
                if !(min.is_finite() && max.is_finite() && max > min) {
                    self.error(
                        &format!("{path}.max"),
                        "empty bar range",
                        "finite `min` and `max` with `max` greater than `min`",
                        format!("min {min}, max {max}"),
                    );
                }
            }
            Node::Crosshair { offset, style, .. } => {
                self.offset(&format!("{path}.offset"), *offset);
                self.crosshair(&format!("{path}.style"), style);
            }
        }
    }

    fn crosshair(&mut self, path: &str, style: &CrosshairStyle) {
        self.finite_at_least(
            &format!("{path}.thickness"),
            style.thickness,
            0.0,
            MAX_THICKNESS,
            true,
        );
        self.finite_at_least(
            &format!("{path}.length"),
            style.length,
            0.0,
            MAX_LENGTH,
            false,
        );
        self.finite_at_least(&format!("{path}.gap"), style.gap, -MAX_GAP, MAX_GAP, false);
        if let Some(outline) = &style.outline {
            self.finite_at_least(
                &format!("{path}.outline.thickness"),
                outline.thickness,
                0.0,
                MAX_OUTLINE,
                true,
            );
            self.finite_at_least(
                &format!("{path}.outline.opacity"),
                outline.opacity,
                0.0,
                1.0,
                false,
            );
        }
    }

    fn menu(&mut self, menu: &Menu) {
        self.offset("menu.offset", menu.offset);
        self.size("menu.item_size", menu.item_size);
        self.finite_at_least("menu.spacing", menu.spacing, 0.0, 10_000.0, false);
        self.finite_at_least("menu.font_size", menu.font_size, 0.0, 1000.0, true);
        if menu.items.is_empty() {
            self.error(
                "menu.items",
                "menu without items",
                "at least one item",
                "[]".to_owned(),
            );
        }
        let mut ids = BTreeSet::new();
        for (i, item) in menu.items.iter().enumerate() {
            let path = format!("menu.items[{i}]");
            let id = item.id();
            self.non_empty(&format!("{path}.id"), id, "a non-empty id");
            if !ids.insert(id.to_owned()) {
                self.error(
                    &format!("{path}.id"),
                    "duplicate item id",
                    "a unique id",
                    format!("`{id}` again"),
                );
            }
            self.non_empty(
                &format!("{path}.label"),
                item.label(),
                "the text of the row",
            );
            match item {
                MenuItem::Button { .. } => {}
                MenuItem::Slider {
                    key,
                    min,
                    max,
                    step,
                    format,
                    ..
                } => {
                    self.key(&format!("{path}.key"), key);
                    self.format(&format!("{path}.format"), format);
                    if !(min.is_finite() && max.is_finite() && max > min) {
                        self.error(
                            &format!("{path}.max"),
                            "empty slider range",
                            "finite `min` and `max` with `max` greater than `min`",
                            format!("min {min}, max {max}"),
                        );
                    }
                    if !(step.is_finite() && *step > 0.0 && *step <= max - min) {
                        self.error(
                            &format!("{path}.step"),
                            "invalid slider step",
                            "a number greater than 0 and at most `max - min`",
                            step.to_string(),
                        );
                    }
                }
                MenuItem::Choice { key, options, .. } => {
                    self.key(&format!("{path}.key"), key);
                    if options.is_empty() {
                        self.error(
                            &format!("{path}.options"),
                            "choice without options",
                            "at least one option",
                            "[]".to_owned(),
                        );
                    }
                    let mut values = Vec::new();
                    for (j, option) in options.iter().enumerate() {
                        let value = option.value();
                        if values.contains(&value) {
                            self.error(
                                &format!("{path}.options[{j}].value"),
                                "duplicate option value",
                                "a value different from the other options",
                                format!("{value:?} again"),
                            );
                        }
                        values.push(value);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_screen;
    use crate::model::Screen;

    #[test]
    fn screens_have_a_json_schema() {
        let schema = serde_json::to_value(schemars::schema_for!(Screen)).expect("json");
        let text = schema.to_string();
        for name in [
            "Crosshair",
            "Bind",
            "Slider",
            "Choice",
            "BottomRight",
            "#RRGGBB",
        ] {
            assert!(text.contains(name), "schema mentions {name}");
        }
    }

    #[test]
    fn screens_round_trip_through_ron() {
        let screen = parse_screen(crate::builtin::SETTINGS_MENU, "ui/settings.ron").expect("valid");
        let text = ferro_core::to_ron(&screen).expect("serialize");
        assert_eq!(
            parse_screen(&text, "ui/settings.ron").expect("parse back"),
            screen
        );
    }

    fn errors(text: &str) -> Vec<(String, String)> {
        match parse_screen(text, "ui/test.ron") {
            Ok(_) => Vec::new(),
            Err(err) => err
                .diagnostics
                .into_iter()
                .map(|d| (d.field.unwrap_or_default(), d.message))
                .collect(),
        }
    }

    #[test]
    fn parses_every_node_kind() {
        let text = r##"
            Screen(
                nodes: [
                    Rect(id: "panel", anchor: TopLeft, offset: (24, 24), size: (300, 112), color: "#0B0F14B3"),
                    Rect(color: "#00000080"),
                    Text(id: "acc", anchor: TopLeft, offset: (40, 58), font_size: 40, bold: true,
                         text: Bind(key: "stats.accuracy", format: "{:.0}%"), shadow: "#000000"),
                    Text(text: Literal("ACCURACY")),
                    Bar(anchor: BottomLeft, offset: (24, -24), size: (240, 16), value: "player.health",
                        max: 100, fill: "#4CD964", direction: RightToLeft),
                    Image(anchor: BottomRight, offset: (-24, -24), size: (48, 48), image: "ui/rifle.png"),
                    Crosshair(style: (color: "#00FFFF", thickness: 2, length: 7, gap: -1, dot: true,
                              outline: (thickness: 1, opacity: 0.6))),
                    Crosshair(style: (outline: None), visible: "hud.crosshair"),
                ],
            )
        "##;
        let screen = parse_screen(text, "ui/hud.ron").expect("valid screen");
        assert_eq!(screen.nodes.len(), 8);
        assert_eq!(screen.node("acc").map(|n| n.kind()), Some("Text"));
        assert!(screen.menu.is_none());
    }

    #[test]
    fn syntax_errors_point_at_the_line_and_field() {
        let err = parse_screen(
            "Screen(\n  nodes: [\n    Rect(colour: \"#FFFFFF\"),\n  ],\n)",
            "ui/hud.ron",
        )
        .expect_err("typo");
        let d = &err.diagnostics[0];
        assert_eq!((d.file.as_deref(), d.line), (Some("ui/hud.ron"), Some(3)));
        assert_eq!(d.found.as_deref(), Some("`colour`"));
        assert!(
            d.expected.as_deref().is_some_and(|e| e.contains("`color`")),
            "{d}"
        );
        let err = parse_screen("Screen(nodes: [Rect(color: \"#FFF\")])", "ui/hud.ron")
            .expect_err("bad color");
        assert!(err.to_string().contains("expected \"#RRGGBB\""), "{err}");
        let err = parse_screen("Screen(nodes: [Image(image: \"../x.png\")])", "ui/hud.ron")
            .expect_err("bad path");
        assert!(err.to_string().contains("must not contain"), "{err}");
    }

    #[test]
    fn semantic_errors_are_all_reported() {
        let text = r#"
            Screen(
                nodes: [
                    Text(id: "a", text: Bind(key: "stats.accuracy", format: "{:.0}% {}")),
                    Text(id: "a", text: Bind(key: "bad key", format: "x")),
                    Bar(size: (10, 10), value: "hp", min: 5, max: 5),
                    Crosshair(style: (thickness: 0, outline: (opacity: 2))),
                    Rect(size: (-1, 10)),
                ],
            )
        "#;
        assert_eq!(
            errors(text),
            [
                (
                    "nodes[0].text.format".to_owned(),
                    "format `{:.0}% {}` has 2 placeholders; expected exactly one".to_owned()
                ),
                ("nodes[1].id".to_owned(), "duplicate node id".to_owned()),
                (
                    "nodes[1].text.key".to_owned(),
                    "invalid value key".to_owned()
                ),
                (
                    "nodes[1].text.format".to_owned(),
                    "format `x` has no placeholder; expected exactly one `{}` or `{:.N}`"
                        .to_owned()
                ),
                ("nodes[2].max".to_owned(), "empty bar range".to_owned()),
                (
                    "nodes[3].style.thickness".to_owned(),
                    "value out of range".to_owned()
                ),
                (
                    "nodes[3].style.outline.opacity".to_owned(),
                    "value out of range".to_owned()
                ),
                ("nodes[4].size".to_owned(), "invalid size".to_owned()),
            ]
        );
    }

    #[test]
    fn menu_errors_are_reported() {
        let text = r#"
            Screen(
                menu: (
                    items: [
                        Slider(id: "fov", label: "FOV", key: "settings.fov", min: 130, max: 60, step: 0),
                        Choice(id: "fov", label: "", key: "settings.cap", options: [
                            (label: "60", value: Number(60)), (label: "Sixty", value: Number(60)),
                        ]),
                        Choice(id: "res", label: "Resolution", key: "settings.resolution", options: []),
                    ],
                ),
            )
        "#;
        let fields: Vec<_> = errors(text).into_iter().map(|(field, _)| field).collect();
        assert_eq!(
            fields,
            [
                "menu.items[0].max",
                "menu.items[0].step",
                "menu.items[1].id",
                "menu.items[1].label",
                "menu.items[1].options[1].value",
                "menu.items[2].options",
            ]
        );
        assert_eq!(errors("Screen(menu: (items: []))").len(), 1);
    }

    #[test]
    fn values_and_actions_parse_from_ron() {
        let text = r#"
            Screen(menu: (items: [
                Choice(id: "cap", label: "Frame cap", key: "settings.frame_cap", options: [
                    (label: "Unlimited", value: Number(0)), (label: "240", value: Number(240.0)),
                ]),
                Choice(id: "res", label: "Resolution", key: "settings.resolution",
                       options: [(label: "1920x1080"), (label: "2560x1440")]),
                Button(id: "s", label: "Settings", action: Open("settings")),
                Button(id: "m", label: "Main menu", action: Custom("main_menu")),
            ]))
        "#;
        let screen = parse_screen(text, "ui/menu.ron").expect("valid menu");
        let menu = screen.menu.expect("menu");
        assert_eq!(menu.items.len(), 4);
        if let crate::menu::MenuItem::Choice { options, .. } = &menu.items[1] {
            assert_eq!(
                options[0].value(),
                crate::value::Value::Text("1920x1080".into())
            );
        }
    }
}
