//! Bakes the light probes of the style reference scene (ADR-0106) with the CPU path tracer of
//! ADR-0190: writes the probe file (ADR-0191), prints the bake report with its timing and, with
//! `--render`, renders the reference cameras with and without the baked probes.
//!
//! ```text
//! cargo run --release -p ferro_render --example bake -- [OUTPUT_DIR] [--samples N]
//!     [--bounces N] [--threads N] [--seed N] [--render] [--size WxH] [--style FILE]
//!     [--software]
//! ```
//!
//! - The grid covers the courtyard with about one probe per meter (17 x 5 x 13). Its lowest
//!   layer is just under the floor and its outer rows are 5 cm inside the walls: those probes
//!   see back faces, count as inside geometry and take the light of their neighbours (ADR-0190),
//!   so the floor and the walls get the light of the probes in the open next to them. A probe
//!   exactly on a surface would sit on the edge of that test.
//! - The materials are the reference's own (`Renderer::material`) mapped by
//!   `BakeMaterial::from_textures` (ADR-0190): diffuse albedo from the mean of the albedo
//!   texture times the tint, metals black (no diffuse), emitters emit, the transparent painted
//!   letter left out (it casts no shadow either, ADR-0101). The renderer keeps only GPU copies
//!   of meshes and textures, so the meshes are rebuilt here from the instance names with the
//!   same procedural shapes and the textures come from `reference::textures`; the bake stops
//!   with an error when a mesh's triangle count or a material's texture slots no longer match.
//! - `--render` writes `<camera>.png` and `<camera>-baked.png` (the final image without and
//!   with the probes) and `<camera>-probes.png` / `<camera>-probes-baked.png` (the `probes`
//!   debug view), plus `bake-sheet.png` with all of them. `--style` applies a style file
//!   (ADR-0105) to the final images.
//!
//! Output goes to `target/bake` by default: `style_reference.probes` and `bake-report.json`.
//! The adapter follows `WGPU_BACKEND` / `WGPU_ADAPTER_NAME` (ADR-0023); `--software` forces the
//! fallback adapter. A GPU is needed even without `--render`: the reference scene is built on
//! a renderer.

#[path = "support/look.rs"]
mod look;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};

use ferro_assets::{MeshData, TextureData};
use ferro_core::math::Vec3;
use ferro_render::bake::{
    self, BakeEnvironment, BakeMaterial, BakeProgress, BakeScene, BakeSettings, EquirectImage,
};
use ferro_render::reference::{self, ReferenceScene, ReferenceTextures};
use ferro_render::{
    AdapterRequest, Capture, DebugView, Gpu, RenderScene, RenderSettings, Renderer, procedural,
};
use ferro_testkit::{RgbaImage, SheetCell, SheetOptions, contact_sheet};
use look::{init_logging, parse_size};

const USAGE: &str = "usage: bake [OUTPUT_DIR] [--samples N] [--bounces N] [--threads N] \
                     [--seed N] [--render] [--size WxH] [--style FILE] [--software]";

struct Options {
    out: PathBuf,
    request: AdapterRequest,
    settings: BakeSettings,
    render: bool,
    width: u32,
    height: u32,
    style: Option<PathBuf>,
}

/// The courtyard grid: about 1 m apart, x and z from 5 cm inside the walls, y from just under
/// the floor.
fn courtyard_grid() -> BakeSettings {
    BakeSettings::new([-8.05, -0.25, -8.05], [8.05, 3.75, 4.0], [17, 5, 13])
}

fn number<T: std::str::FromStr>(name: &str, value: Option<String>) -> Result<T, String> {
    let value = value.unwrap_or_default();
    value
        .parse()
        .map_err(|_| format!("{name} expects a number, found `{value}`"))
}

