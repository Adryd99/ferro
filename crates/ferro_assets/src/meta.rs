//! `.meta.ron` manifests of imported assets (design §5, ADR-0031): source and its hash, import
//! settings, license, the produced files with their hashes and, for textures, the material and
//! role each one belongs to (ADR-0032).
//!
//! ```ron
//! AssetMeta(
//!     source: "raw/props/crate.glb",
//!     source_hash: "xxh3:9f2c4e1a7b3d5f60",
//!     settings: ImportSettings(profile: prop, height: 0.8),
//!     license: License(name: "CC0-1.0", author: "Ferro", source: "Tripo"),
//!     outputs: [
//!         OutputFile(path: "processed/props/crate.glb", hash: "xxh3:0123456789abcdef"),
//!         OutputFile(path: "processed/props/crate_albedo.ktx2", hash: "xxh3:00000000000000aa"),
//!     ],
//!     textures: [
//!         MaterialTexture(material: 0, role: albedo, path: "processed/props/crate_albedo.ktx2"),
//!     ],
//! )
//! ```

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use ferro_core::{AssetPath, ContentRoot, Diagnostic, RonSlice, to_ron};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::content::write_content;
use crate::error::AssetError;
use crate::hash::ContentHash;

/// Suffix of manifest files.
pub const MANIFEST_SUFFIX: &str = ".meta.ron";

/// The manifest of one import: what went in, how, under which license, and what came out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetMeta {
    /// The raw source file inside the content folder (usually under `raw/`).
    pub source: AssetPath,
    /// Hash of the source bytes at import time.
    pub source_hash: ContentHash,
    /// Settings the import ran with.
    #[serde(default)]
    pub settings: ImportSettings,
    /// Other raw files the import read, with their hashes: external glTF buffers and images,
    /// the other maps of a material, the import configuration (ADR-0032).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<InputFile>,
    /// License and provenance of the source.
    pub license: License,
    /// External tools that produced the outputs, with their version (`Blender 5.2.1 LTS`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Every file the import produced, in the order it wrote them.
    pub outputs: Vec<OutputFile>,
    /// The textures among the outputs, with the material and role of each (ADR-0032), so the
    /// renderer and material files can find a material's maps without the import report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub textures: Vec<MaterialTexture>,
}

/// The role of a texture of a material (ADR-0033).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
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

/// A texture an import wrote for a material: which material, which role, which file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialTexture {
    /// Index of the material in the processed GLB; absent for primitives without a material
    /// and for tileable material sets (the set is one material).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<usize>,
    /// What the texture holds.
    pub role: TextureRole,
    /// The KTX2 file, one of the manifest's outputs.
    pub path: AssetPath,
}

/// A raw file an import read besides its source, with its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputFile {
    /// Path inside the content folder.
    pub path: AssetPath,
    /// Hash of the bytes read.
    pub hash: ContentHash,
}

/// Settings of `ferro import`; fields added later get defaults so old manifests stay valid.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportSettings {
    /// Budget profile (design §7); none for assets without one (HDRIs, tileable materials).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ImportProfile>,
    /// Target height in meters (`--height`), overriding the profile's scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    /// Stylization pass for tileable materials (`--stylize`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub stylize: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The asset profiles of design §7, with the names `ferro import --profile` accepts.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ImportProfile {
    /// First-person weapon: 15k–25k triangles, textures up to 2048, no collision.
    HeroWeapon,
    /// Character: 15k–30k triangles, textures up to 2048, hitboxes from the prefab.
    Character,
    /// Prop: 500–5k triangles, textures up to 1024, convex collision.
    Prop,
    /// Large prop: 5k–15k triangles, textures up to 2048, convex decomposition.
    PropLarge,
    /// Modular architecture: free budget, tileable materials, trimesh collision.
    Architecture,
}

impl ImportProfile {
    /// Every profile, in the order of the design's table.
    pub const ALL: [Self; 5] = [
        Self::HeroWeapon,
        Self::Character,
        Self::Prop,
        Self::PropLarge,
        Self::Architecture,
    ];

    /// The profile's name (`hero_weapon`, `prop_large`, ...).
    pub fn name(self) -> &'static str {
        match self {
            Self::HeroWeapon => "hero_weapon",
            Self::Character => "character",
            Self::Prop => "prop",
            Self::PropLarge => "prop_large",
            Self::Architecture => "architecture",
        }
    }
}

