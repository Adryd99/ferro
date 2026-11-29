//! WGSL sources embedded in the binary, the `#include` expansion and the list of shader
//! programs, with naga validation (ADR-0022).

use thiserror::Error;
use wgpu::naga;

/// One WGSL file of the repository's `shaders/` folder, embedded with `include_str!`.
#[derive(Debug, Clone, Copy)]
struct SourceFile {
    name: &'static str,
    text: &'static str,
}

/// Embeds `shaders/<name>`.
macro_rules! source {
    ($name:literal) => {
        SourceFile {
            name: $name,
            text: include_str!(concat!("../../../shaders/", $name)),
        }
    };
}

/// Every embedded file. A new shader file is added here and, if it is an entry file, to
/// [`ShaderProgram::ALL`].
const SOURCES: &[SourceFile] = &[
    source!("constants.wgsl"),
    source!("common.wgsl"),
    source!("fullscreen.wgsl"),
    source!("mesh.wgsl"),
    source!("material.wgsl"),
    source!("clusters.wgsl"),
    source!("shadows.wgsl"),
    source!("cubemap.wgsl"),
    source!("sh.wgsl"),
    source!("ggx.wgsl"),
    source!("indirect.wgsl"),
    source!("lighting.wgsl"),
    source!("decals.wgsl"),
    source!("forward.wgsl"),
    source!("shadow.wgsl"),
    source!("light_culling.wgsl"),
    source!("wireframe.wgsl"),
    source!("procedural_sky.wgsl"),
    source!("sky.wgsl"),
    source!("ssao.wgsl"),
    source!("bloom_filter.wgsl"),
    source!("bloom.wgsl"),
    source!("tonemap.wgsl"),
    source!("environment_bake.wgsl"),
    source!("particle_data.wgsl"),
    source!("particle_simulate.wgsl"),
    source!("particle_draw.wgsl"),
];

/// Names of the embedded WGSL files.
pub fn source_names() -> impl Iterator<Item = &'static str> {
    SOURCES.iter().map(|file| file.name)
}

/// Text of an embedded WGSL file, before `#include` expansion.
pub fn source(name: &str) -> Option<&'static str> {
    find(SOURCES, name).map(|file| file.text)
}

/// A shader program used by a pipeline: a WGSL entry file and its entry points. A render
/// program has a vertex entry and optionally a fragment entry (depth-only passes have none); a
/// compute program has only a compute entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShaderProgram {
    /// Short name, used in labels and errors.
    pub name: &'static str,
    /// Entry file in `shaders/`.
    pub file: &'static str,
    /// Vertex entry point.
    pub vertex: Option<&'static str>,
    /// Fragment entry point.
    pub fragment: Option<&'static str>,
    /// Compute entry point.
    pub compute: Option<&'static str>,
}

impl ShaderProgram {
    /// A render program of `forward.wgsl`.
    const fn forward(name: &'static str, vertex: &'static str, fragment: &'static str) -> Self {
        Self {
            name,
            file: "forward.wgsl",
            vertex: Some(vertex),
            fragment: Some(fragment),
            compute: None,
        }
    }

    /// Opaque meshes with stylized PBR shading (`MaterialModel::StandardPbr`, ADR-0025).
    pub const FORWARD_STANDARD: Self = Self::forward("forward_standard", "vs_main", "fs_standard");
    /// Opaque meshes without lighting (`MaterialModel::Unlit`).
    pub const FORWARD_UNLIT: Self = Self::forward("forward_unlit", "vs_main", "fs_unlit");
    /// Alpha-tested, double-sided meshes (`MaterialModel::Foliage`, ADR-0101).
    pub const FORWARD_FOLIAGE: Self = Self::forward("forward_foliage", "vs_main", "fs_foliage");
    /// Light-emitting surfaces (`MaterialModel::Emissive`, ADR-0101).
    pub const FORWARD_EMISSIVE: Self = Self::forward("forward_emissive", "vs_main", "fs_emissive");
    /// Blended meshes of the transparent pass (`MaterialModel::Transparent`, ADR-0101).
    pub const FORWARD_TRANSPARENT: Self =
        Self::forward("forward_transparent", "vs_main", "fs_transparent");
    /// Fragment counting of the overdraw debug view (ADR-0101).
    pub const OVERDRAW: Self = Self::forward("overdraw", "vs_main", "fs_overdraw");
    /// Depth and normals of the depth prepass (ADR-0028).
    pub const PREPASS: Self = Self::forward("prepass", "vs_main", "fs_prepass");
    /// Depth prepass of alpha-tested materials.
    pub const PREPASS_FOLIAGE: Self =
        Self::forward("prepass_foliage", "vs_main", "fs_prepass_foliage");
    /// The highlight outline (ADR-0101).
    pub const OUTLINE: Self = Self::forward("outline", "vs_outline", "fs_outline");

    /// Shadow casters, depth only (ADR-0029).
    pub const SHADOW: Self = Self {
        name: "shadow",
        file: "shadow.wgsl",
        vertex: Some("vs_shadow"),
        fragment: None,
        compute: None,
    };

