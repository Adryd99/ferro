//! Loading glTF 2.0 files (`.gltf` with external or embedded resources, `.glb`) into a
//! [`Model`] (ADR-0030). Missing normals become smooth normals and missing tangents MikkTSpace
//! tangents, so every primitive has normals, UVs and tangents. Skins, animations, morph
//! targets, vertex colors and texture transforms are skipped and counted in
//! [`Model::ignored`].

use std::borrow::Cow;
use std::path::Path;

use ferro_core::Transform;
use ferro_core::math::{Quat, Vec3};
use gltf::accessor::{DataType, Dimensions, Item, Iter};
use gltf::mesh::Mode;
use gltf::{Accessor, Document, Semantic};
use thiserror::Error;

use crate::decode::{ImageFileFormat, decode_rgba8};
use crate::mesh::MeshData;
use crate::model::{
    AlphaMode, IgnoredFeatures, Material, Mesh, Model, ModelImage, Node, Primitive, TextureRef,
};
use crate::uri::{Uri, parse_uri};

/// Extensions a file may list in `extensionsRequired`: Ferro reads them or they do not affect
/// what it loads.
pub const SUPPORTED_REQUIRED_EXTENSIONS: &[&str] = &[
    "KHR_lights_punctual",
    "KHR_materials_emissive_strength",
    "KHR_materials_unlit",
];

/// Why a glTF file cannot be loaded or written.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GltfError {
    /// The JSON or GLB container is invalid.
    #[error("not a valid glTF 2.0 file: {0}")]
    Parse(String),
    /// The file requires extensions Ferro does not implement.
    #[error("requires {0}, which Ferro does not support; export the model without it")]
    UnsupportedExtension(String),
    /// A URI is neither relative nor a base64 `data:` URI.
    #[error("URI `{uri}` {reason}")]
    BadUri {
        /// The URI as written.
        uri: String,
        /// What is wrong with it.
        reason: String,
    },
    /// An external file could not be read.
    #[error("cannot read `{uri}`: {reason}")]
    Resource {
        /// The URI as written.
        uri: String,
        /// The underlying error.
        reason: String,
    },
    /// A buffer is missing or too short.
    #[error("buffer {index} {reason}")]
    Buffer {
        /// Buffer index.
        index: usize,
        /// What is wrong.
        reason: String,
    },
    /// An image cannot be decoded.
    #[error("image {index}: {reason}")]
    Image {
        /// Image index.
        index: usize,
        /// What is wrong.
        reason: String,
    },
    /// A primitive has invalid or unsupported data.
    #[error("mesh {mesh} primitive {primitive} {reason}")]
    Primitive {
        /// Mesh index.
        mesh: usize,
        /// Primitive index within the mesh.
        primitive: usize,
        /// What is wrong.
        reason: String,
    },
    /// A model cannot be written as glTF.
    #[error("cannot write glTF: {0}")]
    Write(String),
}

