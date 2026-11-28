//! `ferro import <file>`: the asset pipeline of design §7 (ADR-0032 to ADR-0034) from the command
//! line (ADR-0131). The extension picks the import (`glb`/`gltf` model, `png`/`jpg`/`jpeg`
//! tileable material, `hdr`/`exr` HDRI); a file from outside the content folder is first copied
//! into `raw/`; the options are those of the pipeline; the result is the import report, and an
//! import over the budget of its profile fails like `ferro validate` would. Every model gets a
//! contact sheet in `processed/previews/` unless `--no-preview` is given (ADR-0133).

mod errors;
mod license;
mod preview;
mod report;
mod source;

use std::path::PathBuf;

use clap::Args;
use ferro_assets::pipeline::{
    self, Blender, CONFIG_FILE, HdriImport, ImportConfig, ImportKind, ImportOptions, ImportReport,
    MaterialImport, MaterialMaps, MeshTools, ModelImport,
};
use ferro_assets::{ImportProfile, ImportSettings};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use serde::Serialize;

use crate::cli::GlobalArgs;
use crate::games::Project;
use crate::output::{self, Exit, Failure};

use self::errors::import_failure;
use self::preview::GpuPreview;
use self::source::Source;

/// Arguments of `ferro import` (ADR-0131).
#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The raw file: a path in the content folder (`raw/props/crate.glb`) or on disk. A file
    /// from outside the content folder is copied into `raw/` first. glb/gltf: a model;
    /// png/jpg/jpeg: the albedo of a tileable material set; hdr/exr: an HDRI.
    #[arg(value_name = "FILE")]
    pub file: String,

    /// Budget profile of a model (required for models): hero_weapon, character, prop,
    /// prop_large or architecture.
    #[arg(long, value_name = "PROFILE", value_parser = parse_profile)]
    pub profile: Option<ImportProfile>,

    /// Height in meters a model is scaled to, instead of the profile's (models).
    #[arg(long, value_name = "METERS", value_parser = parse_height)]
    pub height: Option<f32>,

    /// The stylization pass: less high-frequency detail, values pulled toward the palette, a
    /// softer normal map (tileable materials and models).
    #[arg(long)]
    pub stylize: bool,

    /// Clean and decimate a model with the builtin tools instead of Blender, without the normal
    /// and AO bake (models).
    #[arg(long)]
    pub no_blender: bool,

    /// Skip the contact sheet of a model in `processed/previews/`, rendered offscreen on the GPU
    /// (models; without a GPU adapter the sheet is only a warning).
    #[arg(long)]
    pub no_preview: bool,

    /// The output in the content folder: the processed `.glb` of a model, the `.ktx2` of an
    /// HDRI, the prefix of the textures of a material (default: the source's path under
    /// `processed/`).
    #[arg(long, value_name = "PATH")]
    pub output: Option<String>,

    /// License: an SPDX identifier (`CC0-1.0`, `CC-BY-4.0`) or the license's name. Required for
    /// a new asset; a re-import keeps the license of its manifest.
    #[arg(long, value_name = "NAME")]
    pub license: Option<String>,

    /// Author or rights holder (required for a new asset).
    #[arg(long, value_name = "NAME")]
    pub author: Option<String>,

    /// Where the asset comes from: `Tripo`, `ambientCG`, `Poly Haven`, ... (required for a new
    /// asset).
    #[arg(long, value_name = "ORIGIN")]
    pub source: Option<String>,

    /// Web page the asset was obtained from.
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,

    /// Threads for texture compression; the output does not depend on it (default: every core,
    /// at most 16).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..=256))]
    pub threads: Option<u16>,

    /// Folder for the intermediate files, which stay in `<out>/import/<name>/` for inspection.
    #[arg(long, value_name = "DIR", default_value = "out")]
    pub out: PathBuf,
}

/// `value_parser` of `--profile`.
fn parse_profile(text: &str) -> Result<ImportProfile, String> {
    text.parse()
}

/// `value_parser` of `--height`: a finite, positive number of meters.
fn parse_height(text: &str) -> Result<f32, String> {
    match text.parse::<f32>() {
        Ok(height) if height.is_finite() && height > 0.0 => Ok(height),
        _ => Err(format!(
            "`{text}` is not a height: expected a positive number of meters"
        )),
    }
}

/// The name of an import kind in the output.
fn kind_name(kind: ImportKind) -> &'static str {
    match kind {
        ImportKind::Model => "model",
        ImportKind::Material => "material",
        ImportKind::Hdri => "hdri",
    }
}

