//! The input of a bake (ADR-0190): world-space triangles with their materials, the sun, the
//! local lights and the environment, as plain data that the scene extract fills.

use ferro_assets::{MeshData, TextureData, TextureFormat};
use ferro_core::math::{Mat3, Mat4, Vec3};
use serde::{Deserialize, Serialize};

use super::error::BakeError;
use crate::error::RenderError;
use crate::lights::Light;
use crate::material::{MaterialDesc, MaterialModel};
use crate::scene::{Sky, Sun};

/// Smallest height of an environment image, as for `Renderer::add_environment` (ADR-0102).
const MIN_ENVIRONMENT_HEIGHT: u32 = 8;
/// Most triangles of a scene: `u32::MAX` is reserved for "no triangle".
const MAX_TRIANGLES: usize = u32::MAX as usize - 1;

/// One triangle of a [`BakeScene`], in world space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BakeTriangle {
    /// Vertex positions in meters, counter-clockwise seen from the front (as in the renderer).
    pub positions: [[f32; 3]; 3],
    /// Unit shading normals of the vertices.
    pub normals: [[f32; 3]; 3],
    /// Index in [`BakeScene::materials`].
    pub material: u32,
}

/// How a surface reflects and emits light in the bake (ADR-0190).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BakeMaterial {
    /// Linear diffuse reflectance per channel, 0 to 1.
    pub albedo: [f32; 3],
    /// Emitted linear radiance (HDR values allowed).
    pub emissive: [f32; 3],
    /// Both faces reflect light (`Foliage`). Back faces of single-sided materials are black, stop
    /// light and mark the probes that see them as inside geometry.
    pub double_sided: bool,
}

impl Default for BakeMaterial {
    /// A mid-gray single-sided diffuse surface without emission.
    fn default() -> Self {
        Self::diffuse([0.5; 3])
    }
}

impl BakeMaterial {
    /// A single-sided diffuse surface of linear `albedo`, without emission.
    pub fn diffuse(albedo: [f32; 3]) -> Self {
        Self {
            albedo,
            emissive: [0.0; 3],
            double_sided: false,
        }
    }

    /// A single-sided black surface emitting the linear `radiance`.
    pub fn emitter(radiance: [f32; 3]) -> Self {
        Self {
            albedo: [0.0; 3],
            emissive: radiance,
            double_sided: false,
        }
    }

    /// How the bake sees a renderer material (ADR-0190). `albedo_mean` is the mean linear color
    /// of its albedo texture and `metallic_mean` the mean metallic channel of its ORM texture
    /// (white and 1 without textures). `StandardPbr` reflects albedo × tint × (1 − metallic),
    /// `Foliage` the same on both faces (its alpha test is ignored), `Emissive` and `Unlit`
    /// only emit (albedo × emissive, albedo + emissive). `Transparent` gives `None`: like in the
    /// renderer it casts no shadow, so the bake leaves it out.
    pub fn from_material(
        material: &MaterialDesc,
        albedo_mean: [f32; 3],
        metallic_mean: f32,
    ) -> Option<Self> {
        let color: [f32; 3] = std::array::from_fn(|i| albedo_mean[i] * material.albedo_tint[i]);
        let diffuse = 1.0 - (material.metallic_scale * metallic_mean).clamp(0.0, 1.0);
        let reflecting = |double_sided| Self {
            albedo: color.map(|c| c.clamp(0.0, 1.0) * diffuse),
            emissive: material.emissive.map(|c| c.max(0.0)),
            double_sided,
        };
        let emitting = |emission: [f32; 3]| Some(Self::emitter(emission.map(|c| c.max(0.0))));
        let emissive = material.emissive;
        match material.model {
            MaterialModel::StandardPbr => Some(reflecting(false)),
            MaterialModel::Foliage => Some(reflecting(true)),
            MaterialModel::Emissive => emitting(std::array::from_fn(|i| color[i] * emissive[i])),
            MaterialModel::Unlit => emitting(std::array::from_fn(|i| color[i] + emissive[i])),
            MaterialModel::Transparent => None,
        }
    }
}

