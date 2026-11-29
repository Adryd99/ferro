//! The style reference scene (design §2, ADR-0106): the scene that fixes the look of Ferro and
//! that the renderer's golden images protect, built in code until the scene file
//! (`scenes/style_reference.ron`) exists.
//!
//! A 24 x 24 m courtyard in calm, desaturated colors: a tiled floor, two-tone painted walls with
//! inner corners (shadows and ambient occlusion), an inner wall to clear, a low cover block,
//! crates and barrels in rough dielectrics, metal only on a pipe and the sign frame, a painted
//! site letter, an emissive direction sign, a warm lamp above the crates and a white spot, both
//! in the shade, and a saturated red "enemy" capsule that must stand out from the walls
//! (figure/ground contrast).
//! The sun shines from the south-west, about 48 degrees high; the sky is an HDR image generated
//! in code ([`sky_image`]) that lights the scene and is its background. Four fixed cameras at
//! eye height ([`cameras`]) give the golden images.
//!
//! ```no_run
//! use ferro_render::{AdapterRequest, Gpu, RenderSettings, Renderer, reference};
//!
//! let mut renderer = Renderer::new(Gpu::new(&AdapterRequest::from_env())?)?;
//! let reference = reference::build(&mut renderer)?;
//! for camera in &reference.cameras {
//!     let scene = reference.seen_from(camera.name).expect("a reference camera");
//!     let capture = renderer.capture(&scene, &RenderSettings::default(), 960, 540)?;
//!     capture.write(format!("out/{}.png", camera.name))?;
//! }
//! # Ok::<(), ferro_render::RenderError>(())
//! ```

mod sky;
mod textures;

use ferro_assets::{MeshData, TextureData};
use ferro_core::Transform;
use ferro_core::math::{Mat4, Quat, Vec3};

use crate::demo::srgb;
use crate::error::RenderError;
use crate::handle::{MaterialHandle, MeshHandle};
use crate::lights::{Light, PointLight, SpotLight};
use crate::material::{MaterialDesc, MaterialModel, StyleParams};
use crate::procedural;
use crate::renderer::Renderer;
use crate::scene::{Camera, Environment, Highlight, RenderInstance, RenderScene, Sky, Sun};

pub use sky::{SUN_DISC_DEGREES, SUN_DISC_RADIANCE};

/// Name of the scene: the folder of its golden images and the stem of its future scene file.
pub const SCENE: &str = "style_reference";
/// Width of the generated sky image (a 256-texel source cube, ADR-0102).
pub const SKY_WIDTH: u32 = 1024;
/// Height of the cameras above the floor, in meters (a standing player's eyes).
pub const EYE_HEIGHT: f32 = 1.65;
/// Vertical field of view of the cameras: about 103 degrees horizontally at 16:9.
pub const FOV_Y_DEGREES: f32 = 70.0;
/// Name of the enemy capsule's instance.
pub const ENEMY: &str = "enemy";

/// One of the fixed cameras of the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReferenceCamera {
    /// Name of the camera: `overview`, `corner`, `enemy` or `sign` (golden image names).
    pub name: &'static str,
    /// The camera.
    pub camera: Camera,
}

/// The reference scene uploaded to a renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceScene {
    /// The scene, seen from the first camera.
    pub scene: RenderScene,
    /// The fixed cameras, in golden order.
    pub cameras: Vec<ReferenceCamera>,
    /// The name of every instance, in the order of `scene.instances`.
    pub names: Vec<&'static str>,
}

impl ReferenceScene {
    /// The scene seen from the camera called `name`, or `None` for an unknown name.
    pub fn seen_from(&self, name: &str) -> Option<RenderScene> {
        let camera = self.cameras.iter().find(|camera| camera.name == name)?;
        Some(RenderScene {
            camera: camera.camera,
            ..self.scene.clone()
        })
    }

    /// Index in `scene.instances` of the instance called `name`.
    pub fn instance(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|&n| n == name)
    }

    /// Sets the highlight (ADR-0101) of the instance called `name`; false if there is none.
    pub fn set_highlight(&mut self, name: &str, highlight: Option<Highlight>) -> bool {
        match self.instance(name) {
            Some(index) => {
                self.scene.instances[index].highlight = highlight;
                true
            }
            None => false,
        }
    }
}

