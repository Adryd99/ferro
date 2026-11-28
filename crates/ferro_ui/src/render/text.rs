//! Text with glyphon: font loading, the glyph atlas, and per `render` call a viewport, one
//! glyphon renderer per text batch and a shaping cache.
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
use crate::layout::{MAX_PIXEL, ScreenSize};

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

/// Fonts and glyph atlas for one target format, shared by every `render` call.
pub(crate) struct TextSystem {
    font: Option<LoadedFont>,
    swash: SwashCache,
    cache: Cache,
    atlas: TextAtlas,
}

/// The viewport, glyphon renderers (one per text batch) and shaped texts of one `render` call.
/// Calls recorded before the same submit each have their own, because glyphon writes vertices
/// and viewport with `Queue::write_buffer`.
pub(crate) struct TextBatches {
    viewport: Viewport,
    renderers: Vec<TextRenderer>,
    slots: Vec<Slot>,
}

/// Text further than this from the screen is invisible anyway; clamping keeps glyphon's pixel
/// arithmetic far from `i32` overflow.
const MAX_TEXT_POSITION: f32 = MAX_PIXEL as f32;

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
        Ok(Self {
            font,
            swash: SwashCache::new(),
            cache,
            atlas,
        })
    }

    /// The font family in use, if a font is available.
    pub fn family(&self) -> Option<&str> {
        self.font.as_ref().map(|font| font.family.as_str())
    }

    /// Text resources for one more `render` call of a frame.
    pub fn batches(&self, device: &wgpu::Device) -> TextBatches {
        TextBatches {
            viewport: Viewport::new(device, &self.cache),
            renderers: Vec::new(),
            slots: Vec::new(),
        }
    }

    /// Shapes the texts of every batch of one call and uploads their glyphs into `call`.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        call: &mut TextBatches,
        size: ScreenSize,
        batches: &[Vec<&TextItem>],
    ) -> Result<(), UiError> {
        let Self {
            font, swash, atlas, ..
        } = self;
        let TextBatches {
            viewport,
            renderers,
            slots,
        } = call;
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
                    left: text_position(item.position[0] - item.pivot[0] * w),
                    top: text_position(item.position[1] - item.pivot[1] * h),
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

    /// Draws text batch `index` of `call` (prepared by [`TextSystem::prepare`]) into `pass`.
    pub fn render(
        &self,
        call: &TextBatches,
        index: usize,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<(), UiError> {
        match call.renderers.get(index) {
            Some(renderer) => Ok(renderer.render(&self.atlas, &call.viewport, pass)?),
            None => Ok(()),
        }
    }

    /// Lets the atlas evict glyphs not used since the last trim. Only safe once every pass
    /// that drew them has been submitted.
    pub fn trim(&mut self) {
        self.atlas.trim();
    }
}

/// A text box edge in pixels: rounded to a whole pixel and clamped to ±[`MAX_TEXT_POSITION`]
/// (NaN gives 0).
fn text_position(v: f32) -> f32 {
    if v.is_nan() {
        0.0
    } else {
        v.round().clamp(-MAX_TEXT_POSITION, MAX_TEXT_POSITION)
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
    use std::path::PathBuf;

    use glyphon::cosmic_text::Align;
    use glyphon::fontdb;

    use super::{
        FontSource, MAX_TEXT_POSITION, SYSTEM_FAMILIES, align_of, is_symbol_family, load_font,
        text_position,
    };
    use crate::render::UiError;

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

    #[test]
    fn text_positions_are_whole_pixels_in_range() {
        assert_eq!(text_position(10.5), 11.0);
        assert_eq!(text_position(-10.5), -11.0);
        assert_eq!(text_position(f32::NAN), 0.0);
        assert_eq!(text_position(1e30), MAX_TEXT_POSITION);
        assert_eq!(text_position(f32::NEG_INFINITY), -MAX_TEXT_POSITION);
    }

    /// An installed font file whose first face has one of the preferred families, with that
    /// family; `None` on a system without such a font.
    fn system_font_file() -> Option<(PathBuf, String)> {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        db.faces().find_map(|face| {
            let path = match &face.source {
                fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path.clone(),
                fontdb::Source::Binary(_) => return None,
            };
            let family = &face.families.first()?.0;
            (face.index == 0 && SYSTEM_FAMILIES.contains(&family.as_str()))
                .then(|| (path, family.clone()))
        })
    }

    #[test]
    fn missing_font_files_are_reported_with_their_path() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("no-such-font.ttf");
        let err = load_font(&FontSource::File(path.clone())).err();
        assert!(
            matches!(&err, Some(UiError::FontFile { path: p, .. }) if *p == path),
            "{err:?}"
        );
        let message = err.map(|e| e.to_string()).unwrap_or_default();
        assert!(message.contains("no-such-font.ttf"), "{message}");
    }

    #[test]
    fn files_and_bytes_without_a_font_face_are_rejected() {
        let not_a_font = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let err = load_font(&FontSource::File(not_a_font)).err();
        assert!(
            matches!(&err, Some(UiError::NoFontFace { what }) if what.ends_with("Cargo.toml")),
            "{err:?}"
        );
        let err = load_font(&FontSource::Data(b"definitely not a font".to_vec())).err();
        assert!(
            matches!(&err, Some(UiError::NoFontFace { what }) if what == "21 bytes of font data"),
            "{err:?}"
        );
        let err = load_font(&FontSource::Data(Vec::new())).err();
        assert!(matches!(err, Some(UiError::NoFontFace { .. })), "{err:?}");
    }

    #[test]
    fn font_files_and_bytes_give_their_first_family() {
        let Some((path, family)) = system_font_file() else {
            eprintln!("skipped: no system font file");
            return;
        };
        let from_file = load_font(&FontSource::File(path.clone()))
            .expect("the font file loads")
            .expect("a font");
        assert_eq!(from_file.family, family, "{}", path.display());
        let bytes = std::fs::read(&path).expect("the font file is readable");
        let from_data = load_font(&FontSource::Data(bytes))
            .expect("the font bytes load")
            .expect("a font");
        assert_eq!(from_data.family, family);
    }
}