/// `data` of the JSON envelope: the import report with the kind, the files placed in `raw/`,
/// the work folder and the budget verdict (ADR-0131).
#[derive(Debug, Serialize)]
struct ImportOutput<'a> {
    kind: &'static str,
    staged: &'a [AssetPath],
    work: String,
    within_budget: bool,
    #[serde(flatten)]
    report: &'a ImportReport,
}

/// Runs the import and prints its report.
pub fn run(args: &ImportArgs, global: &GlobalArgs) -> Result<Exit, Failure> {
    let project = Project::select(global)?;
    let content = project.content()?;
    let kind = ImportKind::of(&args.file).ok_or_else(|| {
        Failure::usage(format!(
            "cannot import `{}`: ferro import takes models (glb, gltf), the albedo of a \
             tileable material set (png, jpg, jpeg) and HDRIs (hdr, exr)",
            args.file
        ))
    })?;
    check_options(kind, args)?;
    let source = Source::locate(content, &args.file, kind, args.profile)?;
    let raw = source.content_path()?;

    let config_file = AssetPath::parse(CONFIG_FILE)
        .map_err(|error| Failure::internal(format!("the configuration path: {error}")))?;
    let (config, config_file) = if content.exists(&config_file) {
        let config = ImportConfig::load(content, &config_file).map_err(|diagnostics| {
            Failure::validation(
                format!("the import configuration `{CONFIG_FILE}` is invalid"),
                diagnostics,
            )
        })?;
        (config, Some(config_file))
    } else {
        (ImportConfig::default(), None)
    };

    let plan = Plan::new(kind, args, &raw, content)?;
    let tools = match (kind, args.no_blender) {
        (ImportKind::Model, false) => MeshTools::Blender(Blender::locate().map_err(|error| {
            Failure::tool(format!(
                "{error}; or import with `--no-blender` (builtin cleanup, no bake)"
            ))
        })?),
        _ => MeshTools::Builtin,
    };
    let staged = source.stage(content).map_err(import_failure)?;

    let work = args.out.join("import").join(&plan.name);
    let mut options = ImportOptions::new(&config, &tools, &work);
    options.config_file = config_file.as_ref();
    if let Some(threads) = args.threads {
        options.threads = usize::from(threads);
    }
    let renderer = GpuPreview;
    if kind == ImportKind::Model && !args.no_preview {
        options.preview = Some(&renderer);
    }
    let report = plan
        .import(content, &raw, &options)
        .map_err(import_failure)?;

    let data = ImportOutput {
        kind: kind_name(kind),
        staged: &staged,
        work: work.display().to_string(),
        within_budget: report.within_budget(),
        report: &report,
    };
    let over = over_budget(&report);
    if global.json {
        if !over.is_empty() {
            return Err(budget_failure(
                &report,
                over,
                Some(output::to_value(&data)?),
            ));
        }
        output::print_success("import", &data)?;
    } else {
        output::print_text(&report::render(&data.work, kind, &staged, &report))?;
        if !over.is_empty() {
            return Err(budget_failure(&report, over, None));
        }
    }
    Ok(Exit::Ok)
}

/// Rejects the options that do not apply to `kind`, so that none is ignored silently.
fn check_options(kind: ImportKind, args: &ImportArgs) -> Result<(), Failure> {
    let given: [(&str, bool, bool); 5] = [
        // (option, given, applies)
        (
            "--profile",
            args.profile.is_some(),
            kind == ImportKind::Model,
        ),
        ("--height", args.height.is_some(), kind == ImportKind::Model),
        ("--no-blender", args.no_blender, kind == ImportKind::Model),
        ("--no-preview", args.no_preview, kind == ImportKind::Model),
        ("--stylize", args.stylize, kind != ImportKind::Hdri),
    ];
    let wrong: Vec<&str> = given
        .iter()
        .filter(|(_, given, applies)| *given && !applies)
        .map(|(option, _, _)| *option)
        .collect();
    if !wrong.is_empty() {
        return Err(Failure::usage(format!(
            "{} do{} not apply to {} imports (`{}`)",
            wrong.join(", "),
            if wrong.len() == 1 { "es" } else { "" },
            kind_name(kind),
            args.file
        )));
    }
    if kind == ImportKind::Model && args.profile.is_none() {
        let names: Vec<&str> = ImportProfile::ALL.iter().map(|p| p.name()).collect();
        return Err(Failure::usage(format!(
            "a model import needs --profile: one of {}",
            names.join(", ")
        )));
    }
    Ok(())
}

/// What to import, decided before anything is written: the output, its manifest, the
/// settings and the license.
struct Plan {
    kind: ImportKind,
    /// The processed GLB or KTX2, or the prefix of a material's textures.
    output: AssetPath,
    settings: ImportSettings,
    license: ferro_assets::License,
    /// The name of the work folder (the output's file name without extension).
    name: String,
}

