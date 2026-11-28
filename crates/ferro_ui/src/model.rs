//! The RON content model of a UI screen (HUD or menu): nodes, anchors, bindings, crosshair.
//!
//! ```ron
//! Screen(
//!     nodes: [
//!         Rect(anchor: TopLeft, offset: (24, 24), size: (300, 112), color: "#0B0F14B3"),
//!         Text(anchor: TopLeft, offset: (40, 58), font_size: 40, bold: true,
//!              text: Bind(key: "stats.accuracy", format: "{:.0}%")),
//!         Bar(anchor: BottomLeft, offset: (24, -24), size: (240, 16),
//!             value: "player.health", max: 100, fill: "#4CD964"),
//!         Image(anchor: BottomRight, offset: (-24, -24), size: (48, 48), image: "ui/rifle.png"),
//!         Crosshair(style: (color: "#00FFFF", thickness: 2, length: 7, gap: 4)),
//!     ],
//! )
//! ```
//!
//! Sizes and offsets are in reference pixels of a 1920×1080 screen (see
//! [`crate::layout`](mod@crate::layout)).

use ferro_core::AssetPath;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::menu::Menu;

/// A HUD or menu screen: the content of a `ui/*.ron` file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    /// Nodes in paint order: later nodes are drawn on top of earlier ones.
    #[serde(default)]
    pub nodes: Vec<Node>,
    /// Interactive menu drawn on top of the nodes; absent for a HUD.
    #[serde(default)]
    pub menu: Option<Menu>,
}

/// Point of the screen a node is attached to; the node is attached by the same point of itself
/// (a `TopRight` node has its top-right corner at the top-right corner of the screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum Anchor {
    /// Top-left corner.
    #[default]
    TopLeft,
    /// Middle of the top edge.
    Top,
    /// Top-right corner.
    TopRight,
    /// Middle of the left edge.
    Left,
    /// Center of the screen.
    Center,
    /// Middle of the right edge.
    Right,
    /// Bottom-left corner.
    BottomLeft,
    /// Middle of the bottom edge.
    Bottom,
    /// Bottom-right corner.
    BottomRight,
}

impl Anchor {
    /// Horizontal and vertical position of the anchor as a fraction of the frame: 0, 0.5 or 1.
    pub fn factors(self) -> [f32; 2] {
        match self {
            Self::TopLeft => [0.0, 0.0],
            Self::Top => [0.5, 0.0],
            Self::TopRight => [1.0, 0.0],
            Self::Left => [0.0, 0.5],
            Self::Center => [0.5, 0.5],
            Self::Right => [1.0, 0.5],
            Self::BottomLeft => [0.0, 1.0],
            Self::Bottom => [0.5, 1.0],
            Self::BottomRight => [1.0, 1.0],
        }
    }
}

/// What a text node shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum TextSource {
    /// Fixed text: `Literal("ACCURACY")`.
    Literal(String),
    /// A game value: `Bind(key: "stats.accuracy", format: "{:.0}%")` (see [`crate::format`]).
    Bind {
        /// Key looked up in the [`crate::ValueSource`].
        key: String,
        /// Format with exactly one `{}` or `{:.N}` placeholder.
        #[serde(default = "default_format")]
        format: String,
    },
}

fn default_format() -> String {
    "{}".to_owned()
}

/// Which way a bar fills as its value grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum BarDirection {
    /// From the left edge to the right.
    #[default]
    LeftToRight,
    /// From the right edge to the left.
    RightToLeft,
    /// From the bottom edge up.
    BottomToTop,
    /// From the top edge down.
    TopToBottom,
}

/// A crosshair like the ones of Valorant and CS2. Lengths are reference pixels, snapped to whole
/// screen pixels after scaling (see [`crate::crosshair`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CrosshairStyle {
    /// Color of lines and dot, alpha included.
    #[serde(default = "default_crosshair_color")]
    pub color: Color,
    /// Thickness of the lines and side of the center dot.
    #[serde(default = "default_thickness")]
    pub thickness: f32,
    /// Length of each of the four lines; 0 draws no lines.
    #[serde(default = "default_length")]
    pub length: f32,
    /// Distance between the center box and each line; negative values overlap the center.
    #[serde(default = "default_gap")]
    pub gap: f32,
    /// Draws the center dot (a square as thick as the lines).
    #[serde(default)]
    pub dot: bool,
    /// Black outline around lines and dot; `None` for no outline.
    #[serde(default = "default_outline")]
    pub outline: Option<CrosshairOutline>,
}