    /// Alpha-tested shadow casters.
    pub const SHADOW_FOLIAGE: Self = Self {
        name: "shadow_foliage",
        file: "shadow.wgsl",
        vertex: Some("vs_shadow_foliage"),
        fragment: Some("fs_shadow_foliage"),
        compute: None,
    };

    /// Assignment of the local lights to the clusters (ADR-0100).
    pub const LIGHT_CULLING: Self = Self {
        name: "light_culling",
        file: "light_culling.wgsl",
        vertex: None,
        fragment: None,
        compute: Some("cull_lights"),
    };

    /// The wireframe debug view (ADR-0101).
    pub const WIREFRAME: Self = Self {
        name: "wireframe",
        file: "wireframe.wgsl",
        vertex: Some("vs_wireframe"),
        fragment: Some("fs_wireframe"),
        compute: None,
    };

    /// The background behind the geometry: an HDR environment or the procedural sky
    /// (ADR-0024, ADR-0102).
    pub const SKY: Self = Self::fullscreen("sky", "sky.wgsl", "fs_sky");

    /// The post chain into the output image: exposure, bloom, tonemapper, sharpening, LUT and
    /// vignette (ADR-0024, ADR-0104).
    pub const TONEMAP: Self = Self::fullscreen("tonemap", "tonemap.wgsl", "fs_tonemap");

    /// A fullscreen render program of `file`.
    const fn fullscreen(name: &'static str, file: &'static str, fragment: &'static str) -> Self {
        Self {
            name,
            file,
            vertex: Some("vs_fullscreen"),
            fragment: Some(fragment),
            compute: None,
        }
    }

    /// A compute program of `environment_bake.wgsl` (ADR-0102).
    const fn bake(name: &'static str, compute: &'static str) -> Self {
        Self {
            name,
            file: "environment_bake.wgsl",
            vertex: None,
            fragment: None,
            compute: Some(compute),
        }
    }

    /// Simplified GTAO at half resolution (ADR-0103).
    pub const SSAO_GTAO: Self = Self::fullscreen("ssao_gtao", "ssao.wgsl", "fs_gtao");
    /// Horizontal bilateral blur of the SSAO.
    pub const SSAO_BLUR_X: Self = Self::fullscreen("ssao_blur_x", "ssao.wgsl", "fs_ssao_blur_x");
    /// Vertical bilateral blur of the SSAO.
    pub const SSAO_BLUR_Y: Self = Self::fullscreen("ssao_blur_y", "ssao.wgsl", "fs_ssao_blur_y");
    /// First downsample of the bloom chain: exposure, threshold, Karis average (ADR-0104).
    pub const BLOOM_PREFILTER: Self =
        Self::fullscreen("bloom_prefilter", "bloom.wgsl", "fs_bloom_prefilter");
    /// Dual-filter downsample of the bloom chain.
    pub const BLOOM_DOWN: Self = Self::fullscreen("bloom_down", "bloom.wgsl", "fs_bloom_down");
    /// Dual-filter upsample of the bloom chain.
    pub const BLOOM_UP: Self = Self::fullscreen("bloom_up", "bloom.wgsl", "fs_bloom_up");

    /// Equirectangular HDR image into the source cube of an environment (ADR-0102).
    pub const ENVIRONMENT_EQUIRECT: Self =
        Self::bake("environment_equirect", "cs_equirect_to_cube");
    /// Procedural sky into the source cube of the fallback environment.
    pub const ENVIRONMENT_SKY: Self = Self::bake("environment_sky", "cs_sky_to_cube");
    /// Box-filtered mips of an environment's source cube.
    pub const ENVIRONMENT_DOWNSAMPLE: Self =
        Self::bake("environment_downsample", "cs_downsample_cube");
    /// SH L2 irradiance of an environment.
    pub const ENVIRONMENT_SH: Self = Self::bake("environment_sh", "cs_project_sh");
    /// GGX-prefiltered specular cube of an environment.
    pub const ENVIRONMENT_PREFILTER: Self = Self::bake("environment_prefilter", "cs_prefilter");
    /// The split-sum BRDF LUT.
    pub const BRDF_LUT: Self = Self::bake("brdf_lut", "cs_brdf_lut");

    /// A compute program of `particle_simulate.wgsl` (ADR-0151).
    const fn particle_compute(name: &'static str, compute: &'static str) -> Self {
        Self {
            name,
            file: "particle_simulate.wgsl",
            vertex: None,
            fragment: None,
            compute: Some(compute),
        }
    }

    /// A render program of `particle_draw.wgsl` (ADR-0151).
    const fn particle_draw(
        name: &'static str,
        vertex: &'static str,
        fragment: &'static str,
    ) -> Self {
        Self {
            name,
            file: "particle_draw.wgsl",
            vertex: Some(vertex),
            fragment: Some(fragment),
            compute: None,
        }
    }

