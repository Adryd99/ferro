//! The output of layout: pixel-exact quads and anchored texts in paint order, ready for the GPU.
//!
//! A [`DrawList`] is plain data (serializable to JSON for inspection): the renderer only
//! rasterizes it, so everything about positions can be tested without a GPU.

use ferro_core::AssetPath;
use serde::Serialize;

use crate::color::Color;
use crate::layout::{PixelRect, ScreenSize};

/// Everything to draw for one screen at one resolution, in paint order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrawList {
    /// Target size the list was laid out for.
    pub size: ScreenSize,
    /// UI scale used (see [`ScreenSize::scale`]).
    pub scale: f32,
    /// Quads and texts, back to front.
    pub items: Vec<DrawItem>,
    /// Binding keys that had no value, sorted and without duplicates.
    pub missing_values: Vec<String>,
}

/// One primitive of a [`DrawList`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawItem {
    /// A solid or textured rectangle.
    Quad(Quad),
    /// A text, placed by the renderer once its size is known.
    Text(TextItem),
}

/// A rectangle of whole pixels, filled with a color or an image multiplied by the color.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quad {
    /// Id of the node that produced the quad.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Covered pixels.
    pub rect: PixelRect,
    /// Color, or tint of the image.
    pub color: Color,
    /// Image drawn in the rectangle, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<AssetPath>,
}

/// A text attached to a point: the renderer measures it and puts `pivot` of its box (0..1 of
/// width and height) on `position`, rounded to whole pixels.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TextItem {
    /// Id of the node that produced the text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The text, bindings already formatted.
    pub text: String,
    /// Attachment point in pixels.
    pub position: [f32; 2],
    /// Point of the text box placed on `position`: `[0, 0]` top-left, `[1, 1]` bottom-right.
    pub pivot: [f32; 2],
    /// Font size in pixels.
    pub font_size: f32,
    /// Bold weight.
    pub bold: bool,
    /// Text color.
    pub color: Color,
}

impl DrawList {
    /// An empty list for `size`.
    pub fn new(size: ScreenSize) -> Self {
        Self {
            size,
            scale: size.scale(),
            items: Vec::new(),
            missing_values: Vec::new(),
        }
    }

    /// Appends the items of `other` (drawn on top), e.g. a pause menu over the HUD.
    pub fn append(&mut self, other: DrawList) {
        self.items.extend(other.items);
        for key in other.missing_values {
            self.note_missing(&key);
        }
    }

    /// Records that `key` had no value.
    pub fn note_missing(&mut self, key: &str) {
        if let Err(at) = self
            .missing_values
            .binary_search_by(|k| k.as_str().cmp(key))
        {
            self.missing_values.insert(at, key.to_owned());
        }
    }

    /// The quads, in paint order.
    pub fn quads(&self) -> impl Iterator<Item = &Quad> {
        self.items.iter().filter_map(|item| match item {
            DrawItem::Quad(quad) => Some(quad),
            DrawItem::Text(_) => None,
        })
    }

    /// The texts, in paint order.
    pub fn texts(&self) -> impl Iterator<Item = &TextItem> {
        self.items.iter().filter_map(|item| match item {
            DrawItem::Text(text) => Some(text),
            DrawItem::Quad(_) => None,
        })
    }

    /// The quads produced by the node with `id`.
    pub fn quads_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Quad> + 'a {
        self.quads()
            .filter(move |quad| quad.id.as_deref() == Some(id))
    }

    /// The texts produced by the node with `id` (a shadow comes before its text).
    pub fn texts_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a TextItem> + 'a {
        self.texts()
            .filter(move |text| text.id.as_deref() == Some(id))
    }
}

#[cfg(test)]
mod tests {
    use super::DrawList;
    use crate::layout::{ScreenSize, layout};
    use crate::validate::parse_screen;
    use crate::value::Values;

    #[test]
    fn draw_lists_serialize_to_json_for_inspection() {
        let screen = parse_screen(
            r##"Screen(nodes: [
                Rect(id: "panel", offset: (10, 20), size: (30, 40), color: "#11223380"),
                Text(id: "acc", text: Bind(key: "stats.accuracy", format: "{:.0}%")),
            ])"##,
            "ui/test.ron",
        )
        .expect("valid");
        let values = Values::new().with("stats.accuracy", 72.5);
        let list = layout(&screen, ScreenSize::new(1920, 1080), &values, None);
        let json = serde_json::to_value(&list).expect("json");
        assert_eq!(
            json["items"][0],
            serde_json::json!({
                "kind": "quad", "id": "panel", "color": "#11223380",
                "rect": {"x0": 10, "y0": 20, "x1": 40, "y1": 60}
            })
        );
        assert_eq!(json["items"][1]["kind"], "text");
        assert_eq!(json["items"][1]["text"], "72%");
        assert_eq!(
            json["size"],
            serde_json::json!({"width": 1920, "height": 1080})
        );
    }

    #[test]
    fn missing_values_stay_sorted_and_unique() {
        let mut list = DrawList::new(ScreenSize::new(1920, 1080));
        for key in ["b", "a", "b", "c", "a"] {
            list.note_missing(key);
        }
        assert_eq!(list.missing_values, ["a", "b", "c"]);
        let mut other = DrawList::new(ScreenSize::new(1920, 1080));
        other.note_missing("0");
        list.append(other);
        assert_eq!(list.missing_values, ["0", "a", "b", "c"]);
    }
}