/// The black outline of a crosshair.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CrosshairOutline {
    /// Width of the outline around every line and the dot.
    #[serde(default = "default_outline_thickness")]
    pub thickness: f32,
    /// Opacity of the outline, from 0 to 1.
    #[serde(default = "default_outline_opacity")]
    pub opacity: f32,
}

fn default_crosshair_color() -> Color {
    Color::rgb(0, 255, 0)
}
fn default_thickness() -> f32 {
    2.0
}
fn default_length() -> f32 {
    6.0
}
fn default_gap() -> f32 {
    3.0
}
fn default_outline() -> Option<CrosshairOutline> {
    Some(CrosshairOutline::default())
}
fn default_outline_thickness() -> f32 {
    1.0
}
fn default_outline_opacity() -> f32 {
    0.5
}
fn default_font_size() -> f32 {
    24.0
}

impl Default for CrosshairStyle {
    fn default() -> Self {
        Self {
            color: default_crosshair_color(),
            thickness: default_thickness(),
            length: default_length(),
            gap: default_gap(),
            dot: false,
            outline: default_outline(),
        }
    }
}

impl Default for CrosshairOutline {
    fn default() -> Self {
        Self {
            thickness: default_outline_thickness(),
            opacity: default_outline_opacity(),
        }
    }
}

/// One element of a screen. Every node can have an `id` (for tests and inspection) and a
/// `visible` binding: the node is drawn only while that value is true.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub enum Node {
    /// A line of text (several with `\n`), fixed or bound to a game value.
    Text {
        /// Optional unique name.
        #[serde(default)]
        id: Option<String>,
        /// Screen point the text is attached to; also sets the alignment.
        #[serde(default)]
        anchor: Anchor,
        /// Offset from the anchor in reference pixels (+x right, +y down).
        #[serde(default)]
        offset: [f32; 2],
        /// The text.
        text: TextSource,
        /// Font size in reference pixels.
        #[serde(default = "default_font_size")]
        font_size: f32,
        /// Bold weight.
        #[serde(default)]
        bold: bool,
        /// Text color.
        #[serde(default)]
        color: Color,
        /// Drop-shadow color, drawn 2 reference pixels down-right; `None` for no shadow.
        #[serde(default)]
        shadow: Option<Color>,
        /// Key of a value that must be true for the node to show.
        #[serde(default)]
        visible: Option<String>,
    },
    /// A solid rectangle.
    Rect {
        /// Optional unique name.
        #[serde(default)]
        id: Option<String>,
        /// Screen point the rectangle is attached to.
        #[serde(default)]
        anchor: Anchor,
        /// Offset from the anchor in reference pixels.
        #[serde(default)]
        offset: [f32; 2],
        /// Size in reference pixels; absent to cover the whole screen.
        #[serde(default)]
        size: Option<[f32; 2]>,
        /// Fill color.
        #[serde(default)]
        color: Color,
        /// Key of a value that must be true for the node to show.
        #[serde(default)]
        visible: Option<String>,
    },
    /// A picture registered by the game with [`crate::UiRenderer::set_image`].
    Image {
        /// Optional unique name.
        #[serde(default)]
        id: Option<String>,
        /// Screen point the image is attached to.
        #[serde(default)]
        anchor: Anchor,
        /// Offset from the anchor in reference pixels.
        #[serde(default)]
        offset: [f32; 2],
        /// Size in reference pixels; absent to cover the whole screen.
        #[serde(default)]
        size: Option<[f32; 2]>,
        /// Image path relative to the content folder.
        image: AssetPath,
        /// Color multiplied with the image (white keeps it unchanged).
        #[serde(default)]
        tint: Color,
        /// Key of a value that must be true for the node to show.
        #[serde(default)]
        visible: Option<String>,
    },
    /// A bar filled in proportion to a game value between `min` and `max`.
    Bar {
        /// Optional unique name.
        #[serde(default)]
        id: Option<String>,
        /// Screen point the bar is attached to.
        #[serde(default)]
        anchor: Anchor,
        /// Offset from the anchor in reference pixels.
        #[serde(default)]
        offset: [f32; 2],
        /// Size in reference pixels.
        size: [f32; 2],
        /// Key of the number shown.
        value: String,
        /// Value of an empty bar.
        #[serde(default)]
        min: f32,
        /// Value of a full bar.
        #[serde(default = "default_bar_max")]
        max: f32,
        /// Direction of growth.
        #[serde(default)]
        direction: BarDirection,
        /// Color of the filled part.
        #[serde(default)]
        fill: Color,
        /// Color of the whole bar, drawn below the fill.
        #[serde(default = "default_bar_background")]
        background: Color,
        /// Key of a value that must be true for the node to show.
        #[serde(default)]
        visible: Option<String>,
    },
    /// The crosshair, at the center of the screen.
    Crosshair {
        /// Optional unique name.
        #[serde(default)]
        id: Option<String>,
        /// Offset from the screen center in reference pixels.
        #[serde(default)]
        offset: [f32; 2],
        /// Look of the crosshair.
        #[serde(default)]
        style: CrosshairStyle,
        /// Key of a value that must be true for the node to show.
        #[serde(default)]
        visible: Option<String>,
    },
}