    /// Simulation of the frame's live particles from their birth (ADR-0150, ADR-0151).
    pub const PARTICLE_SIMULATE: Self = Self::particle_compute("particle_simulate", "cs_simulate");
    /// Far-to-near sort of the particles of each `Alpha` emitter.
    pub const PARTICLE_SORT: Self = Self::particle_compute("particle_sort", "cs_sort");
    /// Billboard and stretched particles in the transparent pass.
    pub const PARTICLE_SPRITE: Self =
        Self::particle_draw("particle_sprite", "vs_sprite", "fs_particle");
    /// Mesh particles in the transparent pass.
    pub const PARTICLE_MESH: Self =
        Self::particle_draw("particle_mesh", "vs_particle_mesh", "fs_particle");
    /// Sprite particles in the overdraw view.
    pub const PARTICLE_SPRITE_OVERDRAW: Self = Self::particle_draw(
        "particle_sprite_overdraw",
        "vs_sprite",
        "fs_particle_overdraw",
    );
    /// Mesh particles in the overdraw view.
    pub const PARTICLE_MESH_OVERDRAW: Self = Self::particle_draw(
        "particle_mesh_overdraw",
        "vs_particle_mesh",
        "fs_particle_overdraw",
    );

    /// Every program the renderer creates pipelines for; the shader tests validate them all.
    pub const ALL: &'static [Self] = &[
        Self::FORWARD_STANDARD,
        Self::FORWARD_UNLIT,
        Self::FORWARD_FOLIAGE,
        Self::FORWARD_EMISSIVE,
        Self::FORWARD_TRANSPARENT,
        Self::OVERDRAW,
        Self::PREPASS,
        Self::PREPASS_FOLIAGE,
        Self::OUTLINE,
        Self::SHADOW,
        Self::SHADOW_FOLIAGE,
        Self::LIGHT_CULLING,
        Self::WIREFRAME,
        Self::SKY,
        Self::SSAO_GTAO,
        Self::SSAO_BLUR_X,
        Self::SSAO_BLUR_Y,
        Self::BLOOM_PREFILTER,
        Self::BLOOM_DOWN,
        Self::BLOOM_UP,
        Self::TONEMAP,
        Self::ENVIRONMENT_EQUIRECT,
        Self::ENVIRONMENT_SKY,
        Self::ENVIRONMENT_DOWNSAMPLE,
        Self::ENVIRONMENT_SH,
        Self::ENVIRONMENT_PREFILTER,
        Self::BRDF_LUT,
        Self::PARTICLE_SIMULATE,
        Self::PARTICLE_SORT,
        Self::PARTICLE_SPRITE,
        Self::PARTICLE_MESH,
        Self::PARTICLE_SPRITE_OVERDRAW,
        Self::PARTICLE_MESH_OVERDRAW,
    ];

    /// The entry points with their stage names and naga stages.
    fn entry_points(&self) -> [(&'static str, Option<&'static str>, naga::ShaderStage); 3] {
        [
            ("vertex", self.vertex, naga::ShaderStage::Vertex),
            ("fragment", self.fragment, naga::ShaderStage::Fragment),
            ("compute", self.compute, naga::ShaderStage::Compute),
        ]
    }
}

/// A broken shader source: unknown file, bad `#include`, or a WGSL error found by naga.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ShaderError {
    /// No embedded file has this name.
    #[error("unknown shader file `{0}`")]
    UnknownFile(String),
    /// An `#include` names a file that is not embedded.
    #[error("{file}:{line}: `#include` of unknown file `{target}`")]
    UnknownInclude {
        /// File containing the directive.
        file: String,
        /// 1-based line of the directive.
        line: u32,
        /// The missing file.
        target: String,
    },
    /// A line starting with `#` is not a valid directive.
    #[error("{file}:{line}: malformed directive `{text}`: expected `#include \"file.wgsl\"`")]
    MalformedDirective {
        /// File containing the directive.
        file: String,
        /// 1-based line.
        line: u32,
        /// The line as written.
        text: String,
    },
    /// Files include each other.
    #[error("{file}:{line}: include cycle {cycle}")]
    IncludeCycle {
        /// File containing the directive that closes the cycle.
        file: String,
        /// 1-based line.
        line: u32,
        /// The chain of files, `a.wgsl -> b.wgsl -> a.wgsl`.
        cycle: String,
    },
    /// naga rejected the expanded module.
    #[error("{location}: {message}")]
    Invalid {
        /// `file:line` in the original sources (or the program name if unknown).
        location: String,
        /// naga's report.
        message: String,
    },
    /// An entry point of a program is missing or has the wrong stage.
    #[error("program `{program}`: {stage} entry point `{entry_point}` not found in `{file}`")]
    MissingEntryPoint {
        /// Program name.
        program: &'static str,
        /// Entry file.
        file: &'static str,
        /// `vertex`, `fragment` or `compute`.
        stage: &'static str,
        /// Expected function name.
        entry_point: &'static str,
    },
}

/// A module after `#include` expansion, with the origin of every line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedSource {
    /// WGSL text ready for wgpu or naga.
    pub text: String,
    origins: Vec<(&'static str, u32)>,
}

impl ExpandedSource {
    /// File and 1-based line where 1-based line `line` of [`Self::text`] comes from.
    pub fn origin(&self, line: u32) -> Option<(&'static str, u32)> {
        let index = usize::try_from(line.checked_sub(1)?).ok()?;
        self.origins.get(index).copied()
    }
}