fn options() -> Result<Option<Options>, Box<dyn Error>> {
    let mut options = Options {
        out: PathBuf::from("target/bake"),
        request: AdapterRequest::from_env(),
        settings: courtyard_grid(),
        render: false,
        width: 960,
        height: 540,
        style: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--samples" => options.settings.samples_per_probe = number(&arg, args.next())?,
            "--bounces" => options.settings.bounces = number(&arg, args.next())?,
            "--threads" => options.settings.threads = number(&arg, args.next())?,
            "--seed" => options.settings.seed = number(&arg, args.next())?,
            "--render" => options.render = true,
            "--style" => options.style = Some(PathBuf::from(args.next().unwrap_or_default())),
            "--software" => options.request = options.request.software(),
            "--size" => {
                let value = args.next().unwrap_or_default();
                (options.width, options.height) = parse_size(&value)
                    .ok_or_else(|| format!("--size expects WIDTHxHEIGHT, found `{value}`"))?;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            path if !path.starts_with("--") => options.out = PathBuf::from(path),
            other => return Err(format!("unknown option `{other}`; {USAGE}").into()),
        }
    }
    Ok(Some(options))
}

fn main() -> ExitCode {
    init_logging();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

/// The shape of every reference instance (its mesh was uploaded to the GPU only), or `None`
/// for a name this example does not know.
fn mesh_of(name: &str) -> Option<MeshData> {
    let block = |x, y, z| procedural::block(Vec3::new(x, y, z));
    Some(match name {
        "floor" => procedural::plane(24.0, 24.0),
        "wall_north" => block(16.0, 3.6, 0.4),
        "wall_west" => block(0.4, 3.6, 12.4),
        "wall_inner" => block(0.4, 3.6, 4.0),
        "wall_east" => block(0.4, 3.6, 6.0),
        "cover" => block(2.4, 1.0, 0.6),
        "sign" | "sign_frame" | "lamp_warm" | "lamp_spot" => procedural::cube(1.0),
        crate_name if crate_name.starts_with("crate_") => procedural::cube(1.0),
        barrel if barrel.starts_with("barrel_") => procedural::cylinder(0.35, 1.0, 32),
        pipe if pipe.starts_with("pipe_") => procedural::cylinder(0.06, 1.0, 16),
        reference::ENEMY => procedural::capsule(0.32, 1.16, 32, 12),
        _ => return None,
    })
}

/// The CPU data of the albedo texture of a reference instance (its material holds only the
/// handle of the GPU copy), `None` for instances without one.
fn albedo_of<'a>(name: &str, textures: &'a ReferenceTextures) -> Option<&'a TextureData> {
    match name {
        "floor" => Some(&textures.floor),
        wall if wall.starts_with("wall_") => Some(&textures.wall),
        crate_name if crate_name.starts_with("crate_") => Some(&textures.crate_planks),
        "sign" => Some(&textures.sign),
        "letter_a" => Some(&textures.letter),
        _ => None,
    }
}

