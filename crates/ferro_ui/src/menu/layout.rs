//! Geometry of menu rows and the nodes that draw them, shared by drawing and pointer tests.
//!
//! Rows are `item_size` reference pixels, `spacing` apart, stacked from the top of a list box
//! attached to the screen like any node. Inside a row (its own frame): the label at the left
//! (centered for buttons), the value at the right, and slider bars just left of the value.

use super::{Menu, MenuItem, MenuState};
use crate::format::MISSING_VALUE;
use crate::layout::{Frame, LayoutContext, PixelRect, ScreenSize};
use crate::model::{Anchor, Node, TextSource};

/// Horizontal padding between the row edges and its texts, in reference pixels.
pub(crate) const ROW_PADDING: f32 = 24.0;
/// Width reserved at the right of a row for the value text, in reference pixels.
pub(crate) const VALUE_WIDTH: f32 = 150.0;
/// Height of a slider bar, in reference pixels.
pub(crate) const BAR_HEIGHT: f32 = 10.0;
/// Width of a slider bar as a fraction of the row width.
pub(crate) const BAR_WIDTH_FRACTION: f32 = 0.36;

/// Pixel rectangles of a menu at one screen size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuGeometry {
    /// The row of each item.
    pub rows: Vec<PixelRect>,
    /// The bar of each slider (`None` for buttons and choices).
    pub bars: Vec<Option<PixelRect>>,
}

impl MenuGeometry {
    /// Index of the row under the point (pixels), if any.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().position(|row| row.contains(x, y))
    }
}

impl Menu {
    /// Rows and slider bars of this menu on a screen of `size`.
    pub fn geometry(&self, size: ScreenSize) -> MenuGeometry {
        let scale = size.scale();
        let rows = row_rects(self, size, scale);
        let bars = self
            .items
            .iter()
            .zip(&rows)
            .map(|(item, row)| match item {
                MenuItem::Slider { key, min, max, .. } => {
                    let Node::Bar {
                        anchor,
                        offset,
                        size,
                        ..
                    } = slider_bar(self, item.id(), key, *min, *max)
                    else {
                        return None;
                    };
                    Some(
                        Frame::from_rect(*row)
                            .place(anchor, offset, size, scale)
                            .snap(),
                    )
                }
                MenuItem::Button { .. } | MenuItem::Choice { .. } => None,
            })
            .collect();
        MenuGeometry { rows, bars }
    }
}

fn row_rects(menu: &Menu, size: ScreenSize, scale: f32) -> Vec<PixelRect> {
    let n = menu.items.len();
    let [w, h] = menu.item_size;
    let total = n as f32 * h + n.saturating_sub(1) as f32 * menu.spacing;
    let list = Frame::screen(size).place(menu.anchor, menu.offset, [w, total], scale);
    (0..n)
        .map(|i| {
            Frame {
                x: list.x,
                y: list.y + i as f32 * (h + menu.spacing) * scale,
                w: w * scale,
                h: h * scale,
            }
            .snap()
        })
        .collect()
}

fn slider_bar(menu: &Menu, id: &str, key: &str, min: f64, max: f64) -> Node {
    Node::Bar {
        id: Some(id.to_owned()),
        anchor: Anchor::Right,
        offset: [-(ROW_PADDING + VALUE_WIDTH), 0.0],
        size: [menu.item_size[0] * BAR_WIDTH_FRACTION, BAR_HEIGHT],
        value: key.to_owned(),
        min: min as f32,
        max: max as f32,
        direction: crate::model::BarDirection::LeftToRight,
        fill: menu.style.bar_fill,
        background: menu.style.bar_background,
        visible: None,
    }
}

fn text_node(
    id: &str,
    anchor: Anchor,
    offset: f32,
    text: TextSource,
    size: f32,
    bold: bool,
    color: crate::color::Color,
) -> Node {
    Node::Text {
        id: Some(id.to_owned()),
        anchor,
        offset: [offset, 0.0],
        text,
        font_size: size,
        bold,
        color,
        shadow: None,
        visible: None,
    }
}