/// Expands the `#include` directives of embedded file `name`.
///
/// A line whose first non-blank character is `#` must be `#include "file.wgsl"` (optionally
/// followed by a `//` comment). Each file is included at most once per module; cycles and
/// unknown files are errors.
pub fn expand(name: &str) -> Result<ExpandedSource, ShaderError> {
    expand_from(SOURCES, name)
}

/// Expands, parses and validates `program` with naga, without a GPU (ADR-0022), and checks
/// that each of its entry points exists with the right stage.
pub fn validate(program: &ShaderProgram) -> Result<(), ShaderError> {
    let (_, module) = parse_and_validate(program.file)?;
    for (stage, entry_point, naga_stage) in program.entry_points() {
        let Some(entry_point) = entry_point else {
            continue;
        };
        let found = module
            .entry_points
            .iter()
            .any(|entry| entry.name == entry_point && entry.stage == naga_stage);
        if !found {
            return Err(ShaderError::MissingEntryPoint {
                program: program.name,
                file: program.file,
                stage,
                entry_point,
            });
        }
    }
    Ok(())
}

/// Creates the wgpu shader module of embedded entry file `file`.
pub(crate) fn create_module(
    device: &wgpu::Device,
    file: &'static str,
) -> Result<wgpu::ShaderModule, ShaderError> {
    let expanded = expand(file)?;
    Ok(device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(file),
        source: wgpu::ShaderSource::Wgsl(expanded.text.into()),
    }))
}

/// Expands, parses and validates embedded file `file`.
fn parse_and_validate(file: &str) -> Result<(ExpandedSource, naga::Module), ShaderError> {
    let expanded = expand(file)?;
    let module = naga::front::wgsl::parse_str(&expanded.text).map_err(|err| {
        let line = err.location(&expanded.text).map(|loc| loc.line_number);
        ShaderError::Invalid {
            location: describe_location(&expanded, file, line),
            message: err.emit_to_string(&expanded.text),
        }
    })?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .map_err(|err| {
        let line = err.location(&expanded.text).map(|loc| loc.line_number);
        ShaderError::Invalid {
            location: describe_location(&expanded, file, line),
            message: err.emit_to_string(&expanded.text),
        }
    })?;
    Ok((expanded, module))
}

fn describe_location(expanded: &ExpandedSource, file: &str, line: Option<u32>) -> String {
    match line.and_then(|line| expanded.origin(line)) {
        Some((origin, origin_line)) => format!("{origin}:{origin_line}"),
        None => file.to_owned(),
    }
}

fn find<'a>(files: &'a [SourceFile], name: &str) -> Option<&'a SourceFile> {
    files.iter().find(|file| file.name == name)
}

fn expand_from(files: &[SourceFile], name: &str) -> Result<ExpandedSource, ShaderError> {
    let root = find(files, name).ok_or_else(|| ShaderError::UnknownFile(name.to_owned()))?;
    let mut expansion = Expansion {
        files,
        stack: Vec::new(),
        included: Vec::new(),
        out: ExpandedSource {
            text: String::new(),
            origins: Vec::new(),
        },
    };
    expansion.file(root)?;
    Ok(expansion.out)
}

/// State of one `#include` expansion.
struct Expansion<'a> {
    files: &'a [SourceFile],
    /// Files being expanded, outermost first (cycle detection).
    stack: Vec<&'static str>,
    /// Files already expanded once.
    included: Vec<&'static str>,
    out: ExpandedSource,
}

impl Expansion<'_> {
    fn file(&mut self, file: &SourceFile) -> Result<(), ShaderError> {
        self.stack.push(file.name);
        self.included.push(file.name);
        for (index, text) in file.text.lines().enumerate() {
            let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
            match directive(text) {
                Directive::None => {
                    self.out.text.push_str(text);
                    self.out.text.push('\n');
                    self.out.origins.push((file.name, line));
                }
                Directive::Malformed => {
                    return Err(ShaderError::MalformedDirective {
                        file: file.name.to_owned(),
                        line,
                        text: text.trim().to_owned(),
                    });
                }
                Directive::Include(target) => {
                    let child =
                        find(self.files, target).ok_or_else(|| ShaderError::UnknownInclude {
                            file: file.name.to_owned(),
                            line,
                            target: target.to_owned(),
                        })?;
                    if self.stack.contains(&child.name) {
                        let mut chain = self.stack.clone();
                        chain.push(child.name);
                        return Err(ShaderError::IncludeCycle {
                            file: file.name.to_owned(),
                            line,
                            cycle: chain.join(" -> "),
                        });
                    }
                    if !self.included.contains(&child.name) {
                        self.file(child)?;
                    }
                }
            }
        }
        self.stack.pop();
        Ok(())
    }
}

/// What a source line is for the preprocessor.
#[derive(Debug, PartialEq, Eq)]
enum Directive<'a> {
    /// Ordinary WGSL.
    None,
    /// `#include "target"`.
    Include(&'a str),
    /// Starts with `#` but is not a valid include.
    Malformed,
}

fn directive(line: &str) -> Directive<'_> {
    let trimmed = line.trim();
    if !trimmed.starts_with('#') {
        return Directive::None;
    }
    let Some(rest) = trimmed.strip_prefix("#include") else {
        return Directive::Malformed;
    };
    let Some(quoted) = rest.trim_start().strip_prefix('"') else {
        return Directive::Malformed;
    };
    let Some((target, tail)) = quoted.split_once('"') else {
        return Directive::Malformed;
    };
    let tail = tail.trim();
    if target.is_empty() || !(tail.is_empty() || tail.starts_with("//")) {
        return Directive::Malformed;
    }
    Directive::Include(target)
}