fn default_bar_max() -> f32 {
    1.0
}

fn default_bar_background() -> Color {
    Color::TRANSPARENT
}

impl Node {
    /// The optional unique name of the node.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Text { id, .. }
            | Self::Rect { id, .. }
            | Self::Image { id, .. }
            | Self::Bar { id, .. }
            | Self::Crosshair { id, .. } => id.as_deref(),
        }
    }

    /// The key of the `visible` binding, if any.
    pub fn visible_key(&self) -> Option<&str> {
        match self {
            Self::Text { visible, .. }
            | Self::Rect { visible, .. }
            | Self::Image { visible, .. }
            | Self::Bar { visible, .. }
            | Self::Crosshair { visible, .. } => visible.as_deref(),
        }
    }

    /// The node kind as written in RON (`Text`, `Rect`, ...).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "Text",
            Self::Rect { .. } => "Rect",
            Self::Image { .. } => "Image",
            Self::Bar { .. } => "Bar",
            Self::Crosshair { .. } => "Crosshair",
        }
    }
}

impl Screen {
    /// The first node with `id`, if any.
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id() == Some(id))
    }

    /// Replaces the style of every crosshair (e.g. with the player's crosshair settings, checked
    /// first with [`CrosshairStyle::validate`]; out-of-range values are clamped when drawn).
    pub fn set_crosshair_style(&mut self, new_style: &CrosshairStyle) {
        for node in &mut self.nodes {
            if let Node::Crosshair { style, .. } = node {
                style.clone_from(new_style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CrosshairStyle, Node};
    use crate::color::Color;
    use crate::validate::parse_screen;

    #[test]
    fn crosshair_settings_replace_every_crosshair_and_nothing_else() {
        let mut screen = parse_screen(
            r##"Screen(nodes: [
                Crosshair(id: "a", style: (color: "#00FFFF", gap: 4)),
                Rect(id: "panel", size: (10, 10), color: "#112233"),
                Crosshair(id: "b", offset: (0, 40), style: (dot: true)),
            ])"##,
            "ui/test.ron",
        )
        .expect("valid");
        let before = screen.clone();
        let player = CrosshairStyle {
            color: Color::rgb(255, 255, 0),
            gap: -1.0,
            outline: None,
            ..CrosshairStyle::default()
        };
        screen.set_crosshair_style(&player);
        for id in ["a", "b"] {
            assert!(
                matches!(screen.node(id), Some(Node::Crosshair { style, .. }) if *style == player),
                "{id}"
            );
        }
        assert!(
            matches!(screen.node("b"), Some(Node::Crosshair { offset, .. }) if *offset == [0.0, 40.0]),
            "the offset is the screen's, not the style's"
        );
        assert_eq!(screen.node("panel"), before.node("panel"));
        assert_eq!(screen.nodes.len(), before.nodes.len());
    }
}