/// The sun of the scene: the color and intensity of design §5, from the south-west and about
/// 48 degrees high, so that the walls cast long shadows across the floor.
pub fn sun() -> Sun {
    Sun {
        direction: Vec3::new(0.45, -0.75, -0.5),
        ..Sun::default()
    }
}

/// The gradient of the scene's sky (also its `RenderScene::sky`, the fallback without the HDR
/// map): a clear blue day whose lower half stands for the warm light bounced by the floor.
pub fn sky_colors() -> Sky {
    sky::colors()
}

/// The sky of the scene as an equirectangular HDR image `width` texels wide: the gradient of
/// [`sky_colors`] with a moderate sun disc and a halo in the direction of [`sun`].
pub fn sky_image(width: u32) -> TextureData {
    sky::image(&sun(), width)
}

fn eye_camera(eye_x: f32, eye_z: f32, target: Vec3) -> Camera {
    Camera {
        fov_y_degrees: FOV_Y_DEGREES,
        ..Camera::look_at(Vec3::new(eye_x, EYE_HEIGHT, eye_z), target)
    }
}

/// The fixed cameras: the whole courtyard, the inner corner with the crates, the enemy at the
/// inner wall and the sign with the local lights.
pub fn cameras() -> Vec<ReferenceCamera> {
    vec![
        ReferenceCamera {
            name: "overview",
            camera: eye_camera(4.8, 4.6, Vec3::new(-2.0, 1.45, -5.0)),
        },
        ReferenceCamera {
            name: "corner",
            camera: eye_camera(-3.0, -2.6, Vec3::new(-7.0, 0.9, -7.3)),
        },
        ReferenceCamera {
            name: "enemy",
            camera: eye_camera(2.4, 3.2, Vec3::new(-2.3, 1.35, -3.4)),
        },
        ReferenceCamera {
            name: "sign",
            camera: eye_camera(2.6, -1.6, Vec3::new(-1.3, 1.7, -6.2)),
        },
    ]
}

/// The local lights, both where the sun does not reach: a warm lamp on the west wall above the
/// crates, in the wall's own shade (the wall faces away from the sun), and a white spot in the
/// shade of the inner wall.
pub fn lights() -> Vec<Light> {
    vec![
        Light::Point(PointLight {
            position: Vec3::new(-7.55, 2.55, -6.5),
            color: [1.0, 0.72, 0.42],
            intensity: 6.0,
            range: 6.0,
        }),
        Light::Spot(SpotLight {
            position: Vec3::new(-1.05, 3.3, -6.5),
            direction: Vec3::new(0.25, -1.0, -0.1),
            color: [1.0, 0.95, 0.85],
            intensity: 40.0,
            range: 7.0,
            inner_angle_degrees: 16.0,
            outer_angle_degrees: 28.0,
        }),
    ]
}

/// The calm, slightly soft style of walls and concrete (the design §5 example material).
const CONCRETE_STYLE: StyleParams = StyleParams {
    rim: 0.15,
    wrap: 0.2,
    specular_clamp: 0.6,
    saturation: 0.9,
};

/// The style of props: a little more wrap and rim than the walls, so they read as objects.
const PROP_STYLE: StyleParams = StyleParams {
    rim: 0.2,
    wrap: 0.25,
    specular_clamp: 0.6,
    saturation: 1.0,
};

/// The textures of the scene, generated in code (sRGB albedos with mips and one linear normal
/// map), for whoever writes the scene as content files.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceTextures {
    /// Floor tiles, 4 x 4 per repeat (4 m).
    pub floor: TextureData,
    /// Normal map of the floor tiles' bevels.
    pub floor_normal: TextureData,
    /// Two-tone painted wall panels, one repeat per 4 m x 3.6 m.
    pub wall: TextureData,
    /// The painted site letter "A", opaque only on its strokes (a transparent decal).
    pub letter: TextureData,
    /// Crate faces.
    pub crate_planks: TextureData,
    /// The direction sign (arrow and "A" on a dark panel), lit by its emission.
    pub sign: TextureData,
}

