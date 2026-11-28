//! A loaded glTF file as plain data: meshes and primitives, materials, images and the node
//! hierarchy (ADR-0030). Node transforms are exposed, not applied: mesh data stays in mesh
//! space and [`Model::instances`] gives the world matrix of every mesh instance.

use ferro_core::Transform;
use ferro_core::math::Mat4;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::color::ColorSpace;
use crate::mesh::MeshData;
use crate::raster::Rgba8Image;

/// Everything loaded from one glTF or GLB file, in the file's order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    /// Meshes; `file.glb#mesh<N>` selects `meshes[N]`.
    pub meshes: Vec<Mesh>,
    /// Materials, referenced by [`Primitive::material`].
    pub materials: Vec<Material>,
    /// Images decoded to RGBA8, referenced by [`TextureRef::image`].
    pub images: Vec<ModelImage>,
    /// Every node of the file.
    pub nodes: Vec<Node>,
    /// Root nodes of the default scene (the first scene if none is marked default, or every
    /// parentless node if the file has no scene).
    pub scene: Vec<usize>,
    /// What the file has that the loader does not read (ADR-0030).
    pub ignored: IgnoredFeatures,
}

/// The parts of a glTF file the loader skips (ADR-0030), counted so that callers can say what
/// is lost (the import pipeline warns about them).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IgnoredFeatures {
    /// Skins (skeletons that deform meshes).
    pub skins: usize,
    /// Animations.
    pub animations: usize,
    /// Primitives with morph targets.
    pub morph_targets: usize,
    /// Primitives with vertex colors.
    pub vertex_colors: usize,
    /// The file uses `KHR_texture_transform` (texture offset, rotation and scale).
    pub texture_transform: bool,
}

impl IgnoredFeatures {
    /// True if nothing was skipped.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// One phrase per skipped feature, in a fixed order: `1 skin`, `2 animations`,
    /// `morph targets on 1 primitive`, `vertex colors on 3 primitives`, `texture transforms`.
    pub fn describe(&self) -> Vec<String> {
        let count =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = Vec::new();
        if self.skins > 0 {
            parts.push(count(self.skins, "skin", "skins"));
        }
        if self.animations > 0 {
            parts.push(count(self.animations, "animation", "animations"));
        }
        if self.morph_targets > 0 {
            parts.push(format!(
                "morph targets on {}",
                count(self.morph_targets, "primitive", "primitives")
            ));
        }
        if self.vertex_colors > 0 {
            parts.push(format!(
                "vertex colors on {}",
                count(self.vertex_colors, "primitive", "primitives")
            ));
        }
        if self.texture_transform {
            parts.push("texture transforms (`KHR_texture_transform`)".to_owned());
        }
        parts
    }
}

/// A glTF mesh: one or more primitives drawn together.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    /// Name in the file, if any.
    pub name: Option<String>,
    /// Primitives, each with its own material.
    pub primitives: Vec<Primitive>,
}

/// Triangles drawn with one material. After loading they always have normals, UVs and
/// tangents (generated when the file has none).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Primitive {
    /// Vertex and index data in mesh space.
    pub data: MeshData,
    /// Index into [`Model::materials`]; `None` means the glTF default material.
    pub material: Option<usize>,
}

/// An image of the file, decoded to RGBA8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelImage {
    /// Name in the file, if any.
    pub name: Option<String>,
    /// The pixels.
    pub image: Rgba8Image,
}

/// A node of the hierarchy.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    /// Name in the file, if any.
    pub name: Option<String>,
    /// Index into [`Model::meshes`] of the mesh this node draws.
    pub mesh: Option<usize>,
    /// Indices into [`Model::nodes`] of the children.
    pub children: Vec<usize>,
    /// Transform relative to the parent.
    pub transform: Transform,
}

/// One drawn mesh of the default scene, with its world matrix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshInstance {
    /// Index into [`Model::nodes`].
    pub node: usize,
    /// Index into [`Model::meshes`].
    pub mesh: usize,
    /// Mesh space to world space: the product of the transforms from the root to the node.
    pub world: Mat4,
}

/// How a material's alpha is used (glTF `alphaMode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum AlphaMode {
    /// Alpha is ignored.
    #[default]
    Opaque,
    /// Fully opaque or fully transparent, split at [`Material::alpha_cutoff`].
    Mask,
    /// Blended over the background.
    Blend,
}

