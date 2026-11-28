//! Import configuration (ADR-0032, ADR-0033): the profile budgets of design §7 and the
//! parameters of cleanup, bake, delighting, stylization and convex decomposition. Every field
//! has a default; `content/import.ron` overrides only what it names:
//!
//! ```ron
//! ImportConfig(
//!     profiles: (prop: (triangles: (min: 500, max: 4000), texture_size: 512)),
//!     palette: ["#8a8f99", "#c2b59b"],
//!     stylize: (normal_strength: 0.5),
//! )
//! ```

use std::fmt;
use std::str::FromStr;

use ferro_core::{AssetPath, Diagnostic, RonSlice};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::ColorSpace;
use crate::meta::ImportProfile;
use crate::root::ContentRoot;

/// The import configuration of a content folder: this file at its root (ADR-0032, ADR-0131).
pub const CONFIG_FILE: &str = "import.ron";

/// Collision generated for a profile (design §7, ADR-0034).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CollisionKind {
    /// No collision (first-person weapons).
    None,
    /// Hitboxes are written in the prefab (characters, ADR-0007); no file is generated.
    PrefabHitboxes,
    /// One convex hull.
    ConvexHull,
    /// Several convex hulls from VHACD.
    ConvexDecomposition,
    /// The triangle mesh itself (large static geometry).
    TriMesh,
}

impl CollisionKind {
    /// The name in configuration files: `none`, `prefab_hitboxes`, `convex_hull`,
    /// `convex_decomposition`, `tri_mesh`.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PrefabHitboxes => "prefab_hitboxes",
            Self::ConvexHull => "convex_hull",
            Self::ConvexDecomposition => "convex_decomposition",
            Self::TriMesh => "tri_mesh",
        }
    }
}

/// Triangle budget of LOD0: decimation targets `max`; below `min` the report warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TriangleBudget {
    /// Fewest triangles the profile expects.
    pub min: u32,
    /// Most triangles allowed; `None` is a free budget (no decimation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

/// Everything a profile decides about an import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    /// Triangles of LOD0.
    pub triangles: TriangleBudget,
    /// Largest texture edge in pixels (a power of two).
    pub texture_size: u32,
    /// Collision to generate.
    pub collision: CollisionKind,
    /// Triangle fractions of LOD0 for LOD1, LOD2, ... (descending, in `(0, 1)`).
    pub lods: Vec<f32>,
    /// Height in meters the model is scaled to when `--height` is not given; `None` keeps the
    /// source size.
    pub height: Option<f32>,
    /// Texture size from the texel density target (environment assets) instead of the maximum.
    pub texel_density: bool,
    /// Decimate to the budget and bake normal and AO maps (false keeps the mesh as it is).
    pub bake: bool,
}

impl Budget {
    /// The design's budget for `profile` (design §7, ADR-0032).
    pub fn of(profile: ImportProfile) -> Self {
        let lods = vec![0.5, 0.25, 0.1];
        match profile {
            ImportProfile::HeroWeapon => Self {
                triangles: TriangleBudget {
                    min: 15_000,
                    max: Some(25_000),
                },
                texture_size: 2048,
                collision: CollisionKind::None,
                lods,
                height: None,
                texel_density: false,
                bake: true,
            },
            ImportProfile::Character => Self {
                triangles: TriangleBudget {
                    min: 15_000,
                    max: Some(30_000),
                },
                texture_size: 2048,
                collision: CollisionKind::PrefabHitboxes,
                lods,
                height: Some(1.8),
                texel_density: false,
                bake: true,
            },
            ImportProfile::Prop => Self {
                triangles: TriangleBudget {
                    min: 500,
                    max: Some(5_000),
                },
                texture_size: 1024,
                collision: CollisionKind::ConvexHull,
                lods,
                height: None,
                texel_density: true,
                bake: true,
            },
            ImportProfile::PropLarge => Self {
                triangles: TriangleBudget {
                    min: 5_000,
                    max: Some(15_000),
                },
                texture_size: 2048,
                collision: CollisionKind::ConvexDecomposition,
                lods,
                height: None,
                texel_density: true,
                bake: true,
            },
            ImportProfile::Architecture => Self {
                triangles: TriangleBudget { min: 0, max: None },
                texture_size: 2048,
                collision: CollisionKind::TriMesh,
                lods: Vec::new(),
                height: None,
                texel_density: true,
                bake: false,
            },
        }
    }

