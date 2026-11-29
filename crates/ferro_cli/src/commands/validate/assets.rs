//! The asset parts of `ferro validate` (ADR-0131): import manifests (`*.meta.ron`: text,
//! structure, hashes of the files and the budget of their profile), collision files
//! (`*.collision.ron`, as the physics reads them) and the import configuration (`import.ron`).

use ferro_assets::pipeline::{CONFIG_FILE, ImportConfig, audit_manifest};
use ferro_core::{AssetPath, ContentRoot, Diagnostic};
use ferro_physics::CollisionShapes;

use crate::formats::Format;

/// The checks of the asset formats, with the import configuration of the content folder read
/// once, when the first manifest needs its budgets.
pub struct AssetChecks<'a> {
    content: &'a ContentRoot,
    /// `None` until read; then the configuration, or `None` inside when `import.ron` has
    /// problems (its own diagnostics say why, and budgets are not checked).
    config: Option<Option<ImportConfig>>,
}

impl<'a> AssetChecks<'a> {
    /// The checks for the content folder `content`.
    pub fn new(content: &'a ContentRoot) -> Self {
        Self {
            content,
            config: None,
        }
    }

    /// Whether `format` is one of the asset formats.
    pub fn handles(format: Format) -> bool {
        matches!(
            format,
            Format::AssetMeta | Format::Collision | Format::ImportConfig
        )
    }

    /// The problems of `file` (text `text`) of an asset format, each with file, line, column
    /// and field. A manifest whose budgets cannot be checked, because `import.ron` has
    /// problems, says so in a warning (the file may not be among those checked).
    pub fn check(&mut self, format: Format, file: &AssetPath, text: &str) -> Vec<Diagnostic> {
        let name = file.path();
        match format {
            Format::AssetMeta => {
                let config = self.config().cloned();
                let mut problems = audit_manifest(self.content, file, text, config.as_ref());
                if config.is_none() {
                    problems.push(unchecked_budgets(name));
                }
                problems
            }
            Format::Collision => match CollisionShapes::from_ron(text, name) {
                Ok(shapes) => shapes.warnings().to_vec(),
                Err(problems) => problems,
            },
            Format::ImportConfig => import_config(text, name).err().unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// The import configuration of the content folder: `import.ron` if it exists (`None` if it
    /// has problems), the design's defaults otherwise.
    fn config(&mut self) -> Option<&ImportConfig> {
        if self.config.is_none() {
            let config = match AssetPath::parse(CONFIG_FILE) {
                Ok(path) if self.content.exists(&path) => self
                    .content
                    .read_to_string(&path)
                    .ok()
                    .and_then(|text| import_config(&text, CONFIG_FILE).ok()),
                _ => Some(ImportConfig::default()),
            };
            self.config = Some(config);
        }
        self.config.as_ref().and_then(Option::as_ref)
    }
}

/// The import configuration in `text` (the file `file`): parse errors and range checks, each
/// with its position and field path.
fn import_config(text: &str, file: &str) -> Result<ImportConfig, Vec<Diagnostic>> {
    ImportConfig::from_ron(text, file)
}

/// The warning of the manifest `file` whose budgets are not checked because the import
/// configuration cannot be read.
fn unchecked_budgets(file: &str) -> Diagnostic {
    Diagnostic::warning(format!(
        "the budgets of this asset are not checked: the import configuration `{CONFIG_FILE}` \
         has problems (`ferro validate {CONFIG_FILE}` lists them)"
    ))
    .in_file(file)
}

#[cfg(test)]
mod tests {
    use super::{import_config, unchecked_budgets};

    #[test]
    fn unchecked_budgets_name_the_configuration() {
        let warning = unchecked_budgets("processed/props/crate.glb.meta.ron");
        assert!(!warning.is_error());
        assert_eq!(
            warning.to_string(),
            "processed/props/crate.glb.meta.ron: warning: the budgets of this asset are not \
             checked: the import configuration `import.ron` has problems (`ferro validate \
             import.ron` lists them)"
        );
    }

    #[test]
    fn configuration_problems_have_positions() {
        let text = "ImportConfig(\n    profiles: (prop: (texture_size: 1000)),\n)\n";
        let problems = import_config(text, "import.ron").expect_err("not a power of two");
        assert_eq!(problems.len(), 1);
        assert_eq!(
            problems[0].field.as_deref(),
            Some("profiles.prop.texture_size")
        );
        assert_eq!((problems[0].line, problems[0].column), (Some(2), Some(23)));
        let typo = import_config("(profiles: (props: ()))", "import.ron").expect_err("typo");
        assert!(
            typo[0].message.contains("did you mean `prop`?"),
            "{}",
            typo[0]
        );
        assert!(import_config("ImportConfig()", "import.ron").is_ok());
    }
}