/// An equirectangular HDR image as linear RGB radiance with the mapping of ADR-0102: the image
/// center looks along -Z, its right along +X, row 0 is the zenith.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EquirectImage {
    /// Width in texels (twice the height).
    pub width: u32,
    /// Height in texels (at least 8).
    pub height: u32,
    /// `width × height` texels, row by row from the top.
    pub texels: Vec<[f32; 3]>,
}

impl EquirectImage {
    /// Level 0 of an image that `Renderer::add_environment` accepts (`Rgba16Float` or
    /// `Rgba32Float`, one layer, twice as wide as tall, finite texels); alpha is ignored.
    pub fn from_texture(image: &TextureData) -> Result<Self, BakeError> {
        let invalid =
            |expected: &str, found: String| BakeError::scene("environment.image", expected, found);
        let bytes_per_texel = match image.format {
            TextureFormat::Rgba16Float => 8,
            TextureFormat::Rgba32Float => 16,
            other => {
                return Err(invalid(
                    "an HDR image in Rgba16Float or Rgba32Float",
                    format!("{other:?}"),
                ));
            }
        };
        if image.cube || image.layers != 1 {
            return Err(invalid(
                "a single equirectangular image",
                format!("{} layers (cube: {})", image.layers, image.cube),
            ));
        }
        image
            .validate()
            .map_err(|err| invalid("consistent pixel data", err.to_string()))?;
        let level = image.mips.first().map(Vec::as_slice).unwrap_or_default();
        let texels = level
            .chunks_exact(bytes_per_texel)
            .map(|texel| {
                if bytes_per_texel == 16 {
                    [0, 4, 8].map(|at| {
                        f32::from_le_bytes([texel[at], texel[at + 1], texel[at + 2], texel[at + 3]])
                    })
                } else {
                    [0, 2, 4]
                        .map(|at| half::f16::from_le_bytes([texel[at], texel[at + 1]]).to_f32())
                }
            })
            .collect();
        let decoded = Self {
            width: image.width,
            height: image.height,
            texels,
        };
        decoded.validate()?;
        Ok(decoded)
    }

    /// Fails with the offending field (`environment.image...`) if the image is malformed.
    pub fn validate(&self) -> Result<(), BakeError> {
        if self.width != 2 * self.height || self.height < MIN_ENVIRONMENT_HEIGHT {
            return Err(BakeError::scene(
                "environment.image",
                format!(
                    "an equirectangular image twice as wide as tall, at least {}x{}",
                    2 * MIN_ENVIRONMENT_HEIGHT,
                    MIN_ENVIRONMENT_HEIGHT
                ),
                format!("{}x{}", self.width, self.height),
            ));
        }
        let expected = self.width as usize * self.height as usize;
        if self.texels.len() != expected {
            return Err(BakeError::scene(
                "environment.image.texels",
                format!("{expected} texels ({}x{})", self.width, self.height),
                format!("{} texels", self.texels.len()),
            ));
        }
        if let Some(index) = self
            .texels
            .iter()
            .position(|texel| texel.iter().any(|c| !c.is_finite()))
        {
            let (x, y) = (index % self.width as usize, index / self.width as usize);
            return Err(BakeError::scene(
                format!("environment.image.texels[{index}]"),
                "finite radiance in every texel",
                format!("{:?} at texel ({x}, {y})", self.texels[index]),
            ));
        }
        Ok(())
    }
}

/// The light arriving from outside the scene (ADR-0102), seen by every ray that leaves it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum BakeEnvironment {
    /// The renderer's procedural sky gradient (ADR-0024) with its intensity: the environment of
    /// a scene without an HDR map.
    Sky(Sky),
    /// An HDR map with the intensity and rotation of an `Environment` (ADR-0102).
    Map {
        /// The map.
        image: EquirectImage,
        /// Multiplier of the map's radiance (>= 0).
        intensity: f32,
        /// Rotation of the map around +Y in degrees, counterclockwise seen from above.
        rotation_degrees: f32,
    },
}

impl Default for BakeEnvironment {
    /// The default procedural sky.
    fn default() -> Self {
        Self::Sky(Sky::default())
    }
}