/// Loads a glTF or GLB document. `read_external` returns the bytes of a file the document
/// references, given its relative path (percent-decoded, `/`-separated); `data:` URIs and the
/// GLB binary chunk are handled here.
pub fn load_gltf(
    bytes: &[u8],
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Model, GltfError> {
    let gltf::Gltf { document, blob } =
        gltf::Gltf::from_slice(bytes).map_err(|error| parse_error(bytes, &error))?;
    check_required_extensions(document.extensions_required())?;
    let buffers = load_buffers(&document, blob, read_external)?;
    let images = load_images(&document, &buffers, read_external)?;
    let meshes = load_meshes(&document, &buffers)?;
    Ok(Model {
        meshes,
        materials: document.materials().map(|m| material(&m)).collect(),
        images,
        nodes: document.nodes().map(|n| node(&n)).collect(),
        scene: scene_roots(&document),
        ignored: ignored_features(&document),
    })
}

/// What the document has that [`load_gltf`] does not read (ADR-0030).
fn ignored_features(document: &Document) -> IgnoredFeatures {
    let primitives = || document.meshes().flat_map(|mesh| mesh.primitives());
    IgnoredFeatures {
        skins: document.skins().count(),
        animations: document.animations().count(),
        morph_targets: primitives()
            .filter(|primitive| primitive.morph_targets().next().is_some())
            .count(),
        vertex_colors: primitives()
            .filter(|primitive| {
                primitive
                    .attributes()
                    .any(|(semantic, _)| matches!(semantic, Semantic::Colors(_)))
            })
            .count(),
        texture_transform: document
            .extensions_used()
            .any(|name| name == "KHR_texture_transform"),
    }
}

/// Loads a glTF or GLB file from disk, reading external resources relative to its folder.
pub fn load_gltf_file(path: &Path) -> Result<Model, GltfError> {
    let bytes = std::fs::read(path).map_err(|error| GltfError::Resource {
        uri: path.display().to_string(),
        reason: error.to_string(),
    })?;
    let folder = path.parent().unwrap_or_else(|| Path::new(""));
    load_gltf(&bytes, &mut |relative| {
        let file = folder.join(relative);
        std::fs::read(&file).map_err(|error| format!("`{}`: {error}", file.display()))
    })
}

/// Explains a parse failure, naming unsupported required extensions when that is the cause.
fn parse_error(bytes: &[u8], error: &gltf::Error) -> GltfError {
    if matches!(error, gltf::Error::Validation(_))
        && let Ok(raw) = gltf::Gltf::from_slice_without_validation(bytes)
        && let Err(unsupported) = check_required_extensions(raw.extensions_required())
    {
        return unsupported;
    }
    GltfError::Parse(error.to_string())
}

fn check_required_extensions<'a>(required: impl Iterator<Item = &'a str>) -> Result<(), GltfError> {
    let unsupported: Vec<String> = required
        .filter(|name| !SUPPORTED_REQUIRED_EXTENSIONS.contains(name))
        .map(|name| format!("`{name}`"))
        .collect();
    if unsupported.is_empty() {
        Ok(())
    } else {
        Err(GltfError::UnsupportedExtension(unsupported.join(", ")))
    }
}

