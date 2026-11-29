//! The sky, sun and light probes of a frame (ADR-0102, ADR-0113, ADR-0192), from the world's
//! `Environment`: the procedural sky always, the sky image baked as an HDR environment when the
//! scene names one, and the baked probe grid of its `.probes` file.

use ferro_ecs::World;
use ferro_render::ProbeGridHandle;
use ferro_scene::Environment;

use crate::render::cache::{GpuCache, Loading};
use crate::render::convert;
use crate::render::error::ExtractIssue;

/// Prefix of the fields of the probe volume, which only the bake uses (ADR-0192).
const PROBE_VOLUME_FIELD: &str = "probe_volume";

/// What the renderer gets of the environment.
pub(crate) struct Skies {
    /// The sun.
    pub(crate) sun: ferro_render::Sun,
    /// The procedural sky (the background and the indirect light without a sky image).
    pub(crate) sky: ferro_render::Sky,
    /// The sky image, baked, with its intensity and rotation.
    pub(crate) environment: Option<ferro_render::Environment>,
}

/// The renderer's sun and skies of the world's `Environment` (the default one without it).
/// Values out of range give an error each and the default sun and skies (the probe volume is not
/// drawn and is left to the bake); a sky image that does not load gives an error with its
/// diagnostics and the procedural sky.
pub(crate) fn skies(
    world: &World,
    cache: &mut GpuCache,
    load: &mut Loading<'_>,
    issues: &mut Vec<ExtractIssue>,
) -> Skies {
    let written = world
        .get_resource::<Environment>()
        .map(|environment| environment.clone())
        .unwrap_or_default();
    let problems: Vec<_> = written
        .issues()
        .into_iter()
        .filter(|problem| !problem.field.starts_with(PROBE_VOLUME_FIELD))
        .collect();
    let environment = if problems.is_empty() {
        written
    } else {
        for problem in problems {
            issues.push(ExtractIssue::resource_error(
                &format!("Environment.{}", problem.field),
                format!(
                    "out of range: expected {}, found {}; the default sun and sky are drawn",
                    problem.expected, problem.found
                ),
            ));
        }
        Environment {
            sky_hdri: written.sky_hdri,
            probes: written.probes,
            ..Environment::default()
        }
    };
    let map = environment
        .sky_hdri
        .as_ref()
        .and_then(|path| match cache.sky(path, load) {
            Ok(map) => Some(map),
            Err(failure) => {
                issues.push(
                    ExtractIssue::resource_error(
                        "Environment.sky_hdri",
                        format!(
                            "the sky image `{path}` cannot be used ({}); the procedural sky is \
                             drawn instead",
                            failure.message
                        ),
                    )
                    .with_diagnostics(failure.diagnostics),
                );
                None
            }
        });
    Skies {
        sun: convert::sun(&environment),
        sky: convert::sky(&environment),
        environment: map.map(|map| convert::hdri(&environment, map)),
    }
}

/// The light probe grid of the world's `Environment.probes` file (ADR-0191), read with
/// `ProbeFile::parse` and uploaded once: `None` without one, and an error with the diagnostics
/// of the file when it cannot be used (missing, damaged, a Git LFS pointer), so that the
/// diffuse indirect light comes from the sky.
pub(crate) fn probes(
    world: &World,
    cache: &mut GpuCache,
    load: &mut Loading<'_>,
    issues: &mut Vec<ExtractIssue>,
) -> Option<ProbeGridHandle> {
    let path = world.get_resource::<Environment>()?.probes.clone()?;
    match cache.probe_grid(&path, load) {
        Ok(grid) => Some(grid),
        Err(failure) => {
            issues.push(
                ExtractIssue::resource_error(
                    "Environment.probes",
                    format!(
                        "the light probes `{path}` cannot be used ({}); the diffuse indirect \
                         light comes from the sky",
                        failure.message
                    ),
                )
                .with_diagnostics(failure.diagnostics),
            );
            None
        }
    }
}

/// The fields of the probe volume of `environment` outside their limits, as the errors of
/// `Environment.probe_volume.<field>` (the extract does not draw them; the bake needs them).
pub(crate) fn probe_volume_issues(environment: &Environment) -> Vec<ExtractIssue> {
    environment
        .issues()
        .into_iter()
        .filter(|problem| problem.field.starts_with(PROBE_VOLUME_FIELD))
        .map(|problem| {
            ExtractIssue::resource_error(
                &format!("Environment.{}", problem.field),
                format!(
                    "out of range: expected {}, found {}",
                    problem.expected, problem.found
                ),
            )
        })
        .collect()
}