/// Generates the textures of the scene.
pub fn textures() -> ReferenceTextures {
    ReferenceTextures {
        floor: textures::floor_tiles(512, 4),
        floor_normal: procedural::tile_normal_map(512, 4, 0.02),
        wall: textures::wall_panels(512, 512),
        letter: textures::painted_letter(512),
        crate_planks: textures::crate_planks(256),
        sign: textures::sign_panel(512, 128),
    }
}

/// Materials of the scene.
struct Materials {
    floor: MaterialHandle,
    wall: MaterialHandle,
    letter: MaterialHandle,
    concrete: MaterialHandle,
    wood: MaterialHandle,
    barrel: MaterialHandle,
    metal: MaterialHandle,
    enemy: MaterialHandle,
    sign: MaterialHandle,
    lamp_warm: MaterialHandle,
    lamp_spot: MaterialHandle,
}

impl Materials {
    fn upload(renderer: &mut Renderer) -> Result<Self, RenderError> {
        let generated = textures();
        let floor_albedo = renderer.add_texture("reference/floor", &generated.floor)?;
        let floor_normal =
            renderer.add_texture("reference/floor_normal", &generated.floor_normal)?;
        let wall_albedo = renderer.add_texture("reference/wall", &generated.wall)?;
        let letter_albedo = renderer.add_texture("reference/letter", &generated.letter)?;
        let crate_albedo = renderer.add_texture("reference/crate", &generated.crate_planks)?;
        let sign_albedo = renderer.add_texture("reference/sign", &generated.sign)?;

        let solid = |rgb, roughness_scale, style| MaterialDesc {
            roughness_scale,
            style,
            ..MaterialDesc::solid(MaterialModel::StandardPbr, rgb)
        };
        let emitter = |albedo, emissive| MaterialDesc {
            albedo,
            emissive,
            ..MaterialDesc::solid(MaterialModel::Emissive, [1.0; 3])
        };
        let mut add = |label: &str, desc: MaterialDesc| renderer.add_material(label, &desc);
        Ok(Self {
            floor: add(
                "reference/floor",
                MaterialDesc {
                    albedo: Some(floor_albedo),
                    normal: Some(floor_normal),
                    normal_strength: 0.5,
                    roughness_scale: 0.85,
                    // 4 m per repeat over the 24 m floor: tiles of 1 m.
                    uv_scale: [6.0, 6.0],
                    style: StyleParams {
                        wrap: 0.1,
                        specular_clamp: 0.6,
                        ..StyleParams::default()
                    },
                    ..MaterialDesc::default()
                },
            )?,
            wall: add(
                "reference/wall",
                MaterialDesc {
                    albedo: Some(wall_albedo),
                    roughness_scale: 0.9,
                    // Block faces are mapped in meters: one repeat is 4 m wide and 3.6 m tall.
                    uv_scale: [1.0 / 4.0, 1.0 / 3.6],
                    style: CONCRETE_STYLE,
                    ..MaterialDesc::default()
                },
            )?,
            letter: add(
                "reference/letter",
                MaterialDesc {
                    model: MaterialModel::Transparent,
                    albedo: Some(letter_albedo),
                    opacity: 0.92,
                    roughness_scale: 0.8,
                    style: CONCRETE_STYLE,
                    ..MaterialDesc::default()
                },
            )?,
            concrete: add(
                "reference/concrete",
                solid(srgb(156, 150, 140), 0.95, CONCRETE_STYLE),
            )?,
            wood: add(
                "reference/crate",
                MaterialDesc {
                    albedo: Some(crate_albedo),
                    roughness_scale: 0.8,
                    style: PROP_STYLE,
                    ..MaterialDesc::default()
                },
            )?,
            barrel: add(
                "reference/barrel",
                solid(srgb(78, 110, 150), 0.55, PROP_STYLE),
            )?,
            metal: add(
                "reference/metal",
                MaterialDesc {
                    metallic_scale: 1.0,
                    ..solid(srgb(200, 200, 206), 0.35, PROP_STYLE)
                },
            )?,
            enemy: add(
                "reference/enemy",
                solid(
                    srgb(228, 46, 38),
                    0.5,
                    StyleParams {
                        rim: 0.35,
                        wrap: 0.3,
                        specular_clamp: 0.8,
                        saturation: 1.1,
                    },
                ),
            )?,
            sign: add(
                "reference/sign",
                emitter(Some(sign_albedo), [6.0, 4.6, 2.2]),
            )?,
            lamp_warm: add("reference/lamp_warm", emitter(None, [9.0, 6.5, 3.5]))?,
            lamp_spot: add("reference/lamp_spot", emitter(None, [6.0, 5.6, 4.8]))?,
        })
    }
}

