//! The contact sheet of an imported model (design §7 step 8, ADR-0133), rendered offscreen with
//! `ferro_render` (no window) and composed with `ferro_testkit::contact_sheet`: the six views of
//! the design, every level of detail side by side and the texture maps, labeled.

mod camera;
mod maps;
mod sheet;
mod wireframe;

use std::collections::BTreeMap;
use std::sync::Arc;

use ferro_assets::pipeline::{PreviewRenderer, PreviewRequest, PreviewView, TextureRole};
use ferro_assets::{AssetDb, ColorSpace, Material, Model, TextureData, TextureFormat};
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
/// The neutral gray of the sky (linear radiance).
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
        let mut scene = GpuScene::new(Renderer::new(gpu).map_err(|error| error.to_string())?);
        scene.upload(&request.model.to_string(), &model, &textures)?;
        let sections = [
            scene.views(&model, &request.views)?,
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
    framing: Option<Framing>,
    captures: BTreeMap<(usize, PreviewView, DebugView), RgbaImage>,
}

impl GpuScene {
    fn new(renderer: Renderer) -> Self {
        Self {
            renderer,
            lods: Vec::new(),
            framing: None,
            captures: BTreeMap::new(),
        }
    }

    /// Uploads the textures, one material per material of the GLB (and one for primitives
    /// without material) and every primitive of every mesh.
    fn upload(&mut self, label: &str, model: &Model, maps: &[Map]) -> Result<(), String> {
        let bc = self.renderer.gpu().features().bc_textures;
        let mut slots: BTreeMap<Option<usize>, Slots> = BTreeMap::new();
        for map in maps {
            let handle = upload_texture(&mut self.renderer, &map.label, &map.texture, bc)?;
            let slot = slots.entry(map.material).or_default();
            match map.role {
                TextureRole::Albedo => slot.albedo = Some(handle),
                TextureRole::Normal => slot.normal = Some(handle),
                TextureRole::Orm => slot.orm = Some(handle),
                // The M3 material has no emissive texture: the map is only shown on the sheet.
                TextureRole::Emissive | TextureRole::Environment => {}
            }
        }
        let default = Material::default();
        let mut materials: BTreeMap<Option<usize>, MaterialHandle> = BTreeMap::new();
        for mesh in &model.meshes {
            for primitive in &mesh.primitives {
                let key = primitive.material;
                if materials.contains_key(&key) {
                    continue;
                }
                let source = key.and_then(|i| model.materials.get(i)).unwrap_or(&default);
                let desc = material_desc(source, slots.get(&key).copied().unwrap_or_default());
                let name = key.map_or_else(|| "none".to_owned(), |i| i.to_string());
                let handle = self
                    .renderer
                    .add_material(&format!("{label} material {name}"), &desc)
                    .map_err(|error| error.to_string())?;
                materials.insert(key, handle);
            }
        }
        for (level, mesh) in model.meshes.iter().enumerate() {
            let mut instances = Vec::with_capacity(mesh.primitives.len());
            for (index, primitive) in mesh.primitives.iter().enumerate() {
                let handle = self
                    .renderer
                    .add_mesh(&format!("{label}#mesh{level}/{index}"), &primitive.data)
                    .map_err(|error| error.to_string())?;
                let material = materials
                    .get(&primitive.material)
                    .copied()
                    .ok_or_else(|| format!("no material for primitive {index} of mesh {level}"))?;
                instances.push(RenderInstance {
                    mesh: handle,
                    material,
                    transform: Mat4::IDENTITY,
                });
            }
            self.lods.push(instances);
        }
        let lod0 = model.meshes.first().map(|lod0| {
            lod0.primitives
                .iter()
                .flat_map(|primitive| primitive.data.positions.iter().copied())
        });
        self.framing = Some(
            lod0.and_then(Framing::new)
                .ok_or_else(|| format!("`{label}` has no vertices in mesh 0 (LOD0)"))?,
        );
        Ok(())
    }

    /// The cells of `views`, all of LOD0.
    fn views(&mut self, model: &Model, views: &[PreviewView]) -> Result<Vec<Cell>, String> {
        let mut cells = Vec::with_capacity(views.len());
        for &view in views {
            let image = match view {
                PreviewView::Wireframe => {
                    let mut image = self.capture(0, view, DebugView::Final)?;
                    let camera = self.framing()?.camera(Framing::direction(view));
                    if let Some(lod0) = model.meshes.first() {
                        wireframe::draw_edges(&mut image, lod0, camera.view_projection(1.0));
                    }
                    image
                }
                PreviewView::Albedo => self.capture(0, view, DebugView::Albedo)?,
                _ => self.capture(0, view, DebugView::Final)?,
            };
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

    fn framing(&self) -> Result<&Framing, String> {
        self.framing
            .as_ref()
            .ok_or_else(|| "the model was not uploaded".to_owned())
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
        let camera = self.framing()?.camera(Framing::direction(view));
        let instances = self
            .lods
            .get(level)
            .cloned()
            .ok_or_else(|| format!("no mesh {level}"))?;
        // The rest of the scene (the ambient light of the M3 renderer, the lights of M4) keeps
        // its defaults, so this builds with both renderer versions (ADR-0133).
        let scene = RenderScene {
            camera,
            sun: camera::sun(&camera),
            sky: Sky::uniform(SKY_GRAY),
            instances,
            ..RenderScene::default()
        };
        let settings = RenderSettings {
            debug_view,
            ..RenderSettings::default()
        };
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

/// The texture handles of one material.
#[derive(Debug, Clone, Copy, Default)]
struct Slots {
    albedo: Option<TextureHandle>,
    normal: Option<TextureHandle>,
    orm: Option<TextureHandle>,
}

/// The renderer's material for a material of the processed GLB: its factors multiply the KTX2
/// maps as in glTF (the normal scale and occlusion strength are in the maps, ADR-0033).
fn material_desc(material: &Material, slots: Slots) -> MaterialDesc {
    let [r, g, b, _] = material.base_color_factor;
    MaterialDesc {
        model: if material.unlit {
            MaterialModel::Unlit
        } else {
            MaterialModel::StandardPbr
        },
        albedo: slots.albedo,
        albedo_tint: [r, g, b],
        normal: slots.normal,
        orm: slots.orm,
        roughness_scale: material.roughness_factor,
        metallic_scale: material.metallic_factor,
        emissive: material
            .emissive_factor
            .map(|channel| channel * material.emissive_strength),
        ..MaterialDesc::default()
    }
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
    use ferro_assets::Material;
    use ferro_render::MaterialModel;

    use super::{Slots, material_desc};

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
}