fn resolve(
    uri: &str,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, GltfError> {
    match parse_uri(uri).map_err(|reason| GltfError::BadUri {
        uri: uri.to_owned(),
        reason,
    })? {
        Uri::Data(bytes) => Ok(bytes),
        Uri::Relative(path) => read_external(&path).map_err(|reason| GltfError::Resource {
            uri: uri.to_owned(),
            reason,
        }),
    }
}

fn load_buffers(
    document: &Document,
    mut blob: Option<Vec<u8>>,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<Vec<u8>>, GltfError> {
    let mut buffers = Vec::new();
    for buffer in document.buffers() {
        let index = buffer.index();
        let data = match buffer.source() {
            gltf::buffer::Source::Bin => blob.take().ok_or_else(|| GltfError::Buffer {
                index,
                reason: "refers to the GLB binary chunk, which is missing or already used"
                    .to_owned(),
            })?,
            gltf::buffer::Source::Uri(uri) => resolve(uri, read_external)?,
        };
        if data.len() < buffer.length() {
            return Err(GltfError::Buffer {
                index,
                reason: format!(
                    "has {} bytes, but the file declares {}",
                    data.len(),
                    buffer.length()
                ),
            });
        }
        buffers.push(data);
    }
    Ok(buffers)
}

fn view_slice<'a>(view: &gltf::buffer::View<'_>, buffers: &'a [Vec<u8>]) -> Option<&'a [u8]> {
    let data = buffers.get(view.buffer().index())?;
    data.get(view.offset()..view.offset().checked_add(view.length())?)
}

fn load_images(
    document: &Document,
    buffers: &[Vec<u8>],
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<ModelImage>, GltfError> {
    let mut images = Vec::new();
    for image in document.images() {
        let index = image.index();
        let fail = |reason: String| GltfError::Image { index, reason };
        let (bytes, mime_type, extension) = match image.source() {
            gltf::image::Source::View { view, mime_type } => {
                let bytes = view_slice(&view, buffers)
                    .ok_or_else(|| fail("bufferView lies outside its buffer".to_owned()))?;
                (Cow::Borrowed(bytes), Some(mime_type), None)
            }
            gltf::image::Source::Uri { uri, mime_type } => {
                let extension = uri.rsplit_once('.').map(|(_, ext)| ext.to_owned());
                (
                    Cow::Owned(resolve(uri, read_external)?),
                    mime_type,
                    extension,
                )
            }
        };
        let format = mime_type
            .and_then(ImageFileFormat::from_mime_type)
            .or_else(|| {
                extension
                    .as_deref()
                    .and_then(ImageFileFormat::from_extension)
            })
            .or_else(|| ImageFileFormat::sniff(&bytes))
            .filter(|format| !format.is_float())
            .ok_or_else(|| {
                fail(format!(
                    "has unsupported type `{}`; expected PNG or JPEG",
                    mime_type.unwrap_or("unknown")
                ))
            })?;
        let decoded = decode_rgba8(&bytes, format).map_err(|error| fail(error.to_string()))?;
        images.push(ModelImage {
            name: image.name().map(str::to_owned),
            image: decoded,
        });
    }
    Ok(images)
}

fn load_meshes(document: &Document, buffers: &[Vec<u8>]) -> Result<Vec<Mesh>, GltfError> {
    let mut meshes = Vec::new();
    for mesh in document.meshes() {
        let mut primitives = Vec::new();
        for primitive in mesh.primitives() {
            let loaded =
                read_primitive(&primitive, buffers).map_err(|reason| GltfError::Primitive {
                    mesh: mesh.index(),
                    primitive: primitive.index(),
                    reason,
                })?;
            primitives.push(loaded);
        }
        meshes.push(Mesh {
            name: mesh.name().map(str::to_owned),
            primitives,
        });
    }
    Ok(meshes)
}

fn read_primitive(
    primitive: &gltf::Primitive<'_>,
    buffers: &[Vec<u8>],
) -> Result<Primitive, String> {
    let positions: Vec<[f32; 3]> = match primitive.get(&Semantic::Positions) {
        Some(accessor) => read_floats(accessor, "POSITION", Dimensions::Vec3, buffers)?,
        None => return Err("has no POSITION attribute".to_owned()),
    };
    let count = positions.len();
    let normals = primitive
        .get(&Semantic::Normals)
        .map(|a| read_floats::<[f32; 3]>(a, "NORMAL", Dimensions::Vec3, buffers))
        .transpose()?;
    let tangents = primitive
        .get(&Semantic::Tangents)
        .map(|a| read_floats::<[f32; 4]>(a, "TANGENT", Dimensions::Vec4, buffers))
        .transpose()?;
    let uvs = primitive
        .get(&Semantic::TexCoords(0))
        .map(|a| read_tex_coords(a, buffers))
        .transpose()?;
    let lengths = [
        ("NORMAL", normals.as_ref().map(Vec::len)),
        ("TANGENT", tangents.as_ref().map(Vec::len)),
        ("TEXCOORD_0", uvs.as_ref().map(Vec::len)),
    ];
    for (name, length) in lengths {
        if let Some(length) = length.filter(|&length| length != count) {
            return Err(format!(
                "{name} has {length} values but POSITION has {count}"
            ));
        }
    }
    let indices = match primitive.indices() {
        Some(accessor) => read_indices(accessor, buffers)?,
        None => {
            let count = u32::try_from(count).map_err(|_| format!("has {count} vertices"))?;
            (0..count).collect()
        }
    };
    let indices = triangle_list(primitive.mode(), indices)?;

    let generate_normals = normals.is_none();
    // glTF: without normals, provided tangents are ignored.
    let generate_tangents = generate_normals || tangents.is_none();
    let mut data = MeshData {
        positions,
        normals: normals.unwrap_or_default(),
        uvs: uvs.unwrap_or_else(|| vec![[0.0, 0.0]; count]),
        tangents: if generate_tangents {
            Vec::new()
        } else {
            tangents.unwrap_or_default()
        },
        indices,
    };
    if generate_normals {
        data.generate_smooth_normals()
            .map_err(|error| error.to_string())?;
    }
    if generate_tangents {
        data.generate_tangents()
            .map_err(|error| error.to_string())?;
    }
    data.validate().map_err(|error| error.to_string())?;
    Ok(Primitive {
        data,
        material: primitive.material().index(),
    })
}

/// glTF name of a component type.
fn type_name(data_type: DataType) -> &'static str {
    match data_type {
        DataType::I8 => "BYTE",
        DataType::U8 => "UNSIGNED_BYTE",
        DataType::I16 => "SHORT",
        DataType::U16 => "UNSIGNED_SHORT",
        DataType::U32 => "UNSIGNED_INT",
        DataType::F32 => "FLOAT",
    }
}

/// glTF name of an accessor type.
fn dimensions_name(dimensions: Dimensions) -> &'static str {
    match dimensions {
        Dimensions::Scalar => "SCALAR",
        Dimensions::Vec2 => "VEC2",
        Dimensions::Vec3 => "VEC3",
        Dimensions::Vec4 => "VEC4",
        Dimensions::Mat2 => "MAT2",
        Dimensions::Mat3 => "MAT3",
        Dimensions::Mat4 => "MAT4",
    }
}

fn describe(accessor: &Accessor<'_>) -> String {
    format!(
        "{}{} {}",
        if accessor.normalized() {
            "normalized "
        } else {
            ""
        },
        type_name(accessor.data_type()),
        dimensions_name(accessor.dimensions())
    )
}

fn read_floats<T: Item + Copy>(
    accessor: Accessor<'_>,
    name: &str,
    dimensions: Dimensions,
    buffers: &[Vec<u8>],
) -> Result<Vec<T>, String> {
    if accessor.data_type() != DataType::F32 || accessor.dimensions() != dimensions {
        return Err(format!(
            "has {name} as {}, expected FLOAT {} (KHR_mesh_quantization is not supported)",
            describe(&accessor),
            dimensions_name(dimensions)
        ));
    }
    read_accessor(accessor, name, buffers)
}

fn read_tex_coords(accessor: Accessor<'_>, buffers: &[Vec<u8>]) -> Result<Vec<[f32; 2]>, String> {
    let name = "TEXCOORD_0";
    match (
        accessor.data_type(),
        accessor.normalized(),
        accessor.dimensions(),
    ) {
        (DataType::F32, _, Dimensions::Vec2) => read_accessor(accessor, name, buffers),
        (DataType::U8, true, Dimensions::Vec2) => {
            Ok(read_accessor::<[u8; 2]>(accessor, name, buffers)?
                .into_iter()
                .map(|uv| uv.map(|c| f32::from(c) / 255.0))
                .collect())
        }
        (DataType::U16, true, Dimensions::Vec2) => {
            Ok(read_accessor::<[u16; 2]>(accessor, name, buffers)?
                .into_iter()
                .map(|uv| uv.map(|c| f32::from(c) / 65535.0))
                .collect())
        }
        _ => Err(format!(
            "has {name} as {}, expected FLOAT VEC2 or normalized UNSIGNED_BYTE/UNSIGNED_SHORT VEC2",
            describe(&accessor)
        )),
    }
}

fn read_indices(accessor: Accessor<'_>, buffers: &[Vec<u8>]) -> Result<Vec<u32>, String> {
    let name = "indices";
    match (accessor.data_type(), accessor.dimensions()) {
        (DataType::U8, Dimensions::Scalar) => Ok(read_accessor::<u8>(accessor, name, buffers)?
            .into_iter()
            .map(u32::from)
            .collect()),
        (DataType::U16, Dimensions::Scalar) => Ok(read_accessor::<u16>(accessor, name, buffers)?
            .into_iter()
            .map(u32::from)
            .collect()),
        (DataType::U32, Dimensions::Scalar) => read_accessor(accessor, name, buffers),
        _ => Err(format!(
            "has indices as {}, expected UNSIGNED_BYTE, UNSIGNED_SHORT or UNSIGNED_INT SCALAR",
            describe(&accessor)
        )),
    }
}

/// Reads every element of an accessor whose element type is `T` (checked by the caller),
/// including sparse accessors; an accessor without data is all zeros, as glTF specifies.
fn read_accessor<T: Item + Copy>(
    accessor: Accessor<'_>,
    name: &str,
    buffers: &[Vec<u8>],
) -> Result<Vec<T>, String> {
    let count = accessor.count();
    if count == 0 {
        return Ok(Vec::new());
    }
    if accessor.sparse().is_some_and(|sparse| sparse.count() == 0) {
        return Err(format!("has a sparse {name} accessor with no values"));
    }
    let element = std::mem::size_of::<T>();
    match accessor.view() {
        Some(view) if view.stride().is_some_and(|stride| stride < element) => {
            return Err(format!(
                "has {name} with byteStride {} smaller than its element size {element}",
                view.stride().unwrap_or_default()
            ));
        }
        None if accessor.sparse().is_none() => return Ok(vec![T::zero(); count]),
        _ => {}
    }
    let values: Vec<T> = Iter::<T>::new(accessor, |buffer| {
        buffers.get(buffer.index()).map(Vec::as_slice)
    })
    .ok_or_else(|| format!("has {name} data outside its buffer"))?
    .collect();
    if values.len() != count {
        return Err(format!(
            "has {} {name} values, but its accessor declares {count}",
            values.len()
        ));
    }
    Ok(values)
}

/// Converts strips and fans to a triangle list (glTF 2.0 §3.7.2.1 vertex order).
fn triangle_list(mode: Mode, indices: Vec<u32>) -> Result<Vec<u32>, String> {
    let n = indices.len();
    match mode {
        Mode::Triangles if n.is_multiple_of(3) => Ok(indices),
        Mode::Triangles => Err(format!("has {n} indices, not a multiple of 3")),
        Mode::TriangleStrip => Ok((0..n.saturating_sub(2))
            .flat_map(|i| {
                if i % 2 == 0 {
                    [indices[i], indices[i + 1], indices[i + 2]]
                } else {
                    [indices[i], indices[i + 2], indices[i + 1]]
                }
            })
            .collect()),
        Mode::TriangleFan => Ok((1..n.saturating_sub(1))
            .flat_map(|i| [indices[i], indices[i + 1], indices[0]])
            .collect()),
        Mode::Points | Mode::Lines | Mode::LineLoop | Mode::LineStrip => Err(format!(
            "draws {mode:?}; only triangles, strips and fans are supported"
        )),
    }
}

fn texture_ref(texture: &gltf::Texture<'_>, tex_coord: u32) -> TextureRef {
    TextureRef {
        image: texture.source().index(),
        tex_coord,
    }
}

fn material(material: &gltf::Material<'_>) -> Material {
    let pbr = material.pbr_metallic_roughness();
    let normal = material.normal_texture();
    let occlusion = material.occlusion_texture();
    Material {
        name: material.name().map(str::to_owned),
        base_color_factor: pbr.base_color_factor(),
        base_color_texture: pbr
            .base_color_texture()
            .map(|info| texture_ref(&info.texture(), info.tex_coord())),
        metallic_factor: pbr.metallic_factor(),
        roughness_factor: pbr.roughness_factor(),
        metallic_roughness_texture: pbr
            .metallic_roughness_texture()
            .map(|info| texture_ref(&info.texture(), info.tex_coord())),
        normal_texture: normal
            .as_ref()
            .map(|n| texture_ref(&n.texture(), n.tex_coord())),
        normal_scale: normal.as_ref().map_or(1.0, |n| n.scale()),
        occlusion_texture: occlusion
            .as_ref()
            .map(|o| texture_ref(&o.texture(), o.tex_coord())),
        occlusion_strength: occlusion.as_ref().map_or(1.0, |o| o.strength()),
        emissive_factor: material.emissive_factor(),
        emissive_texture: material
            .emissive_texture()
            .map(|info| texture_ref(&info.texture(), info.tex_coord())),
        emissive_strength: material.emissive_strength().unwrap_or(1.0),
        alpha_mode: match material.alpha_mode() {
            gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
            gltf::material::AlphaMode::Mask => AlphaMode::Mask,
            gltf::material::AlphaMode::Blend => AlphaMode::Blend,
        },
        alpha_cutoff: material.alpha_cutoff().unwrap_or(0.5),
        double_sided: material.double_sided(),
        unlit: material.unlit(),
    }
}

fn node(node: &gltf::Node<'_>) -> Node {
    let (translation, rotation, scale) = node.transform().decomposed();
    Node {
        name: node.name().map(str::to_owned),
        mesh: node.mesh().map(|mesh| mesh.index()),
        children: node.children().map(|child| child.index()).collect(),
        transform: Transform {
            translation: Vec3::from_array(translation),
            rotation: Quat::from_array(rotation),
            scale: Vec3::from_array(scale),
        },
    }
}

/// Roots of the default scene, of the first scene, or every parentless node.
fn scene_roots(document: &Document) -> Vec<usize> {
    if let Some(scene) = document
        .default_scene()
        .or_else(|| document.scenes().next())
    {
        return scene.nodes().map(|node| node.index()).collect();
    }
    let mut is_child = vec![false; document.nodes().count()];
    for node in document.nodes() {
        for child in node.children() {
            if let Some(flag) = is_child.get_mut(child.index()) {
                *flag = true;
            }
        }
    }
    (0..is_child.len()).filter(|&i| !is_child[i]).collect()
}