/// A material's use of an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct TextureRef {
    /// Index into [`Model::images`].
    pub image: usize,
    /// UV set the texture is sampled with; Ferro loads only set 0.
    pub tex_coord: u32,
}

/// The texture slots of a [`Material`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TextureSlot {
    /// Albedo (RGB) and alpha.
    BaseColor,
    /// Roughness in G, metallic in B.
    MetallicRoughness,
    /// Tangent-space normal map.
    Normal,
    /// Ambient occlusion in R.
    Occlusion,
    /// Emitted light.
    Emissive,
}

impl TextureSlot {
    /// Every slot, in a fixed order.
    pub const ALL: [Self; 5] = [
        Self::BaseColor,
        Self::MetallicRoughness,
        Self::Normal,
        Self::Occlusion,
        Self::Emissive,
    ];

    /// How the slot's image encodes its values (glTF: color slots are sRGB, data is linear).
    pub fn color_space(self) -> ColorSpace {
        match self {
            Self::BaseColor | Self::Emissive => ColorSpace::Srgb,
            Self::MetallicRoughness | Self::Normal | Self::Occlusion => ColorSpace::Linear,
        }
    }
}

/// A glTF metallic/roughness material as plain data; defaults are the glTF defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Material {
    /// Name in the file, if any.
    pub name: Option<String>,
    /// Linear RGBA multiplier of the base color.
    pub base_color_factor: [f32; 4],
    /// Base color texture (sRGB).
    pub base_color_texture: Option<TextureRef>,
    /// Metalness multiplier.
    pub metallic_factor: f32,
    /// Roughness multiplier.
    pub roughness_factor: f32,
    /// Roughness (G) and metallic (B) texture (linear).
    pub metallic_roughness_texture: Option<TextureRef>,
    /// Tangent-space normal map (linear).
    pub normal_texture: Option<TextureRef>,
    /// Scale of the normal map's X and Y.
    pub normal_scale: f32,
    /// Occlusion texture, R channel (linear).
    pub occlusion_texture: Option<TextureRef>,
    /// How much occlusion applies (0 none, 1 full).
    pub occlusion_strength: f32,
    /// Linear RGB emitted light multiplier.
    pub emissive_factor: [f32; 3],
    /// Emissive texture (sRGB).
    pub emissive_texture: Option<TextureRef>,
    /// Extra emissive multiplier (`KHR_materials_emissive_strength`).
    pub emissive_strength: f32,
    /// How alpha is used.
    pub alpha_mode: AlphaMode,
    /// Alpha threshold for [`AlphaMode::Mask`].
    pub alpha_cutoff: f32,
    /// Whether back faces are drawn.
    pub double_sided: bool,
    /// Lighting is ignored (`KHR_materials_unlit`).
    pub unlit: bool,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: None,
            base_color_factor: [1.0; 4],
            base_color_texture: None,
            metallic_factor: 1.0,
            roughness_factor: 1.0,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            emissive_factor: [0.0; 3],
            emissive_texture: None,
            emissive_strength: 1.0,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            double_sided: false,
            unlit: false,
        }
    }
}

impl Material {
    /// The texture in `slot`, if any.
    pub fn texture(&self, slot: TextureSlot) -> Option<TextureRef> {
        match slot {
            TextureSlot::BaseColor => self.base_color_texture,
            TextureSlot::MetallicRoughness => self.metallic_roughness_texture,
            TextureSlot::Normal => self.normal_texture,
            TextureSlot::Occlusion => self.occlusion_texture,
            TextureSlot::Emissive => self.emissive_texture,
        }
    }
}

impl Mesh {
    /// Axis-aligned bounds `(min, max)` of all primitives in mesh space, or `None` if empty.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        self.primitives
            .iter()
            .filter_map(|p| p.data.bounds())
            .reduce(|(lo, hi), (plo, phi)| {
                (
                    [0, 1, 2].map(|i| lo[i].min(plo[i])),
                    [0, 1, 2].map(|i| hi[i].max(phi[i])),
                )
            })
    }

    /// Total triangle count of all primitives.
    pub fn triangle_count(&self) -> usize {
        self.primitives
            .iter()
            .map(|p| p.data.triangle_count())
            .sum()
    }
}

