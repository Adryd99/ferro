//! Writing a [`Model`] as binary glTF (GLB), deterministically: same model, same bytes.
//!
//! Every primitive writes POSITION (with min/max), NORMAL, TEXCOORD_0, TANGENT (if present)
//! and 32-bit indices, each in its own buffer view; images are embedded as PNG; one texture
//! per image with the default sampler. JSON keys are sorted (`serde_json` maps).

use std::borrow::Cow;

use image::ImageEncoder as _;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use serde_json::{Map, Value, json};

use crate::gltf_read::GltfError;
use crate::mesh::MeshData;
use crate::model::{AlphaMode, Material, Model, TextureRef};

/// The `asset.generator` string written into every file.
pub const GENERATOR: &str = "ferro_assets";

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;

/// Collects the binary chunk, buffer views and accessors while the JSON is built.
#[derive(Default)]
struct Builder {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Builder {
    /// Appends `bytes` as a new buffer view (4-byte aligned) and returns its index.
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let mut view =
            json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len()});
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.bin.extend_from_slice(bytes);
        self.views.push(view);
        self.views.len() - 1
    }

    /// Appends float vectors (`kind` is `VEC2`, `VEC3`, `VEC4`) and returns the accessor index.
    fn floats<const N: usize>(&mut self, values: &[[f32; N]], kind: &str, bounds: bool) -> usize {
        let bytes: Vec<u8> = values
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let view = self.view(&bytes, Some(ARRAY_BUFFER));
        let mut accessor = json!({
            "bufferView": view, "componentType": FLOAT, "count": values.len(), "type": kind
        });
        if bounds && let Some(first) = values.first() {
            let (min, max) = values.iter().fold((*first, *first), |(mut lo, mut hi), v| {
                for axis in 0..N {
                    lo[axis] = lo[axis].min(v[axis]);
                    hi[axis] = hi[axis].max(v[axis]);
                }
                (lo, hi)
            });
            accessor["min"] = json!(min.as_slice());
            accessor["max"] = json!(max.as_slice());
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn indices(&mut self, indices: &[u32]) -> usize {
        let bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
        self.accessors.push(json!({
            "bufferView": view, "componentType": UNSIGNED_INT, "count": indices.len(), "type": "SCALAR"
        }));
        self.accessors.len() - 1
    }
}

/// Writes `model` as a GLB file. Fails if the model references missing meshes, materials or
/// images, or holds invalid or non-finite mesh data.
pub fn write_glb(model: &Model) -> Result<Vec<u8>, GltfError> {
    check_references(model)?;
    let mut builder = Builder::default();
    let mut root = Map::new();
    root.insert(
        "asset".to_owned(),
        json!({"version": "2.0", "generator": GENERATOR}),
    );

    let mut meshes = Vec::new();
    for (mesh_index, mesh) in model.meshes.iter().enumerate() {
        let mut primitives = Vec::new();
        for (primitive_index, primitive) in mesh.primitives.iter().enumerate() {
            check_mesh_data(&primitive.data).map_err(|reason| {
                GltfError::Write(format!(
                    "mesh {mesh_index} primitive {primitive_index} {reason}"
                ))
            })?;
            primitives.push(write_primitive(
                &mut builder,
                &primitive.data,
                primitive.material,
            ));
        }
        let mut value = json!({"primitives": primitives});
        if let Some(name) = &mesh.name {
            value["name"] = json!(name);
        }
        meshes.push(value);
    }

    let mut images = Vec::new();
    for (index, image) in model.images.iter().enumerate() {
        let png = encode_png(
            image.image.width(),
            image.image.height(),
            image.image.pixels(),
        )
        .map_err(|reason| GltfError::Write(format!("image {index}: {reason}")))?;
        let view = builder.view(&png, None);
        let mut value = json!({"bufferView": view, "mimeType": "image/png"});
        if let Some(name) = &image.name {
            value["name"] = json!(name);
        }
        images.push(value);
    }
    let textures: Vec<Value> = (0..model.images.len())
        .map(|source| json!({"source": source}))
        .collect();

    let mut extensions_used = Vec::new();
    let materials: Vec<Value> = model
        .materials
        .iter()
        .map(|m| write_material(m, &mut extensions_used))
        .collect();
    extensions_used.sort_unstable();
    extensions_used.dedup();

    let nodes: Vec<Value> = model.nodes.iter().map(write_node).collect();

    insert_array(
        &mut root,
        "accessors",
        std::mem::take(&mut builder.accessors),
    );
    insert_array(&mut root, "bufferViews", std::mem::take(&mut builder.views));
    if !builder.bin.is_empty() {
        builder.bin.resize(builder.bin.len().next_multiple_of(4), 0);
        root.insert(
            "buffers".to_owned(),
            json!([{"byteLength": builder.bin.len()}]),
        );
    }
    insert_array(
        &mut root,
        "extensionsUsed",
        extensions_used.into_iter().map(Value::from).collect(),
    );
    insert_array(&mut root, "images", images);
    insert_array(&mut root, "materials", materials);
    insert_array(&mut root, "meshes", meshes);
    insert_array(&mut root, "nodes", nodes);
    if !model.scene.is_empty() {
        root.insert("scene".to_owned(), json!(0));
        root.insert("scenes".to_owned(), json!([{"nodes": model.scene}]));
    }
    insert_array(&mut root, "textures", textures);

    let json = serde_json::to_vec(&Value::Object(root))
        .map_err(|error| GltfError::Write(error.to_string()))?;
    let length = 12 + 8 + json.len().next_multiple_of(4) + 8 + builder.bin.len();
    let glb = gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: u32::try_from(length)
                .map_err(|_| GltfError::Write(format!("{length} bytes exceed the GLB limit")))?,
        },
        json: Cow::Owned(json),
        bin: (!builder.bin.is_empty()).then_some(Cow::Owned(builder.bin)),
    };
    glb.to_vec()
        .map_err(|error| GltfError::Write(error.to_string()))
}