    /// The budget with the fields `patch` sets replaced.
    pub fn patched(mut self, patch: &BudgetPatch) -> Self {
        if let Some(triangles) = patch.triangles {
            self.triangles = triangles;
        }
        if let Some(size) = patch.texture_size {
            self.texture_size = size;
        }
        if let Some(collision) = patch.collision {
            self.collision = collision;
        }
        if let Some(lods) = &patch.lods {
            self.lods.clone_from(lods);
        }
        if let Some(height) = patch.height {
            self.height = Some(height);
        }
        if let Some(texel_density) = patch.texel_density {
            self.texel_density = texel_density;
        }
        if let Some(bake) = patch.bake {
            self.bake = bake;
        }
        self
    }
}

/// Overrides of some fields of a profile's [`Budget`]; absent fields keep the default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BudgetPatch {
    /// Replaces [`Budget::triangles`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triangles: Option<TriangleBudget>,
    /// Replaces [`Budget::texture_size`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_size: Option<u32>,
    /// Replaces [`Budget::collision`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collision: Option<CollisionKind>,
    /// Replaces [`Budget::lods`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lods: Option<Vec<f32>>,
    /// Replaces [`Budget::height`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    /// Replaces [`Budget::texel_density`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texel_density: Option<bool>,
    /// Replaces [`Budget::bake`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bake: Option<bool>,
}

/// Per-profile overrides, named like `--profile`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ProfilePatches {
    /// Overrides for `hero_weapon`.
    pub hero_weapon: BudgetPatch,
    /// Overrides for `character`.
    pub character: BudgetPatch,
    /// Overrides for `prop`.
    pub prop: BudgetPatch,
    /// Overrides for `prop_large`.
    pub prop_large: BudgetPatch,
    /// Overrides for `architecture`.
    pub architecture: BudgetPatch,
}

impl ProfilePatches {
    /// The overrides of `profile`.
    pub fn get(&self, profile: ImportProfile) -> &BudgetPatch {
        match profile {
            ImportProfile::HeroWeapon => &self.hero_weapon,
            ImportProfile::Character => &self.character,
            ImportProfile::Prop => &self.prop,
            ImportProfile::PropLarge => &self.prop_large,
            ImportProfile::Architecture => &self.architecture,
        }
    }
}

/// Mesh cleanup (Blender `clean.py` or the builtin tools).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CleanupSettings {
    /// Vertices closer than this (meters) are welded.
    pub merge_distance: f32,
    /// Connected pieces with less than this fraction of the total area are removed.
    pub min_island_area: f32,
    /// Edges between faces at a larger angle (degrees) get split normals.
    pub sharp_angle_degrees: f32,
    /// Keep every UV-seam and border vertex out of Blender's decimation: exact seams and
    /// holes, but atlases with many charts may not reach the budget (ADR-0032).
    pub lock_seams: bool,
}

impl Default for CleanupSettings {
    fn default() -> Self {
        Self {
            merge_distance: 1e-5,
            min_island_area: 0.001,
            sharp_angle_degrees: 60.0,
            lock_seams: false,
        }
    }
}

/// Normal and AO bake (Blender `bake.py`); distances are fractions of the model's bounding-box
/// diagonal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BakeSettings {
    /// Samples per texel of the normal map.
    pub normal_samples: u32,
    /// Samples per texel of the ambient occlusion.
    pub ao_samples: u32,
    /// How far the reduced mesh is inflated to cast rays at the original.
    pub cage_extrusion: f32,
    /// Longest ray between the two meshes.
    pub max_ray_distance: f32,
    /// Occluders farther than this do not darken.
    pub ao_distance: f32,
    /// Texels the islands are extended by, as a fraction of the map size (at least 2).
    pub margin: f32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            normal_samples: 8,
            ao_samples: 64,
            cage_extrusion: 0.01,
            max_ray_distance: 0.03,
            ao_distance: 0.15,
            margin: 1.0 / 64.0,
        }
    }
}

