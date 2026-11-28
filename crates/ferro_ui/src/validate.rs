//! Loading and checking UI screens: RON syntax errors and semantic errors, all as
//! [`Diagnostic`]s with file, line, column, field path, what was expected and what was found.
//! Positions and field paths come from `ferro_core`'s [`RonSlice`] and [`SourceMap`] (ADR-0093,
//! ADR-0132).

use std::collections::BTreeSet;
use std::fmt;

use ferro_core::{Diagnostic, RonSlice, SourceMap};
use thiserror::Error;

use crate::crosshair::{MAX_GAP, MAX_LENGTH, MAX_OUTLINE, MAX_THICKNESS};
use crate::format::Format;
use crate::menu::{Menu, MenuItem};
use crate::model::{CrosshairStyle, Node, Screen, TextSource};

/// Largest offset magnitude and size, in reference pixels, that a screen may use: about five
/// reference screens. Larger values are content mistakes.
pub const MAX_EXTENT: f32 = 10_000.0;

/// Largest font size, in reference pixels.
pub const MAX_FONT_SIZE: f32 = 1000.0;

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

/// Parses and validates the RON text of a screen; `file` is used in diagnostics, which all carry
/// the line and column of the offending field and its path (`nodes[2].max`).
pub fn parse_screen(text: &str, file: &str) -> Result<Screen, ScreenError> {
    let document = RonSlice::document(file, text);
    let screen: Screen = document.parse().map_err(|diagnostic| ScreenError {
        diagnostics: vec![explain_syntax_error(text, diagnostic)],
    })?;
    let diagnostics = screen.validate(file);
    if diagnostics.iter().any(Diagnostic::is_error) {
        let diagnostics = diagnostics
            .into_iter()
            .map(
                |diagnostic| match (diagnostic.line, diagnostic.field.clone()) {
                    (None, Some(field)) => document.place(diagnostic, &field),
                    _ => diagnostic,
                },
            )
            .collect();
        return Err(ScreenError { diagnostics });
    }
    Ok(screen)
}

/// Completes a RON error about an enum-valued field (where RON only says "Expected identifier")
/// with what that field accepts and the value written there. The error already has the field
/// path at its position ([`RonSlice`]).
fn explain_syntax_error(text: &str, mut diagnostic: Diagnostic) -> Diagnostic {
    let Some(path) = diagnostic.field.clone() else {
        return diagnostic;
    };
    if diagnostic.expected.is_none()
        && let Some(expected) = expected_value(&path)
    {
        diagnostic.expected = Some(expected.to_owned());
        if diagnostic.found.is_none()
            && let Some(written) = SourceMap::new(text)
                .find(&path)
                .and_then(|location| location.value_bytes)
                .and_then(|bytes| text.get(bytes))
        {
            diagnostic.found = Some(format!("`{}`", shorten(written)));
        }
    }
    diagnostic
}

/// What a valid value of the enum-valued field at `path` looks like.
fn expected_value(path: &str) -> Option<&'static str> {
    const TEXT: &str = "`Literal(\"...\")` for fixed text or `Bind(key: \"...\", format: \"{}\")` \
                        for a game value";
    const ANCHOR: &str = "one of `TopLeft`, `Top`, `TopRight`, `Left`, `Center`, `Right`, \
                          `BottomLeft`, `Bottom`, `BottomRight`";
    const DIRECTION: &str = "one of `LeftToRight`, `RightToLeft`, `BottomToTop`, `TopToBottom`";
    const ACTION: &str =
        "`Play`, `Resume`, `Open(\"screen\")`, `Back`, `Quit` or `Custom(\"name\")`";
    const VALUE: &str = "`Number(60)`, `Text(\"...\")` or `Bool(true)`";
    let indexed = |segment: &str, name: &str| {
        segment
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('[') && rest.ends_with(']'))
    };
    let segments: Vec<&str> = path.split('.').collect();
    match segments.as_slice() {
        [node, "text"] if indexed(node, "nodes") => Some(TEXT),
        [node, "anchor"] if indexed(node, "nodes") => Some(ANCHOR),
        ["menu", "anchor"] => Some(ANCHOR),
        [node, "direction"] if indexed(node, "nodes") => Some(DIRECTION),
        ["menu", item, "action"] if indexed(item, "items") => Some(ACTION),
        ["menu", item, option, "value"] if indexed(item, "items") && indexed(option, "options") => {
            Some(VALUE)
        }
        _ => None,
    }
}

