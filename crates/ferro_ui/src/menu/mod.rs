//! Menus v1: a vertical list of buttons, sliders and choices with pure focus/selection logic.
//!
//! ```ron
//! menu: (
//!     anchor: Center,
//!     items: [
//!         Slider(id: "fov", label: "Field of view", key: "settings.fov",
//!                min: 60, max: 130, step: 1, format: "{:.0}"),
//!         Choice(id: "frame_cap", label: "Frame cap", key: "settings.frame_cap",
//!                options: [(label: "Unlimited", value: Number(0)), (label: "240", value: Number(240))]),
//!         Button(id: "back", label: "Back", action: Back),
//!     ],
//! )
//! ```
//!
//! The settings themselves belong to the game: the menu reads them through a
//! [`crate::ValueSource`] and proposes changes as [`MenuEvent::Changed`].

pub(crate) mod layout;
mod nav;
mod stack;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::model::Anchor;
use crate::value::Value;

pub use layout::MenuGeometry;
pub use nav::{MenuEvent, MenuInput, MenuState};
pub use stack::{MenuEntry, MenuStack};

/// The interactive part of a menu screen: rows of items laid out top to bottom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Menu {
    /// Screen point the item list is attached to.
    #[serde(default = "default_anchor")]
    pub anchor: Anchor,
    /// Offset of the list from the anchor, in reference pixels.
    #[serde(default)]
    pub offset: [f32; 2],
    /// Size of one row in reference pixels.
    #[serde(default = "default_item_size")]
    pub item_size: [f32; 2],
    /// Vertical space between rows, in reference pixels.
    #[serde(default = "default_spacing")]
    pub spacing: f32,
    /// Font size of labels and values, in reference pixels.
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    /// Colors of rows, focus, text and slider bars.
    #[serde(default)]
    pub style: MenuStyle,
    /// The rows, top to bottom; focus starts on the first.
    pub items: Vec<MenuItem>,
}

fn default_anchor() -> Anchor {
    Anchor::Center
}
fn default_item_size() -> [f32; 2] {
    [760.0, 60.0]
}
fn default_spacing() -> f32 {
    10.0
}
fn default_font_size() -> f32 {
    28.0
}

/// One row of a menu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum MenuItem {
    /// Runs `action` when confirmed or clicked.
    Button {
        /// Unique name in the menu.
        id: String,
        /// Text of the row.
        label: String,
        /// What confirming the button asks the game to do.
        action: MenuAction,
    },
    /// A number between `min` and `max` in steps of `step`, changed with left/right or a click
    /// on its bar.
    Slider {
        /// Unique name in the menu.
        id: String,
        /// Text of the row.
        label: String,
        /// Key of the setting (read from the value source, written by the game on `Changed`).
        key: String,
        /// Smallest value.
        min: f64,
        /// Largest value.
        max: f64,
        /// Increment of one left/right press; values snap to `min + k·step`.
        step: f64,
        /// Format of the value shown at the right of the row.
        #[serde(default = "default_slider_format")]
        format: String,
    },
    /// One of a fixed list of options, cycled with left/right or confirm.
    Choice {
        /// Unique name in the menu.
        id: String,
        /// Text of the row.
        label: String,
        /// Key of the setting.
        key: String,
        /// The options, in cycling order.
        options: Vec<ChoiceOption>,
    },
}

fn default_slider_format() -> String {
    "{}".to_owned()
}

impl MenuItem {
    /// The unique name of the item.
    pub fn id(&self) -> &str {
        match self {
            Self::Button { id, .. } | Self::Slider { id, .. } | Self::Choice { id, .. } => id,
        }
    }

    /// The text of the row.
    pub fn label(&self) -> &str {
        match self {
            Self::Button { label, .. }
            | Self::Slider { label, .. }
            | Self::Choice { label, .. } => label,
        }
    }
}