impl fmt::Display for ImportProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for ImportProfile {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|profile| profile.name() == text)
            .ok_or_else(|| {
                let names: Vec<&str> = Self::ALL.iter().map(|p| p.name()).collect();
                format!(
                    "unknown profile `{text}`; expected one of {}",
                    names.join(", ")
                )
            })
    }
}

/// License and provenance of an asset, for `ferro assets licenses`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct License {
    /// SPDX identifier (`CC0-1.0`, `CC-BY-4.0`) or the license's name if it has none.
    pub name: String,
    /// Author or rights holder.
    pub author: String,
    /// Where the asset comes from (`Tripo`, `ambientCG`, `Poly Haven`, ...).
    pub source: String,
    /// Page the asset was obtained from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A file produced by an import, with its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputFile {
    /// Path inside the content folder (usually under `processed/`).
    pub path: AssetPath,
    /// Hash of the bytes written.
    pub hash: ContentHash,
}

/// The manifest path of an imported asset: its path plus `.meta.ron`, label dropped
/// (`processed/props/crate.glb` → `processed/props/crate.glb.meta.ron`).
pub fn manifest_path(asset: &AssetPath) -> AssetPath {
    AssetPath::parse(&format!("{}{MANIFEST_SUFFIX}", asset.path()))
        .unwrap_or_else(|_| asset.without_label())
}

/// The checks of what an import decides before it runs: the source is a whole file, the
/// license is complete, the settings are in range, the inputs are distinct whole files. The
/// diagnostics name the field but no file: an import runs these on its request, before any
/// work, so a bad request fails without writing anything; [`AssetMeta::validate`] runs them on
/// a manifest.
pub fn validate_request(
    source: &AssetPath,
    settings: &ImportSettings,
    license: &License,
    inputs: &[InputFile],
) -> Vec<Diagnostic> {
    let mut problems = Vec::new();
    if source.label().is_some() {
        problems.push(problem(
            "source",
            "a file path without `#label`",
            format!("`{source}`"),
            "the source must be a whole file",
        ));
    }
    for (field, value, expected) in [
        (
            "license.name",
            &license.name,
            "an SPDX identifier such as `CC0-1.0`, or the license name",
        ),
        (
            "license.author",
            &license.author,
            "the author or rights holder",
        ),
        (
            "license.source",
            &license.source,
            "where the asset comes from (`Tripo`, `ambientCG`, `Poly Haven`, ...)",
        ),
    ] {
        if value.trim().is_empty() {
            problems.push(problem(
                field,
                expected,
                "an empty string".to_owned(),
                "license field is empty",
            ));
        }
    }
    if let Some(url) = &license.url
        && !(url.starts_with("https://") || url.starts_with("http://"))
    {
        problems.push(problem(
            "license.url",
            "an http(s) URL",
            format!("`{url}`"),
            "license URL is not a web address",
        ));
    }
    if let Some(height) = settings.height
        && !(height.is_finite() && height > 0.0)
    {
        problems.push(problem(
            "settings.height",
            "a positive height in meters",
            height.to_string(),
            "invalid import height",
        ));
    }
    let mut seen = BTreeSet::new();
    for (i, input) in inputs.iter().enumerate() {
        let field = format!("inputs[{i}].path");
        if input.path.label().is_some() {
            problems.push(problem(
                &field,
                "a file path without `#label`",
                format!("`{}`", input.path),
                "inputs are whole files",
            ));
        }
        if input.path == *source || !seen.insert(input.path.path()) {
            problems.push(problem(
                &field,
                "each input listed once and different from the source",
                format!("`{}` again", input.path),
                "duplicate input",
            ));
        }
    }
    problems
}

/// An error diagnostic with field, expectation and finding, without a file.
fn problem(field: &str, expected: &str, found: String, message: &str) -> Diagnostic {
    Diagnostic::error(message)
        .field(field)
        .expected(expected)
        .found(found)
}

impl AssetMeta {
    /// Parses a manifest; `file` is used in the diagnostic, which has the line, the column and
    /// the field path in the file (`license.author`) and a "did you mean" for misspelled names
    /// (ADR-0093).
    pub fn from_ron(text: &str, file: &str) -> Result<Self, Diagnostic> {
        RonSlice::document(file, text).parse()
    }