impl BakeEnvironment {
    fn validate(&self) -> Result<(), BakeError> {
        match self {
            Self::Sky(sky) => {
                for (name, color) in [
                    ("zenith", sky.zenith),
                    ("horizon", sky.horizon),
                    ("ground", sky.ground),
                ] {
                    check_color(&format!("environment.{name}"), color)?;
                }
                check_non_negative("environment.intensity", sky.intensity)
            }
            Self::Map {
                image,
                intensity,
                rotation_degrees,
            } => {
                image.validate()?;
                check_non_negative("environment.intensity", *intensity)?;
                if rotation_degrees.is_finite() {
                    Ok(())
                } else {
                    Err(BakeError::scene(
                        "environment.rotation_degrees",
                        "finite degrees",
                        rotation_degrees,
                    ))
                }
            }
        }
    }
}

/// Everything a bake sees (ADR-0190): world-space triangles and their materials, the sun, the
/// local lights and the environment, with the units of the renderer (ADR-0025, ADR-0100).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BakeScene {
    /// Triangles in world space.
    pub triangles: Vec<BakeTriangle>,
    /// Materials the triangles refer to.
    pub materials: Vec<BakeMaterial>,
    /// The directional light (bounced light only: the renderer draws its direct light).
    pub sun: Sun,
    /// Point and spot lights (bounced light only, like the sun).
    pub lights: Vec<Light>,
    /// The light from outside the scene.
    pub environment: BakeEnvironment,
}

const NON_NEGATIVE: &str = "a finite value >= 0";

fn check_non_negative(field: &str, value: f32) -> Result<(), BakeError> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(BakeError::scene(field, NON_NEGATIVE, value))
    }
}

fn check_color(field: &str, color: [f32; 3]) -> Result<(), BakeError> {
    match color.iter().position(|c| !(c.is_finite() && *c >= 0.0)) {
        None => Ok(()),
        Some(channel) => Err(BakeError::scene(
            format!("{field}[{channel}]"),
            NON_NEGATIVE,
            color[channel],
        )),
    }
}

impl BakeScene {
    /// Adds `mesh` placed by `transform` with `material`, as the renderer draws it: positions by
    /// the matrix, normals by its cofactor matrix (the inverse transpose up to a positive
    /// factor), winding reversed when the matrix mirrors, so front faces stay counter-clockwise.
    pub fn add_mesh(
        &mut self,
        mesh: &MeshData,
        transform: Mat4,
        material: u32,
    ) -> Result<(), BakeError> {
        mesh.validate()
            .map_err(|err| BakeError::scene("mesh", "a valid mesh", err))?;
        let linear = Mat3::from_mat4(transform);
        let (c0, c1, c2) = (linear.x_axis, linear.y_axis, linear.z_axis);
        let mirrored = c0.dot(c1.cross(c2)) < 0.0;
        let sign = if mirrored { -1.0 } else { 1.0 };
        let normal_matrix = Mat3::from_cols(c1.cross(c2), c2.cross(c0), c0.cross(c1)) * sign;
        let position = |index: u32| {
            let p = Vec3::from(mesh.positions[index as usize]);
            transform.transform_point3(p).to_array()
        };
        let normal = |index: u32| {
            let n = Vec3::from(mesh.normals[index as usize]);
            (normal_matrix * n).normalize_or_zero().to_array()
        };
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = *triangle;
            let corners = if mirrored { [a, c, b] } else { [a, b, c] };
            self.triangles.push(BakeTriangle {
                positions: corners.map(position),
                normals: corners.map(normal),
                material,
            });
        }
        Ok(())
    }

    /// The smallest box around every triangle (`min`, `max`), `None` without triangles.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut corners = self
            .triangles
            .iter()
            .flat_map(|triangle| triangle.positions.map(Vec3::from));
        let first = corners.next()?;
        let (min, max) = corners.fold((first, first), |(min, max), p| (min.min(p), max.max(p)));
        Some((min.to_array(), max.to_array()))
    }

    /// Fails with the offending field if a value is out of range or a triangle names a
    /// material that does not exist.
    pub fn validate(&self) -> Result<(), BakeError> {
        if self.triangles.len() > MAX_TRIANGLES {
            return Err(BakeError::scene(
                "triangles",
                format!("at most {MAX_TRIANGLES} triangles"),
                self.triangles.len(),
            ));
        }
        for (index, material) in self.materials.iter().enumerate() {
            if let Some(channel) = material
                .albedo
                .iter()
                .position(|c| !(c.is_finite() && (0.0..=1.0).contains(c)))
            {
                return Err(BakeError::scene(
                    format!("materials[{index}].albedo[{channel}]"),
                    "a linear reflectance between 0 and 1",
                    material.albedo[channel],
                ));
            }
            check_color(&format!("materials[{index}].emissive"), material.emissive)?;
        }
        for (index, triangle) in self.triangles.iter().enumerate() {
            if triangle.material as usize >= self.materials.len() {
                return Err(BakeError::scene(
                    format!("triangles[{index}].material"),
                    format!(
                        "an index below {} (the number of materials)",
                        self.materials.len()
                    ),
                    triangle.material,
                ));
            }
            for (name, vectors) in [
                ("positions", &triangle.positions),
                ("normals", &triangle.normals),
            ] {
                if let Some(vertex) = vectors
                    .iter()
                    .position(|v| v.iter().any(|c| !c.is_finite()))
                {
                    return Err(BakeError::scene(
                        format!("triangles[{index}].{name}[{vertex}]"),
                        "finite coordinates",
                        format!("{:?}", vectors[vertex]),
                    ));
                }
            }
        }
        if !(self.sun.direction.is_finite() && self.sun.direction.length() > 1e-6) {
            return Err(BakeError::scene(
                "sun.direction",
                "a finite non-zero vector",
                format!("{:?}", self.sun.direction),
            ));
        }
        check_color("sun.color", self.sun.color)?;
        check_non_negative("sun.intensity", self.sun.intensity)?;
        for (index, light) in self.lights.iter().enumerate() {
            light.validate(index).map_err(|err| match err {
                RenderError::InvalidScene {
                    field,
                    expected,
                    found,
                } => BakeError::InvalidScene {
                    field,
                    expected,
                    found,
                },
                other => BakeError::scene(format!("lights[{index}]"), "a valid light", other),
            })?;
        }
        self.environment.validate()
    }
}

