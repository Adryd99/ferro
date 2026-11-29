//! The contact sheet of an imported model (design §7 step 8, ADR-0133), rendered offscreen with
//! `ferro_render` (no window) and composed with `ferro_testkit::contact_sheet`: the six views of
//! the design, every level of detail side by side and the texture maps, labeled.

mod camera;
mod maps;
mod sheet;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ferro_assets::pipeline::{PreviewRenderer, PreviewRequest, PreviewView, TextureRole};
use ferro_assets::{AlphaMode, AssetDb, ColorSpace, Material, Model, TextureData, TextureFormat};
use ferro_core::ContentRoot;
use ferro_core::math::Mat4;
use ferro_render::{
    AdapterRequest, DebugView, Gpu, MaterialDesc, MaterialHandle, MaterialModel, RenderInstance,
    RenderScene, RenderSettings, Renderer, Sky, TextureHandle,
};
use ferro_testkit::RgbaImage;

use self::camera::Framing;
use self::sheet::Cell;

/// Side of the square cells, in pixels.
const CELL: u32 = 256;
/// The neutral gray of the sky (linear radiance): the background and, baked as the environment,
/// the indirect light (ADR-0102).
const SKY_GRAY: [f32; 3] = [0.22; 3];

/// Renders the preview of `ferro import` on the GPU chosen by the environment (ADR-0023):
/// `WGPU_BACKEND`, `WGPU_ADAPTER_NAME`, `WGPU_POWER_PREF`.
#[derive(Debug, Clone, Copy, Default)]
pub struct GpuPreview;

impl PreviewRenderer for GpuPreview {
    fn render(&self, root: &ContentRoot, request: &PreviewRequest) -> Result<Vec<u8>, String> {
        let mut db = AssetDb::new(root.clone());
        let model = db
            .model(&request.model)
            .map_err(|error| error.to_string())?;
        let mut textures = Vec::with_capacity(request.textures.len());
        for (material, role, path) in &request.textures {
            let space = match role {
                TextureRole::Albedo | TextureRole::Emissive => ColorSpace::Srgb,
                _ => ColorSpace::Linear,
            };
            let texture = db.texture(path, space).map_err(|error| error.to_string())?;
            textures.push(Map {
                material: *material,
                role: *role,
                label: path.to_string(),
                texture,
            });
        }
        let gpu = Gpu::new(&AdapterRequest::from_env()).map_err(|error| {
            format!("{error}; `ferro import --no-preview` skips the contact sheet")
        })?;
        tracing::info!(adapter = %gpu.info().name, "rendering the contact sheet");
        let renderer = Renderer::new(gpu).map_err(|error| error.to_string())?;
        let mut scene = GpuScene::new(renderer, &request.model.to_string(), &model, &textures)?;
        let sections = [
            scene.views(&request.views)?,
            scene.lods(&model)?,
            map_cells(&textures)?,
        ];
        sheet::compose(&request.title, &sections)
    }
}

/// A texture of the model, loaded as stored.
struct Map {
    material: Option<usize>,
    role: TextureRole,
    label: String,
    texture: Arc<TextureData>,
}

/// The model on the GPU: one instance list per level of detail, and the images rendered so far
/// by mesh, camera and debug view (the three-quarter view of LOD0 serves three cells).
struct GpuScene {
    renderer: Renderer,
    lods: Vec<Vec<RenderInstance>>,
    framing: Framing,
    captures: BTreeMap<(usize, PreviewView, DebugView), RgbaImage>,
}