    /// The manifest as RON with LF line endings on every platform and a final newline.
    pub fn to_ron(&self) -> Result<String, Diagnostic> {
        let mut text = to_ron(self)?.replace("\r\n", "\n");
        if !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
    }

    /// Reads and parses the manifest at `manifest`.
    pub fn load(root: &ContentRoot, manifest: &AssetPath) -> Result<Self, Diagnostic> {
        let text = root
            .read_to_string(manifest)
            .map_err(|error| error.to_diagnostic())?;
        Self::from_ron(&text, manifest.path())
    }

    /// Writes the manifest to `manifest`.
    pub fn save(&self, root: &ContentRoot, manifest: &AssetPath) -> Result<(), AssetError> {
        let text = self.to_ron().map_err(|diagnostic| AssetError::Serialize {
            path: manifest.to_string(),
            message: diagnostic.message,
        })?;
        write_content(root, manifest, text.as_bytes())
    }

    /// Structural checks that need no files; `file` is the manifest's path for diagnostics.
    pub fn validate(&self, file: &str) -> Vec<Diagnostic> {
        let mut problems =
            validate_request(&self.source, &self.settings, &self.license, &self.inputs);
        problems.extend(self.output_problems());
        problems
            .into_iter()
            .map(|problem| problem.in_file(file))
            .collect()
    }

