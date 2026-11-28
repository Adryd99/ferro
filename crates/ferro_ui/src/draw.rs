//! The output of layout: pixel-exact quads and anchored texts in paint order, ready for the GPU.
//!
//! A [`DrawList`] is plain data (serializable to JSON for inspection): the renderer only
//! rasterizes it, so everything about positions can be tested without a GPU.

use ferro_core::AssetPath;
use serde::Serialize;
use thiserror::Error;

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
    /// Binding keys whose value has the wrong type for its node (a bar bound to text or to a
    /// boolean, drawn empty), sorted and without duplicates.
    pub wrong_type_values: Vec<String>,
}

/// [`DrawList::append`] was given a list laid out for another target size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error(
    "cannot append a draw list laid out for {found} to one laid out for {expected}: lay out \
     both screens for the same target size"
)]
pub struct SizeMismatch {
    /// Size of the list appended to.
    pub expected: ScreenSize,
    /// Size of the list appended.
    pub found: ScreenSize,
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
            wrong_type_values: Vec::new(),
        }
    }

    /// Appends the items of `other` (drawn on top), e.g. a pause menu over the HUD; both lists
    /// must be laid out for the same target size.
    pub fn append(&mut self, other: DrawList) -> Result<(), SizeMismatch> {
        if other.size != self.size {
            return Err(SizeMismatch {
                expected: self.size,
                found: other.size,
            });
        }
        self.items.extend(other.items);
        for key in other.missing_values {
            self.note_missing(&key);
        }
        for key in other.wrong_type_values {
            self.note_wrong_type(&key);
        }
        Ok(())
    }

    /// Records that `key` had no value.
    pub fn note_missing(&mut self, key: &str) {
        insert_sorted(&mut self.missing_values, key);
    }

    /// Records that the value of `key` has the wrong type for a node bound to it.
    pub fn note_wrong_type(&mut self, key: &str) {
        insert_sorted(&mut self.wrong_type_values, key);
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

/// Inserts `key` into the sorted `keys` unless it is already there.
fn insert_sorted(keys: &mut Vec<String>, key: &str) {
    if let Err(at) = keys.binary_search_by(|k| k.as_str().cmp(key)) {
        keys.insert(at, key.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::{DrawList, SizeMismatch};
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
        other.note_wrong_type("fx.flag");
        list.append(other).expect("same size");
        assert_eq!(list.missing_values, ["0", "a", "b", "c"]);
        assert_eq!(list.wrong_type_values, ["fx.flag"]);
    }

    #[test]
    fn lists_of_another_size_are_not_appended() {
        let mut hud = DrawList::new(ScreenSize::new(1920, 1080));
        let mut menu = DrawList::new(ScreenSize::new(1280, 720));
        menu.note_missing("settings.fov");
        assert_eq!(
            hud.append(menu),
            Err(SizeMismatch {
                expected: ScreenSize::new(1920, 1080),
                found: ScreenSize::new(1280, 720)
            })
        );
        assert!(hud.missing_values.is_empty(), "nothing was appended");
        let err = SizeMismatch {
            expected: ScreenSize::new(1920, 1080),
            found: ScreenSize::new(1280, 720),
        };
        assert!(
            err.to_string().starts_with(
                "cannot append a draw list laid out for 1280x720 to one laid out for 1920x1080"
            ),
            "{err}"
        );
    }
}
