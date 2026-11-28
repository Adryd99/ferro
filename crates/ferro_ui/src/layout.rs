//! Layout: from a [`Screen`] and game values to a pixel-exact [`DrawList`].
//!
//! Scaling rule (ADR-0080): sizes and offsets are reference pixels of a 1920×1080 screen and
//! are multiplied by `s = min(W / 1920, H / 1080)`. A node attached to `anchor` (factors
//! `ax, ay` of 0, ½ or 1) has its own `anchor` point at `(ax·W + offset.x·s, ay·H + offset.y·s)`,
//! so its left edge is `ax·W + offset.x·s − ax·size.x·s`. Each edge is then rounded to the
//! nearest pixel (halves away from zero), which keeps adjacent elements seamless. Wider than
//! 16:9 the scale follows the height and anchored nodes follow the real screen edges; narrower,
//! it follows the width so the HUD stays on screen.
//!
//! Layout never panics: pixel coordinates are clamped to ±[`MAX_PIXEL`] and pixel arithmetic
//! saturates, whatever the values (validation keeps content far inside these limits).

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use ferro_core::AssetPath;

use crate::color::Color;
use crate::crosshair::crosshair_geometry;
use crate::draw::{DrawItem, DrawList, Quad, TextItem};
use crate::format::Format;
use crate::menu::MenuState;
use crate::model::{Anchor, BarDirection, Node, Screen, TextSource};
use crate::value::{Value, ValueSource};

/// Width of the reference screen that UI sizes are written for.
pub const REFERENCE_WIDTH: f32 = 1920.0;
/// Height of the reference screen that UI sizes are written for.
pub const REFERENCE_HEIGHT: f32 = 1080.0;
/// Largest pixel coordinate magnitude layout produces (2^24, far beyond any GPU target): sums
/// and differences of a few coordinates stay inside `i32`.
pub const MAX_PIXEL: i32 = 1 << 24;

/// Size of the render target in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct ScreenSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl ScreenSize {
    /// A size of `width` × `height` pixels.
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// UI scale: `min(width / 1920, height / 1080)`.
    pub fn scale(self) -> f32 {
        (self.width as f32 / REFERENCE_WIDTH).min(self.height as f32 / REFERENCE_HEIGHT)
    }
}

impl fmt::Display for ScreenSize {
    /// `1920x1080`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

/// A rectangle of whole pixels, half-open: it covers `x0 <= x < x1` and `y0 <= y < y1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
pub struct PixelRect {
    /// Left edge (first covered column).
    pub x0: i32,
    /// Top edge (first covered row).
    pub y0: i32,
    /// Right edge (first column after the rectangle).
    pub x1: i32,
    /// Bottom edge (first row after the rectangle).
    pub y1: i32,
}

impl PixelRect {
    /// The rectangle with the given edges.
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    /// Width in pixels (0 if empty, saturating at `i32::MAX`).
    pub fn width(self) -> i32 {
        self.x1.saturating_sub(self.x0).max(0)
    }

    /// Height in pixels (0 if empty, saturating at `i32::MAX`).
    pub fn height(self) -> i32 {
        self.y1.saturating_sub(self.y0).max(0)
    }

    /// True if the rectangle covers no pixel.
    pub fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    /// True if the point (in pixels, fractional) lies inside.
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x0 as f32 && x < self.x1 as f32 && y >= self.y0 as f32 && y < self.y1 as f32
    }

    /// True if pixel `(x, y)` is covered.
    pub fn covers(self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    /// The rectangle grown by `d` pixels on every side (saturating).
    pub fn expand(self, d: i32) -> Self {
        Self::new(
            self.x0.saturating_sub(d),
            self.y0.saturating_sub(d),
            self.x1.saturating_add(d),
            self.y1.saturating_add(d),
        )
    }

    /// The part of the rectangle inside `other`.
    pub fn intersect(self, other: Self) -> Self {
        Self::new(
            self.x0.max(other.x0),
            self.y0.max(other.y0),
            self.x1.min(other.x1),
            self.y1.min(other.y1),
        )
    }
}

/// A rectangle in fractional pixels that nodes are attached to: the screen, or a menu row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Left edge in pixels.
    pub x: f32,
    /// Top edge in pixels.
    pub y: f32,
    /// Width in pixels.
    pub w: f32,
    /// Height in pixels.
    pub h: f32,
}