#[cfg(test)]
mod tests {
    use wgpu::naga;

    use super::{
        Directive, SOURCES, ShaderError, ShaderProgram, SourceFile, directive, expand, expand_from,
        parse_and_validate, source, source_names, validate,
    };
    use crate::decals::gpu::{
        DECAL_CLUSTER_STRIDE, GpuDecal, GpuDecalBounds, MAX_DECALS_PER_CLUSTER,
    };
    use crate::frame::FrameUniform;
    use crate::ibl::{BakeUniform, EnvironmentShUniform};
    use crate::lights::GpuLight;
    use crate::lut::LutUniform;
    use crate::material::{MaterialModel, MaterialUniform};
    use crate::mesh::VERTEX_FLOATS;
    use crate::particles::gpu::{
        self as particle_gpu, GpuEmitterDraw, GpuEmitterParams, GpuParticle, GpuParticleFrame,
        GpuParticleSlot,
    };
    use crate::passes::light_culling::{
        CLUSTER_STRIDE, CLUSTER_X, CLUSTER_Y, CLUSTER_Z, MAX_LIGHTS_PER_CLUSTER,
    };
    use crate::passes::shadow::ShadowPassUniform;
    use crate::probes::ProbeGridUniform;
    use crate::settings::{DebugView, MAX_CASCADES, Tonemapper};

    const FAKE: &[SourceFile] = &[
        SourceFile {
            name: "a.wgsl",
            text: "#include \"b.wgsl\"\n#include \"c.wgsl\" // twice through b\nfn a() {}\n",
        },
        SourceFile {
            name: "b.wgsl",
            text: "  #include \"c.wgsl\"\nfn b() {}\n",
        },
        SourceFile {
            name: "c.wgsl",
            text: "fn c() {}\n",
        },
        SourceFile {
            name: "loop.wgsl",
            text: "#include \"loop2.wgsl\"\n",
        },
        SourceFile {
            name: "loop2.wgsl",
            text: "fn x() {}\n#include \"loop.wgsl\"\n",
        },
        SourceFile {
            name: "missing.wgsl",
            text: "fn y() {}\n#include \"nope.wgsl\"\n",
        },
        SourceFile {
            name: "bad.wgsl",
            text: "#define X 1\n",
        },
    ];

    #[test]
    fn includes_expand_once_with_line_origins() {
        let expanded = expand_from(FAKE, "a.wgsl").expect("expands");
        assert_eq!(expanded.text, "fn c() {}\nfn b() {}\nfn a() {}\n");
        assert_eq!(expanded.origin(1), Some(("c.wgsl", 1)));
        assert_eq!(expanded.origin(2), Some(("b.wgsl", 2)));
        assert_eq!(expanded.origin(3), Some(("a.wgsl", 3)));
        assert_eq!(expanded.origin(0), None);
        assert_eq!(expanded.origin(4), None);
    }

    #[test]
    fn bad_includes_are_reported_with_file_and_line() {
        assert_eq!(
            expand_from(FAKE, "loop.wgsl"),
            Err(ShaderError::IncludeCycle {
                file: "loop2.wgsl".to_owned(),
                line: 2,
                cycle: "loop.wgsl -> loop2.wgsl -> loop.wgsl".to_owned(),
            })
        );
        assert_eq!(
            expand_from(FAKE, "missing.wgsl"),
            Err(ShaderError::UnknownInclude {
                file: "missing.wgsl".to_owned(),
                line: 2,
                target: "nope.wgsl".to_owned(),
            })
        );
        let err = expand_from(FAKE, "bad.wgsl").expect_err("unknown directive");
        assert_eq!(
            err.to_string(),
            "bad.wgsl:1: malformed directive `#define X 1`: expected `#include \"file.wgsl\"`"
        );
        assert_eq!(
            expand_from(FAKE, "zzz.wgsl"),
            Err(ShaderError::UnknownFile("zzz.wgsl".to_owned()))
        );
    }

    #[test]
    fn directive_syntax() {
        assert_eq!(directive("fn main() {}"), Directive::None);
        assert_eq!(directive("// #include \"a\""), Directive::None);
        assert_eq!(
            directive("#include \"a.wgsl\""),
            Directive::Include("a.wgsl")
        );
        assert_eq!(
            directive("#include   \"a.wgsl\"  "),
            Directive::Include("a.wgsl")
        );
        assert_eq!(directive("#include a.wgsl"), Directive::Malformed);
        assert_eq!(directive("#include \"\""), Directive::Malformed);
        assert_eq!(directive("#include \"a.wgsl\" fn"), Directive::Malformed);
        assert_eq!(directive("#includex \"a\""), Directive::Malformed);
    }

    #[test]
    fn every_program_validates_with_naga() {
        for program in ShaderProgram::ALL {
            if let Err(err) = validate(program) {
                panic!("program `{}`:\n{err}", program.name);
            }
        }
    }