/// glTF arrays must not be empty: empty ones are left out.
fn insert_array(root: &mut Map<String, Value>, key: &str, values: Vec<Value>) {
    if !values.is_empty() {
        root.insert(key.to_owned(), Value::Array(values));
    }
}

fn write_primitive(builder: &mut Builder, data: &MeshData, material: Option<usize>) -> Value {
    let mut attributes = Map::new();
    attributes.insert(
        "POSITION".to_owned(),
        json!(builder.floats(&data.positions, "VEC3", true)),
    );
    attributes.insert(
        "NORMAL".to_owned(),
        json!(builder.floats(&data.normals, "VEC3", false)),
    );
    attributes.insert(
        "TEXCOORD_0".to_owned(),
        json!(builder.floats(&data.uvs, "VEC2", false)),
    );
    if !data.tangents.is_empty() {
        attributes.insert(
            "TANGENT".to_owned(),
            json!(builder.floats(&data.tangents, "VEC4", false)),
        );
    }
    let mut primitive =
        json!({"attributes": attributes, "indices": builder.indices(&data.indices)});
    if let Some(material) = material {
        primitive["material"] = json!(material);
    }
    primitive
}

fn texture_info(texture: &TextureRef) -> Value {
    let mut info = json!({"index": texture.image});
    if texture.tex_coord != 0 {
        info["texCoord"] = json!(texture.tex_coord);
    }
    info
}