impl Frame {
    /// The whole screen.
    pub fn screen(size: ScreenSize) -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: size.width as f32,
            h: size.height as f32,
        }
    }

    /// The frame covering exactly `rect`.
    pub fn from_rect(rect: PixelRect) -> Self {
        Self {
            x: rect.x0 as f32,
            y: rect.y0 as f32,
            w: rect.width() as f32,
            h: rect.height() as f32,
        }
    }

    /// The pixel position of `anchor` moved by `offset` reference pixels.
    pub fn point(&self, anchor: Anchor, offset: [f32; 2], scale: f32) -> [f32; 2] {
        let [ax, ay] = anchor.factors();
        [
            self.x + ax * self.w + offset[0] * scale,
            self.y + ay * self.h + offset[1] * scale,
        ]
    }

    /// The frame of a box of `size` reference pixels whose `anchor` point sits on this
    /// frame's `anchor` point moved by `offset`.
    pub fn place(&self, anchor: Anchor, offset: [f32; 2], size: [f32; 2], scale: f32) -> Self {
        let [ax, ay] = anchor.factors();
        let [px, py] = self.point(anchor, offset, scale);
        let (w, h) = (size[0] * scale, size[1] * scale);
        Self {
            x: px - ax * w,
            y: py - ay * h,
            w,
            h,
        }
    }

    /// Rounds every edge to the nearest pixel (halves away from zero).
    pub fn snap(&self) -> PixelRect {
        PixelRect::new(
            snap(self.x),
            snap(self.y),
            snap(self.x + self.w),
            snap(self.y + self.h),
        )
    }
}

/// Rounds a pixel coordinate to the nearest whole pixel (halves away from zero), clamped to
/// ±[`MAX_PIXEL`]; NaN gives 0.
pub fn snap(v: f32) -> i32 {
    (v.round() as i32).clamp(-MAX_PIXEL, MAX_PIXEL)
}

/// Lays out `screen` for a target of `size` pixels, reading bound values from `values`.
/// `menu` is the focus state of the screen's menu (the first item is focused if `None`).
pub fn layout(
    screen: &Screen,
    size: ScreenSize,
    values: &dyn ValueSource,
    menu: Option<&MenuState>,
) -> DrawList {
    let mut ctx = LayoutContext::new(size, values);
    let frame = Frame::screen(size);
    for node in &screen.nodes {
        ctx.node(node, frame);
    }
    if let Some(screen_menu) = &screen.menu {
        let default_state = MenuState::default();
        crate::menu::layout::layout_menu(screen_menu, menu.unwrap_or(&default_state), &mut ctx);
    }
    ctx.list
}

/// Shared state while laying out the nodes of one screen.
pub(crate) struct LayoutContext<'a> {
    pub(crate) scale: f32,
    values: &'a dyn ValueSource,
    pub(crate) list: DrawList,
}

impl<'a> LayoutContext<'a> {
    pub(crate) fn new(size: ScreenSize, values: &'a dyn ValueSource) -> Self {
        Self {
            scale: size.scale(),
            values,
            list: DrawList::new(size),
        }
    }

    /// Reads `key`, recording it as missing if the game has no value for it.
    pub(crate) fn read(&mut self, key: &str) -> Option<Value> {
        let value = self.values.value(key);
        if value.is_none() {
            self.list.note_missing(key);
        }
        value
    }