#[cfg(test)]
mod tests {
    use ferro_assets::{TextureData, TextureFormat};
    use ferro_core::math::{Mat4, Quat, Vec3};

    use super::{BakeEnvironment, BakeMaterial, BakeScene, BakeTriangle, EquirectImage};
    use crate::lights::{Light, PointLight};
    use crate::material::{MaterialDesc, MaterialModel};
    use crate::procedural;
    use crate::scene::Sky;

    fn triangle(material: u32) -> BakeTriangle {
        BakeTriangle {
            positions: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: [[0.0, 0.0, 1.0]; 3],
            material,
        }
    }

    fn field(scene: &BakeScene) -> String {
        scene
            .validate()
            .expect_err("invalid")
            .field()
            .expect("a field")
            .to_owned()
    }

    #[test]
    fn invalid_scenes_name_the_field() {
        let mut scene = BakeScene {
            triangles: vec![triangle(0)],
            materials: vec![BakeMaterial::default()],
            ..BakeScene::default()
        };
        assert_eq!(scene.validate(), Ok(()));
        scene.triangles.push(triangle(1));
        assert_eq!(field(&scene), "triangles[1].material");
        scene.triangles[1].material = 0;
        scene.triangles[1].positions[2][1] = f32::NAN;
        assert_eq!(field(&scene), "triangles[1].positions[2]");
        scene.triangles[1] = triangle(0);
        scene.materials[0].albedo[2] = 1.5;
        assert_eq!(field(&scene), "materials[0].albedo[2]");
        scene.materials[0] = BakeMaterial::emitter([1.0, -1.0, 0.0]);
        assert_eq!(field(&scene), "materials[0].emissive[1]");
        scene.materials[0] = BakeMaterial::default();
        scene.sun.direction = Vec3::ZERO;
        assert_eq!(field(&scene), "sun.direction");
        scene.sun = Default::default();
        scene.lights.push(Light::Point(PointLight {
            range: 0.0,
            ..PointLight::default()
        }));
        assert_eq!(field(&scene), "lights[0].range");
        scene.lights.clear();
        scene.environment = BakeEnvironment::Sky(Sky {
            intensity: -1.0,
            ..Sky::default()
        });
        assert_eq!(field(&scene), "environment.intensity");
        scene.environment = BakeEnvironment::Sky(Sky::uniform([0.0, f32::INFINITY, 0.0]));
        assert_eq!(field(&scene), "environment.zenith[1]");
    }