/// At most 40 characters of `text`, with `...` when cut.
fn shorten(text: &str) -> String {
    const MAX: usize = 40;
    match text.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

impl CrosshairStyle {
    /// Checks the ranges of a crosshair, e.g. one loaded from the player's settings: `file` and
    /// `field` (such as `crosshair`) prefix the diagnostics.
    pub fn validate(&self, file: &str, field: &str) -> Vec<Diagnostic> {
        let mut checker = Checker {
            file,
            diagnostics: Vec::new(),
        };
        checker.crosshair(field, self);
        checker.diagnostics
    }
}

impl Screen {
    /// Checks everything the RON syntax cannot: formats, ranges, sizes, unique ids, keys. The
    /// diagnostics have a field path but no line: [`parse_screen`] adds it from the text.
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
        if !size.iter().all(|v| (0.0..=MAX_EXTENT).contains(v)) {
            self.error(
                field,
                "invalid size",
                &format!("two numbers from 0 to {MAX_EXTENT} (reference pixels)"),
                format!("({}, {})", size[0], size[1]),
            );
        }
    }

    fn offset(&mut self, field: &str, offset: [f32; 2]) {
        if !offset
            .iter()
            .all(|v| (-MAX_EXTENT..=MAX_EXTENT).contains(v))
        {
            self.error(
                field,
                "invalid offset",
                &format!("two numbers from -{MAX_EXTENT} to {MAX_EXTENT} (reference pixels)"),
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
                self.finite_at_least(
                    &format!("{path}.font_size"),
                    *font_size,
                    0.0,
                    MAX_FONT_SIZE,
                    true,
                );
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
        self.finite_at_least("menu.spacing", menu.spacing, 0.0, MAX_EXTENT, false);
        self.finite_at_least("menu.font_size", menu.font_size, 0.0, MAX_FONT_SIZE, true);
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
        assert_eq!(
            d.field.as_deref(),
            Some("nodes[0].colour"),
            "the field path, not the type name"
        );
        assert!(d.message.ends_with("did you mean `color`?"), "{d}");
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
    fn semantic_errors_point_at_their_line_and_column() {
        let text = "Screen(\n  nodes: [\n    Bar(size: (10, 10), value: \"hp\",\n        min: 5, max: 5),\n    Rect(offset: (1e10, 0)),\n    Text(text: Literal(\"x\")),\n    Rect(size: (20000, 10)),\n  ],\n  menu: (items: []),\n)";
        let err = parse_screen(text, "ui/hud.ron").expect_err("invalid");
        let at: Vec<_> = err
            .diagnostics
            .iter()
            .map(|d| (d.field.clone().unwrap_or_default(), d.line, d.column))
            .collect();
        assert_eq!(
            at,
            [
                ("nodes[0].max".to_owned(), Some(4), Some(17)),
                ("nodes[1].offset".to_owned(), Some(5), Some(10)),
                ("nodes[3].size".to_owned(), Some(7), Some(10)),
                ("menu.items".to_owned(), Some(9), Some(10)),
            ]
        );
        assert!(
            err.to_string()
                .starts_with("ui/hud.ron:4:17: error: empty bar range"),
            "{err}"
        );
        // `max` is left to its default (1): the error points at the bar that lacks it.
        let err = parse_screen(
            "Screen(nodes: [\n  Bar(size: (10, 10), value: \"hp\", min: 5),\n])",
            "ui/hud.ron",
        )
        .expect_err("empty range");
        let d = &err.diagnostics[0];
        assert_eq!(
            (d.field.as_deref(), d.line, d.column),
            (Some("nodes[0].max"), Some(2), Some(3))
        );
    }

    #[test]
    fn extreme_offsets_and_sizes_are_rejected() {
        let fields: Vec<_> = errors(
            "Screen(nodes: [Crosshair(offset: (1e10, 0)), Bar(offset: (-1e10, 0), \
             size: (2e10, 10), value: \"hp\")], menu: (offset: (0, 10001), item_size: (-1, 60), \
             items: [Button(id: \"b\", label: \"B\", action: Back)]))",
        )
        .into_iter()
        .map(|(field, _)| field)
        .collect();
        assert_eq!(
            fields,
            [
                "nodes[0].offset",
                "nodes[1].offset",
                "nodes[1].size",
                "menu.offset",
                "menu.item_size"
            ]
        );
        assert!(
            parse_screen(
                "Screen(nodes: [Rect(offset: (-10000, 10000), size: (10000, 0))])",
                "ui/edge.ron"
            )
            .is_ok(),
            "the limits themselves are valid"
        );
    }

    #[test]
    fn enum_fields_written_as_strings_explain_the_syntax() {
        let err = parse_screen("Screen(nodes: [Text(text: \"ACCURACY\")])", "ui/hud.ron")
            .expect_err("plain string");
        let d = &err.diagnostics[0];
        assert_eq!((d.line, d.column), (Some(1), Some(27)));
        assert_eq!(d.field.as_deref(), Some("nodes[0].text"));
        assert_eq!(d.found.as_deref(), Some("`\"ACCURACY\"`"));
        let expected = d.expected.as_deref().unwrap_or_default();
        assert!(
            expected.contains("Literal(") && expected.contains("Bind(key:"),
            "{d}"
        );
        let err = parse_screen(
            "Screen(nodes: [Text(text: Bind(\"stats.accuracy\"))])",
            "ui/hud.ron",
        )
        .expect_err("positional bind");
        assert_eq!(err.diagnostics[0].field.as_deref(), Some("nodes[0].text"));
        assert!(err.to_string().contains("Literal("), "{err}");
        let err = parse_screen(
            "Screen(menu: (items: [Button(id: \"p\", label: \"Play\", action: \"play\")]))",
            "ui/start.ron",
        )
        .expect_err("string action");
        assert_eq!(
            err.diagnostics[0].field.as_deref(),
            Some("menu.items[0].action")
        );
        assert!(err.to_string().contains("`Open(\"screen\")`"), "{err}");
        // Errors that already say what was expected keep their explanation.
        let err = parse_screen("Screen(nodes: [Rect(anchor: Middle)])", "ui/hud.ron")
            .expect_err("bad variant");
        assert!(err.to_string().contains("`BottomRight`"), "{err}");
    }

    #[test]
    fn crosshair_styles_validate_on_their_own() {
        use crate::model::{CrosshairOutline, CrosshairStyle};

        assert!(
            CrosshairStyle::default()
                .validate("user/settings.ron", "crosshair")
                .is_empty()
        );
        let bad = CrosshairStyle {
            thickness: 0.0,
            gap: f32::NAN,
            outline: Some(CrosshairOutline {
                thickness: 1.0,
                opacity: 2.0,
            }),
            ..CrosshairStyle::default()
        };
        let fields: Vec<_> = bad
            .validate("user/settings.ron", "crosshair")
            .into_iter()
            .map(|d| (d.file.unwrap_or_default(), d.field.unwrap_or_default()))
            .collect();
        assert_eq!(
            fields,
            [
                (
                    "user/settings.ron".to_owned(),
                    "crosshair.thickness".to_owned()
                ),
                ("user/settings.ron".to_owned(), "crosshair.gap".to_owned()),
                (
                    "user/settings.ron".to_owned(),
                    "crosshair.outline.opacity".to_owned()
                ),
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
