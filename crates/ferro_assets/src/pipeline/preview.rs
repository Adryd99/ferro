//! Step 8 of a model import (design §7, ADR-0032, ADR-0133): the contact sheet hook. The renderer
//! sits a layer above this crate, so the caller (the CLI) passes an implementation of
//! [`PreviewRenderer`]; the pipeline asks it for a PNG and writes it to `processed/previews/`.
//! Previews depend on GPU and driver, so they are not manifest outputs.

use ferro_core::{AssetPath, ContentRoot};
use serde::Serialize;

use crate::pipeline::report::TextureRole;

/// One view of the contact sheet (design §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewView {
    /// Looking along -Z at the front.
    Front,
    /// Looking along -X at the right side.
    Side,
    /// Looking along +Z at the back.
    Back,
    /// From the front-right, above.
    ThreeQuarter,
    /// The triangle edges of LOD0, hidden lines removed (the renderer's wireframe view).
    Wireframe,
    /// The albedo debug view (unlit base color), to check the delighting.
    Albedo,
}

impl PreviewView {
    /// The views of design §7, in sheet order.
    pub const ALL: [Self; 6] = [
        Self::Front,
        Self::Side,
        Self::Back,
        Self::ThreeQuarter,
        Self::Wireframe,
        Self::Albedo,
    ];

    /// The name in JSON and on the sheet: `front`, `side`, `back`, `three_quarter`,
    /// `wireframe`, `albedo`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Side => "side",
            Self::Back => "back",
            Self::ThreeQuarter => "three_quarter",
            Self::Wireframe => "wireframe",
            Self::Albedo => "albedo",
        }
    }
}

/// What to render: the imported model and its textures, in content paths. The sheet shows the
/// views, then every mesh of the GLB (its levels of detail), then the textures (ADR-0133).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreviewRequest {
    /// The processed GLB; mesh `k` is LOD `k`.
    pub model: AssetPath,
    /// The KTX2 textures by material index (`None`: primitives without material) and role.
    pub textures: Vec<(Option<usize>, TextureRole, AssetPath)>,
    /// The views, in sheet order.
    pub views: Vec<PreviewView>,
    /// The line above the grid: the output, its profile, LOD0 and the budget verdict.
    pub title: String,
    /// Where the pipeline writes the PNG.
    pub output: AssetPath,
}

/// Renders contact sheets (implemented on top of the renderer).
pub trait PreviewRenderer {
    /// The PNG bytes of the sheet, or why it could not be rendered.
    fn render(&self, root: &ContentRoot, request: &PreviewRequest) -> Result<Vec<u8>, String>;
}

/// The preview of an output: `processed/props/crate.glb` → `processed/previews/props/crate.png`.
pub fn preview_path(output: &AssetPath) -> Option<AssetPath> {
    let relative = output.path().strip_prefix("processed/")?;
    let stem = relative.rsplit_once('.').map_or(relative, |(stem, _)| stem);
    AssetPath::parse(&format!("processed/previews/{stem}.png")).ok()
}

#[cfg(test)]
mod tests {
    use ferro_core::AssetPath;

    use super::{PreviewView, preview_path};

    #[test]
    fn previews_mirror_the_output() {
        let output = AssetPath::parse("processed/props/crate.glb").expect("valid");
        assert_eq!(
            preview_path(&output).map(|p| p.to_string()).as_deref(),
            Some("processed/previews/props/crate.png")
        );
        assert_eq!(
            preview_path(&AssetPath::parse("raw/a.glb").expect("valid")),
            None
        );
    }

    #[test]
    fn views_are_named_as_in_json() {
        assert_eq!(PreviewView::ALL.len(), 6);
        for view in PreviewView::ALL {
            let json = serde_json::to_string(&view).expect("json");
            assert_eq!(json, format!("\"{}\"", view.name()));
        }
    }
}