/// The bake input of the reference scene: its instances with their own materials, its sun,
/// lights and HDR sky.
fn bake_scene(
    renderer: &Renderer,
    reference: &ReferenceScene,
) -> Result<BakeScene, Box<dyn Error>> {
    let textures = reference::textures();
    let sky = EquirectImage::from_texture(&reference::sky_image(reference::SKY_WIDTH))?;
    let mut scene = BakeScene {
        sun: reference.scene.sun,
        lights: reference.scene.lights.clone(),
        environment: BakeEnvironment::Map {
            image: sky,
            intensity: 1.0,
            rotation_degrees: 0.0,
        },
        ..BakeScene::default()
    };
    for (instance, name) in reference.scene.instances.iter().zip(&reference.names) {
        let desc = renderer
            .material(instance.material)
            .ok_or_else(|| format!("reference instance `{name}`: no material"))?;
        let material = BakeMaterial::from_textures(desc, albedo_of(name, &textures), None)
            .map_err(|err| format!("reference instance `{name}`: {err}"))?;
        // Transparent surfaces cast no shadow and bounce no light.
        let Some(material) = material else {
            continue;
        };
        let mesh = mesh_of(name).ok_or_else(|| format!("unknown reference instance `{name}`"))?;
        let triangles = u32::try_from(mesh.indices.len() / 3)?;
        let uploaded = renderer.mesh_triangles(instance.mesh);
        if uploaded != Some(triangles) {
            return Err(format!(
                "reference instance `{name}`: the renderer's mesh has {uploaded:?} triangles, \
                 the copy of this example {triangles}"
            )
            .into());
        }
        let index = u32::try_from(scene.materials.len())?;
        scene.materials.push(material);
        scene.add_mesh(&mesh, instance.transform, index)?;
    }
    Ok(scene)
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<(), Box<dyn Error>> {
    let mut json = serde_json::to_string_pretty(value)?;
    json.push('\n');
    std::fs::write(path, json)?;
    Ok(())
}

fn rgba(capture: &Capture) -> Result<RgbaImage, Box<dyn Error>> {
    let image = &capture.image;
    RgbaImage::from_raw(image.width(), image.height(), image.pixels().to_vec())
        .ok_or_else(|| "a capture with an unexpected size".into())
}

/// Renders every camera without and with the probes, final image and `probes` view.
fn render(
    renderer: &mut Renderer,
    reference: &ReferenceScene,
    grid: &ferro_render::ProbeGrid,
    options: &Options,
) -> Result<(), Box<dyn Error>> {
    let probes = renderer.add_probe_grid("baked/style_reference.probes", grid)?;
    let look = look::base_settings(options.style.as_deref(), renderer)?;
    look.validate()?;
    let view = RenderSettings {
        debug_view: DebugView::Probes,
        ..look.clone()
    };
    let mut images = Vec::new();
    for camera in &reference.cameras {
        let plain = reference
            .seen_from(camera.name)
            .ok_or("a reference camera")?;
        let baked = RenderScene {
            probes: Some(probes),
            ..plain.clone()
        };
        let shots = [
            (camera.name.to_owned(), &plain, look.clone()),
            (format!("{}-baked", camera.name), &baked, look.clone()),
            (format!("{}-probes", camera.name), &plain, view.clone()),
            (
                format!("{}-probes-baked", camera.name),
                &baked,
                view.clone(),
            ),
        ];
        for (name, scene, settings) in shots {
            let capture = renderer.capture(scene, &settings, options.width, options.height)?;
            let path = options.out.join(format!("{name}.png"));
            capture.write(&path)?;
            println!("wrote {}", path.display());
            images.push((name, rgba(&capture)?));
        }
    }
    let cells: Vec<SheetCell<'_>> = images
        .iter()
        .map(|(label, image)| SheetCell::new(label, image))
        .collect();
    let sheet = contact_sheet(
        &cells,
        &SheetOptions {
            columns: Some(4),
            max_cell: Some([480, 270]),
            title: Some(format!(
                "style reference: environment only and baked probes ({})",
                renderer.adapter_info().name
            )),
            ..SheetOptions::default()
        },
    )?;
    let path = options.out.join("bake-sheet.png");
    ferro_testkit::image_io::save_png(&path, &sheet)?;
    println!("wrote {}", path.display());
    Ok(())
}

fn run() -> Result<(), Box<dyn Error>> {
    let Some(options) = options()? else {
        return Ok(());
    };
    std::fs::create_dir_all(&options.out)?;
    let mut renderer = Renderer::new(Gpu::new(&options.request)?)?;
    let reference = reference::build(&mut renderer)?;
    let scene = bake_scene(&renderer, &reference)?;
    let settings = options.settings;

    let step = AtomicUsize::new(0);
    let progress = |progress: BakeProgress| {
        let tenth = progress.done * 10 / progress.total.max(1);
        if step.fetch_max(tenth, Ordering::Relaxed) < tenth {
            eprintln!("baked {} of {} probes", progress.done, progress.total);
        }
    };
    let output = bake::bake_with_progress(&scene, &settings, &progress)?;
    let report = &output.report;
    println!(
        "{} probes ({} inside geometry), {} triangles, {} BVH nodes, {} samples, {} bounces: \
         {:.2} s tracing on {} threads ({:.1} M rays/s), {:.3} s building",
        report.probes,
        report.invalid_probes.len(),
        report.triangles,
        report.bvh_nodes,
        settings.samples_per_probe,
        settings.bounces,
        report.trace_seconds,
        report.threads,
        report.rays_per_second() / 1.0e6,
        report.build_seconds,
    );
    write_json(&options.out.join("bake-report.json"), report)?;
    let file = output.probe_file(&scene, &settings);
    let path = options.out.join("style_reference.probes");
    file.write(&path).map_err(|d| d.to_string())?;
    println!("wrote {}", path.display());
    if options.render {
        render(&mut renderer, &reference, &output.grid, &options)?;
    }
    Ok(())
}