/// Why a `#label` does not select a mesh of a model.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SelectError {
    /// The file has no meshes at all.
    #[error("the file has no meshes")]
    NoMeshes,
    /// No label, and more than one mesh to choose from.
    #[error(
        "the file has {count} meshes; select one with `#mesh<index>` or `#<name>`: {available}"
    )]
    NeedsLabel {
        /// Number of meshes.
        count: usize,
        /// The valid selections.
        available: String,
    },
    /// The label matches no mesh.
    #[error("no mesh `#{label}`; available: {available}")]
    NotFound {
        /// The label given.
        label: String,
        /// The valid selections.
        available: String,
    },
    /// Several meshes have the name given.
    #[error(
        "several meshes are named `{label}` (indices {indices}); select one with `#mesh<index>`"
    )]
    Ambiguous {
        /// The name given.
        label: String,
        /// Indices of the meshes with that name.
        indices: String,
    },
}

impl Model {
    /// Index of the mesh selected by a `#label`: `mesh<N>` is the mesh with index N (this form
    /// always wins), any other label is an exact mesh name, and no label selects the only mesh.
    pub fn select_mesh(&self, label: Option<&str>) -> Result<usize, SelectError> {
        if self.meshes.is_empty() {
            return Err(SelectError::NoMeshes);
        }
        let Some(label) = label else {
            return match self.meshes.len() {
                1 => Ok(0),
                count => Err(SelectError::NeedsLabel {
                    count,
                    available: self.available_meshes(),
                }),
            };
        };
        if let Some(index) = mesh_index(label) {
            return if index < self.meshes.len() {
                Ok(index)
            } else {
                Err(SelectError::NotFound {
                    label: label.to_owned(),
                    available: self.available_meshes(),
                })
            };
        }
        let named: Vec<usize> = (0..self.meshes.len())
            .filter(|&i| self.meshes[i].name.as_deref() == Some(label))
            .collect();
        match named.as_slice() {
            [index] => Ok(*index),
            [] => Err(SelectError::NotFound {
                label: label.to_owned(),
                available: self.available_meshes(),
            }),
            several => Err(SelectError::Ambiguous {
                label: label.to_owned(),
                indices: several
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            }),
        }
    }