/// Instances and their names, in drawing order.
#[derive(Default)]
struct Layout {
    instances: Vec<RenderInstance>,
    names: Vec<&'static str>,
}

impl Layout {
    /// Places `mesh` with `material` at `translation`, turned by `yaw_degrees` about +Y and
    /// scaled by `scale`.
    fn place(
        &mut self,
        name: &'static str,
        (mesh, material): (MeshHandle, MaterialHandle),
        translation: Vec3,
        yaw_degrees: f32,
        scale: Vec3,
    ) {
        let transform = Transform {
            translation,
            rotation: Quat::from_rotation_y(yaw_degrees.to_radians()),
            scale,
        };
        self.add(name, mesh, material, transform.matrix());
    }

    fn add(
        &mut self,
        name: &'static str,
        mesh: MeshHandle,
        material: MaterialHandle,
        transform: Mat4,
    ) {
        self.instances
            .push(RenderInstance::new(mesh, material, transform));
        self.names.push(name);
    }
}

/// Wall height, in meters.
const WALL_HEIGHT: f32 = 3.6;
/// Wall thickness, in meters.
const WALL_THICKNESS: f32 = 0.4;

/// Uploads the meshes, textures, materials and the sky of the scene to `renderer` and returns
/// the scene with its cameras and instance names.
pub fn build(renderer: &mut Renderer) -> Result<ReferenceScene, RenderError> {
    let m = Materials::upload(renderer)?;
    let sky = renderer.add_environment("reference/sky", &sky_image(SKY_WIDTH))?;
    let mut mesh = |label: &str, data: MeshData| renderer.add_mesh(label, &data);
    let floor = mesh("reference/floor", procedural::plane(24.0, 24.0))?;
    let wall_long = mesh(
        "reference/wall_long",
        procedural::block(Vec3::new(16.0, WALL_HEIGHT, WALL_THICKNESS)),
    )?;
    let wall_side = mesh(
        "reference/wall_side",
        procedural::block(Vec3::new(WALL_THICKNESS, WALL_HEIGHT, 12.4)),
    )?;
    let wall_inner = mesh(
        "reference/wall_inner",
        procedural::block(Vec3::new(WALL_THICKNESS, WALL_HEIGHT, 4.0)),
    )?;
    let wall_east = mesh(
        "reference/wall_east",
        procedural::block(Vec3::new(WALL_THICKNESS, WALL_HEIGHT, 6.0)),
    )?;
    let cover = mesh(
        "reference/cover",
        procedural::block(Vec3::new(2.4, 1.0, 0.6)),
    )?;
    let cube = mesh("reference/cube", procedural::cube(1.0))?;
    let barrel = mesh("reference/barrel", procedural::cylinder(0.35, 1.0, 32))?;
    let pipe = mesh("reference/pipe", procedural::cylinder(0.06, 1.0, 16))?;
    let decal = mesh("reference/decal", procedural::plane(1.0, 1.0))?;
    let capsule = mesh("reference/capsule", procedural::capsule(0.32, 1.16, 32, 12))?;

    let mut layout = Layout::default();
    let one = Vec3::ONE;
    let wall_y = WALL_HEIGHT * 0.5;
    layout.add("floor", floor, m.floor, Mat4::IDENTITY);
    layout.place(
        "wall_north",
        (wall_long, m.wall),
        Vec3::new(0.0, wall_y, -8.2),
        0.0,
        one,
    );
    layout.place(
        "wall_west",
        (wall_side, m.wall),
        Vec3::new(-8.2, wall_y, -2.2),
        0.0,
        one,
    );
    layout.place(
        "wall_inner",
        (wall_inner, m.wall),
        Vec3::new(-1.5, wall_y, -6.0),
        0.0,
        one,
    );
    layout.place(
        "wall_east",
        (wall_east, m.wall),
        Vec3::new(8.2, wall_y, -5.2),
        0.0,
        one,
    );
    layout.place(
        "cover",
        (cover, m.concrete),
        Vec3::new(3.4, 0.5, -2.2),
        0.0,
        one,
    );
    // The painted site letter: a transparent decal 1 cm in front of the north wall.
    let upright = Quat::from_rotation_x(90f32.to_radians());
    layout.add(
        "letter_a",
        decal,
        m.letter,
        Mat4::from_scale_rotation_translation(
            Vec3::new(1.6, 1.0, 1.6),
            upright,
            Vec3::new(-4.6, 2.0, -7.99),
        ),
    );
    // Crates in the north-west corner (one stacked) and against the inner wall.
    layout.place(
        "crate_a",
        (cube, m.wood),
        Vec3::new(-7.15, 0.6, -7.15),
        8.0,
        Vec3::splat(1.2),
    );
    layout.place(
        "crate_b",
        (cube, m.wood),
        Vec3::new(-7.2, 1.65, -7.1),
        -12.0,
        Vec3::splat(0.9),
    );
    layout.place(
        "crate_c",
        (cube, m.wood),
        Vec3::new(-5.75, 0.5, -7.3),
        20.0,
        one,
    );
    layout.place(
        "crate_d",
        (cube, m.wood),
        Vec3::new(-0.55, 0.6, -7.3),
        -6.0,
        Vec3::splat(1.2),
    );
    layout.place(
        "barrel_a",
        (barrel, m.barrel),
        Vec3::new(5.3, 0.5, -7.45),
        0.0,
        one,
    );
    layout.place(
        "barrel_b",
        (barrel, m.barrel),
        Vec3::new(6.15, 0.5, -7.2),
        0.0,
        one,
    );
    // Metal only where needed: a pipe along the north wall that turns down to the floor.
    layout.add(
        "pipe_run",
        pipe,
        m.metal,
        Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 6.0, 1.0),
            Quat::from_rotation_z(90f32.to_radians()),
            Vec3::new(4.3, 3.1, -7.92),
        ),
    );
    layout.place(
        "pipe_drop",
        (pipe, m.metal),
        Vec3::new(7.3, 1.55, -7.92),
        0.0,
        Vec3::new(1.0, 3.1, 1.0),
    );
    // The direction sign in a metal frame on the shaded east face of the inner wall.
    layout.place(
        "sign_frame",
        (cube, m.metal),
        Vec3::new(-1.285, 2.45, -5.5),
        0.0,
        Vec3::new(0.03, 0.56, 1.8),
    );
    layout.place(
        "sign",
        (cube, m.sign),
        Vec3::new(-1.25, 2.45, -5.5),
        0.0,
        Vec3::new(0.04, 0.4, 1.6),
    );
    // Light fixtures of the local lights: the warm lamp on the west wall, the spot on the
    // inner wall.
    layout.place(
        "lamp_warm",
        (cube, m.lamp_warm),
        Vec3::new(-7.91, 2.85, -6.5),
        0.0,
        Vec3::new(0.18, 0.12, 0.32),
    );
    layout.place(
        "lamp_spot",
        (cube, m.lamp_spot),
        Vec3::new(-1.22, 3.35, -6.5),
        0.0,
        Vec3::new(0.16, 0.1, 0.32),
    );
    layout.place(
        ENEMY,
        (capsule, m.enemy),
        Vec3::new(-2.3, 0.9, -3.4),
        0.0,
        one,
    );

    let cameras = cameras();
    Ok(ReferenceScene {
        scene: RenderScene {
            camera: cameras[0].camera,
            sun: sun(),
            sky: sky_colors(),
            environment: Some(Environment::new(sky)),
            probes: None,
            lights: lights(),
            instances: layout.instances,
            ..RenderScene::default()
        },
        cameras,
        names: layout.names,
    })
}