fn write_material(material: &Material, extensions_used: &mut Vec<&'static str>) -> Value {
    let mut pbr = json!({
        "baseColorFactor": material.base_color_factor,
        "metallicFactor": material.metallic_factor,
        "roughnessFactor": material.roughness_factor,
    });
    if let Some(texture) = &material.base_color_texture {
        pbr["baseColorTexture"] = texture_info(texture);
    }
    if let Some(texture) = &material.metallic_roughness_texture {
        pbr["metallicRoughnessTexture"] = texture_info(texture);
    }
    let mut value = json!({
        "pbrMetallicRoughness": pbr,
        "emissiveFactor": material.emissive_factor,
        "alphaMode": match material.alpha_mode {
            AlphaMode::Opaque => "OPAQUE",
            AlphaMode::Mask => "MASK",
            AlphaMode::Blend => "BLEND",
        },
        "doubleSided": material.double_sided,
    });
    if material.alpha_mode == AlphaMode::Mask {
        value["alphaCutoff"] = json!(material.alpha_cutoff);
    }
    if let Some(name) = &material.name {
        value["name"] = json!(name);
    }
    if let Some(texture) = &material.normal_texture {
        let mut info = texture_info(texture);
        info["scale"] = json!(material.normal_scale);
        value["normalTexture"] = info;
    }
    if let Some(texture) = &material.occlusion_texture {
        let mut info = texture_info(texture);
        info["strength"] = json!(material.occlusion_strength);
        value["occlusionTexture"] = info;
    }
    if let Some(texture) = &material.emissive_texture {
        value["emissiveTexture"] = texture_info(texture);
    }
    let mut extensions = Map::new();
    if material.emissive_strength != 1.0 {
        extensions.insert(
            "KHR_materials_emissive_strength".to_owned(),
            json!({"emissiveStrength": material.emissive_strength}),
        );
        extensions_used.push("KHR_materials_emissive_strength");
    }
    if material.unlit {
        extensions.insert("KHR_materials_unlit".to_owned(), json!({}));
        extensions_used.push("KHR_materials_unlit");
    }
    if !extensions.is_empty() {
        value["extensions"] = Value::Object(extensions);
    }
    value
}

fn write_node(node: &crate::model::Node) -> Value {
    let transform = node.transform;
    let mut value = json!({
        "translation": transform.translation.to_array(),
        "rotation": transform.rotation.to_array(),
        "scale": transform.scale.to_array(),
    });
    if let Some(name) = &node.name {
        value["name"] = json!(name);
    }
    if let Some(mesh) = node.mesh {
        value["mesh"] = json!(mesh);
    }
    if !node.children.is_empty() {
        value["children"] = json!(node.children);
    }
    value
}

fn check_references(model: &Model) -> Result<(), GltfError> {
    let fail = |what: String| Err(GltfError::Write(what));
    for (index, mesh) in model.meshes.iter().enumerate() {
        if mesh.primitives.is_empty() {
            return fail(format!("mesh {index} has no primitives"));
        }
        for (primitive_index, primitive) in mesh.primitives.iter().enumerate() {
            if primitive
                .material
                .is_some_and(|m| m >= model.materials.len())
            {
                return fail(format!(
                    "mesh {index} primitive {primitive_index} uses a missing material"
                ));
            }
        }
    }
    for (index, material) in model.materials.iter().enumerate() {
        let textures = [
            material.base_color_texture,
            material.metallic_roughness_texture,
            material.normal_texture,
            material.occlusion_texture,
            material.emissive_texture,
        ];
        if textures
            .iter()
            .flatten()
            .any(|texture| texture.image >= model.images.len())
        {
            return fail(format!("material {index} uses a missing image"));
        }
    }
    for (index, node) in model.nodes.iter().enumerate() {
        if node.mesh.is_some_and(|mesh| mesh >= model.meshes.len())
            || node
                .children
                .iter()
                .any(|&child| child >= model.nodes.len())
        {
            return fail(format!("node {index} references a missing mesh or node"));
        }
    }
    if model.scene.iter().any(|&root| root >= model.nodes.len()) {
        return fail("the scene references a missing node".to_owned());
    }
    Ok(())
}

fn check_mesh_data(data: &MeshData) -> Result<(), String> {
    data.validate()
        .map_err(|error| format!("is invalid: {error}"))?;
    if data.positions.is_empty() {
        return Err("has no vertices".to_owned());
    }
    let finite = data.positions.iter().flatten().all(|v| v.is_finite())
        && data.normals.iter().flatten().all(|v| v.is_finite())
        && data.uvs.iter().flatten().all(|v| v.is_finite())
        && data.tangents.iter().flatten().all(|v| v.is_finite());
    if finite {
        Ok(())
    } else {
        Err("has non-finite vertex data".to_owned())
    }
}

/// Deterministic PNG encoding (fixed compression level and filter).
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|error| error.to_string())?;
    Ok(out)
}