/// Delighting of model albedo (ADR-0033): an approximation, to be checked with the albedo
/// debug view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DelightSettings {
    /// How much of the baked AO is divided out (0 none, 1 all).
    pub ao: f32,
    /// Exponent of the low-frequency luminance flattening (0 none, 1 flat).
    pub flatten: f32,
    /// Blur radius of the low-frequency luminance, as a fraction of the texture size.
    pub flatten_radius: f32,
    /// Fraction of the way each color moves toward the nearest palette color.
    pub palette_pull: f32,
}

impl Default for DelightSettings {
    fn default() -> Self {
        Self {
            ao: 0.7,
            flatten: 0.5,
            flatten_radius: 1.0 / 8.0,
            palette_pull: 0.15,
        }
    }
}

/// The `--stylize` pass (ADR-0033).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StylizeSettings {
    /// How much high-frequency albedo detail is blurred away (0 none, 1 all).
    pub detail: f32,
    /// Blur radius of the detail reduction, as a fraction of the texture size.
    pub detail_radius: f32,
    /// Luminance contrast kept around the mean (1 unchanged).
    pub contrast: f32,
    /// Fraction of the way each color moves toward the nearest palette color.
    pub palette_pull: f32,
    /// Scale of the normal map's X and Y (1 unchanged).
    pub normal_strength: f32,
}

impl Default for StylizeSettings {
    fn default() -> Self {
        Self {
            detail: 0.5,
            detail_radius: 1.0 / 128.0,
            contrast: 0.85,
            palette_pull: 0.3,
            normal_strength: 0.6,
        }
    }
}

/// VHACD parameters for `convex_decomposition` collision (ADR-0034).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DecompositionSettings {
    /// Voxel grid resolution along the longest axis.
    pub resolution: u32,
    /// Largest concavity a part may keep.
    pub concavity: f32,
    /// Most parts.
    pub max_hulls: u32,
}

impl Default for DecompositionSettings {
    fn default() -> Self {
        Self {
            resolution: 64,
            concavity: 0.01,
            max_hulls: 16,
        }
    }
}

/// An sRGB color of the palette, written `"#rrggbb"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PaletteColor(pub [u8; 3]);

impl PaletteColor {
    /// The color in linear light.
    pub fn linear(self) -> [f32; 3] {
        self.0.map(|c| ColorSpace::Srgb.decode(c))
    }
}

impl fmt::Display for PaletteColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl FromStr for PaletteColor {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || format!("invalid color `{text}`: expected `#rrggbb` (sRGB, hexadecimal)");
        let digits = text.strip_prefix('#').ok_or_else(invalid)?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let channel = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| invalid());
        Ok(Self([channel(0)?, channel(2)?, channel(4)?]))
    }
}

impl TryFrom<String> for PaletteColor {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<PaletteColor> for String {
    fn from(color: PaletteColor) -> Self {
        color.to_string()
    }
}

impl JsonSchema for PaletteColor {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PaletteColor".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "sRGB color, `#` and six hexadecimal digits.",
            "pattern": "^#[0-9a-fA-F]{6}$"
        })
    }
}

/// The whole import configuration; [`Default`] is the design's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ImportConfig {
    /// Per-profile overrides of the budgets.
    pub profiles: ProfilePatches,
    /// Texel density target for environment assets, pixels per meter.
    pub texel_density: f32,
    /// Smallest texture edge the pipeline produces.
    pub min_texture_size: u32,
    /// Largest texture edge of tileable materials.
    pub material_texture_size: u32,
    /// Colors that delighting and stylization pull toward; empty skips the pull.
    pub palette: Vec<PaletteColor>,
    /// Mesh cleanup.
    pub cleanup: CleanupSettings,
    /// Normal and AO bake.
    pub bake: BakeSettings,
    /// Delighting of model albedo.
    pub delight: DelightSettings,
    /// The `--stylize` pass.
    pub stylize: StylizeSettings,
    /// Convex decomposition.
    pub decomposition: DecompositionSettings,
}

