//! Text with glyphon: font loading, a shaping cache and one glyphon renderer per text batch.
//!
//! Each [`TextItem`] is shaped once and reshaped only when its text, size or weight change.
//! Its box (widest line × sum of line heights) is placed so that `pivot` sits on `position`,
//! rounded to whole pixels; lines are aligned left, centered or right after the pivot.

use std::collections::BTreeSet;
use std::path::PathBuf;

use glyphon::cosmic_text::Align;
use glyphon::{
    Attrs, Buffer, Cache, ColorMode, Family, FontSystem, Metrics, Resolution, Shaping, SwashCache,
    TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight, Wrap, fontdb,
};

use super::UiError;
use crate::draw::TextItem;
use crate::layout::ScreenSize;

/// Line height as a multiple of the font size.
pub const LINE_HEIGHT: f32 = 1.2;

/// Font families tried in order when the font comes from the system.
pub const SYSTEM_FAMILIES: [&str; 12] = [
    "Inter",
    "Segoe UI",
    "Arial",
    "Helvetica",
    "Roboto",
    "Noto Sans",
    "DejaVu Sans",
    "Liberation Sans",
    "Ubuntu",
    "Cantarell",
    "Open Sans",
    "Verdana",
];

/// Where the UI takes its font from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FontSource {
    /// A font installed on the system: the first of [`SYSTEM_FAMILIES`] that is present.
    #[default]
    System,
    /// A font file (TTF, OTF or a collection); its first family is used.
    File(PathBuf),
    /// The bytes of a font file; its first family is used.
    Data(Vec<u8>),
}

struct LoadedFont {
    system: FontSystem,
    family: String,
}

/// A shaped text kept between frames.
struct Slot {
    buffer: Buffer,
    key: Option<SlotKey>,
    size: [f32; 2],
}

/// What a slot was shaped from: reshaping is needed only when one of these changes.
struct SlotKey {
    text: String,
    font_size: u32,
    bold: bool,
    align: u8,
}

impl SlotKey {
    fn matches(&self, item: &TextItem, align: u8) -> bool {
        self.text == item.text
            && self.font_size == item.font_size.to_bits()
            && self.bold == item.bold
            && self.align == align
    }
}

/// Fonts, glyph atlas and glyphon renderers for one target format.
pub(crate) struct TextSystem {
    font: Option<LoadedFont>,
    swash: SwashCache,
    atlas: TextAtlas,
    viewport: Viewport,
    renderers: Vec<TextRenderer>,
    slots: Vec<Slot>,
}

impl TextSystem {
    /// Loads the font and creates the glyph atlas for targets of `format`.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        source: &FontSource,
    ) -> Result<Self, UiError> {
        let font = load_font(source)?;
        let cache = Cache::new(device);
        let mode = if format.is_srgb() {
            ColorMode::Accurate
        } else {
            ColorMode::Web
        };
        let atlas = TextAtlas::with_color_mode(device, queue, &cache, format, mode);
        let viewport = Viewport::new(device, &cache);
        Ok(Self {
            font,
            swash: SwashCache::new(),
            atlas,
            viewport,
            renderers: Vec::new(),
            slots: Vec::new(),
        })
    }

    /// The font family in use, if a font is available.
    pub fn family(&self) -> Option<&str> {
        self.font.as_ref().map(|font| font.family.as_str())
    }

    /// Shapes the texts of every batch and uploads their glyphs.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: ScreenSize,
        batches: &[Vec<&TextItem>],
    ) -> Result<(), UiError> {
        let Self {
            font,
            swash,
            atlas,
            viewport,
            renderers,
            slots,
        } = self;
        let Some(LoadedFont { system, family }) = font else {
            return Ok(());
        };
        viewport.update(
            queue,
            Resolution {
                width: size.width,
                height: size.height,
            },
        );
        while renderers.len() < batches.len() {
            renderers.push(TextRenderer::new(
                atlas,
                device,
                wgpu::MultisampleState::default(),
                None,
            ));
        }
        let total: usize = batches.iter().map(Vec::len).sum();
        while slots.len() < total {
            slots.push(Slot {
                buffer: Buffer::new(system, Metrics::new(16.0, 16.0 * LINE_HEIGHT)),
                key: None,
                size: [0.0, 0.0],
            });
        }
        let bounds = TextBounds {
            left: 0,
            top: 0,
            right: i32::try_from(size.width).unwrap_or(i32::MAX),
            bottom: i32::try_from(size.height).unwrap_or(i32::MAX),
        };
        let mut first = 0;
        for (batch, renderer) in batches.iter().zip(renderers.iter_mut()) {
            let batch_slots = &mut slots[first..first + batch.len()];
            for (item, slot) in batch.iter().zip(batch_slots.iter_mut()) {
                shape(slot, system, family, item);
            }
            let areas = batch.iter().zip(batch_slots.iter()).map(|(item, slot)| {
                let [w, h] = slot.size;
                TextArea {
                    buffer: &slot.buffer,
                    left: (item.position[0] - item.pivot[0] * w).round(),
                    top: (item.position[1] - item.pivot[1] * h).round(),
                    scale: 1.0,
                    bounds,
                    default_color: glyphon::Color::rgba(
                        item.color.r,
                        item.color.g,
                        item.color.b,
                        item.color.a,
                    ),
                    custom_glyphs: &[],
                }
            });
            renderer.prepare(device, queue, system, atlas, viewport, areas, swash)?;
            first += batch.len();
        }
        Ok(())
    }

    /// Draws text batch `index` (prepared by [`TextSystem::prepare`]) into `pass`.
    pub fn render(&self, index: usize, pass: &mut wgpu::RenderPass<'_>) -> Result<(), UiError> {
        match self.renderers.get(index) {
            Some(renderer) => Ok(renderer.render(&self.atlas, &self.viewport, pass)?),
            None => Ok(()),
        }
    }

    /// Lets the atlas evict glyphs not used by the last frame.
    pub fn trim(&mut self) {
        self.atlas.trim();
    }
}

