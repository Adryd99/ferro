//! What an import produced, for `ferro import` (text or `--json`): LOD triangle counts, texture
//! sizes, collision, output hashes and the checks against the profile budget.

use std::fmt;

use ferro_core::AssetPath;
use serde::Serialize;

use crate::meta::{ImportProfile, OutputFile};
use crate::pipeline::config::{Budget, CollisionKind};

/// The role of a texture of a material (ADR-0033).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureRole {
    /// Base color, BC7 sRGB.
    Albedo,
    /// Tangent-space normal X and Y, BC5.
    Normal,
    /// Occlusion, roughness, metallic, BC7 linear.
    Orm,
    /// Emitted color, BC7 sRGB.
    Emissive,
    /// An HDRI panorama, `Rgba16Float`.
    Environment,
}

impl TextureRole {
    /// The roles of a material, in output order.
    pub const MATERIAL: [Self; 4] = [Self::Albedo, Self::Normal, Self::Orm, Self::Emissive];

    /// The file name part: `albedo`, `normal`, `orm`, `emissive`, `environment`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Albedo => "albedo",
            Self::Normal => "normal",
            Self::Orm => "orm",
            Self::Emissive => "emissive",
            Self::Environment => "environment",
        }
    }
}

impl fmt::Display for TextureRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One level of detail of the output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LodReport {
    /// Mesh name in the GLB (`lod0`, `lod1`, ...), also its `#label`.
    pub mesh: String,
    /// Triangles.
    pub triangles: usize,
    /// Vertices.
    pub vertices: usize,
}

/// One texture of the output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TextureReport {
    /// Material index in the GLB (`None`: primitives without material).
    pub material: Option<usize>,
    /// Role.
    pub role: TextureRole,
    /// The KTX2 file.
    pub path: AssetPath,
    /// Width and height of level 0.
    pub size: u32,
    /// Pixel format (`Bc7RgbaUnormSrgb`, ...).
    pub format: String,
    /// Mip levels.
    pub mips: usize,
    /// Texels per meter on the model, when it has UVs.
    pub texel_density: Option<f32>,
}

/// The collision file of the output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CollisionReport {
    /// What was generated.
    pub kind: CollisionKind,
    /// The RON file, if the kind has one.
    pub path: Option<AssetPath>,
    /// Shapes in the file.
    pub shapes: usize,
    /// Points over all shapes.
    pub points: usize,
}

/// What the cleanup step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CleanupReport {
    /// Triangles of the normalized source.
    pub triangles_in: usize,
    /// Connected pieces.
    pub islands: usize,
    /// Small floating pieces removed.
    pub islands_removed: usize,
    /// Triangles after cleanup, before decimation.
    pub triangles_cleaned: usize,
    /// Triangles of LOD0.
    pub triangles_out: usize,
}

/// One comparison with the profile budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BudgetCheck {
    /// What is checked (`lod0 triangles`, `texture size of ...`).
    pub check: String,
    /// The budget.
    pub limit: String,
    /// The value found.
    pub value: String,
    /// True when within the budget.
    pub ok: bool,
}

/// Everything an import did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportReport {
    /// The raw source.
    pub source: AssetPath,
    /// The manifest written.
    pub manifest: AssetPath,
    /// The profile, for models.
    pub profile: Option<ImportProfile>,
    /// The budget applied, for models.
    pub budget: Option<Budget>,
    /// External tools used, with versions (or `builtin`).
    pub tools: Vec<String>,
    /// Cleanup statistics, for models.
    pub cleanup: Option<CleanupReport>,
    /// Levels of detail, LOD0 first.
    pub lods: Vec<LodReport>,
    /// Textures written.
    pub textures: Vec<TextureReport>,
    /// Collision, for models.
    pub collision: Option<CollisionReport>,
    /// Every output with its hash, as in the manifest.
    pub outputs: Vec<OutputFile>,
    /// Outputs of a previous import of the same asset that are no longer produced (deleted).
    pub removed: Vec<AssetPath>,
    /// Comparisons with the budget.
    pub checks: Vec<BudgetCheck>,
    /// Things to look at (below the triangle minimum, dropped features, skipped steps).
    pub warnings: Vec<String>,
    /// The contact sheet, if a renderer produced one.
    pub preview: Option<AssetPath>,
}

impl ImportReport {
    /// True when every budget check passed.
    pub fn within_budget(&self) -> bool {
        self.checks.iter().all(|check| check.ok)
    }
}

#[cfg(test)]
mod tests {
    use super::{BudgetCheck, TextureRole};

    #[test]
    fn roles_name_their_files() {
        let names: Vec<&str> = TextureRole::MATERIAL.iter().map(|r| r.name()).collect();
        assert_eq!(names, ["albedo", "normal", "orm", "emissive"]);
        assert_eq!(
            serde_json::to_string(&TextureRole::Orm).expect("json"),
            "\"orm\""
        );
        let check = BudgetCheck {
            check: "lod0 triangles".to_owned(),
            limit: "<= 5000".to_owned(),
            value: "4999".to_owned(),
            ok: true,
        };
        assert!(
            serde_json::to_string(&check)
                .expect("json")
                .contains("\"ok\":true")
        );
    }
}