    /// Lays out one node inside `frame`.
    pub(crate) fn node(&mut self, node: &Node, frame: Frame) {
        if let Some(key) = node.visible_key()
            && !self.read(key).is_some_and(|v| v.is_truthy())
        {
            return;
        }
        let scale = self.scale;
        let id = node.id().map(str::to_owned);
        match node {
            Node::Text {
                anchor,
                offset,
                text,
                font_size,
                bold,
                color,
                shadow,
                ..
            } => {
                let content = match text {
                    TextSource::Literal(literal) => literal.clone(),
                    TextSource::Bind { key, format } => {
                        let value = self.read(key);
                        Format::parse(format)
                            .map(|f| f.apply(value.as_ref()))
                            .unwrap_or_else(|_| format.clone())
                    }
                };
                let position = frame.point(*anchor, *offset, scale);
                let text_item = TextItem {
                    id,
                    text: content,
                    position,
                    pivot: anchor.factors(),
                    font_size: font_size * scale,
                    bold: *bold,
                    color: *color,
                };
                if let Some(shadow) = shadow {
                    let d = (2.0 * scale).round().max(1.0);
                    let shadow_item = TextItem {
                        position: [position[0] + d, position[1] + d],
                        color: *shadow,
                        ..text_item.clone()
                    };
                    self.push_text(shadow_item);
                }
                self.push_text(text_item);
            }
            Node::Rect {
                anchor,
                offset,
                size,
                color,
                ..
            } => {
                let rect = place_or_fill(frame, *anchor, *offset, *size, scale);
                self.push_quad(id, rect, *color, None);
            }
            Node::Image {
                anchor,
                offset,
                size,
                image,
                tint,
                ..
            } => {
                let rect = place_or_fill(frame, *anchor, *offset, *size, scale);
                self.push_quad(id, rect, *tint, Some(image.clone()));
            }
            Node::Bar {
                anchor,
                offset,
                size,
                value,
                min,
                max,
                direction,
                fill,
                background,
                ..
            } => {
                let rect = frame.place(*anchor, *offset, *size, scale).snap();
                self.push_quad(id.clone(), rect, *background, None);
                match self.read(value) {
                    Some(Value::Number(v)) => {
                        let filled = bar_fill(rect, *direction, fraction(v as f32, *min, *max));
                        self.push_quad(id, filled, *fill, None);
                    }
                    Some(Value::Text(_) | Value::Bool(_)) => self.list.note_wrong_type(value),
                    None => {}
                }
            }
            Node::Crosshair { offset, style, .. } => {
                let geometry = crosshair_geometry(style, *offset, frame.snap(), scale);
                if let Some(outline) = &style.outline {
                    let outline_color = Color::BLACK.with_alpha_factor(outline.opacity);
                    for rect in geometry.outline {
                        self.push_quad(id.clone(), rect, outline_color, None);
                    }
                }
                for rect in geometry.fill {
                    self.push_quad(id.clone(), rect, style.color, None);
                }
            }
        }
    }

    pub(crate) fn push_quad(
        &mut self,
        id: Option<String>,
        rect: PixelRect,
        color: Color,
        image: Option<AssetPath>,
    ) {
        if rect.is_empty() || color.is_invisible() {
            return;
        }
        self.list.items.push(DrawItem::Quad(Quad {
            id,
            rect,
            color,
            image,
        }));
    }

    fn push_text(&mut self, text: TextItem) {
        let drawable_size = text.font_size.is_finite() && text.font_size > 0.0;
        if text.text.is_empty() || text.color.is_invisible() || !drawable_size {
            return;
        }
        self.list.items.push(DrawItem::Text(text));
    }
}

/// A node box, or the whole frame when the node has no size.
fn place_or_fill(
    frame: Frame,
    anchor: Anchor,
    offset: [f32; 2],
    size: Option<[f32; 2]>,
    scale: f32,
) -> PixelRect {
    match size {
        Some(size) => frame.place(anchor, offset, size, scale).snap(),
        None => frame.snap(),
    }
}

/// Position of `value` between `min` and `max`, clamped to 0..=1 (0 if undefined).
pub fn fraction(value: f32, min: f32, max: f32) -> f32 {
    let t = (value - min) / (max - min);
    if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) }
}