impl GpuScene {
    /// `model` (labeled `label`) on `renderer`: its textures, one material per material of the
    /// GLB (and one for primitives without material) and every primitive of every mesh.
    fn new(
        mut renderer: Renderer,
        label: &str,
        model: &Model,
        maps: &[Map],
    ) -> Result<Self, String> {
        let lod0 = model.meshes.first().map(|lod0| {
            lod0.primitives
                .iter()
                .flat_map(|primitive| primitive.data.positions.iter().copied())
        });
        let framing = lod0
            .and_then(Framing::new)
            .ok_or_else(|| format!("`{label}` has no vertices in mesh 0 (LOD0)"))?;
        let slots = upload_textures(&mut renderer, maps)?;
        let materials = upload_materials(&mut renderer, label, model, &slots)?;
        let mut lods = Vec::with_capacity(model.meshes.len());
        for (level, mesh) in model.meshes.iter().enumerate() {
            let mut instances = Vec::with_capacity(mesh.primitives.len());
            for (index, primitive) in mesh.primitives.iter().enumerate() {
                let handle = renderer
                    .add_mesh(&format!("{label}#mesh{level}/{index}"), &primitive.data)
                    .map_err(|error| error.to_string())?;
                let material = materials
                    .get(&primitive.material)
                    .copied()
                    .ok_or_else(|| format!("no material for primitive {index} of mesh {level}"))?;
                instances.push(RenderInstance::new(handle, material, Mat4::IDENTITY));
            }
            lods.push(instances);
        }
        Ok(Self {
            renderer,
            lods,
            framing,
            captures: BTreeMap::new(),
        })
    }

    /// The cells of `views`, all of LOD0.
    fn views(&mut self, views: &[PreviewView]) -> Result<Vec<Cell>, String> {
        let mut cells = Vec::with_capacity(views.len());
        for &view in views {
            let image = self.capture(0, view, debug_view(view))?;
            cells.push(Cell::new(view.name(), image));
        }
        Ok(cells)
    }

    /// Every level of detail from the three-quarter view, with its triangle count; none for a
    /// model without levels beyond LOD0.
    fn lods(&mut self, model: &Model) -> Result<Vec<Cell>, String> {
        if model.meshes.len() < 2 {
            return Ok(Vec::new());
        }
        let mut cells = Vec::with_capacity(model.meshes.len());
        for (level, mesh) in model.meshes.iter().enumerate() {
            let image = self.capture(level, PreviewView::ThreeQuarter, DebugView::Final)?;
            let name = mesh.name.clone().unwrap_or_else(|| format!("lod{level}"));
            cells.push(Cell::new(
                format!("{name} {} tris", mesh.triangle_count()),
                image,
            ));
        }
        Ok(cells)
    }

    /// Mesh `level` seen from the camera of `view`, with the neutral sun and sky.
    fn capture(
        &mut self,
        level: usize,
        view: PreviewView,
        debug_view: DebugView,
    ) -> Result<RgbaImage, String> {
        let camera_view = match view {
            PreviewView::Wireframe | PreviewView::Albedo => PreviewView::ThreeQuarter,
            other => other,
        };
        let key = (level, camera_view, debug_view);
        if let Some(image) = self.captures.get(&key) {
            return Ok(image.clone());
        }
        let image = self.render(level, camera_view, debug_view)?;
        self.captures.insert(key, image.clone());
        Ok(image)
    }

    fn render(
        &mut self,
        level: usize,
        view: PreviewView,
        debug_view: DebugView,
    ) -> Result<RgbaImage, String> {
        let camera = self.framing.camera(Framing::direction(view));
        let instances = self
            .lods
            .get(level)
            .cloned()
            .ok_or_else(|| format!("no mesh {level}"))?;
        // Neutral light (ADR-0133): the white sun and the uniform gray sky, which without an HDRI
        // or probes is also the indirect light; no local lights.
        let scene = RenderScene {
            camera,
            sun: camera::sun(&camera),
            sky: Sky::uniform(SKY_GRAY),
            environment: None,
            probes: None,
            lights: Vec::new(),
            instances,
            // No particles or decals in a preview (ADR-0150, ADR-0153).
            ..RenderScene::default()
        };
        // The default style without the post chain (bloom, grading, vignette, sharpening): the
        // asset, not the look of a game.
        let settings = RenderSettings::with_view(debug_view).without_post();
        let capture = self
            .renderer
            .capture(&scene, &settings, CELL, CELL)
            .map_err(|error| error.to_string())?;
        let image = capture.image;
        let (width, height) = (image.width(), image.height());
        RgbaImage::from_raw(width, height, image.pixels().to_vec())
            .ok_or_else(|| format!("a {width}x{height} capture has the wrong size"))
    }
}

