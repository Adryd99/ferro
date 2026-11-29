//! Particle effects uploaded to a renderer (ADR-0150): the checked file format with its assets
//! resolved into handles, the spawn calendar of every emitter and its GPU parameters.

use ferro_assets::TextureFormat;
use ferro_core::Diagnostic;
use ferro_core::math::Vec3;

use super::curve::ValueRange;
use super::format::{Blend, ParticleEffect, ParticleEmitter, RenderMode, Shape};
use super::gpu::GpuEmitterParams;
use super::instance::ParticleAssets;
use super::schedule::Schedule;
use crate::error::RenderError;
use crate::handle::{MeshHandle, TextureHandle};
use crate::mesh::GpuMesh;
use crate::texture::{GpuTexture, TextureInfo};

/// Formats of the particle textures (ADR-0151): colors in sRGB like a material's albedo
/// (ADR-0021), or linear HDR. Every adapter filters them; `Rgba32Float` needs a device feature
/// the renderer does not ask for.
const TEXTURE_FORMATS: [TextureFormat; 3] = [
    TextureFormat::Rgba8UnormSrgb,
    TextureFormat::Bc7RgbaUnormSrgb,
    TextureFormat::Rgba16Float,
];

/// One emitter of an uploaded effect.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LoadedEmitter {
    pub schedule: Schedule,
    pub pool: u32,
    pub lifetime: ValueRange,
    /// The file's seed, combined with each instance's.
    pub file_seed: u32,
    pub texture: Option<TextureHandle>,
    pub mesh: Option<MeshHandle>,
    /// `Alpha` blending: the GPU sorts its particles.
    pub sorted: bool,
    /// Soft fade or collisions: the frame needs the depth prepass.
    pub needs_depth: bool,
    /// Radius of the emission shape in emitter space (scaled with the instance).
    pub extent: f32,
    /// How far from the shape a particle can get, in meters, plus its size and streak.
    pub reach: f32,
    pub params: GpuEmitterParams,
}

/// An uploaded effect.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LoadedEffect {
    pub label: String,
    pub emitters: Vec<LoadedEmitter>,
}

/// The error of effect `label` with `problems`.
fn effect_error(label: &str, problems: Vec<Diagnostic>) -> RenderError {
    RenderError::ParticleEffect {
        label: label.to_owned(),
        problems,
    }
}

/// Why `texture` cannot be a particle texture, if it cannot: it must be a 2D image of one layer
/// in one of [`TEXTURE_FORMATS`].
fn texture_problem(texture: &TextureInfo) -> Option<Diagnostic> {
    let flat = texture.layers == 1 && !texture.cube;
    if flat && TEXTURE_FORMATS.contains(&texture.format) {
        return None;
    }
    let message = match texture.format {
        TextureFormat::Rgba32Float => {
            "Rgba32Float textures cannot be filtered: store the image as Rgba16Float"
        }
        _ if !flat => "particle textures are 2D images",
        _ => "particle colors are sRGB (ADR-0021) or linear HDR",
    };
    let shape = match (texture.cube, texture.layers) {
        (true, _) => "cube map".to_owned(),
        (false, 1) => "1 layer".to_owned(),
        (false, layers) => format!("{layers} layers"),
    };
    Some(
        Diagnostic::error(message)
            .expected(
                "a 2D texture of one layer in Rgba8UnormSrgb or Bc7RgbaUnormSrgb (sRGB) or \
                 Rgba16Float (linear HDR)",
            )
            .found(format!(
                "`{}`: {:?}, {shape}",
                texture.label, texture.format
            )),
    )
}

/// Radius of the emission shape around the emitter's origin.
fn shape_extent(shape: &Shape) -> f32 {
    match *shape {
        Shape::Point => 0.0,
        Shape::Sphere { radius } | Shape::Cone { radius, .. } => radius,
        Shape::Box { half_extents, .. } => Vec3::from(half_extents).length(),
    }
}