impl Plan {
    /// The plan for the source `raw` (in the content folder, maybe not copied there yet).
    fn new(
        kind: ImportKind,
        args: &ImportArgs,
        raw: &AssetPath,
        root: &ContentRoot,
    ) -> Result<Self, Failure> {
        let output = match &args.output {
            Some(text) => AssetPath::parse(text)
                .map_err(|error| Failure::usage(format!("--output `{text}`: {error}")))?,
            None => match kind {
                ImportKind::Model => pipeline::default_output(raw, "glb"),
                ImportKind::Hdri => pipeline::default_output(raw, "ktx2"),
                ImportKind::Material => albedo_only(raw).default_prefix(),
            }
            .map_err(import_failure)?,
        };
        let primary = match kind {
            ImportKind::Material => AssetPath::parse(&format!("{}_albedo.ktx2", output.path()))
                .map_err(|error| Failure::usage(format!("--output `{output}`: {error}")))?,
            _ => output.clone(),
        };
        let license = license::resolve(args, root, &primary, raw)?;
        let settings = ImportSettings {
            profile: args.profile,
            height: args.height,
            stylize: args.stylize,
        };
        let file = output.path().rsplit('/').next().unwrap_or(output.path());
        let name = match kind {
            ImportKind::Material => file,
            _ => file.rsplit_once('.').map_or(file, |(stem, _)| stem),
        }
        .to_owned();
        Ok(Self {
            kind,
            output,
            settings,
            license,
            name,
        })
    }

    /// Runs the import of `raw`, now in the content folder.
    fn import(
        self,
        root: &ContentRoot,
        raw: &AssetPath,
        options: &ImportOptions<'_>,
    ) -> Result<ImportReport, pipeline::ImportError> {
        match self.kind {
            ImportKind::Model => pipeline::import_model(
                root,
                &ModelImport {
                    source: raw.clone(),
                    output: self.output,
                    settings: self.settings,
                    license: self.license,
                },
                options,
            ),
            ImportKind::Material => pipeline::import_material(
                root,
                &MaterialImport {
                    maps: MaterialMaps::discover(root, raw)?,
                    prefix: self.output,
                    settings: self.settings,
                    license: self.license,
                },
                options,
            ),
            ImportKind::Hdri => pipeline::import_hdri(
                root,
                &HdriImport {
                    source: raw.clone(),
                    output: self.output,
                    license: self.license,
                },
                options,
            ),
        }
    }
}

/// A material set of only its albedo, for its default prefix.
fn albedo_only(albedo: &AssetPath) -> MaterialMaps {
    MaterialMaps {
        albedo: albedo.clone(),
        normal: None,
        normal_convention: pipeline::NormalConvention::OpenGl,
        roughness: None,
        metallic: None,
        occlusion: None,
        orm: None,
    }
}

/// The budget checks of `report` that failed.
fn over_budget(report: &ImportReport) -> Vec<&pipeline::BudgetCheck> {
    report.checks.iter().filter(|check| !check.ok).collect()
}

/// The `validation` failure of an import that wrote its outputs over the budget of its profile:
/// one diagnostic per failed check, on the processed output.
fn budget_failure(
    report: &ImportReport,
    over: Vec<&pipeline::BudgetCheck>,
    data: Option<serde_json::Value>,
) -> Failure {
    let profile = report
        .profile
        .map_or_else(|| "its budget".to_owned(), |p| format!("profile `{p}`"));
    let output = report
        .outputs
        .first()
        .map_or_else(|| report.source.to_string(), |o| o.path.to_string());
    let diagnostics: Vec<Diagnostic> = over
        .iter()
        .map(|check| {
            Diagnostic::error(format!(
                "over the budget of {profile}: {} is {}, the budget is {}; change the budget in \
                 `{CONFIG_FILE}` or the source, and import again",
                check.check, check.value, check.limit
            ))
            .in_file(output.clone())
            .expected(check.limit.clone())
            .found(check.value.clone())
        })
        .collect();
    Failure {
        data,
        ..Failure::validation(
            format!(
                "`{output}` was imported over the budget of {profile} ({} failed check{})",
                over.len(),
                if over.len() == 1 { "" } else { "s" }
            ),
            diagnostics,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_height, parse_profile};

    #[test]
    fn profiles_and_heights_are_checked_on_the_command_line() {
        assert_eq!(
            parse_profile("prop_large").map(|p| p.name()),
            Ok("prop_large")
        );
        assert!(
            parse_profile("props")
                .expect_err("unknown")
                .contains("prop_large")
        );
        assert_eq!(parse_height("1.8"), Ok(1.8));
        for bad in ["0", "-1", "inf", "NaN", "tall"] {
            assert!(parse_height(bad).is_err(), "{bad}");
        }
    }
}