    #[test]
    fn every_embedded_file_belongs_to_a_program() {
        let mut used = Vec::new();
        for program in ShaderProgram::ALL {
            let expanded = expand(program.file).expect("expands");
            used.extend((1..).map_while(|line| expanded.origin(line).map(|(file, _)| file)));
        }
        for name in source_names() {
            assert!(used.contains(&name), "`{name}` is not used by any program");
            assert!(source(name).is_some());
        }
        assert_eq!(source_names().count(), SOURCES.len());
    }

    /// Layout of the WGSL struct `name` as naga computes it: each member's name and byte
    /// offset in order, and the size of the whole struct.
    fn wgsl_struct_layout(module: &naga::Module, name: &str) -> (Vec<(String, usize)>, usize) {
        let mut layouter = naga::proc::Layouter::default();
        layouter.update(module.to_ctx()).expect("layout");
        let (handle, ty) = module
            .types
            .iter()
            .find(|(_, ty)| ty.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("struct `{name}` not found"));
        let naga::TypeInner::Struct { members, .. } = &ty.inner else {
            panic!("`{name}` is not a struct");
        };
        let members = members
            .iter()
            .map(|member| {
                let name = member.name.clone().unwrap_or_default();
                (name, member.offset as usize)
            })
            .collect();
        (members, layouter[handle].size as usize)
    }

    /// How the WGSL struct `name` and its Rust mirror differ, if they do: fields (name and
    /// offset, in order) and size must be equal.
    fn layout_mismatch(
        module: &naga::Module,
        name: &str,
        rust_fields: &[(&str, usize)],
        rust_size: usize,
    ) -> Option<String> {
        let (wgsl_fields, wgsl_size) = wgsl_struct_layout(module, name);
        let rust_fields: Vec<(String, usize)> = rust_fields
            .iter()
            .map(|&(field, offset)| (field.to_owned(), offset))
            .collect();
        if wgsl_fields != rust_fields {
            return Some(format!(
                "fields (name, offset) of WGSL `{name}`: {wgsl_fields:?}\nof its Rust mirror: \
                 {rust_fields:?}"
            ));
        }
        (wgsl_size != rust_size)
            .then(|| format!("WGSL `{name}` has {wgsl_size} bytes, its Rust mirror {rust_size}"))
    }

    /// Value of the WGSL `u32` constant `name`.
    fn wgsl_u32_constant(module: &naga::Module, name: &str) -> u32 {
        let (_, constant) = module
            .constants
            .iter()
            .find(|(_, constant)| constant.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("constant `{name}` not found"));
        match module.global_expressions[constant.init] {
            naga::Expression::Literal(naga::Literal::U32(value)) => value,
            ref other => panic!("constant `{name}` is not a u32 literal: {other:?}"),
        }
    }

    #[test]
    fn missing_entry_points_are_reported() {
        let program = ShaderProgram {
            fragment: Some("fs_nope"),
            ..ShaderProgram::FORWARD_UNLIT
        };
        assert!(matches!(
            validate(&program),
            Err(ShaderError::MissingEntryPoint {
                stage: "fragment",
                ..
            })
        ));
        // An entry point of the wrong stage does not count.
        let program = ShaderProgram {
            compute: Some("vs_shadow"),
            ..ShaderProgram::SHADOW
        };
        assert!(matches!(
            validate(&program),
            Err(ShaderError::MissingEntryPoint {
                stage: "compute",
                entry_point: "vs_shadow",
                ..
            })
        ));
    }