    /// The checks of the outputs and of the textures among them.
    fn output_problems(&self) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        if self.outputs.is_empty() {
            problems.push(problem(
                "outputs",
                "at least one output file",
                "an empty list".to_owned(),
                "the import produced no files",
            ));
        }
        let mut seen = BTreeSet::new();
        for (i, output) in self.outputs.iter().enumerate() {
            let field = format!("outputs[{i}].path");
            if output.path.label().is_some() {
                problems.push(problem(
                    &field,
                    "a file path without `#label`",
                    format!("`{}`", output.path),
                    "outputs are whole files",
                ));
            }
            if output.path == self.source {
                problems.push(problem(
                    &field,
                    "a path different from the source",
                    format!("`{}`", output.path),
                    "an output would overwrite the source",
                ));
            }
            if !seen.insert(output.path.path()) {
                problems.push(problem(
                    &field,
                    "each output listed once",
                    format!("`{}` twice", output.path),
                    "duplicate output",
                ));
            }
        }
        let mut roles = BTreeSet::new();
        for (i, texture) in self.textures.iter().enumerate() {
            if !self
                .outputs
                .iter()
                .any(|output| output.path == texture.path)
            {
                problems.push(problem(
                    &format!("textures[{i}].path"),
                    "one of the outputs",
                    format!("`{}`", texture.path),
                    "a texture that the import did not write",
                ));
            }
            if !roles.insert((texture.material, texture.role)) {
                let material = texture
                    .material
                    .map_or("no material".to_owned(), |m| format!("material {m}"));
                problems.push(problem(
                    &format!("textures[{i}]"),
                    "each material and role listed once",
                    format!("{material}, role `{}` again", texture.role),
                    "duplicate texture",
                ));
            }
        }
        problems
    }

    /// Compares the hashes with the files on disk: a changed or missing source is a warning
    /// (re-import), a changed or missing output an error.
    pub fn verify(&self, root: &ContentRoot, file: &str) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        match root.read(&self.source) {
            Ok(bytes) => {
                let hash = ContentHash::of(&bytes);
                if hash != self.source_hash {
                    problems.push(
                        Diagnostic::warning(
                            "the source changed since the import; run `ferro import` again",
                        )
                        .in_file(file)
                        .field("source_hash")
                        .expected(self.source_hash.to_string())
                        .found(hash.to_string()),
                    );
                }
            }
            Err(read_error) => problems.push(
                Diagnostic::warning(format!(
                    "the source cannot be read, so the asset cannot be re-imported: {read_error}"
                ))
                .in_file(file)
                .field("source"),
            ),
        }
        for (i, input) in self.inputs.iter().enumerate() {
            let field = format!("inputs[{i}]");
            match root.read(&input.path) {
                Ok(bytes) => {
                    let hash = ContentHash::of(&bytes);
                    if hash != input.hash {
                        problems.push(
                            Diagnostic::warning(format!(
                                "`{}` changed since the import; run `ferro import` again",
                                input.path
                            ))
                            .in_file(file)
                            .field(format!("{field}.hash"))
                            .expected(input.hash.to_string())
                            .found(hash.to_string()),
                        );
                    }
                }
                Err(read_error) => problems.push(
                    Diagnostic::warning(format!(
                        "an input of the import cannot be read: {read_error}"
                    ))
                    .in_file(file)
                    .field(format!("{field}.path")),
                ),
            }
        }
        for (i, output) in self.outputs.iter().enumerate() {
            let field = format!("outputs[{i}]");
            match root.read(&output.path) {
                Ok(bytes) => {
                    let hash = ContentHash::of(&bytes);
                    if hash != output.hash {
                        problems.push(
                            Diagnostic::error(format!(
                                "`{}` was modified after the import; run `ferro import` again",
                                output.path
                            ))
                            .in_file(file)
                            .field(format!("{field}.hash"))
                            .expected(output.hash.to_string())
                            .found(hash.to_string()),
                        );
                    }
                }
                Err(read_error) => problems.push(
                    Diagnostic::error(format!("an imported file is missing: {read_error}"))
                        .in_file(file)
                        .field(format!("{field}.path")),
                ),
            }
        }
        problems
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use ferro_core::{AssetPath, ContentRoot};

    use super::{
        AssetMeta, ImportProfile, ImportSettings, InputFile, License, MaterialTexture, OutputFile,
        TextureRole, manifest_path, validate_request,
    };
    use crate::content::write_content;
    use crate::hash::ContentHash;

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid asset path")
    }

    pub(crate) fn sample() -> AssetMeta {
        AssetMeta {
            source: asset("raw/props/crate.glb"),
            source_hash: ContentHash::of(b"raw crate"),
            settings: ImportSettings {
                profile: Some(ImportProfile::PropLarge),
                height: Some(0.8),
                stylize: false,
            },
            inputs: Vec::new(),
            license: License {
                name: "CC0-1.0".to_owned(),
                author: "Ferro".to_owned(),
                source: "Tripo".to_owned(),
                url: None,
            },
            tools: Vec::new(),
            outputs: vec![
                OutputFile {
                    path: asset("processed/props/crate.glb"),
                    hash: ContentHash::of(b"crate glb"),
                },
                OutputFile {
                    path: asset("processed/props/crate_albedo.ktx2"),
                    hash: ContentHash::of(b"crate albedo"),
                },
            ],
            textures: Vec::new(),
        }
    }

    #[test]
    fn round_trips_through_ron_with_lf_line_endings() {
        let meta = sample();
        let text = meta.to_ron().expect("serialize");
        assert!(!text.contains('\r'), "{text:?}");
        assert!(text.ends_with('\n'));
        assert!(text.starts_with("AssetMeta("), "{text}");
        assert!(text.contains("profile: prop_large"), "{text}");
        assert!(
            !text.contains("url"),
            "absent optional fields are omitted: {text}"
        );
        assert!(!text.contains("stylize"), "false flags are omitted: {text}");
        assert_eq!(
            AssetMeta::from_ron(&text, "m.meta.ron").expect("parse"),
            meta
        );
        assert_eq!(meta.validate("m.meta.ron"), vec![]);
    }

    #[test]
    fn hand_written_manifests_parse() {
        let text = r#"
            // Written by hand: implicit Some, no struct names, settings omitted.
            (
                source: "raw/hdri/noon.exr",
                source_hash: "xxh3:00000000000000ff",
                license: (name: "CC0-1.0", author: "Poly Haven", source: "Poly Haven",
                          url: "https://polyhaven.com/a/noon"),
                outputs: [(path: "processed/hdri/noon.ktx2", hash: "xxh3:0000000000000001")],
            )
        "#;
        let meta = AssetMeta::from_ron(text, "processed/hdri/noon.ktx2.meta.ron").expect("parse");
        assert_eq!(meta.settings, ImportSettings::default());
        assert_eq!(
            meta.license.url.as_deref(),
            Some("https://polyhaven.com/a/noon")
        );
        assert_eq!(meta.source_hash, ContentHash::new(0xff));
    }

    #[test]
    fn parse_errors_point_at_the_field() {
        let text = "AssetMeta(\n  source: \"raw/a.glb\",\n  source_hash: \"xxh3:00000000000000ff\",\n  licence: (),\n)";
        let error = AssetMeta::from_ron(text, "a.meta.ron").expect_err("typo");
        assert_eq!(error.file.as_deref(), Some("a.meta.ron"));
        assert_eq!(error.line, Some(4));
        assert_eq!(error.found.as_deref(), Some("`licence`"));

        let text = "(source: \"raw/a.glb\", source_hash: \"md5:12\", license: (name: \"x\", author: \"y\", source: \"z\"), outputs: [])";
        let error = AssetMeta::from_ron(text, "a.meta.ron").expect_err("bad hash");
        assert!(error.message.contains("xxh3:"), "{error}");

        let text = "(source: \"raw/a.glb\", source_hash: \"xxh3:00000000000000ff\", settings: (profile: big_prop), license: (name: \"x\", author: \"y\", source: \"z\"), outputs: [])";
        let error = AssetMeta::from_ron(text, "a.meta.ron").expect_err("bad profile");
        assert!(
            error
                .expected
                .as_deref()
                .is_some_and(|e| e.contains("`prop_large`")),
            "{error}"
        );
    }

    #[test]
    fn validation_reports_each_problem_with_its_field() {
        let mut meta = sample();
        meta.license.author = "  ".to_owned();
        meta.license.url = Some("polyhaven.com".to_owned());
        meta.settings.height = Some(-1.0);
        meta.outputs.push(meta.outputs[0].clone());
        meta.outputs.push(OutputFile {
            path: meta.source.clone(),
            hash: ContentHash::new(1),
        });
        let fields: Vec<String> = meta
            .validate("m.meta.ron")
            .into_iter()
            .filter_map(|d| d.field)
            .collect();
        assert_eq!(
            fields,
            [
                "license.author",
                "license.url",
                "settings.height",
                "outputs[2].path",
                "outputs[3].path"
            ]
        );
        let mut empty = sample();
        empty.outputs.clear();
        assert_eq!(empty.validate("m")[0].field.as_deref(), Some("outputs"));
    }

    #[test]
    fn requests_are_checked_without_a_file() {
        let meta = sample();
        let mut license = meta.license.clone();
        license.author = String::new();
        let settings = ImportSettings {
            height: Some(f32::NAN),
            ..ImportSettings::default()
        };
        let problems = validate_request(&meta.source, &settings, &license, &[]);
        let fields: Vec<Option<&str>> = problems.iter().map(|d| d.field.as_deref()).collect();
        assert_eq!(fields, [Some("license.author"), Some("settings.height")]);
        assert!(problems.iter().all(|d| d.file.is_none() && d.is_error()));
        assert_eq!(
            validate_request(&meta.source, &meta.settings, &meta.license, &meta.inputs),
            vec![]
        );
    }

    #[test]
    fn textures_name_their_material_and_role() {
        let mut meta = sample();
        let albedo = meta.outputs[1].path.clone();
        meta.textures = vec![MaterialTexture {
            material: Some(0),
            role: TextureRole::Albedo,
            path: albedo.clone(),
        }];
        let text = meta.to_ron().expect("serialize");
        assert!(
            text.contains("material: 0") && text.contains("role: albedo"),
            "{text}"
        );
        assert_eq!(AssetMeta::from_ron(&text, "m").expect("parse"), meta);
        assert_eq!(meta.validate("m"), vec![]);
        assert!(
            !sample().to_ron().expect("serialize").contains("textures"),
            "an empty list is omitted"
        );

        meta.textures.push(meta.textures[0].clone());
        meta.textures.push(MaterialTexture {
            material: None,
            role: TextureRole::Normal,
            path: asset("processed/props/elsewhere.ktx2"),
        });
        let fields: Vec<Option<String>> = meta.validate("m").into_iter().map(|d| d.field).collect();
        assert_eq!(
            fields,
            [
                Some("textures[1]".to_owned()),
                Some("textures[2].path".to_owned())
            ]
        );
    }

    #[test]
    fn verify_compares_hashes_with_the_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let mut meta = sample();
        write_content(&root, &meta.source, b"raw crate").expect("write");
        write_content(&root, &meta.outputs[0].path, b"crate glb").expect("write");
        write_content(&root, &meta.outputs[1].path, b"crate albedo").expect("write");
        assert_eq!(meta.verify(&root, "m"), vec![]);

        let manifest = manifest_path(&meta.outputs[0].path);
        assert_eq!(manifest.path(), "processed/props/crate.glb.meta.ron");
        meta.save(&root, &manifest).expect("save");
        assert_eq!(AssetMeta::load(&root, &manifest).expect("load"), meta);

        write_content(&root, &meta.source, b"raw crate v2").expect("write");
        write_content(&root, &meta.outputs[1].path, b"edited by hand").expect("write");
        meta.outputs[0].path = AssetPath::parse("processed/props/gone.glb").expect("valid");
        let problems = meta.verify(&root, "m");
        let summary: Vec<(bool, Option<String>)> = problems
            .iter()
            .map(|d| (d.is_error(), d.field.clone()))
            .collect();
        assert_eq!(
            summary,
            [
                (false, Some("source_hash".to_owned())),
                (true, Some("outputs[0].path".to_owned())),
                (true, Some("outputs[1].hash".to_owned())),
            ]
        );
        assert_eq!(
            problems[1].message,
            "an imported file is missing: `processed/props/gone.glb` does not exist in the \
             content folder",
            "relative to the content folder, the same on every machine"
        );
    }

    #[test]
    fn inputs_and_tools_round_trip_and_are_verified() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = ContentRoot::new(dir.path());
        let mut meta = sample();
        let config = asset("import.ron");
        meta.inputs = vec![InputFile {
            path: config.clone(),
            hash: ContentHash::of(b"config"),
        }];
        meta.tools = vec!["Blender 5.2.1 LTS".to_owned()];
        let text = meta.to_ron().expect("serialize");
        assert!(
            text.contains("inputs: [") && text.contains("tools: ["),
            "{text}"
        );
        assert_eq!(AssetMeta::from_ron(&text, "m").expect("parse"), meta);
        assert_eq!(meta.validate("m"), vec![]);

        write_content(&root, &meta.source, b"raw crate").expect("write");
        write_content(&root, &meta.outputs[0].path, b"crate glb").expect("write");
        write_content(&root, &meta.outputs[1].path, b"crate albedo").expect("write");
        let fields = |meta: &AssetMeta| -> Vec<(bool, Option<String>)> {
            meta.verify(&root, "m")
                .into_iter()
                .map(|d| (d.is_error(), d.field))
                .collect()
        };
        assert_eq!(fields(&meta), [(false, Some("inputs[0].path".to_owned()))]);
        write_content(&root, &config, b"config").expect("write");
        assert_eq!(fields(&meta), []);
        write_content(&root, &config, b"config v2").expect("write");
        assert_eq!(fields(&meta), [(false, Some("inputs[0].hash".to_owned()))]);

        meta.inputs.push(meta.inputs[0].clone());
        meta.inputs.push(InputFile {
            path: meta.source.clone(),
            hash: ContentHash::new(1),
        });
        let problems: Vec<Option<String>> =
            meta.validate("m").into_iter().map(|d| d.field).collect();
        assert_eq!(
            problems,
            [
                Some("inputs[1].path".to_owned()),
                Some("inputs[2].path".to_owned())
            ]
        );
    }

    #[test]
    fn json_schema_describes_the_format() {
        let schema = serde_json::to_value(schemars::schema_for!(AssetMeta)).expect("json");
        let properties = schema["properties"].as_object().expect("properties");
        for field in ["source", "source_hash", "settings", "license", "outputs"] {
            assert!(
                properties.contains_key(field),
                "{field} missing from {schema}"
            );
        }
        assert_eq!(
            schema["additionalProperties"], false,
            "unknown fields are rejected"
        );
        let required: Vec<&str> = schema["required"]
            .as_array()
            .expect("required")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!required.contains(&"settings"), "settings has a default");
        assert!(schema.to_string().contains("xxh3:[0-9a-f]{16}"));
    }

    #[test]
    fn profiles_parse_from_their_cli_names() {
        for profile in ImportProfile::ALL {
            assert_eq!(profile.name().parse::<ImportProfile>(), Ok(profile));
            assert_eq!(profile.to_string(), profile.name());
        }
        let error = "huge".parse::<ImportProfile>().expect_err("unknown");
        assert!(error.contains("hero_weapon, character, prop, prop_large, architecture"));
    }
}