#[cfg(test)]
mod tests {
    use ferro_assets::TextureFormat;

    use std::f32::consts::{PI, TAU};

    use ferro_core::math::Vec3;

    use super::{
        EYE_HEIGHT, SKY_WIDTH, SUN_DISC_DEGREES, SUN_DISC_RADIANCE, cameras, lights, sky_colors,
        sky_image, sun, textures,
    };
    use crate::scene::RenderScene;

    #[test]
    fn cameras_are_named_at_eye_height_and_look_at_the_courtyard() {
        let cameras = cameras();
        let names: Vec<&str> = cameras.iter().map(|c| c.name).collect();
        assert_eq!(names, ["overview", "corner", "enemy", "sign"]);
        for camera in &cameras {
            let t = &camera.camera.transform;
            assert_eq!(t.translation.y, EYE_HEIGHT, "{}", camera.name);
            assert!(camera.camera.validate().is_ok());
            assert!(t.translation.x.abs() < 8.0 && t.translation.z.abs() < 12.0);
            // Every camera looks roughly level, as a player does.
            assert!(t.forward().y.abs() < 0.3, "{} looks level", camera.name);
        }
    }

    #[test]
    fn the_sun_and_the_lights_are_valid() {
        let scene = RenderScene {
            sun: sun(),
            lights: lights(),
            ..RenderScene::default()
        };
        assert!(scene.validate().is_ok());
        let to_sun = sun().to_sun();
        let elevation = to_sun.y.asin().to_degrees();
        assert!((45.0..52.0).contains(&elevation), "{elevation}");
        assert!(to_sun.x < 0.0 && to_sun.z > 0.0, "from the south-west");
    }