    #[test]
    fn uniform_structs_match_their_rust_mirrors() {
        let material = (
            "Material",
            MaterialUniform::field_offsets(),
            size_of::<MaterialUniform>(),
        );
        let light = ("Light", GpuLight::field_offsets(), size_of::<GpuLight>());
        let shadow_pass = (
            "ShadowPass",
            ShadowPassUniform::field_offsets(),
            size_of::<ShadowPassUniform>(),
        );
        let environment_sh = (
            "EnvironmentSh",
            EnvironmentShUniform::field_offsets(),
            size_of::<EnvironmentShUniform>(),
        );
        let probe_grid = (
            "ProbeGridInfo",
            ProbeGridUniform::field_offsets(),
            size_of::<ProbeGridUniform>(),
        );
        let lut = (
            "LutInfo",
            LutUniform::field_offsets(),
            size_of::<LutUniform>(),
        );
        let bake = (
            "Bake",
            BakeUniform::field_offsets(),
            size_of::<BakeUniform>(),
        );
        let emitter_params = (
            "EmitterParams",
            GpuEmitterParams::field_offsets(),
            size_of::<GpuEmitterParams>(),
        );
        let emitter_draw = (
            "EmitterDraw",
            GpuEmitterDraw::field_offsets(),
            size_of::<GpuEmitterDraw>(),
        );
        let slot = (
            "ParticleSlot",
            GpuParticleSlot::field_offsets(),
            size_of::<GpuParticleSlot>(),
        );
        let particle = (
            "Particle",
            GpuParticle::field_offsets(),
            size_of::<GpuParticle>(),
        );
        let particle_frame = (
            "ParticleFrame",
            GpuParticleFrame::field_offsets(),
            size_of::<GpuParticleFrame>(),
        );
        let decal = ("Decal", GpuDecal::field_offsets(), size_of::<GpuDecal>());
        let decal_bounds = (
            "DecalBounds",
            GpuDecalBounds::field_offsets(),
            size_of::<GpuDecalBounds>(),
        );
        let checks = [
            ("forward.wgsl", &decal),
            ("light_culling.wgsl", &decal_bounds),
            ("forward.wgsl", &material),
            ("shadow.wgsl", &material),
            ("forward.wgsl", &light),
            ("light_culling.wgsl", &light),
            ("shadow.wgsl", &shadow_pass),
            ("forward.wgsl", &environment_sh),
            ("forward.wgsl", &probe_grid),
            ("tonemap.wgsl", &lut),
            ("environment_bake.wgsl", &bake),
            ("particle_simulate.wgsl", &emitter_params),
            ("particle_simulate.wgsl", &emitter_draw),
            ("particle_simulate.wgsl", &slot),
            ("particle_simulate.wgsl", &particle),
            ("particle_simulate.wgsl", &particle_frame),
            ("particle_simulate.wgsl", &environment_sh),
            ("particle_draw.wgsl", &emitter_params),
            ("particle_draw.wgsl", &emitter_draw),
            ("particle_draw.wgsl", &particle),
        ];
        for (file, (name, fields, size)) in checks {
            let (_, module) = parse_and_validate(file).expect("valid");
            assert_eq!(
                layout_mismatch(&module, name, fields, *size),
                None,
                "in `{file}`"
            );
        }
        // Every frame pass binds the same frame uniform; only the load-time bake does not.
        for program in ShaderProgram::ALL {
            let (_, module) = parse_and_validate(program.file).expect("valid");
            let has_frame = module
                .types
                .iter()
                .any(|(_, ty)| ty.name.as_deref() == Some("Frame"));
            if program.file == "environment_bake.wgsl" {
                assert!(!has_frame, "the bake runs outside frames");
                continue;
            }
            let frame = layout_mismatch(
                &module,
                "Frame",
                &FrameUniform::field_offsets(),
                size_of::<FrameUniform>(),
            );
            assert_eq!(frame, None, "in `{}`", program.file);
        }
    }

    #[test]
    fn layout_check_catches_swapped_and_missing_fields() {
        let (_, module) = parse_and_validate("forward.wgsl").expect("valid");
        let size = size_of::<MaterialUniform>();
        // Swapping two vec4 fields on one side keeps the size: the offsets tell them apart.
        let mut swapped = MaterialUniform::field_offsets();
        swapped.swap(1, 2);
        let swapped_offsets: Vec<(&str, usize)> = swapped
            .iter()
            .zip(MaterialUniform::field_offsets())
            .map(|(&(name, _), (_, offset))| (name, offset))
            .collect();
        assert!(layout_mismatch(&module, "Material", &swapped_offsets, size).is_some());
        let mut missing = MaterialUniform::field_offsets();
        missing.pop();
        assert!(layout_mismatch(&module, "Material", &missing, size).is_some());
        let fields = MaterialUniform::field_offsets();
        assert!(layout_mismatch(&module, "Material", &fields, size + 16).is_some());
    }

