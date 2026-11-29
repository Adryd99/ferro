//! What an offscreen image shows (ADR-0111): `lit`, the final image, or one of the renderer's
//! debug views by name.

use std::fmt;
use std::str::FromStr;

use ferro_render::DebugView;
use thiserror::Error;

/// The view of an image: `lit` (the shaded, tonemapped frame; `final` is accepted too) or a
/// debug view of the renderer (`albedo`, `normals`, `roughness`, `metallic`, `lighting`,
/// `shadow_cascades`, `light_clusters`, `overdraw`, `wireframe`, `ao`, `probes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct View(DebugView);

impl View {
    /// The final image.
    pub const LIT: Self = Self(DebugView::Final);

    /// The view showing `debug_view`.
    pub fn new(debug_view: DebugView) -> Self {
        Self(debug_view)
    }

    /// The renderer's debug view.
    pub fn debug_view(self) -> DebugView {
        self.0
    }

    /// Name on the command line and in file names: `lit`, `albedo`, ...
    pub fn name(self) -> &'static str {
        match self.0 {
            DebugView::Final => "lit",
            other => other.name(),
        }
    }

    /// Every view, `lit` first.
    pub fn all() -> Vec<Self> {
        DebugView::ALL.into_iter().map(Self).collect()
    }
}

impl Default for View {
    fn default() -> Self {
        Self::LIT
    }
}

impl fmt::Display for View {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A view name that is not one of the views.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown view `{found}`; expected one of: {expected}")]
pub struct UnknownView {
    /// The name given.
    pub found: String,
    /// The valid names, comma separated.
    pub expected: String,
}

impl FromStr for View {
    type Err = UnknownView;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "lit" || text == "final" {
            return Ok(Self::LIT);
        }
        text.parse::<DebugView>()
            .map(Self)
            .map_err(|_| UnknownView {
                found: text.to_owned(),
                expected: Self::all()
                    .iter()
                    .map(|view| view.name())
                    .collect::<Vec<_>>()
                    .join(", "),
            })
    }
}

#[cfg(test)]
mod tests {
    use ferro_render::DebugView;

    use super::View;

    #[test]
    fn lit_is_the_final_image_and_debug_views_keep_their_names() {
        assert_eq!("lit".parse::<View>(), Ok(View::LIT));
        assert_eq!("final".parse::<View>(), Ok(View::LIT));
        assert_eq!(View::LIT.debug_view(), DebugView::Final);
        assert_eq!(View::default().to_string(), "lit");
        let albedo: View = "albedo".parse().expect("a view");
        assert_eq!(albedo.debug_view(), DebugView::Albedo);
        assert_eq!(albedo.name(), "albedo");
        for view in View::all() {
            assert_eq!(view.name().parse::<View>(), Ok(view));
        }
        assert_eq!(View::all()[0], View::LIT);
        let err = "normal".parse::<View>().expect_err("typo");
        assert_eq!(
            err.to_string(),
            "unknown view `normal`; expected one of: lit, albedo, normals, roughness, metallic, \
             lighting, shadow_cascades, light_clusters, overdraw, wireframe, ao, probes"
        );
    }
}