impl Default for ImportConfig {
    fn default() -> Self {
        Self {
            profiles: ProfilePatches::default(),
            texel_density: 512.0,
            min_texture_size: 64,
            material_texture_size: 2048,
            palette: Vec::new(),
            cleanup: CleanupSettings::default(),
            bake: BakeSettings::default(),
            delight: DelightSettings::default(),
            stylize: StylizeSettings::default(),
            decomposition: DecompositionSettings::default(),
        }
    }
}

impl ImportConfig {
    /// Parses and validates a configuration; `file` is used in diagnostics, which have the line,
    /// the column and the field path in the file (ADR-0093).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Vec<Diagnostic>> {
        let document = RonSlice::document(file, text);
        let config: Self = document.parse().map_err(|diagnostic| vec![diagnostic])?;
        let problems: Vec<Diagnostic> = config
            .validate(file)
            .into_iter()
            .map(|problem| match problem.field.clone() {
                Some(field) => document.place(problem, &field),
                None => problem,
            })
            .collect();
        if problems.is_empty() {
            Ok(config)
        } else {
            Err(problems)
        }
    }

    /// Reads, parses and validates the configuration at `path`.
    pub fn load(root: &ContentRoot, path: &AssetPath) -> Result<Self, Vec<Diagnostic>> {
        let text = root
            .read_to_string(path)
            .map_err(|error| vec![error.to_diagnostic()])?;
        Self::from_ron(&text, path.path())
    }

    /// The budget of `profile`: the design's default with this configuration's overrides.
    pub fn budget(&self, profile: ImportProfile) -> Budget {
        Budget::of(profile).patched(self.profiles.get(profile))
    }

    /// Range and consistency checks of every value.
    pub fn validate(&self, file: &str) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        let mut check = |ok: bool, field: &str, expected: &str, found: String| {
            if !ok {
                problems.push(
                    Diagnostic::error(format!("invalid import setting `{field}`"))
                        .in_file(file)
                        .field(field)
                        .expected(expected)
                        .found(found),
                );
            }
        };
        let positive = |v: f32| v.is_finite() && v > 0.0;
        let fraction = |v: f32| (0.0..=1.0).contains(&v);
        let size_ok = |v: u32| v.is_power_of_two() && (4..=16_384).contains(&v);
        let pow2 = "a power of two between 4 and 16384";

        for profile in ImportProfile::ALL {
            let budget = self.budget(profile);
            let name = profile.name();
            let triangles = budget.triangles;
            check(
                triangles.max.is_none_or(|max| max >= triangles.min.max(1)),
                &format!("profiles.{name}.triangles"),
                "`max` at least 1 and not below `min`",
                format!("min {} max {:?}", triangles.min, triangles.max),
            );
            check(
                size_ok(budget.texture_size),
                &format!("profiles.{name}.texture_size"),
                pow2,
                budget.texture_size.to_string(),
            );
            check(
                !size_ok(budget.texture_size) || budget.texture_size >= self.min_texture_size,
                &format!("profiles.{name}.texture_size"),
                &format!(
                    "at least `min_texture_size` ({}), or a lower `min_texture_size`",
                    self.min_texture_size
                ),
                budget.texture_size.to_string(),
            );
            let descending = budget.lods.windows(2).all(|w| w[0] > w[1]);
            check(
                descending && budget.lods.iter().all(|&f| f > 0.0 && f < 1.0),
                &format!("profiles.{name}.lods"),
                "descending fractions between 0 and 1 (exclusive)",
                format!("{:?}", budget.lods),
            );
            check(
                budget.height.is_none_or(positive),
                &format!("profiles.{name}.height"),
                "a positive height in meters",
                format!("{:?}", budget.height),
            );
        }
        check(
            positive(self.texel_density),
            "texel_density",
            "positive pixels per meter",
            self.texel_density.to_string(),
        );
        check(
            size_ok(self.min_texture_size),
            "min_texture_size",
            pow2,
            self.min_texture_size.to_string(),
        );
        check(
            size_ok(self.material_texture_size),
            "material_texture_size",
            pow2,
            self.material_texture_size.to_string(),
        );
        let cleanup = &self.cleanup;
        check(
            cleanup.merge_distance.is_finite() && cleanup.merge_distance >= 0.0,
            "cleanup.merge_distance",
            "a distance in meters, 0 or more",
            cleanup.merge_distance.to_string(),
        );
        check(
            fraction(cleanup.min_island_area),
            "cleanup.min_island_area",
            "a fraction between 0 and 1",
            cleanup.min_island_area.to_string(),
        );
        check(
            (0.0..=180.0).contains(&cleanup.sharp_angle_degrees),
            "cleanup.sharp_angle_degrees",
            "an angle between 0 and 180 degrees",
            cleanup.sharp_angle_degrees.to_string(),
        );
        let bake = &self.bake;
        for (field, value) in [
            ("bake.normal_samples", bake.normal_samples),
            ("bake.ao_samples", bake.ao_samples),
        ] {
            check(
                (1..=4096).contains(&value),
                field,
                "between 1 and 4096 samples",
                value.to_string(),
            );
        }
        for (field, value) in [
            ("bake.cage_extrusion", bake.cage_extrusion),
            ("bake.max_ray_distance", bake.max_ray_distance),
            ("bake.ao_distance", bake.ao_distance),
        ] {
            check(
                positive(value),
                field,
                "a positive fraction of the model's diagonal",
                value.to_string(),
            );
        }
        check(
            fraction(bake.margin),
            "bake.margin",
            "a fraction of the map size between 0 and 1",
            bake.margin.to_string(),
        );
        let delight = &self.delight;
        let stylize = &self.stylize;
        for (field, value) in [
            ("delight.ao", delight.ao),
            ("delight.flatten", delight.flatten),
            ("delight.flatten_radius", delight.flatten_radius),
            ("delight.palette_pull", delight.palette_pull),
            ("stylize.detail", stylize.detail),
            ("stylize.detail_radius", stylize.detail_radius),
            ("stylize.contrast", stylize.contrast),
            ("stylize.palette_pull", stylize.palette_pull),
            ("stylize.normal_strength", stylize.normal_strength),
        ] {
            check(
                fraction(value),
                field,
                "a value between 0 and 1",
                value.to_string(),
            );
        }
        let decomposition = &self.decomposition;
        check(
            (8..=512).contains(&decomposition.resolution),
            "decomposition.resolution",
            "between 8 and 512 voxels",
            decomposition.resolution.to_string(),
        );
        check(
            fraction(decomposition.concavity),
            "decomposition.concavity",
            "a fraction between 0 and 1",
            decomposition.concavity.to_string(),
        );
        check(
            (1..=1024).contains(&decomposition.max_hulls),
            "decomposition.max_hulls",
            "between 1 and 1024 parts",
            decomposition.max_hulls.to_string(),
        );
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, CollisionKind, ImportConfig, PaletteColor, TriangleBudget};
    use crate::meta::ImportProfile;

    #[test]
    fn defaults_follow_the_design_table() {
        let config = ImportConfig::default();
        assert_eq!(config.validate("default"), vec![]);
        let prop = config.budget(ImportProfile::Prop);
        assert_eq!(
            prop.triangles,
            TriangleBudget {
                min: 500,
                max: Some(5000)
            }
        );
        assert_eq!(prop.texture_size, 1024);
        assert_eq!(prop.collision, CollisionKind::ConvexHull);
        assert_eq!(prop.lods, [0.5, 0.25, 0.1]);
        let character = config.budget(ImportProfile::Character);
        assert_eq!(character.height, Some(1.8));
        assert_eq!(character.collision, CollisionKind::PrefabHitboxes);
        assert!(!character.texel_density);
        let architecture = config.budget(ImportProfile::Architecture);
        assert_eq!(architecture.triangles.max, None);
        assert!(!architecture.bake && architecture.lods.is_empty());
        assert_eq!(
            config.budget(ImportProfile::PropLarge).collision,
            CollisionKind::ConvexDecomposition
        );
        assert_eq!(
            config.budget(ImportProfile::HeroWeapon).collision,
            CollisionKind::None
        );
        assert_eq!(config.texel_density, 512.0);
    }

    #[test]
    fn a_file_overrides_only_what_it_names() {
        let text = r##"
            ImportConfig(
                profiles: (prop: (triangles: (min: 100, max: 2000), texture_size: 512)),
                palette: ["#8a8f99", "#C2B59B"],
                stylize: (normal_strength: 0.5),
            )
        "##;
        let config = ImportConfig::from_ron(text, "import.ron").expect("valid");
        let prop = config.budget(ImportProfile::Prop);
        assert_eq!(prop.triangles.max, Some(2000));
        assert_eq!(prop.texture_size, 512);
        assert_eq!(prop.collision, CollisionKind::ConvexHull, "kept");
        assert_eq!(
            config.budget(ImportProfile::PropLarge),
            Budget::of(ImportProfile::PropLarge)
        );
        assert_eq!(config.stylize.normal_strength, 0.5);
        assert_eq!(config.stylize.contrast, 0.85, "kept");
        assert_eq!(config.palette[1], PaletteColor([0xc2, 0xb5, 0x9b]));
        assert_eq!(config.palette[1].to_string(), "#c2b59b");
    }

    #[test]
    fn errors_name_the_field() {
        let error =
            ImportConfig::from_ron("(profiles: (props: ()))", "import.ron").expect_err("typo");
        assert_eq!(error[0].file.as_deref(), Some("import.ron"));
        assert!(
            error[0]
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("`prop_large`")),
            "{:?}",
            error[0]
        );

        let error =
            ImportConfig::from_ron("(palette: [\"red\"])", "import.ron").expect_err("bad color");
        assert!(error[0].message.contains("#rrggbb"), "{:?}", error[0]);

        let text =
            "(profiles: (prop: (texture_size: 1000, lods: [0.25, 0.5])), delight: (ao: 2.0))";
        let fields: Vec<String> = ImportConfig::from_ron(text, "import.ron")
            .expect_err("invalid values")
            .into_iter()
            .filter_map(|d| d.field)
            .collect();
        assert_eq!(
            fields,
            [
                "profiles.prop.texture_size",
                "profiles.prop.lods",
                "delight.ao"
            ]
        );

        // A budget below the minimum size would produce textures over the budget.
        let error = ImportConfig::from_ron("(profiles: (prop: (texture_size: 32)))", "import.ron")
            .expect_err("below the minimum");
        assert_eq!(error.len(), 1, "{error:?}");
        assert_eq!(
            error[0].field.as_deref(),
            Some("profiles.prop.texture_size")
        );
        assert!(
            error[0]
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("min_texture_size")),
            "{:?}",
            error[0]
        );
        let text = "(min_texture_size: 16, profiles: (prop: (texture_size: 32)))";
        assert!(ImportConfig::from_ron(text, "import.ron").is_ok());
    }

    #[test]
    fn collision_names_match_the_file_format() {
        for kind in [
            CollisionKind::None,
            CollisionKind::PrefabHitboxes,
            CollisionKind::ConvexHull,
            CollisionKind::ConvexDecomposition,
            CollisionKind::TriMesh,
        ] {
            let json = serde_json::to_string(&kind).expect("json");
            assert_eq!(json, format!("\"{}\"", kind.name()));
        }
    }

    #[test]
    fn schema_lists_every_section() {
        let schema = serde_json::to_value(schemars::schema_for!(ImportConfig)).expect("json");
        let properties = schema["properties"].as_object().expect("properties");
        for key in [
            "profiles",
            "texel_density",
            "palette",
            "bake",
            "delight",
            "stylize",
        ] {
            assert!(properties.contains_key(key), "{key}");
        }
        assert!(schema.to_string().contains("^#[0-9a-fA-F]{6}$"));
    }
}