    #[test]
    fn environment_images_are_decoded_and_checked() {
        let image = procedural::equirect(16, |d| [d.y.max(0.0), 0.5, 2.0]);
        let decoded = EquirectImage::from_texture(&image).expect("an HDR image");
        assert_eq!((decoded.width, decoded.height), (16, 8));
        assert_eq!(decoded.texels.len(), 128);
        assert_eq!(decoded.texels[3][1..], [0.5, 2.0]);
        assert!(decoded.texels[0][0] > 0.9, "the top row looks up");
        // Half floats decode to the same values (exact for these).
        let half = TextureData {
            format: TextureFormat::Rgba16Float,
            mips: vec![
                image.mips[0]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|c| half::f16::from_f32(f32::from_le_bytes(*c)).to_le_bytes())
                    .collect(),
            ],
            ..image.clone()
        };
        let from_half = EquirectImage::from_texture(&half).expect("half floats");
        assert_eq!(from_half.texels[3][1..], [0.5, 2.0]);
        let field = |image: &TextureData| {
            EquirectImage::from_texture(image)
                .expect_err("invalid")
                .field()
                .map(str::to_owned)
        };
        let mut square = procedural::equirect(16, |_| [1.0; 3]);
        square.height = 16;
        let copy = square.mips[0].clone();
        square.mips[0].extend(copy);
        assert_eq!(field(&square).as_deref(), Some("environment.image"));
        let mut infinite = procedural::equirect(16, |_| [1.0; 3]);
        infinite.mips[0][16 * 5..16 * 5 + 4].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert_eq!(
            field(&infinite).as_deref(),
            Some("environment.image.texels[5]")
        );
        let ldr = TextureData {
            format: TextureFormat::Rgba8Unorm,
            ..procedural::checker_texture(16, 2, [0; 3], [255; 3])
        };
        assert_eq!(field(&ldr).as_deref(), Some("environment.image"));
    }

    #[test]
    fn meshes_are_placed_like_the_renderer_places_them() {
        let mut scene = BakeScene::default();
        let quad = procedural::plane(2.0, 2.0);
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 1.0, 1.0),
            Quat::from_rotation_x(90f32.to_radians()),
            Vec3::new(0.0, 1.0, -3.0),
        );
        scene.add_mesh(&quad, transform, 0).expect("valid mesh");
        assert_eq!(scene.triangles.len(), 2);
        let (min, max) = scene.bounds().expect("bounds");
        assert!((min[0] + 2.0).abs() < 1e-5 && (max[0] - 2.0).abs() < 1e-5);
        assert!((min[1]).abs() < 1e-5 && (max[1] - 2.0).abs() < 1e-5);
        for triangle in &scene.triangles {
            let [a, b, c] = triangle.positions.map(Vec3::from);
            let face = (b - a).cross(c - a).normalize();
            assert!(
                face.abs_diff_eq(Vec3::Z, 1e-5),
                "the plane now faces +Z: {face}"
            );
            for n in triangle.normals {
                assert!(Vec3::from(n).abs_diff_eq(Vec3::Z, 1e-5));
            }
        }
        // A mirroring transform keeps the front faces counter-clockwise and facing outwards.
        let mut mirrored = BakeScene::default();
        mirrored
            .add_mesh(
                &procedural::cube(1.0),
                Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)),
                0,
            )
            .expect("valid mesh");
        for triangle in &mirrored.triangles {
            let [a, b, c] = triangle.positions.map(Vec3::from);
            let face = (b - a).cross(c - a);
            let center = (a + b + c) / 3.0;
            assert!(face.dot(center) > 0.0, "outward");
            assert!(face.dot(Vec3::from(triangle.normals[0])) > 0.0);
        }
        let broken = ferro_assets::MeshData {
            indices: vec![0, 1, 9],
            ..procedural::plane(1.0, 1.0)
        };
        let err = scene
            .add_mesh(&broken, Mat4::IDENTITY, 0)
            .expect_err("index out of range");
        assert_eq!(err.field(), Some("mesh"));
        assert_eq!(BakeScene::default().bounds(), None);
    }

    #[test]
    fn renderer_materials_map_to_what_the_bake_sees() {
        let solid = |model| MaterialDesc {
            albedo_tint: [0.8, 0.5, 2.0],
            emissive: [0.1, 0.2, 0.3],
            ..MaterialDesc::solid(model, [1.0; 3])
        };
        let mean = [0.5, 1.0, 0.25];
        let pbr = BakeMaterial::from_material(&solid(MaterialModel::StandardPbr), mean, 1.0);
        let expected = BakeMaterial {
            albedo: [0.4, 0.5, 0.5],
            emissive: [0.1, 0.2, 0.3],
            double_sided: false,
        };
        assert_eq!(pbr, Some(expected));
        let foliage = BakeMaterial::from_material(&solid(MaterialModel::Foliage), mean, 1.0);
        assert_eq!(
            foliage,
            Some(BakeMaterial {
                double_sided: true,
                ..expected
            })
        );
        // A metal reflects no diffuse light; half metal half of it.
        let metal = MaterialDesc {
            metallic_scale: 1.0,
            ..solid(MaterialModel::StandardPbr)
        };
        let half = BakeMaterial::from_material(&metal, mean, 0.5).expect("a material");
        assert_eq!(half.albedo, [0.2, 0.25, 0.25]);
        let full = BakeMaterial::from_material(&metal, mean, 1.0).expect("a material");
        assert_eq!(full.albedo, [0.0; 3]);
        // Emitters only emit; transparent surfaces are left out.
        let emits = |model, expected: [f32; 3]| {
            let material = BakeMaterial::from_material(&solid(model), mean, 1.0);
            let material = material.expect("an emitter");
            assert_eq!((material.albedo, material.double_sided), ([0.0; 3], false));
            let found = Vec3::from(material.emissive);
            assert!(
                found.abs_diff_eq(Vec3::from(expected), 1e-6),
                "{model:?}: {found}"
            );
        };
        emits(MaterialModel::Emissive, [0.04, 0.1, 0.15]);
        emits(MaterialModel::Unlit, [0.5, 0.7, 0.8]);
        let glass = BakeMaterial::from_material(&solid(MaterialModel::Transparent), mean, 1.0);
        assert_eq!(glass, None);
        // Every mapped material passes the scene's validation.
        for model in MaterialModel::ALL {
            if let Some(material) = BakeMaterial::from_material(&solid(model), mean, 1.0) {
                let scene = BakeScene {
                    materials: vec![material],
                    ..BakeScene::default()
                };
                assert_eq!(scene.validate(), Ok(()), "{model:?}");
            }
        }
    }

    #[test]
    fn scenes_round_trip_through_ron_and_reject_unknown_fields() {
        let mut scene = BakeScene {
            materials: vec![BakeMaterial::diffuse([0.5, 0.25, 1.0])],
            lights: vec![Light::Point(PointLight::default())],
            environment: BakeEnvironment::Map {
                image: EquirectImage::from_texture(&procedural::equirect(16, |d| {
                    [d.y.max(0.0), 0.5, 0.25]
                }))
                .expect("valid map"),
                intensity: 2.0,
                rotation_degrees: 30.0,
            },
            ..BakeScene::default()
        };
        scene
            .add_mesh(&procedural::cube(1.0), Mat4::IDENTITY, 0)
            .expect("valid mesh");
        let text = ferro_core::to_ron(&scene).expect("ron");
        let back: BakeScene = ferro_core::from_ron(&text, "bake.ron").expect("parse");
        assert_eq!(back, scene);
        let typo = text.replacen("rotation_degrees", "rotation", 1);
        let err = ferro_core::from_ron::<BakeScene>(&typo, "bake.ron").expect_err("typo");
        assert!(
            err.message.contains("rotation"),
            "the unknown field is named: {err}"
        );
    }
}