/// What the cell of `view` shows: the renderer's albedo and wireframe views (ADR-0101) for those
/// two cells, the final image for the others.
fn debug_view(view: PreviewView) -> DebugView {
    match view {
        PreviewView::Wireframe => DebugView::Wireframe,
        PreviewView::Albedo => DebugView::Albedo,
        PreviewView::Front | PreviewView::Side | PreviewView::Back | PreviewView::ThreeQuarter => {
            DebugView::Final
        }
    }
}

/// The texture handles of one material.
#[derive(Debug, Clone, Copy, Default)]
struct Slots {
    albedo: Option<TextureHandle>,
    normal: Option<TextureHandle>,
    orm: Option<TextureHandle>,
}

/// The renderer's material for a material of the processed GLB: its factors multiply the KTX2
/// maps as in glTF (the normal scale and occlusion strength are in the maps, ADR-0033), and its
/// alpha mode picks the model (ADR-0101): `MASK` is `Foliage`, `BLEND` is `Transparent`.
fn material_desc(material: &Material, slots: Slots) -> MaterialDesc {
    let [r, g, b, alpha] = material.base_color_factor;
    let model = match (material.unlit, material.alpha_mode) {
        (true, _) => MaterialModel::Unlit,
        (false, AlphaMode::Opaque) => MaterialModel::StandardPbr,
        (false, AlphaMode::Mask) => MaterialModel::Foliage,
        (false, AlphaMode::Blend) => MaterialModel::Transparent,
    };
    // glTF compares the texture's alpha times the factor's with the cutoff; the renderer
    // compares the texture's alone.
    let alpha_cutoff = if alpha > 0.0 {
        (material.alpha_cutoff / alpha).clamp(0.0, 1.0)
    } else {
        1.0
    };
    MaterialDesc {
        model,
        albedo: slots.albedo,
        albedo_tint: [r, g, b],
        normal: slots.normal,
        orm: slots.orm,
        roughness_scale: material.roughness_factor,
        metallic_scale: material.metallic_factor,
        emissive: material
            .emissive_factor
            .map(|channel| channel * material.emissive_strength),
        alpha_cutoff,
        opacity: alpha.clamp(0.0, 1.0),
        ..MaterialDesc::default()
    }
}

/// Uploads the maps and sorts them into the texture slots of their materials. The renderer's
/// material has no emissive texture: that map is only shown on the sheet.
fn upload_textures(
    renderer: &mut Renderer,
    maps: &[Map],
) -> Result<BTreeMap<Option<usize>, Slots>, String> {
    let bc = renderer.gpu().features().bc_textures;
    let mut slots: BTreeMap<Option<usize>, Slots> = BTreeMap::new();
    for map in maps {
        let slot = slots.entry(map.material).or_default();
        let target = match map.role {
            TextureRole::Albedo => &mut slot.albedo,
            TextureRole::Normal => &mut slot.normal,
            TextureRole::Orm => &mut slot.orm,
            TextureRole::Emissive | TextureRole::Environment => continue,
        };
        *target = Some(upload_texture(renderer, &map.label, &map.texture, bc)?);
    }
    Ok(slots)
}

/// One material for every material the primitives of `model` use (the glTF default for
/// primitives without one), with the textures of `slots`.
fn upload_materials(
    renderer: &mut Renderer,
    label: &str,
    model: &Model,
    slots: &BTreeMap<Option<usize>, Slots>,
) -> Result<BTreeMap<Option<usize>, MaterialHandle>, String> {
    let default = Material::default();
    let used: BTreeSet<Option<usize>> = model
        .meshes
        .iter()
        .flat_map(|mesh| mesh.primitives.iter().map(|primitive| primitive.material))
        .collect();
    let mut materials = BTreeMap::new();
    for key in used {
        let source = key.and_then(|i| model.materials.get(i)).unwrap_or(&default);
        let desc = material_desc(source, slots.get(&key).copied().unwrap_or_default());
        let name = key.map_or_else(|| "none".to_owned(), |i| i.to_string());
        let handle = renderer
            .add_material(&format!("{label} material {name}"), &desc)
            .map_err(|error| error.to_string())?;
        materials.insert(key, handle);
    }
    Ok(materials)
}

