//! The sky, sun and light probes of a frame (ADR-0102, ADR-0113), from the world's
//! `Environment`: the procedural sky always, the sky image baked as an HDR environment when the
//! scene names one.

use ferro_ecs::World;
use ferro_scene::Environment;

use crate::render::cache::{GpuCache, Loading};
use crate::render::convert;
use crate::render::error::ExtractIssue;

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
/// Values out of range give an error each and the default sun and skies; a sky image that does
/// not load gives an error with its diagnostics and the procedural sky; light probes give a
/// warning, since this build has no reader of baked probe files (ADR-0191) yet.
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
    let problems = written.issues();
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
    // The reader of baked probe files (`ferro_render::bake::ProbeFile`, ADR-0191) plugs in
    // here: read the file, `add_probe_grid`, and `RenderScene::probes`.
    if let Some(probes) = &environment.probes {
        issues.push(ExtractIssue::resource_warning(
            "Environment.probes",
            format!(
                "the light probes `{probes}` are not loaded: this build has no reader of baked \
                 probe files yet (ADR-0191); the diffuse indirect light comes from the sky"
            ),
        ));
    }
    Skies {
        sun: convert::sun(&environment),
        sky: convert::sky(&environment),
        environment: map.map(|map| convert::hdri(&environment, map)),
    }
}