/// The filled part of a bar: `t` (0..=1) of its length, rounded to whole pixels, from the start
/// edge.
pub fn bar_fill(rect: PixelRect, direction: BarDirection, t: f32) -> PixelRect {
    let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
    let along = |len: i32| ((len as f32 * t).round() as i32).clamp(0, len);
    match direction {
        BarDirection::LeftToRight => PixelRect::new(
            rect.x0,
            rect.y0,
            rect.x0.saturating_add(along(rect.width())),
            rect.y1,
        ),
        BarDirection::RightToLeft => PixelRect::new(
            rect.x1.saturating_sub(along(rect.width())),
            rect.y0,
            rect.x1,
            rect.y1,
        ),
        BarDirection::TopToBottom => PixelRect::new(
            rect.x0,
            rect.y0,
            rect.x1,
            rect.y0.saturating_add(along(rect.height())),
        ),
        BarDirection::BottomToTop => PixelRect::new(
            rect.x0,
            rect.y1.saturating_sub(along(rect.height())),
            rect.x1,
            rect.y1,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, MAX_PIXEL, PixelRect, ScreenSize, bar_fill, fraction, layout, snap};
    use crate::color::Color;
    use crate::draw::DrawItem;
    use crate::model::{Anchor, BarDirection, CrosshairStyle, Node, Screen, TextSource};
    use crate::value::{NoValues, Value, Values};

    fn rect_node(anchor: Anchor, offset: [f32; 2], size: [f32; 2]) -> Screen {
        Screen {
            nodes: vec![Node::Rect {
                id: Some("r".into()),
                anchor,
                offset,
                size: Some(size),
                color: Color::WHITE,
                visible: None,
            }],
            menu: None,
        }
    }

    fn rect_at(screen: &Screen, size: ScreenSize) -> PixelRect {
        let list = layout(screen, size, &NoValues, None);
        list.quads_of("r").next().expect("one quad").rect
    }

    #[test]
    fn scale_is_the_smaller_ratio_to_1080p() {
        assert_eq!(ScreenSize::new(1920, 1080).scale(), 1.0);
        assert_eq!(ScreenSize::new(3840, 2160).scale(), 2.0);
        assert_eq!(ScreenSize::new(2560, 1440).scale(), 4.0 / 3.0);
        assert_eq!(
            ScreenSize::new(2560, 1080).scale(),
            1.0,
            "21:9 follows the height"
        );
        assert_eq!(
            ScreenSize::new(1440, 1080).scale(),
            0.75,
            "4:3 follows the width"
        );
    }

    #[test]
    fn corner_anchor_across_resolutions() {
        let screen = rect_node(Anchor::TopLeft, [32.0, 32.0], [200.0, 40.0]);
        assert_eq!(
            rect_at(&screen, ScreenSize::new(1920, 1080)),
            PixelRect::new(32, 32, 232, 72)
        );
        assert_eq!(
            rect_at(&screen, ScreenSize::new(3840, 2160)),
            PixelRect::new(64, 64, 464, 144)
        );
        // 1280×720: s = 2/3, edges 21.33 → 21 and 154.67 → 155, 48.0 → 48.
        assert_eq!(
            rect_at(&screen, ScreenSize::new(1280, 720)),
            PixelRect::new(21, 21, 155, 48)
        );
    }

    #[test]
    fn opposite_corner_follows_the_real_edges() {
        let screen = rect_node(Anchor::BottomRight, [-32.0, -32.0], [200.0, 40.0]);
        assert_eq!(
            rect_at(&screen, ScreenSize::new(1920, 1080)),
            PixelRect::new(1688, 1008, 1888, 1048)
        );
        assert_eq!(
            rect_at(&screen, ScreenSize::new(2560, 1080)),
            PixelRect::new(2328, 1008, 2528, 1048),
            "ultrawide: same scale, glued to the right edge"
        );
        assert_eq!(
            rect_at(&screen, ScreenSize::new(2560, 1440)),
            PixelRect::new(2251, 1344, 2517, 1397)
        );
    }

    #[test]
    fn center_and_edge_anchors() {
        let screen = rect_node(Anchor::Center, [0.0, 0.0], [300.0, 100.0]);
        assert_eq!(
            rect_at(&screen, ScreenSize::new(1920, 1080)),
            PixelRect::new(810, 490, 1110, 590)
        );
        let screen = rect_node(Anchor::Center, [0.0, 0.0], [301.0, 101.0]);
        assert_eq!(
            rect_at(&screen, ScreenSize::new(1920, 1080)),
            PixelRect::new(810, 490, 1111, 591),
            "half pixels round away from zero on both edges"
        );
        let screen = rect_node(Anchor::Top, [0.0, 24.0], [480.0, 8.0]);
        assert_eq!(
            rect_at(&screen, ScreenSize::new(1440, 1080)),
            PixelRect::new(540, 18, 900, 24)
        );
        let screen = rect_node(Anchor::Left, [10.0, 0.0], [20.0, 20.0]);
        assert_eq!(
            rect_at(&screen, ScreenSize::new(1920, 1080)),
            PixelRect::new(10, 530, 30, 550)
        );
    }

    #[test]
    fn adjacent_nodes_share_edges_at_any_scale() {
        for (w, h) in [
            (1280, 720),
            (1366, 768),
            (1600, 900),
            (2560, 1440),
            (3440, 1440),
        ] {
            let size = ScreenSize::new(w, h);
            let frame = Frame::screen(size);
            let s = size.scale();
            let a = frame
                .place(Anchor::TopLeft, [10.0, 10.0], [33.3, 20.0], s)
                .snap();
            let b = frame
                .place(Anchor::TopLeft, [43.3, 10.0], [33.3, 20.0], s)
                .snap();
            assert_eq!(a.x1, b.x0, "{w}x{h}");
        }
    }

    #[test]
    fn sizeless_rect_covers_the_screen() {
        let screen = Screen {
            nodes: vec![Node::Rect {
                id: Some("r".into()),
                anchor: Anchor::Center,
                offset: [100.0, 100.0],
                size: None,
                color: Color::BLACK,
                visible: None,
            }],
            menu: None,
        };
        assert_eq!(
            rect_at(&screen, ScreenSize::new(2560, 1080)),
            PixelRect::new(0, 0, 2560, 1080)
        );
    }

    #[test]
    fn text_is_attached_by_its_anchor_and_scaled() {
        let screen = Screen {
            nodes: vec![Node::Text {
                id: Some("t".into()),
                anchor: Anchor::TopRight,
                offset: [-32.0, 32.0],
                text: TextSource::Bind {
                    key: "stats.accuracy".into(),
                    format: "{:.0}%".into(),
                },
                font_size: 28.0,
                bold: true,
                color: Color::WHITE,
                shadow: Some(Color::BLACK),
                visible: None,
            }],
            menu: None,
        };
        let values = Values::new().with("stats.accuracy", 72.4);
        let list = layout(&screen, ScreenSize::new(3840, 2160), &values, None);
        let texts: Vec<_> = list.texts_of("t").collect();
        assert_eq!(texts.len(), 2, "shadow then text");
        assert_eq!(texts[1].text, "72%");
        assert_eq!(texts[1].position, [3840.0 - 64.0, 64.0]);
        assert_eq!(texts[1].pivot, [1.0, 0.0]);
        assert_eq!(texts[1].font_size, 56.0);
        assert_eq!(
            texts[0].position,
            [3840.0 - 60.0, 68.0],
            "shadow 2 px × scale"
        );
        assert_eq!(texts[0].color, Color::BLACK);
        assert!(list.missing_values.is_empty());
    }

    #[test]
    fn missing_values_show_a_placeholder_and_are_reported() {
        let screen = Screen {
            nodes: vec![Node::Text {
                id: Some("t".into()),
                anchor: Anchor::TopLeft,
                offset: [0.0, 0.0],
                text: TextSource::Bind {
                    key: "stats.kills".into(),
                    format: "{} KILLS".into(),
                },
                font_size: 20.0,
                bold: false,
                color: Color::WHITE,
                shadow: None,
                visible: None,
            }],
            menu: None,
        };
        let list = layout(&screen, ScreenSize::new(1920, 1080), &NoValues, None);
        assert_eq!(
            list.texts().next().map(|t| t.text.as_str()),
            Some("-- KILLS")
        );
        assert_eq!(list.missing_values, ["stats.kills"]);
    }

    #[test]
    fn visible_binding_hides_nodes() {
        let mut screen = rect_node(Anchor::Center, [0.0, 0.0], [10.0, 10.0]);
        if let Node::Rect { visible, .. } = &mut screen.nodes[0] {
            *visible = Some("fx.hit".into());
        }
        let size = ScreenSize::new(1920, 1080);
        let shown = layout(&screen, size, &Values::new().with("fx.hit", true), None);
        assert_eq!(shown.quads().count(), 1);
        let hidden = layout(&screen, size, &Values::new().with("fx.hit", false), None);
        assert_eq!(hidden.quads().count(), 0);
        let missing = layout(&screen, size, &NoValues, None);
        assert_eq!(missing.quads().count(), 0);
        assert_eq!(missing.missing_values, ["fx.hit"]);
    }

    #[test]
    fn bars_fill_in_proportion_to_their_value() {
        let bar = |direction| Screen {
            nodes: vec![Node::Bar {
                id: Some("hp".into()),
                anchor: Anchor::TopLeft,
                offset: [100.0, 100.0],
                size: [200.0, 20.0],
                value: "player.health".into(),
                min: 0.0,
                max: 150.0,
                direction,
                fill: Color::rgb(76, 217, 100),
                background: Color::rgba(0, 0, 0, 128),
                visible: None,
            }],
            menu: None,
        };
        let size = ScreenSize::new(1920, 1080);
        let values = Values::new().with("player.health", 75.0);
        let list = layout(&bar(BarDirection::LeftToRight), size, &values, None);
        let quads: Vec<_> = list.quads_of("hp").map(|q| q.rect).collect();
        assert_eq!(
            quads,
            [
                PixelRect::new(100, 100, 300, 120),
                PixelRect::new(100, 100, 200, 120)
            ]
        );
        let list = layout(&bar(BarDirection::BottomToTop), size, &values, None);
        assert_eq!(
            list.quads_of("hp").nth(1).map(|q| q.rect),
            Some(PixelRect::new(100, 110, 300, 120))
        );
        let over = Values::new().with("player.health", 400.0);
        let list = layout(&bar(BarDirection::RightToLeft), size, &over, None);
        assert_eq!(
            list.quads_of("hp").nth(1).map(|q| q.rect),
            Some(PixelRect::new(100, 100, 300, 120)),
            "clamped to full"
        );
        let list = layout(&bar(BarDirection::LeftToRight), size, &NoValues, None);
        assert_eq!(list.quads_of("hp").count(), 1, "background only");
        assert_eq!(list.missing_values, ["player.health"]);
    }

    #[test]
    fn bars_report_values_of_the_wrong_type() {
        let screen = Screen {
            nodes: vec![Node::Bar {
                id: Some("hp".into()),
                anchor: Anchor::TopLeft,
                offset: [0.0, 0.0],
                size: [100.0, 10.0],
                value: "fx.flag".into(),
                min: 0.0,
                max: 1.0,
                direction: BarDirection::LeftToRight,
                fill: Color::WHITE,
                background: Color::BLACK,
                visible: None,
            }],
            menu: None,
        };
        let size = ScreenSize::new(1920, 1080);
        for value in [Value::Bool(true), Value::Text("full".into())] {
            let values = Values::new().with("fx.flag", value);
            let list = layout(&screen, size, &values, None);
            assert_eq!(list.quads_of("hp").count(), 1, "background only");
            assert_eq!(list.wrong_type_values, ["fx.flag"]);
            assert!(list.missing_values.is_empty());
        }
        let list = layout(&screen, size, &Values::new().with("fx.flag", 1.0), None);
        assert_eq!(list.quads_of("hp").count(), 2);
        assert!(list.wrong_type_values.is_empty());
    }

    #[test]
    fn extreme_values_clamp_instead_of_overflowing() {
        let screen = Screen {
            nodes: vec![
                Node::Bar {
                    id: Some("bar".into()),
                    anchor: Anchor::TopLeft,
                    offset: [-1e10, 0.0],
                    size: [2e10, 10.0],
                    value: "hp".into(),
                    min: 0.0,
                    max: 1.0,
                    direction: BarDirection::RightToLeft,
                    fill: Color::WHITE,
                    background: Color::BLACK,
                    visible: None,
                },
                Node::Crosshair {
                    id: Some("crosshair".into()),
                    offset: [1e10, -1e10],
                    style: CrosshairStyle::default(),
                    visible: None,
                },
                Node::Rect {
                    id: Some("rect".into()),
                    anchor: Anchor::BottomRight,
                    offset: [f32::INFINITY, f32::NAN],
                    size: Some([f32::MAX, 1e30]),
                    color: Color::WHITE,
                    visible: None,
                },
            ],
            menu: None,
        };
        let values = Values::new().with("hp", 0.5);
        for size in [
            ScreenSize::new(1920, 1080),
            ScreenSize::new(u32::MAX, u32::MAX),
            ScreenSize::new(0, 0),
        ] {
            let list = layout(&screen, size, &values, None);
            for quad in list.quads() {
                assert!(quad.rect.x0 <= quad.rect.x1 && quad.rect.y0 <= quad.rect.y1);
            }
        }
        let list = layout(&screen, ScreenSize::new(1920, 1080), &values, None);
        let bar: Vec<_> = list.quads_of("bar").map(|q| q.rect).collect();
        assert_eq!(
            bar,
            [
                PixelRect::new(-MAX_PIXEL, 0, MAX_PIXEL, 10),
                PixelRect::new(0, 0, MAX_PIXEL, 10)
            ],
            "edges clamped, the fill still half of the bar"
        );
        assert!(
            list.quads_of("crosshair")
                .all(|q| q.rect.x0 > MAX_PIXEL / 2)
        );
        assert_eq!(snap(f32::NAN), 0);
        assert_eq!(snap(-1e20), -MAX_PIXEL);
        let huge = PixelRect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        assert_eq!((huge.width(), huge.height()), (i32::MAX, i32::MAX));
        assert_eq!(huge.expand(5), huge);
    }

    #[test]
    fn fraction_and_fill_edges() {
        assert_eq!(fraction(5.0, 0.0, 10.0), 0.5);
        assert_eq!(fraction(-1.0, 0.0, 10.0), 0.0);
        assert_eq!(fraction(f32::NAN, 0.0, 10.0), 0.0);
        assert_eq!(fraction(1.0, 1.0, 1.0), 0.0, "empty range");
        let rect = PixelRect::new(0, 0, 3, 1);
        assert_eq!(
            bar_fill(rect, BarDirection::LeftToRight, 0.5),
            PixelRect::new(0, 0, 2, 1)
        );
        assert_eq!(
            bar_fill(rect, BarDirection::TopToBottom, 1.0),
            PixelRect::new(0, 0, 3, 1)
        );
    }

    #[test]
    fn invisible_and_empty_quads_are_dropped() {
        let mut screen = rect_node(Anchor::Center, [0.0, 0.0], [0.0, 10.0]);
        let list = layout(&screen, ScreenSize::new(1920, 1080), &NoValues, None);
        assert!(list.items.is_empty());
        screen = rect_node(Anchor::Center, [0.0, 0.0], [10.0, 10.0]);
        if let Node::Rect { color, .. } = &mut screen.nodes[0] {
            *color = Color::TRANSPARENT;
        }
        let list = layout(&screen, ScreenSize::new(1920, 1080), &NoValues, None);
        assert!(
            list.items
                .iter()
                .all(|item| !matches!(item, DrawItem::Quad(_)))
        );
    }

    #[test]
    fn pixel_rect_helpers() {
        let r = PixelRect::new(10, 10, 20, 30);
        assert_eq!((r.width(), r.height()), (10, 20));
        assert!(r.contains(10.0, 10.0) && !r.contains(20.0, 10.0));
        assert!(r.covers(19, 29) && !r.covers(19, 30));
        assert_eq!(r.expand(1), PixelRect::new(9, 9, 21, 31));
        assert_eq!(
            r.intersect(PixelRect::new(15, 0, 40, 12)),
            PixelRect::new(15, 10, 20, 12)
        );
        assert!(PixelRect::new(5, 5, 5, 9).is_empty());
    }
}