    /// `StandardPbr` as `STANDARD_PBR`.
    fn screaming_snake(name: &str) -> String {
        let mut out = String::new();
        for (index, c) in name.chars().enumerate() {
            if c.is_uppercase() && index > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_uppercase());
        }
        out
    }

    #[test]
    fn shared_constants_match_rust() {
        let (_, module) = parse_and_validate("forward.wgsl").expect("valid");
        let mut expected: Vec<(String, u32)> = DebugView::ALL
            .iter()
            .map(|view| {
                (
                    format!("DEBUG_VIEW_{}", view.name().to_uppercase()),
                    view.shader_value(),
                )
            })
            .collect();
        expected.extend(MaterialModel::ALL.iter().map(|model| {
            let name = screaming_snake(&format!("{model:?}"));
            (format!("MATERIAL_MODEL_{name}"), model.shader_value())
        }));
        expected.extend([
            ("MAX_CASCADES".to_owned(), MAX_CASCADES),
            ("CLUSTER_X".to_owned(), CLUSTER_X),
            ("CLUSTER_Y".to_owned(), CLUSTER_Y),
            ("CLUSTER_Z".to_owned(), CLUSTER_Z),
            ("CLUSTER_STRIDE".to_owned(), CLUSTER_STRIDE),
            ("MAX_LIGHTS_PER_CLUSTER".to_owned(), MAX_LIGHTS_PER_CLUSTER),
            ("DECAL_CLUSTER_STRIDE".to_owned(), DECAL_CLUSTER_STRIDE),
            ("MAX_DECALS_PER_CLUSTER".to_owned(), MAX_DECALS_PER_CLUSTER),
            ("VERTEX_FLOATS".to_owned(), VERTEX_FLOATS),
        ]);
        for (name, value) in &expected {
            assert_eq!(wgsl_u32_constant(&module, name), *value, "{name}");
        }
        assert!(
            expected
                .iter()
                .any(|(name, _)| name == "MATERIAL_MODEL_STANDARD_PBR")
        );
        let (_, culling) = parse_and_validate("light_culling.wgsl").expect("valid");
        assert_eq!(
            wgsl_u32_constant(&culling, "CLUSTER_STRIDE"),
            CLUSTER_STRIDE
        );
        assert_eq!(
            wgsl_u32_constant(&culling, "DECAL_CLUSTER_STRIDE"),
            DECAL_CLUSTER_STRIDE
        );
        let (_, tonemap) = parse_and_validate("tonemap.wgsl").expect("valid");
        for tonemapper in Tonemapper::ALL {
            let name = format!("TONEMAPPER_{}", tonemapper.name().to_uppercase());
            assert_eq!(
                wgsl_u32_constant(&tonemap, &name),
                tonemapper.shader_value(),
                "{name}"
            );
        }
    }

    #[test]
    fn particle_constants_match_rust() {
        use crate::particles::hash::Stream;
        use crate::particles::{MAX_CURVE_KEYS, MAX_SORTED_PARTICLES};
        let (_, module) = parse_and_validate("particle_simulate.wgsl").expect("valid");
        let curve_keys = u32::try_from(MAX_CURVE_KEYS).expect("small");
        let expected = [
            ("SHAPE_POINT", particle_gpu::SHAPE_POINT),
            ("SHAPE_SPHERE", particle_gpu::SHAPE_SPHERE),
            ("SHAPE_CONE", particle_gpu::SHAPE_CONE),
            ("SHAPE_BOX", particle_gpu::SHAPE_BOX),
            ("RENDER_BILLBOARD", particle_gpu::RENDER_BILLBOARD),
            ("RENDER_STRETCHED", particle_gpu::RENDER_STRETCHED),
            ("RENDER_MESH", particle_gpu::RENDER_MESH),
            ("BLEND_ALPHA", particle_gpu::BLEND_ALPHA),
            ("BLEND_ADDITIVE", particle_gpu::BLEND_ADDITIVE),
            ("FLAG_LIT", particle_gpu::FLAG_LIT),
            ("FLAG_COLLISION", particle_gpu::FLAG_COLLISION),
            ("ATLAS_STILL", particle_gpu::ATLAS_STILL),
            ("ATLAS_RANDOM", particle_gpu::ATLAS_RANDOM),
            ("ATLAS_OVER_LIFE", particle_gpu::ATLAS_OVER_LIFE),
            ("ATLAS_FPS", particle_gpu::ATLAS_FPS),
            ("STREAM_SPEED", Stream::Speed as u32),
            ("STREAM_DIRECTION_A", Stream::DirectionA as u32),
            ("STREAM_DIRECTION_B", Stream::DirectionB as u32),
            ("STREAM_POSITION_A", Stream::PositionA as u32),
            ("STREAM_POSITION_B", Stream::PositionB as u32),
            ("STREAM_POSITION_C", Stream::PositionC as u32),
            ("STREAM_SIZE", Stream::Size as u32),
            ("STREAM_ANGLE", Stream::Angle as u32),
            ("STREAM_SPIN", Stream::Spin as u32),
            ("STREAM_FRAME", Stream::Frame as u32),
            ("STREAM_AXIS_A", Stream::AxisA as u32),
            ("STREAM_AXIS_B", Stream::AxisB as u32),
            ("MAX_CURVE_KEYS", curve_keys),
            ("SORT_SIZE", MAX_SORTED_PARTICLES),
            ("SIMULATE_WORKGROUP", particle_gpu::SIMULATE_WORKGROUP),
        ];
        for (name, value) in expected {
            assert_eq!(wgsl_u32_constant(&module, name), value, "{name}");
        }
        let (_, step) = module
            .constants
            .iter()
            .find(|(_, constant)| constant.name.as_deref() == Some("COLLISION_STEP"))
            .expect("COLLISION_STEP");
        assert!(matches!(
            module.global_expressions[step.init],
            naga::Expression::Literal(naga::Literal::F32(value))
                if value == particle_gpu::COLLISION_STEP
        ));
    }

    #[test]
    fn programs_use_the_expected_entry_points() {
        let fullscreen = [
            ShaderProgram::SKY,
            ShaderProgram::TONEMAP,
            ShaderProgram::SSAO_GTAO,
            ShaderProgram::BLOOM_UP,
        ];
        assert!(fullscreen.iter().all(|p| p.vertex == Some("vs_fullscreen")));
        assert!(
            ShaderProgram::ALL
                .iter()
                .filter(|p| p.file == "environment_bake.wgsl")
                .all(|p| p.compute.is_some()),
            "the environment bake is compute only"
        );
        for program in ShaderProgram::ALL {
            match program.compute {
                Some(_) => assert!(
                    program.vertex.is_none() && program.fragment.is_none(),
                    "`{}` mixes compute and render stages",
                    program.name
                ),
                None => assert!(
                    program.vertex.is_some(),
                    "`{}` has no vertex stage",
                    program.name
                ),
            }
        }
        assert_eq!(ShaderProgram::SHADOW.fragment, None, "depth only");
        let mut names: Vec<_> = ShaderProgram::ALL.iter().map(|p| p.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names.len(),
            ShaderProgram::ALL.len(),
            "program names are unique"
        );
    }
}