/// Lays out the rows of `menu`: first every row background and slider bar, then every text, so
/// the whole menu needs one quad batch and one text batch.
pub(crate) fn layout_menu(menu: &Menu, state: &MenuState, ctx: &mut LayoutContext<'_>) {
    let rows = row_rects(menu, ctx.list.size, ctx.scale);
    let focus = state.focus_index(menu);
    let style = &menu.style;
    for (i, (item, row)) in menu.items.iter().zip(&rows).enumerate() {
        let frame = Frame::from_rect(*row);
        let background = if focus == Some(i) {
            style.focus
        } else {
            style.row
        };
        let highlight = Node::Rect {
            id: Some(item.id().to_owned()),
            anchor: Anchor::TopLeft,
            offset: [0.0, 0.0],
            size: None,
            color: background,
            visible: None,
        };
        ctx.node(&highlight, frame);
        if let MenuItem::Slider { key, min, max, .. } = item {
            ctx.node(&slider_bar(menu, item.id(), key, *min, *max), frame);
        }
    }
    for (i, (item, row)) in menu.items.iter().zip(&rows).enumerate() {
        let frame = Frame::from_rect(*row);
        let focused = focus == Some(i);
        let color = if focused {
            style.focus_text
        } else {
            style.text
        };
        let label = TextSource::Literal(item.label().to_owned());
        let size = menu.font_size;
        match item {
            MenuItem::Button { id, .. } => {
                ctx.node(
                    &text_node(id, Anchor::Center, 0.0, label, size, focused, color),
                    frame,
                );
            }
            MenuItem::Slider {
                id, key, format, ..
            } => {
                ctx.node(
                    &text_node(id, Anchor::Left, ROW_PADDING, label, size, focused, color),
                    frame,
                );
                let value = TextSource::Bind {
                    key: key.clone(),
                    format: format.clone(),
                };
                ctx.node(
                    &text_node(id, Anchor::Right, -ROW_PADDING, value, size, focused, color),
                    frame,
                );
            }
            MenuItem::Choice {
                id, key, options, ..
            } => {
                ctx.node(
                    &text_node(id, Anchor::Left, ROW_PADDING, label, size, focused, color),
                    frame,
                );
                let current = ctx.read(key);
                let shown = match &current {
                    None => MISSING_VALUE.to_owned(),
                    Some(value) => options
                        .iter()
                        .find(|option| option.value() == *value)
                        .map_or_else(|| value.to_string(), |option| option.label.clone()),
                };
                let value = TextSource::Literal(format!("< {shown} >"));
                ctx.node(
                    &text_node(id, Anchor::Right, -ROW_PADDING, value, size, focused, color),
                    frame,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::color::Color;
    use crate::layout::{PixelRect, ScreenSize, layout};
    use crate::menu::fixtures::settings_menu;
    use crate::menu::{MenuState, MenuStyle};
    use crate::model::Screen;
    use crate::value::Values;

    #[test]
    fn rows_stack_around_the_anchor() {
        let menu = settings_menu();
        let g = menu.geometry(ScreenSize::new(1920, 1080));
        // Total height 3·60 + 2·10 = 200, centered: top at 540 − 100 = 440.
        assert_eq!(
            g.rows,
            [
                PixelRect::new(580, 440, 1340, 500),
                PixelRect::new(580, 510, 1340, 570),
                PixelRect::new(580, 580, 1340, 640),
            ]
        );
        // Slider bar: 0.36·760 = 273.6 wide, right edge 24 + 150 px from the row's right edge.
        assert_eq!(g.bars[0], Some(PixelRect::new(892, 465, 1166, 475)));
        assert_eq!(g.bars[1], None);
        assert_eq!(g.row_at(600.0, 520.0), Some(1));
        assert_eq!(g.row_at(600.0, 505.0), None, "spacing between rows");
        let g4k = menu.geometry(ScreenSize::new(3840, 2160));
        assert_eq!(g4k.rows[0], PixelRect::new(1160, 880, 2680, 1000));
    }

    #[test]
    fn menu_draws_rows_then_texts_with_values() {
        let screen = Screen {
            nodes: Vec::new(),
            menu: Some(settings_menu()),
        };
        let values = Values::new()
            .with("settings.fov", 103.0)
            .with("settings.frame_cap", 240.0);
        let state = MenuState { focus: 1 };
        let list = layout(&screen, ScreenSize::new(1920, 1080), &values, Some(&state));
        let first_text = list
            .items
            .iter()
            .position(|item| matches!(item, crate::draw::DrawItem::Text(_)))
            .expect("texts");
        assert!(
            list.items[first_text..]
                .iter()
                .all(|item| matches!(item, crate::draw::DrawItem::Text(_)))
        );
        let style = MenuStyle::default();
        let frame_cap_row = list.quads_of("frame_cap").next().expect("row");
        assert_eq!(frame_cap_row.color, style.focus, "focused row");
        assert_eq!(
            list.quads_of("fov").next().map(|q| q.color),
            Some(style.row)
        );
        let fov_texts: Vec<_> = list.texts_of("fov").map(|t| t.text.as_str()).collect();
        assert_eq!(fov_texts, ["Field of view", "103"]);
        let cap_texts: Vec<_> = list
            .texts_of("frame_cap")
            .map(|t| (t.text.as_str(), t.color))
            .collect();
        assert_eq!(
            cap_texts,
            [("Frame cap", Color::WHITE), ("< 240 >", Color::WHITE)]
        );
        // The slider bar is filled to (103 − 60) / 70 of its 274 px.
        let bar: Vec<_> = list.quads_of("fov").skip(1).map(|q| q.rect).collect();
        assert_eq!(
            bar,
            [
                PixelRect::new(892, 465, 1166, 475),
                PixelRect::new(892, 465, 1060, 475)
            ]
        );
        assert!(list.missing_values.is_empty());
    }

    #[test]
    fn unknown_choice_values_are_shown_as_they_are() {
        let screen = Screen {
            nodes: Vec::new(),
            menu: Some(settings_menu()),
        };
        let values = Values::new().with("settings.frame_cap", 165.0);
        let list = layout(&screen, ScreenSize::new(1920, 1080), &values, None);
        let cap: Vec<_> = list
            .texts_of("frame_cap")
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(cap, ["Frame cap", "< 165 >"]);
        assert_eq!(list.missing_values, ["settings.fov"]);
    }
}