/// One option of a [`MenuItem::Choice`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChoiceOption {
    /// Text shown for the option.
    pub label: String,
    /// Value stored in the setting; absent to store the label as text.
    #[serde(default)]
    pub value: Option<Value>,
}

impl ChoiceOption {
    /// The value this option stores: `value`, or the label as [`Value::Text`].
    pub fn value(&self) -> Value {
        self.value
            .clone()
            .unwrap_or_else(|| Value::Text(self.label.clone()))
    }
}

/// What a button asks the game to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum MenuAction {
    /// Start playing (start menu).
    Play,
    /// Close the menus and go back to the game (pause menu).
    Resume,
    /// Open another menu screen by name (`Open("settings")`).
    Open(String),
    /// Go back to the previous menu screen.
    Back,
    /// Quit the game.
    Quit,
    /// A game-specific action (`Custom("main_menu")`).
    Custom(String),
}

/// Colors of a menu.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MenuStyle {
    /// Text of rows without focus.
    #[serde(default = "default_text")]
    pub text: Color,
    /// Text of the focused row.
    #[serde(default = "default_focus_text")]
    pub focus_text: Color,
    /// Background of rows without focus.
    #[serde(default = "default_row")]
    pub row: Color,
    /// Background of the focused row.
    #[serde(default = "default_focus")]
    pub focus: Color,
    /// Filled part of slider bars.
    #[serde(default = "default_bar_fill")]
    pub bar_fill: Color,
    /// Whole slider bar, below the fill.
    #[serde(default = "default_bar_background")]
    pub bar_background: Color,
}

fn default_text() -> Color {
    Color::rgb(200, 205, 210)
}
fn default_focus_text() -> Color {
    Color::WHITE
}
fn default_row() -> Color {
    Color::rgba(255, 255, 255, 13)
}
fn default_focus() -> Color {
    Color::rgba(255, 70, 85, 217)
}
fn default_bar_fill() -> Color {
    Color::WHITE
}
fn default_bar_background() -> Color {
    Color::rgba(255, 255, 255, 51)
}

impl Default for MenuStyle {
    fn default() -> Self {
        Self {
            text: default_text(),
            focus_text: default_focus_text(),
            row: default_row(),
            focus: default_focus(),
            bar_fill: default_bar_fill(),
            bar_background: default_bar_background(),
        }
    }
}

impl Menu {
    /// The item with `id`, with its index.
    pub fn item(&self, id: &str) -> Option<(usize, &MenuItem)> {
        self.items
            .iter()
            .enumerate()
            .find(|(_, item)| item.id() == id)
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::{ChoiceOption, Menu, MenuAction, MenuItem, MenuStyle};
    use crate::model::Anchor;
    use crate::value::Value;

    /// Three rows: a FOV slider, a frame-cap choice and a back button.
    pub(crate) fn settings_menu() -> Menu {
        Menu {
            anchor: Anchor::Center,
            offset: [0.0, 0.0],
            item_size: [760.0, 60.0],
            spacing: 10.0,
            font_size: 28.0,
            style: MenuStyle::default(),
            items: vec![
                MenuItem::Slider {
                    id: "fov".into(),
                    label: "Field of view".into(),
                    key: "settings.fov".into(),
                    min: 60.0,
                    max: 130.0,
                    step: 1.0,
                    format: "{:.0}".into(),
                },
                MenuItem::Choice {
                    id: "frame_cap".into(),
                    label: "Frame cap".into(),
                    key: "settings.frame_cap".into(),
                    options: vec![
                        ChoiceOption {
                            label: "Unlimited".into(),
                            value: Some(Value::Number(0.0)),
                        },
                        ChoiceOption {
                            label: "240".into(),
                            value: Some(Value::Number(240.0)),
                        },
                    ],
                },
                MenuItem::Button {
                    id: "back".into(),
                    label: "Back".into(),
                    action: MenuAction::Back,
                },
            ],
        }
    }
}