/// Horizontal alignment of the lines from the pivot: left, center or right.
fn align_of(pivot_x: f32) -> (Align, u8) {
    if pivot_x <= 0.25 {
        (Align::Left, 0)
    } else if pivot_x >= 0.75 {
        (Align::Right, 2)
    } else {
        (Align::Center, 1)
    }
}

fn shape(slot: &mut Slot, system: &mut FontSystem, family: &str, item: &TextItem) {
    let (align, align_key) = align_of(item.pivot[0]);
    if slot
        .key
        .as_ref()
        .is_some_and(|key| key.matches(item, align_key))
    {
        return;
    }
    let weight = if item.bold {
        Weight::BOLD
    } else {
        Weight::NORMAL
    };
    let attrs = Attrs::new().family(Family::Name(family)).weight(weight);
    let buffer = &mut slot.buffer;
    buffer.set_metrics(Metrics::new(item.font_size, item.font_size * LINE_HEIGHT));
    buffer.set_wrap(Wrap::None);
    buffer.set_size(None, None);
    buffer.set_text(&item.text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(system, false);
    let (size, lines) = measure(buffer);
    if lines > 1 && align != Align::Left {
        buffer.set_size(Some(size[0]), None);
        buffer.set_text(&item.text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(system, false);
    }
    slot.size = size;
    slot.key = Some(SlotKey {
        text: item.text.clone(),
        font_size: item.font_size.to_bits(),
        bold: item.bold,
        align: align_key,
    });
}

/// Width of the widest line, total height and number of lines of a shaped buffer.
fn measure(buffer: &Buffer) -> ([f32; 2], usize) {
    let mut size = [0.0f32, 0.0f32];
    let mut lines = 0;
    for run in buffer.layout_runs() {
        size[0] = size[0].max(run.line_w);
        size[1] += run.line_height;
        lines += 1;
    }
    (size, lines)
}

fn load_font(source: &FontSource) -> Result<Option<LoadedFont>, UiError> {
    let mut db = fontdb::Database::new();
    let family = match source {
        FontSource::System => {
            db.load_system_fonts();
            pick_system_family(&db)
        }
        FontSource::File(path) => {
            db.load_font_file(path)
                .map_err(|source| UiError::FontFile {
                    path: path.clone(),
                    source,
                })?;
            Some(first_family(&db).ok_or_else(|| UiError::NoFontFace {
                what: path.display().to_string(),
            })?)
        }
        FontSource::Data(bytes) => {
            db.load_font_data(bytes.clone());
            Some(first_family(&db).ok_or_else(|| UiError::NoFontFace {
                what: format!("{} bytes of font data", bytes.len()),
            })?)
        }
    };
    let Some(family) = family else {
        return Ok(None);
    };
    db.set_sans_serif_family(family.clone());
    let system = FontSystem::new_with_locale_and_db("en-US".to_owned(), db);
    Ok(Some(LoadedFont { system, family }))
}

fn first_family(db: &fontdb::Database) -> Option<String> {
    db.faces()
        .find_map(|face| face.families.first())
        .map(|(name, _)| name.clone())
}

/// The first preferred family present, else the alphabetically first family that is not a
/// symbol font; `None` when the system has no font.
fn pick_system_family(db: &fontdb::Database) -> Option<String> {
    let available: BTreeSet<&str> = db
        .faces()
        .flat_map(|face| face.families.iter().map(|(name, _)| name.as_str()))
        .collect();
    SYSTEM_FAMILIES
        .iter()
        .copied()
        .find(|family| available.contains(family))
        .or_else(|| {
            available
                .iter()
                .copied()
                .find(|name| !is_symbol_family(name))
        })
        .map(str::to_owned)
}

fn is_symbol_family(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "symbol", "emoji", "dingbat", "wingding", "webding", "marlett", "icon", "math",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

#[cfg(test)]
mod tests {
    use super::{align_of, is_symbol_family};
    use glyphon::cosmic_text::Align;

    #[test]
    fn alignment_follows_the_pivot() {
        assert_eq!(align_of(0.0).0, Align::Left);
        assert_eq!(align_of(0.5).0, Align::Center);
        assert_eq!(align_of(1.0).0, Align::Right);
    }

    #[test]
    fn symbol_fonts_are_never_the_fallback() {
        assert!(is_symbol_family("Segoe UI Symbol"));
        assert!(is_symbol_family("Noto Color Emoji"));
        assert!(is_symbol_family("Wingdings"));
        assert!(!is_symbol_family("DejaVu Sans"));
    }
}