    #[test]
    fn the_sky_has_its_sun_disc() {
        let sky = sky_image(SKY_WIDTH);
        assert_eq!((sky.width, sky.height), (SKY_WIDTH, SKY_WIDTH / 2));
        assert_eq!(sky.validate(), Ok(()));
        // Every texel with its direction (the mapping of `procedural::equirect`, ADR-0102):
        // the disc is where the sun is, and nowhere else.
        let to_sun = sun().to_sun();
        let (width, height) = (sky.width as usize, sky.height as usize);
        let (mut brightest, mut brightest_angle) = (0.0_f32, 180.0_f32);
        let mut away = 0.0_f32;
        for (index, texel) in sky.mips[0].as_chunks::<16>().0.iter().enumerate() {
            let (x, y) = (index % width, index / width);
            let theta = (y as f32 + 0.5) / height as f32 * PI;
            let phi = ((x as f32 + 0.5) / width as f32 - 0.5) * TAU;
            let direction = Vec3::new(
                theta.sin() * phi.sin(),
                theta.cos(),
                -theta.sin() * phi.cos(),
            );
            let red = f32::from_le_bytes([texel[0], texel[1], texel[2], texel[3]]);
            let angle = direction.dot(to_sun).clamp(-1.0, 1.0).acos().to_degrees();
            if red > brightest {
                (brightest, brightest_angle) = (red, angle);
            }
            if angle > 15.0 {
                away = away.max(red);
            }
        }
        assert!(brightest >= SUN_DISC_RADIANCE, "the disc: {brightest}");
        assert!(
            brightest_angle < SUN_DISC_DEGREES,
            "the brightest texel is {brightest_angle} degrees from the sun"
        );
        assert!(away < 2.0, "15 degrees away only the sky is left: {away}");
    }

    #[test]
    fn the_sky_colors_are_a_clear_day_over_a_warm_floor() {
        let sky = sky_colors();
        assert!(
            sky.zenith[2] > sky.zenith[0] * 2.0,
            "a blue zenith: {:?}",
            sky.zenith
        );
        assert!(
            sky.ground[0] > sky.ground[2],
            "a warm bounce: {:?}",
            sky.ground
        );
        assert!(sky.horizon.iter().sum::<f32>() > sky.zenith.iter().sum::<f32>());
    }

    #[test]
    fn the_textures_are_srgb_albedos_and_a_linear_normal_map() {
        let generated = textures();
        for albedo in [
            &generated.floor,
            &generated.wall,
            &generated.letter,
            &generated.crate_planks,
            &generated.sign,
        ] {
            assert_eq!(albedo.validate(), Ok(()));
            assert_eq!(albedo.format, TextureFormat::Rgba8UnormSrgb);
        }
        assert_eq!(generated.floor_normal.validate(), Ok(()));
        assert_eq!(generated.floor_normal.format, TextureFormat::Rgba8Unorm);
        assert_eq!((generated.sign.width, generated.sign.height), (512, 128));
    }
}