/// Uploads `texture`, decoded to RGBA8 with all its mips when it is block-compressed and the
/// adapter has no BC support.
fn upload_texture(
    renderer: &mut Renderer,
    label: &str,
    texture: &TextureData,
    bc: bool,
) -> Result<TextureHandle, String> {
    let decoded;
    let upload = if texture.format.is_compressed() && !bc {
        decoded = decompressed(texture)?;
        &decoded
    } else {
        texture
    };
    renderer
        .add_texture(label, upload)
        .map_err(|error| error.to_string())
}

/// `texture` with every level decoded to RGBA8 (sRGB stays sRGB).
fn decompressed(texture: &TextureData) -> Result<TextureData, String> {
    let mips = (0..texture.mips.len())
        .map(|level| {
            ferro_assets::pipeline::decompress_level(texture, level)
                .map(|image| image.into_pixels())
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(TextureData {
        layers: 1,
        cube: false,
        format: if texture.format.is_srgb() {
            TextureFormat::Rgba8UnormSrgb
        } else {
            TextureFormat::Rgba8Unorm
        },
        mips,
        ..*texture
    })
}

/// The cells of the texture maps, material by material in role order (the order of the
/// request, ADR-0032).
fn map_cells(maps: &[Map]) -> Result<Vec<Cell>, String> {
    let first = maps.first().map(|map| map.material);
    let several = maps.iter().any(|map| Some(map.material) != first);
    maps.iter()
        .filter(|map| TextureRole::MATERIAL.contains(&map.role))
        .map(|map| {
            let image = maps::map_image(&map.texture, map.role, CELL)?;
            let label = maps::map_label(map.material, several, map.role, &map.texture);
            Ok(Cell::new(label, image))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::sync::Arc;

    use ferro_assets::pipeline::{
        BcFormat, PreviewRenderer, PreviewRequest, PreviewView, TextureRole, compress_levels,
    };
    use ferro_assets::{
        AlphaMode, ColorSpace, Material, Mesh, Mips, Model, Node, Primitive, Rgba8Image,
        TextureData, TextureFormat, write_content, write_glb, write_ktx2,
    };
    use ferro_core::{AssetPath, ContentRoot};
    use ferro_render::{DebugView, MaterialModel};

    use super::{GpuPreview, Map, Slots, debug_view, decompressed, map_cells, material_desc};

    fn asset(text: &str) -> AssetPath {
        AssetPath::parse(text).expect("valid path")
    }

    /// A 16 px texture of one color with its mips: BC7 or RGBA8 in `space`.
    fn texture(rgba: [u8; 4], space: ColorSpace, bc7: bool) -> TextureData {
        let image = Rgba8Image::filled(16, 16, rgba).expect("valid");
        let plain = image.to_texture(space, Mips::Full);
        if !bc7 {
            return plain;
        }
        let levels: Vec<Rgba8Image> = (0..plain.mips.len())
            .map(|level| {
                let (w, h) = plain.level_extent(level);
                Rgba8Image::new(w, h, plain.mips[level].clone()).expect("level")
            })
            .collect();
        compress_levels(&levels, BcFormat::Bc7Srgb, 1)
    }

    fn map(material: Option<usize>, role: TextureRole, texture: TextureData) -> Map {
        Map {
            material,
            role,
            label: format!("{role}"),
            texture: Arc::new(texture),
        }
    }

    #[test]
    fn map_cells_name_the_material_when_there_are_several() {
        let red = || texture([200, 30, 30, 255], ColorSpace::Srgb, false);
        let one = [map(Some(0), TextureRole::Albedo, red())];
        let cells = map_cells(&one).expect("cells");
        assert_eq!(cells[0].label, "albedo 16 px");
        assert_eq!(
            cells[0].image.dimensions(),
            (256, 256),
            "enlarged to the cell"
        );
        let several = [
            map(Some(0), TextureRole::Albedo, red()),
            map(Some(1), TextureRole::Orm, red()),
            map(None, TextureRole::Normal, red()),
            map(None, TextureRole::Environment, red()),
        ];
        let labels: Vec<String> = map_cells(&several)
            .expect("cells")
            .into_iter()
            .map(|cell| cell.label)
            .collect();
        assert_eq!(
            labels,
            ["m0 albedo 16 px", "m1 orm 16 px", "none normal 16 px"]
        );
    }

    #[test]
    fn block_compressed_textures_decompress_for_adapters_without_bc() {
        let bc7 = texture([10, 120, 240, 255], ColorSpace::Srgb, true);
        let plain = decompressed(&bc7).expect("decoded");
        assert_eq!(plain.format, TextureFormat::Rgba8UnormSrgb);
        assert_eq!(plain.mips.len(), bc7.mips.len());
        assert_eq!(plain.validate(), Ok(()));
        let pixel = &plain.mips[0][..4];
        assert!(pixel[2].abs_diff(240) < 6 && pixel[3] == 255, "{pixel:?}");
    }

    /// A processed model with two levels of detail of three cubes, drawn with material 0,
    /// material 1 and no material, and maps for some of them.
    fn processed(root: &ContentRoot) -> PreviewRequest {
        let cube = |x: f32| {
            let mut data = ferro_render::procedural::cube(0.8);
            for position in &mut data.positions {
                position[0] += x;
                position[1] += 0.4;
            }
            data
        };
        let lod = |name: &str| Mesh {
            name: Some(name.to_owned()),
            primitives: [Some(0), Some(1), None]
                .into_iter()
                .zip([-1.0, 0.0, 1.0])
                .map(|(material, x)| Primitive {
                    data: cube(x),
                    material,
                })
                .collect(),
        };
        let model = Model {
            meshes: vec![lod("lod0"), lod("lod1")],
            materials: vec![
                Material {
                    metallic_factor: 0.0,
                    ..Material::default()
                },
                Material {
                    base_color_factor: [0.3, 0.6, 1.0, 1.0],
                    metallic_factor: 0.0,
                    ..Material::default()
                },
            ],
            nodes: vec![Node {
                name: Some("cubes".to_owned()),
                mesh: Some(0),
                ..Node::default()
            }],
            scene: vec![0],
            ..Model::default()
        };
        let glb = asset("processed/props/cubes.glb");
        write_content(root, &glb, &write_glb(&model).expect("glb")).expect("write");
        let maps = [
            (
                Some(0),
                TextureRole::Albedo,
                [220, 120, 40, 255],
                ColorSpace::Srgb,
                true,
            ),
            (
                Some(1),
                TextureRole::Albedo,
                [40, 200, 90, 255],
                ColorSpace::Srgb,
                true,
            ),
            (
                Some(1),
                TextureRole::Orm,
                [255, 140, 0, 255],
                ColorSpace::Linear,
                false,
            ),
            (
                None,
                TextureRole::Normal,
                [128, 128, 255, 255],
                ColorSpace::Linear,
                false,
            ),
        ];
        let mut textures = Vec::new();
        for (index, (material, role, rgba, space, bc7)) in maps.into_iter().enumerate() {
            let path = asset(&format!("processed/props/cubes_{index}_{role}.ktx2"));
            let bytes = write_ktx2(&texture(rgba, space, bc7)).expect("ktx2");
            write_content(root, &path, &bytes).expect("write");
            textures.push((material, role, path));
        }
        PreviewRequest {
            model: glb,
            textures,
            views: PreviewView::ALL.to_vec(),
            title: "cubes".to_owned(),
            output: asset("processed/previews/props/cubes.png"),
        }
    }

    #[test]
    fn several_materials_and_primitives_without_one_are_drawn() {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = ContentRoot::new(dir.path());
        let request = processed(&root);
        let png = match GpuPreview.render(&root, &request) {
            Ok(png) => png,
            Err(reason) if reason.starts_with("no GPU adapter") => {
                let required = std::env::var("FERRO_GPU_REQUIRE")
                    .is_ok_and(|value| matches!(value.trim(), "1" | "true"));
                assert!(!required, "FERRO_GPU_REQUIRE is set: {reason}");
                let _ = writeln!(std::io::stderr(), "skipped a GPU preview test: {reason}");
                return;
            }
            Err(reason) => panic!("{reason}"),
        };
        let sheet = image::load_from_memory(&png).expect("a PNG").to_rgba8();
        // Three rows of six 256 px cells: the views, two levels of detail, four maps.
        assert_eq!(sheet.dimensions(), (8 + 6 * 264, 24 + 8 + 3 * 284));
        let center = |column: u32, row: u32| {
            sheet
                .get_pixel(8 + column * 264 + 128, 32 + row * 284 + 128)
                .0
        };
        let background = [24, 24, 24, 255];
        for column in 0..6 {
            assert_ne!(center(column, 0), background, "view {column}");
            assert_eq!(center(column, 1) == background, column >= 2, "lod {column}");
            assert_eq!(center(column, 2) == background, column >= 4, "map {column}");
        }
        // The middle cube of the front view has material 1: its albedo map (green) times its
        // blue tint.
        let middle = center(0, 0);
        assert!(middle[1] > middle[0] && middle[2] > middle[0], "{middle:?}");
    }

    #[test]
    fn materials_keep_the_factors_of_the_glb() {
        let material = Material {
            base_color_factor: [0.5, 0.25, 0.125, 1.0],
            metallic_factor: 0.0,
            roughness_factor: 0.8,
            emissive_factor: [1.0, 0.5, 0.0],
            emissive_strength: 2.0,
            ..Material::default()
        };
        let desc = material_desc(&material, Slots::default());
        assert_eq!(desc.model, MaterialModel::StandardPbr);
        assert_eq!(desc.albedo_tint, [0.5, 0.25, 0.125]);
        assert_eq!((desc.roughness_scale, desc.metallic_scale), (0.8, 0.0));
        assert_eq!(desc.emissive, [2.0, 1.0, 0.0]);
        assert_eq!(desc.normal_strength, 1.0);
        assert!(desc.albedo.is_none() && desc.validate().is_ok());
        let unlit = Material {
            unlit: true,
            ..Material::default()
        };
        assert_eq!(
            material_desc(&unlit, Slots::default()).model,
            MaterialModel::Unlit
        );
    }

    #[test]
    fn alpha_modes_pick_the_foliage_and_transparent_models() {
        let mask = Material {
            alpha_mode: AlphaMode::Mask,
            alpha_cutoff: 0.4,
            base_color_factor: [1.0, 1.0, 1.0, 0.8],
            ..Material::default()
        };
        let desc = material_desc(&mask, Slots::default());
        assert_eq!(desc.model, MaterialModel::Foliage);
        // 0.8 times the texture's alpha below 0.4: the texture's alpha below 0.5.
        assert!(
            (desc.alpha_cutoff - 0.5).abs() < 1e-6,
            "{}",
            desc.alpha_cutoff
        );
        assert!(desc.validate().is_ok());
        let invisible = Material {
            base_color_factor: [1.0, 1.0, 1.0, 0.0],
            ..mask.clone()
        };
        assert_eq!(
            material_desc(&invisible, Slots::default()).alpha_cutoff,
            1.0
        );
        let glass = Material {
            alpha_mode: AlphaMode::Blend,
            base_color_factor: [0.2, 0.4, 0.6, 0.25],
            ..Material::default()
        };
        let desc = material_desc(&glass, Slots::default());
        assert_eq!(desc.model, MaterialModel::Transparent);
        assert_eq!(desc.opacity, 0.25);
        assert_eq!(desc.albedo_tint, [0.2, 0.4, 0.6]);
        assert_eq!(
            material_desc(&Material::default(), Slots::default()).model,
            MaterialModel::StandardPbr
        );
    }

    #[test]
    fn the_albedo_and_wireframe_cells_use_the_renderer_views() {
        let views: Vec<DebugView> = PreviewView::ALL.into_iter().map(debug_view).collect();
        assert_eq!(
            views,
            [
                DebugView::Final,
                DebugView::Final,
                DebugView::Final,
                DebugView::Final,
                DebugView::Wireframe,
                DebugView::Albedo,
            ]
        );
    }
}