/// A bound of how far a particle of `emitter` gets from where it is born, plus its size and the
/// length of its streak: speed and gravity over the longest life (drag only slows it down;
/// bounces never speed it up).
fn reach(emitter: &ParticleEmitter, mesh_radius: f32) -> f32 {
    let life = emitter.max_lifetime();
    let gravity = Vec3::from(emitter.gravity).length();
    let fastest = emitter.speed.max + gravity * life;
    let size = emitter.size.max_value() * emitter.size_scale.max;
    let extent = match emitter.render {
        RenderMode::Billboard => size,
        RenderMode::Stretched { scale } => size + fastest * scale,
        RenderMode::Mesh(_) => size * mesh_radius,
    };
    fastest * life + extent
}

impl LoadedEffect {
    /// Checks `effect` (ADR-0150) and resolves its paths through `assets` into the renderer's
    /// `textures` and `meshes`; errors name the effect and the field.
    pub(crate) fn new(
        label: &str,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
        textures: &[GpuTexture],
        meshes: &[GpuMesh],
    ) -> Result<Self, RenderError> {
        let problems = effect.validate();
        if !problems.is_empty() {
            return Err(effect_error(label, problems));
        }
        let mut problems = Vec::new();
        let mut emitters = Vec::with_capacity(effect.emitters.len());
        for (index, emitter) in effect.emitters.iter().enumerate() {
            let texture = emitter.texture.as_ref().and_then(|path| {
                let field = format!("emitters[{index}].texture");
                let Some(&handle) = assets.textures.get(path) else {
                    problems.push(
                        Diagnostic::error("texture not uploaded")
                            .field(field)
                            .expected("a handle in `ParticleAssets::textures`")
                            .found(format!("`{path}`")),
                    );
                    return None;
                };
                match textures.get(handle.slot()) {
                    Some(gpu) => match texture_problem(&gpu.info) {
                        None => Some(handle),
                        Some(problem) => {
                            problems.push(problem.field(field));
                            None
                        }
                    },
                    None => {
                        problems.push(
                            Diagnostic::error("unknown texture handle")
                                .field(field)
                                .expected(format!("a texture handle below {}", textures.len()))
                                .found(handle.index().to_string()),
                        );
                        None
                    }
                }
            });
            let (mesh, mesh_radius) = match &emitter.render {
                RenderMode::Mesh(path) => {
                    let field = format!("emitters[{index}].render");
                    match assets.meshes.get(path) {
                        Some(&handle) => match meshes.get(handle.slot()) {
                            Some(gpu) => {
                                (Some(handle), gpu.bounds.center.length() + gpu.bounds.radius)
                            }
                            None => {
                                problems.push(
                                    Diagnostic::error("unknown mesh handle")
                                        .field(field)
                                        .expected(format!("a mesh handle below {}", meshes.len()))
                                        .found(handle.index().to_string()),
                                );
                                (None, 0.0)
                            }
                        },
                        None => {
                            problems.push(
                                Diagnostic::error("mesh not uploaded")
                                    .field(field)
                                    .expected("a handle in `ParticleAssets::meshes`")
                                    .found(format!("`{path}`")),
                            );
                            (None, 0.0)
                        }
                    }
                }
                _ => (None, 0.0),
            };
            emitters.push(LoadedEmitter {
                schedule: Schedule::new(emitter),
                pool: emitter.max_particles,
                lifetime: emitter.lifetime,
                file_seed: emitter.seed,
                texture,
                mesh,
                sorted: emitter.blend == Blend::Alpha,
                needs_depth: emitter.soft_fade > 0.0 || emitter.collision.is_some(),
                extent: shape_extent(&emitter.shape),
                reach: reach(emitter, mesh_radius),
                params: GpuEmitterParams::new(emitter),
            });
        }
        if problems.is_empty() {
            Ok(Self {
                label: label.to_owned(),
                emitters,
            })
        } else {
            Err(effect_error(label, problems))
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::TextureFormat;

    use super::{LoadedEffect, TEXTURE_FORMATS, reach, texture_problem};
    use crate::error::RenderError;
    use crate::particles::curve::{Curve, ValueRange};
    use crate::particles::format::{ParticleEffect, ParticleEmitter, RenderMode, Spawn};
    use crate::particles::instance::ParticleAssets;
    use crate::texture::TextureInfo;

    fn info(format: TextureFormat, layers: u32, cube: bool) -> TextureInfo {
        TextureInfo {
            label: "textures/flash.exr".to_owned(),
            format,
            layers,
            cube,
        }
    }

    #[test]
    fn particle_textures_are_filterable_2d_color_images() {
        for format in TEXTURE_FORMATS {
            assert!(
                texture_problem(&info(format, 1, false)).is_none(),
                "{format:?}"
            );
        }
        let hdr = texture_problem(&info(TextureFormat::Rgba32Float, 1, false)).expect("float");
        assert!(
            hdr.message.contains("store the image as Rgba16Float"),
            "{hdr}"
        );
        assert_eq!(
            hdr.found.as_deref(),
            Some("`textures/flash.exr`: Rgba32Float, 1 layer")
        );
        assert!(
            hdr.expected
                .as_deref()
                .is_some_and(|e| e.contains("Rgba8UnormSrgb") && e.contains("Rgba16Float")),
            "{hdr}"
        );
        for format in [
            TextureFormat::Rgba8Unorm,
            TextureFormat::Bc7RgbaUnorm,
            TextureFormat::Bc5RgUnorm,
        ] {
            let data = texture_problem(&info(format, 1, false)).expect("a data format");
            assert!(data.message.contains("sRGB"), "{format:?}: {data}");
        }
        let cube = texture_problem(&info(TextureFormat::Rgba8UnormSrgb, 6, true)).expect("cube");
        assert!(cube.message.contains("2D"), "{cube}");
        assert_eq!(
            cube.found.as_deref(),
            Some("`textures/flash.exr`: Rgba8UnormSrgb, cube map")
        );
        let layers = texture_problem(&info(TextureFormat::Rgba16Float, 4, false)).expect("array");
        assert_eq!(
            layers.found.as_deref(),
            Some("`textures/flash.exr`: Rgba16Float, 4 layers")
        );
    }

    fn emitter() -> ParticleEmitter {
        ParticleEmitter {
            spawn: Spawn {
                rate: 10.0,
                bursts: Vec::new(),
            },
            ..ParticleEmitter::default()
        }
    }

    #[test]
    fn effects_resolve_their_assets_or_name_the_missing_ones() {
        let mut textured = emitter();
        textured.texture = Some(ferro_core::AssetPath::parse("textures/smoke.png").expect("path"));
        let mut meshed = emitter();
        meshed.render =
            RenderMode::Mesh(ferro_core::AssetPath::parse("meshes/chunk.glb").expect("path"));
        let effect = ParticleEffect {
            emitters: vec![emitter(), textured, meshed],
        };
        let err = LoadedEffect::new(
            "particles/a.ron",
            &effect,
            &ParticleAssets::default(),
            &[],
            &[],
        )
        .expect_err("assets missing");
        let RenderError::ParticleEffect { label, problems } = &err else {
            panic!("{err:?}");
        };
        assert_eq!(label, "particles/a.ron");
        let fields: Vec<_> = problems.iter().filter_map(|p| p.field.as_deref()).collect();
        assert_eq!(fields, ["emitters[1].texture", "emitters[2].render"]);
        assert!(
            err.to_string()
                .starts_with("particle effect `particles/a.ron`: "),
            "{err}"
        );
        let invalid = ParticleEffect {
            emitters: Vec::new(),
        };
        assert!(LoadedEffect::new("b", &invalid, &ParticleAssets::default(), &[], &[]).is_err());
        let fine = ParticleEffect {
            emitters: vec![emitter()],
        };
        let loaded =
            LoadedEffect::new("c", &fine, &ParticleAssets::default(), &[], &[]).expect("valid");
        assert!(loaded.emitters[0].sorted && !loaded.emitters[0].needs_depth);
    }

    #[test]
    fn the_reach_bounds_speed_gravity_size_and_streak() {
        let mut sparks = emitter();
        sparks.speed = ValueRange::new(2.0, 8.0);
        sparks.gravity = [0.0, -10.0, 0.0];
        sparks.lifetime = ValueRange::new(0.2, 0.5);
        sparks.size = Curve::linear(0.02, 0.01);
        sparks.render = RenderMode::Stretched { scale: 0.1 };
        // Fastest 8 + 10 * 0.5 = 13 m/s for 0.5 s, plus the size and a 1.3 m streak.
        assert!((reach(&sparks, 0.0) - (6.5 + 0.02 + 1.3)).abs() < 1e-5);
    }
}