    /// The valid mesh selections, e.g. "`#mesh0` (`Body`), `#mesh1`".
    pub fn available_meshes(&self) -> String {
        self.meshes
            .iter()
            .enumerate()
            .map(|(i, mesh)| match &mesh.name {
                Some(name) => format!("`#mesh{i}` (`{name}`)"),
                None => format!("`#mesh{i}`"),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Every mesh drawn by the default scene with its world matrix, in depth-first order
    /// (children in file order). Nodes reached twice (invalid glTF) are visited once.
    pub fn instances(&self) -> Vec<MeshInstance> {
        let mut instances = Vec::new();
        let mut visited = vec![false; self.nodes.len()];
        let mut pending: Vec<(usize, Mat4)> = self
            .scene
            .iter()
            .rev()
            .map(|&root| (root, Mat4::IDENTITY))
            .collect();
        while let Some((index, parent)) = pending.pop() {
            let (Some(node), Some(seen)) = (self.nodes.get(index), visited.get_mut(index)) else {
                continue;
            };
            if std::mem::replace(seen, true) {
                continue;
            }
            let world = parent * node.transform.matrix();
            if let Some(mesh) = node.mesh {
                instances.push(MeshInstance {
                    node: index,
                    mesh,
                    world,
                });
            }
            pending.extend(node.children.iter().rev().map(|&child| (child, world)));
        }
        instances
    }
}

/// `N` if `label` is `mesh<N>` with no sign and no leading zeros.
fn mesh_index(label: &str) -> Option<usize> {
    let digits = label.strip_prefix("mesh")?;
    let canonical = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    if canonical { digits.parse().ok() } else { None }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::{Mat4, Vec3};

    use super::{
        IgnoredFeatures, Material, Mesh, Model, Node, SelectError, TextureRef, TextureSlot,
        mesh_index,
    };
    use crate::color::ColorSpace;

    #[test]
    fn ignored_features_describe_themselves() {
        assert!(IgnoredFeatures::default().is_empty());
        assert!(IgnoredFeatures::default().describe().is_empty());
        let ignored = IgnoredFeatures {
            skins: 1,
            animations: 3,
            morph_targets: 1,
            vertex_colors: 2,
            texture_transform: true,
        };
        assert!(!ignored.is_empty());
        assert_eq!(
            ignored.describe(),
            [
                "1 skin",
                "3 animations",
                "morph targets on 1 primitive",
                "vertex colors on 2 primitives",
                "texture transforms (`KHR_texture_transform`)"
            ]
        );
    }

    fn named(names: &[Option<&str>]) -> Model {
        Model {
            meshes: names
                .iter()
                .map(|name| Mesh {
                    name: name.map(str::to_owned),
                    primitives: Vec::new(),
                })
                .collect(),
            ..Model::default()
        }
    }

    #[test]
    fn selects_by_index_then_by_name() {
        let model = named(&[Some("Body"), Some("mesh0"), Some("Visor"), None]);
        assert_eq!(model.select_mesh(Some("mesh2")), Ok(2));
        assert_eq!(model.select_mesh(Some("mesh0")), Ok(0), "index syntax wins");
        assert_eq!(model.select_mesh(Some("Visor")), Ok(2));
        assert!(matches!(
            model.select_mesh(Some("mesh9")),
            Err(SelectError::NotFound { .. })
        ));
        let error = model.select_mesh(Some("Helmet")).expect_err("unknown");
        assert!(
            error
                .to_string()
                .contains("`#mesh0` (`Body`), `#mesh1` (`mesh0`)"),
            "{error}"
        );
        assert!(matches!(
            model.select_mesh(None),
            Err(SelectError::NeedsLabel { count: 4, .. })
        ));
        assert_eq!(named(&[None]).select_mesh(None), Ok(0));
        assert_eq!(
            Model::default().select_mesh(None),
            Err(SelectError::NoMeshes)
        );
        assert!(matches!(
            named(&[Some("a"), Some("a")]).select_mesh(Some("a")),
            Err(SelectError::Ambiguous { .. })
        ));
    }

    #[test]
    fn only_canonical_indices_use_the_index_form() {
        assert_eq!(mesh_index("mesh0"), Some(0));
        assert_eq!(mesh_index("mesh12"), Some(12));
        assert_eq!(mesh_index("mesh01"), None);
        assert_eq!(mesh_index("mesh"), None);
        assert_eq!(mesh_index("mesh+1"), None);
        assert_eq!(mesh_index("Mesh1"), None);
    }

    #[test]
    fn instances_compose_parent_transforms_depth_first() {
        let translate = |x: f32| Transform::from_translation(Vec3::new(x, 0.0, 0.0));
        let model = Model {
            meshes: vec![Mesh::default(), Mesh::default()],
            nodes: vec![
                Node {
                    children: vec![1, 2],
                    transform: translate(1.0),
                    ..Node::default()
                },
                Node {
                    mesh: Some(0),
                    transform: translate(10.0),
                    ..Node::default()
                },
                Node {
                    mesh: Some(1),
                    children: vec![0], // A cycle: visited once.
                    ..Node::default()
                },
            ],
            scene: vec![0],
            ..Model::default()
        };
        let instances = model.instances();
        assert_eq!(instances.len(), 2);
        assert_eq!((instances[0].node, instances[0].mesh), (1, 0));
        assert_eq!(
            instances[0].world,
            Mat4::from_translation(Vec3::new(11.0, 0.0, 0.0))
        );
        assert_eq!((instances[1].node, instances[1].mesh), (2, 1));
    }

    #[test]
    fn material_slots_know_their_color_space() {
        let material = Material {
            normal_texture: Some(TextureRef {
                image: 3,
                tex_coord: 0,
            }),
            ..Material::default()
        };
        assert_eq!(
            material.texture(TextureSlot::Normal).map(|t| t.image),
            Some(3)
        );
        assert_eq!(material.texture(TextureSlot::BaseColor), None);
        assert_eq!(TextureSlot::BaseColor.color_space(), ColorSpace::Srgb);
        assert_eq!(TextureSlot::Occlusion.color_space(), ColorSpace::Linear);
        assert_eq!(Material::default().metallic_factor, 1.0);
    }
}
