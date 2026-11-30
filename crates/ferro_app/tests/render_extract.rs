//! The extract without a GPU (ADR-0110, ADR-0113): a recording backend stands in for the
//! renderer, so camera choice, instances, materials, textures, glTF meshes, interpolation,
//! environment, sky images, lights, highlights, styles, errors, caching and hot reload are
//! checked exactly.

use std::fs;
use std::path::Path;

use ferro_app::render::{CameraChoice, ExtractError, FrameRequest, RenderBackend, RenderExtract};
use ferro_assets::{Mesh, MeshData, Model, Node, Primitive as GltfPrimitive, TextureData};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{AssetPath, ContentRoot, Severity, Transform};
use ferro_ecs::{Entity, Name, World};
use ferro_render::bake::ProbeFile;
use ferro_render::{
    EnvironmentHandle, Light, Lut3d, LutHandle, MAX_LIGHTS, MaterialDesc, MaterialHandle,
    MeshHandle, ParticleAssets, ParticleEffect, ParticleEffectHandle, ProbeGrid, ProbeGridHandle,
    RenderError, TextureHandle, Tonemapper, procedural,
};
use ferro_scene::{
    Attachment, Camera, Environment, Highlight, MeshRenderer, PointLight, Primitive, Sky,
    SpotLight, Style, Sun,
};

/// A handle with index `index` (handles serialize as plain integers, ADR-0020).
fn handle<T: serde::de::DeserializeOwned>(index: usize) -> T {
    serde_json::from_value(serde_json::json!(index)).expect("handles are integers")
}

/// Records every upload; sky images that are not twice as wide as tall fail, as in the
/// renderer (ADR-0102).
#[derive(Debug, Default)]
struct Recorder {
    meshes: Vec<(String, usize)>,
    textures: Vec<(String, ferro_assets::TextureFormat)>,
    materials: Vec<(String, MaterialDesc)>,
    updates: Vec<(MaterialHandle, MaterialDesc)>,
    /// Sky images: label, width and the red value of the first texel.
    skies: Vec<(String, u32, f32)>,
    /// LUTs: label and size.
    luts: Vec<(String, u32)>,
    /// Particle effects: label and number of emitters.
    effects: Vec<(String, usize)>,
    /// Light probe grids: label, counts and the first coefficient of the first probe (red).
    probe_grids: Vec<(String, [u32; 3], f32)>,
}

impl RenderBackend for Recorder {
    fn add_mesh(&mut self, label: &str, mesh: &MeshData) -> Result<MeshHandle, RenderError> {
        self.meshes.push((label.to_owned(), mesh.triangle_count()));
        Ok(handle(self.meshes.len() - 1))
    }

    fn add_texture(
        &mut self,
        label: &str,
        texture: &TextureData,
    ) -> Result<TextureHandle, RenderError> {
        self.textures.push((label.to_owned(), texture.format));
        Ok(handle(self.textures.len() - 1))
    }

    fn add_material(
        &mut self,
        label: &str,
        desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        self.materials.push((label.to_owned(), desc.clone()));
        Ok(handle(self.materials.len() - 1))
    }

    fn update_material(
        &mut self,
        handle: MaterialHandle,
        desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        self.updates.push((handle, desc.clone()));
        Ok(())
    }

    fn add_environment(
        &mut self,
        label: &str,
        image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError> {
        if image.width != 2 * image.height {
            return Err(RenderError::InvalidEnvironment {
                label: label.to_owned(),
                expected: "an equirectangular image twice as wide as tall".to_owned(),
                found: format!("{}x{}", image.width, image.height),
            });
        }
        let red = image.mips[0]
            .first_chunk::<2>()
            .map(|half| half_to_f32(u16::from_le_bytes(*half)))
            .unwrap_or_default();
        self.skies.push((label.to_owned(), image.width, red));
        Ok(handle(self.skies.len() - 1))
    }

    fn add_lut(&mut self, label: &str, lut: &Lut3d) -> Result<LutHandle, RenderError> {
        self.luts.push((label.to_owned(), lut.size()));
        Ok(handle(self.luts.len() - 1))
    }

    fn add_particle_effect(
        &mut self,
        label: &str,
        effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError> {
        self.effects.push((label.to_owned(), effect.emitters.len()));
        Ok(handle(self.effects.len() - 1))
    }

    fn update_particle_effect(
        &mut self,
        _handle: ParticleEffectHandle,
        _effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<(), RenderError> {
        Ok(())
    }

    fn add_probe_grid(
        &mut self,
        label: &str,
        grid: &ProbeGrid,
    ) -> Result<ProbeGridHandle, RenderError> {
        let red = grid.coefficients.first().map_or(0.0, |probe| probe[0][0]);
        self.probe_grids.push((label.to_owned(), grid.counts, red));
        Ok(handle(self.probe_grids.len() - 1))
    }
}

/// Writes a probe file (ADR-0191) of 3 x 2 x 2 probes that all see the uniform radiance `red`
/// (in red), as `ferro bake` would.
fn probes(root: &Path, file: &str, red: f32) {
    let grid = ProbeGrid::filled(
        [-1.0, 0.0, -1.0],
        [1.0, 2.0, 1.0],
        [3, 2, 2],
        ferro_render::sh::uniform([red, 0.5, 0.25]),
    );
    ProbeFile::new(grid)
        .write(&root.join(file))
        .expect("write the probe file");
}

/// An IEEE half float as `f32` (finite, normal values: the test images).
fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    if exponent == 0 {
        return sign * mantissa * 2f32.powi(-24);
    }
    sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15)
}

fn asset(text: &str) -> AssetPath {
    AssetPath::parse(text).expect("valid asset path")
}

fn write(root: &Path, file: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("create folders");
    fs::write(path, bytes).expect("write");
}

fn png(root: &Path, file: &str, rgba: [u8; 4]) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("create folders");
    image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba))
        .save(&path)
        .expect("write png");
}

/// An HDR image (`.hdr`) of `width` x `height` texels of one color.
fn hdr(root: &Path, file: &str, (width, height): (u32, u32), rgb: [f32; 3]) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("create folders");
    image::Rgb32FImage::from_pixel(width, height, image::Rgb(rgb))
        .save(&path)
        .expect("write hdr");
}

/// The identity color grading LUT of size 2 in `.cube` form.
const IDENTITY_CUBE: &str =
    "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

/// A GLB with one mesh of `parts` primitives (cubes).
fn glb(parts: usize) -> Vec<u8> {
    let model = Model {
        meshes: vec![Mesh {
            name: Some("crate".to_owned()),
            primitives: (0..parts)
                .map(|_| GltfPrimitive {
                    data: procedural::cube(1.0),
                    material: None,
                })
                .collect(),
        }],
        nodes: vec![Node {
            mesh: Some(0),
            ..Node::default()
        }],
        scene: vec![0],
        ..Model::default()
    };
    ferro_assets::write_glb(&model).expect("write glb")
}

fn world() -> World {
    let mut world = World::new();
    ferro_scene::register(&mut world).expect("register");
    world.insert_resource(Environment::default());
    world
}

fn spawn_camera(world: &mut World, name: &str, at: Vec3) -> Entity {
    world
        .spawn((
            Name::new(name),
            Camera::default(),
            Transform::from_translation(at),
        ))
        .expect("spawn camera")
}

fn drawn(world: &mut World, name: &str, renderer: MeshRenderer, transform: Transform) -> Entity {
    world
        .spawn((Name::new(name), renderer, transform))
        .expect("spawn")
}

fn primitive(primitive: Primitive, material: &str) -> MeshRenderer {
    MeshRenderer {
        mesh: None,
        primitive: Some(primitive),
        material: asset(material),
    }
}

fn mesh(path: &str, material: &str) -> MeshRenderer {
    MeshRenderer {
        mesh: Some(asset(path)),
        primitive: None,
        material: asset(material),
    }
}

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        write(
            dir.path(),
            "materials/red.ron",
            "Material(albedo_tint: (0.8, 0.1, 0.1))",
        );
        write(
            dir.path(),
            "materials/gray.ron",
            "Material(albedo_tint: (0.5, 0.5, 0.5), roughness_scale: 0.9)",
        );
        Self { dir }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn extract(&self) -> RenderExtract {
        RenderExtract::new(ContentRoot::new(self.root()))
    }
}

fn frame(
    extract: &mut RenderExtract,
    world: &World,
    gpu: &mut Recorder,
) -> ferro_app::render::RenderFrame {
    extract
        .extract(world, gpu, &FrameRequest::default())
        .expect("a camera")
}

#[test]
fn instances_follow_entity_order_and_each_asset_uploads_once() {
    let fixture = Fixture::new();
    let mut world = world();
    let floor_at = Transform::from_translation(Vec3::ZERO).with_scale(Vec3::new(20.0, 1.0, 20.0));
    drawn(
        &mut world,
        "floor",
        primitive(Primitive::Plane, "materials/gray.ron"),
        floor_at,
    );
    let box_at = Transform {
        translation: Vec3::new(1.0, 0.5, -2.0),
        rotation: Quat::from_rotation_y(0.5),
        scale: Vec3::splat(2.0),
    };
    drawn(
        &mut world,
        "box_a",
        primitive(Primitive::Cube, "materials/red.ron"),
        box_at,
    );
    drawn(
        &mut world,
        "box_b",
        primitive(Primitive::Cube, "materials/red.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "ball",
        primitive(Primitive::Sphere, "materials/gray.ron"),
        Transform::IDENTITY,
    );
    spawn_camera(&mut world, "cam", Vec3::new(0.0, 1.6, 5.0));

    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let first = frame(&mut extract, &world, &mut gpu);
    assert!(first.errors().next().is_none(), "{:?}", first.issues);
    let labels: Vec<&str> = gpu.meshes.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(
        labels,
        ["primitive Plane", "primitive Cube", "primitive Sphere"]
    );
    assert_eq!(
        gpu.meshes[2].1,
        48 * 24 * 2 - 2 * 48,
        "48 x 24 sphere, poles collapsed"
    );
    let materials: Vec<&str> = gpu
        .materials
        .iter()
        .map(|(label, _)| label.as_str())
        .collect();
    assert_eq!(materials, ["materials/gray.ron", "materials/red.ron"]);
    assert_eq!(gpu.materials[1].1.albedo_tint, [0.8, 0.1, 0.1]);
    assert_eq!(gpu.materials[0].1.roughness_scale, 0.9);

    let instances = &first.scene.instances;
    assert_eq!(instances.len(), 4);
    assert_eq!(
        instances.iter().map(|i| i.mesh.index()).collect::<Vec<_>>(),
        [0, 1, 1, 2],
        "entity order"
    );
    assert_eq!(
        instances
            .iter()
            .map(|i| i.material.index())
            .collect::<Vec<_>>(),
        [0, 1, 1, 0]
    );
    assert_eq!(
        instances[0].transform,
        floor_at.matrix(),
        "unit plane scaled to 20 x 20 m"
    );
    assert_eq!(instances[1].transform, box_at.matrix());
    assert_eq!(first.camera_name, "cam");
    assert_eq!(
        first.scene.camera.transform.translation,
        Vec3::new(0.0, 1.6, 5.0)
    );
    assert_eq!(first.scene.camera.fov_y_degrees, 70.0);

    let second = frame(&mut extract, &world, &mut gpu);
    assert_eq!(second, first, "the same world gives the same frame");
    assert_eq!(
        (gpu.meshes.len(), gpu.materials.len()),
        (3, 2),
        "nothing uploaded twice"
    );
    assert_eq!(extract.cached_counts(), (3, 0, 2));
}

#[test]
fn material_textures_load_in_the_color_space_of_their_slot() {
    let fixture = Fixture::new();
    png(
        fixture.root(),
        "textures/wall_albedo.png",
        [200, 150, 100, 255],
    );
    png(
        fixture.root(),
        "textures/wall_normal.png",
        [128, 128, 255, 255],
    );
    png(fixture.root(), "textures/wall_orm.png", [255, 200, 0, 255]);
    write(
        fixture.root(),
        "materials/wall.ron",
        r#"Material(
    albedo: "textures/wall_albedo.png", normal: "textures/wall_normal.png",
    orm: "textures/wall_orm.png", normal_strength: 0.6, uv_scale: (2, 2),
)"#,
    );
    let mut world = world();
    drawn(
        &mut world,
        "wall",
        primitive(Primitive::Cube, "materials/wall.ron"),
        Transform::IDENTITY,
    );
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let frame = frame(&mut extract, &world, &mut gpu);
    assert!(frame.issues.is_empty(), "{:?}", frame.issues);
    use ferro_assets::TextureFormat;
    assert_eq!(
        gpu.textures,
        [
            (
                "textures/wall_albedo.png".to_owned(),
                TextureFormat::Rgba8UnormSrgb
            ),
            (
                "textures/wall_normal.png".to_owned(),
                TextureFormat::Rgba8Unorm
            ),
            (
                "textures/wall_orm.png".to_owned(),
                TextureFormat::Rgba8Unorm
            ),
        ]
    );
    let desc = &gpu.materials[0].1;
    assert_eq!(
        (desc.albedo, desc.normal, desc.orm),
        (Some(handle(0)), Some(handle(1)), Some(handle(2)))
    );
    assert_eq!((desc.normal_strength, desc.uv_scale), (0.6, [2.0, 2.0]));
}

#[test]
fn gltf_meshes_become_one_instance_per_primitive() {
    let fixture = Fixture::new();
    write(fixture.root(), "models/crate.glb", glb(2));
    let mut world = world();
    let at = Transform::from_translation(Vec3::new(3.0, 0.0, 0.0));
    drawn(
        &mut world,
        "crate_1",
        mesh("models/crate.glb#mesh0", "materials/red.ron"),
        at,
    );
    drawn(
        &mut world,
        "crate_2",
        mesh("models/crate.glb#crate", "materials/red.ron"),
        at,
    );
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let frame = frame(&mut extract, &world, &mut gpu);
    assert!(frame.issues.is_empty(), "{:?}", frame.issues);
    let labels: Vec<&str> = gpu.meshes.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "models/crate.glb#mesh0 primitive 0",
            "models/crate.glb#mesh0 primitive 1",
            "models/crate.glb#crate primitive 0",
            "models/crate.glb#crate primitive 1"
        ],
        "selected by index and by name (ADR-0030)"
    );
    assert_eq!(frame.scene.instances.len(), 4);
    assert!(
        frame
            .scene
            .instances
            .iter()
            .all(|i| i.transform == at.matrix())
    );
}

#[test]
fn broken_assets_name_the_entity_and_the_field_and_the_rest_is_drawn() {
    let fixture = Fixture::new();
    write(
        fixture.root(),
        "materials/typo.ron",
        "Material(\n    albedo_tnt: (1, 0, 0),\n)\n",
    );
    write(
        fixture.root(),
        "materials/leaf.ron",
        r#"Material(model: Foliage, albedo: "textures/leaf.png")"#,
    );
    write(fixture.root(), "models/broken.glb", "not a glb");
    let mut world = world();
    drawn(
        &mut world,
        "good",
        primitive(Primitive::Cube, "materials/red.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "missing",
        primitive(Primitive::Cube, "materials/rd.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "typo",
        primitive(Primitive::Cube, "materials/typo.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "leaf",
        primitive(Primitive::Plane, "materials/leaf.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "model",
        mesh("models/broken.glb", "materials/red.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "both",
        MeshRenderer {
            mesh: Some(asset("models/broken.glb")),
            primitive: Some(Primitive::Cube),
            material: asset("materials/red.ron"),
        },
        Transform::IDENTITY,
    );
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let frame = frame(&mut extract, &world, &mut gpu);
    assert_eq!(frame.scene.instances.len(), 1, "only `good` is drawn");
    let targets: Vec<&str> = frame.issues.iter().map(|i| i.target.as_str()).collect();
    assert_eq!(
        targets,
        [
            "missing:MeshRenderer.material",
            "typo:MeshRenderer.material",
            "leaf:MeshRenderer.material",
            "model:MeshRenderer.mesh",
            "both:MeshRenderer.mesh"
        ]
    );
    assert!(
        frame
            .issues
            .iter()
            .all(|issue| issue.severity == Severity::Error)
    );
    let missing = &frame.issues[0];
    assert!(
        missing.diagnostics[0]
            .message
            .contains("did you mean `materials/red.ron`?"),
        "{:?}",
        missing.diagnostics
    );
    let typo = &frame.issues[1].diagnostics[0];
    assert_eq!(
        (typo.file.as_deref(), typo.line, typo.field.as_deref()),
        (Some("materials/typo.ron"), Some(2), Some("albedo_tnt"))
    );
    assert!(
        frame.issues[2]
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("textures/leaf.png")),
        "{:?}",
        frame.issues[2].diagnostics
    );
    assert!(
        frame.issues[3].message.contains("models/broken.glb"),
        "{}",
        frame.issues[3]
    );
    assert!(
        frame.issues[4]
            .message
            .contains("both `mesh` and `primitive`")
    );
    let diagnostics = frame.issues[1].to_diagnostics();
    assert_eq!(
        diagnostics[0].field.as_deref(),
        Some("typo:MeshRenderer.material")
    );

    // Failures are cached: fixing the file changes nothing until it is reloaded.
    write(
        fixture.root(),
        "materials/typo.ron",
        "Material(albedo_tint: (1, 0, 0))",
    );
    let again = self::frame(&mut extract, &world, &mut gpu);
    assert_eq!(again.scene.instances.len(), 1);
    let report = extract.reload(&[asset("materials/typo.ron")], &mut gpu);
    assert_eq!(report.reloaded, [asset("materials/typo.ron")]);
    let fixed = self::frame(&mut extract, &world, &mut gpu);
    assert_eq!(fixed.scene.instances.len(), 2, "{:?}", fixed.issues);
}

#[test]
fn frames_blend_the_last_two_ticks() {
    let fixture = Fixture::new();
    let mut world = world();
    let bot = drawn(
        &mut world,
        "bot",
        primitive(Primitive::Cube, "materials/red.ron"),
        Transform::IDENTITY,
    );
    let cam = spawn_camera(&mut world, "cam", Vec3::new(0.0, 0.0, 10.0));
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    extract.begin_tick(&world);
    world
        .get_mut::<Transform>(bot)
        .expect("transform")
        .translation = Vec3::new(2.0, 0.0, 0.0);
    world
        .get_mut::<Transform>(cam)
        .expect("transform")
        .translation = Vec3::new(0.0, 0.0, 6.0);
    let request = |alpha| FrameRequest {
        camera: CameraChoice::Named("cam".to_owned()),
        alpha,
        ..FrameRequest::default()
    };
    let half = extract
        .extract(&world, &mut gpu, &request(0.5))
        .expect("frame");
    assert!(
        half.scene.instances[0]
            .transform
            .w_axis
            .truncate()
            .abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-6)
    );
    assert!(
        half.scene
            .camera
            .transform
            .translation
            .abs_diff_eq(Vec3::new(0.0, 0.0, 8.0), 1e-6)
    );
    let now = extract
        .extract(&world, &mut gpu, &request(1.0))
        .expect("frame");
    assert_eq!(
        now.scene.instances[0].transform.w_axis.truncate(),
        Vec3::new(2.0, 0.0, 0.0)
    );
    let before = extract
        .extract(&world, &mut gpu, &request(0.0))
        .expect("frame");
    assert_eq!(
        before.scene.instances[0].transform.w_axis.truncate(),
        Vec3::ZERO
    );

    // The window's view: the interpolated position with the rotation and field of view of the
    // request; the world is not touched.
    let look = Quat::from_rotation_y(0.75) * Quat::from_rotation_x(-0.25);
    let viewed = extract
        .extract(
            &world,
            &mut gpu,
            &FrameRequest {
                rotation: Some(look),
                fov_y_degrees: Some(103.0),
                ..request(0.5)
            },
        )
        .expect("frame");
    let camera = viewed.scene.camera;
    assert!(
        camera
            .transform
            .translation
            .abs_diff_eq(Vec3::new(0.0, 0.0, 8.0), 1e-6)
    );
    assert_eq!(camera.transform.rotation, look, "exactly the shown view");
    assert_eq!(camera.fov_y_degrees, 103.0);
    assert_eq!(
        *world.get::<Camera>(cam).expect("camera"),
        Camera::default(),
        "presentation only"
    );
    match extract.extract(
        &world,
        &mut gpu,
        &FrameRequest {
            fov_y_degrees: Some(0.0),
            ..request(1.0)
        },
    ) {
        Err(ExtractError::InvalidCamera { field, found, .. }) => {
            assert_eq!(
                (field.as_str(), found.as_str()),
                ("Camera.fov_y_degrees", "0")
            );
        }
        other => panic!("expected an invalid field of view, got {other:?}"),
    }
    extract.world_rebuilt(&world);
    let rebuilt = extract
        .extract(&world, &mut gpu, &request(0.0))
        .expect("frame");
    assert_eq!(
        rebuilt.scene.instances[0].transform.w_axis.truncate(),
        Vec3::new(2.0, 0.0, 0.0),
        "a new world has no previous poses"
    );
}

#[test]
fn environment_sky_image_lights_style_and_probes_reach_the_renderer() {
    let fixture = Fixture::new();
    hdr(fixture.root(), "hdri/noon.hdr", (16, 8), [2.0, 1.0, 0.5]);
    probes(fixture.root(), "baked/range.probes", 0.75);
    write(fixture.root(), "luts/warm.cube", IDENTITY_CUBE);
    write(
        fixture.root(),
        "style/look.ron",
        "Style(\n    exposure_ev: -0.5,\n    tonemapper: aces_fitted,\n    lut: \"luts/warm.cube\",\n)\n",
    );
    let sky = Sky {
        zenith: [0.1, 0.2, 0.4],
        intensity: 2.0,
        ..Sky::default()
    };
    let mut world = world();
    world.insert_resource(Environment {
        sky_hdri: Some(asset("hdri/noon.hdr")),
        hdri_intensity: 0.75,
        hdri_rotation_degrees: 90.0,
        sky,
        sun: Sun {
            direction: [0.0, -1.0, 0.0],
            color: [1.0, 0.5, 0.25],
            intensity: 3.0,
        },
        probes: Some(asset("baked/range.probes")),
        probe_volume: None,
    });
    world.insert_resource(Style {
        file: asset("style/look.ron"),
    });
    spawn_camera(&mut world, "cam", Vec3::Z);
    let down = Transform {
        translation: Vec3::new(0.0, 4.0, 0.0),
        rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        scale: Vec3::ONE,
    };
    world
        .spawn((Name::new("spot"), SpotLight::default(), down))
        .expect("spawn");
    world
        .spawn((
            Name::new("lamp"),
            PointLight {
                range: 4.0,
                ..PointLight::default()
            },
            Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)),
        ))
        .expect("spawn");
    // Broken lights: issues follow entity order, not the point-then-spot order of the queries.
    world
        .spawn((
            Name::new("wide"),
            SpotLight {
                outer_angle_degrees: 95.0,
                ..SpotLight::default()
            },
            Transform::IDENTITY,
        ))
        .expect("spawn");
    world
        .spawn((
            Name::new("dark"),
            PointLight {
                intensity: -2.0,
                ..PointLight::default()
            },
            Transform::IDENTITY,
        ))
        .expect("spawn");
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let frame = frame(&mut extract, &world, &mut gpu);

    assert_eq!(frame.scene.sun.direction, Vec3::NEG_Y);
    assert_eq!(frame.scene.sun.color, [1.0, 0.5, 0.25]);
    assert_eq!(frame.scene.sun.intensity, 3.0);
    assert_eq!(frame.scene.sky.zenith, [0.1, 0.2, 0.4]);
    assert_eq!(frame.scene.sky.intensity, 2.0);
    // The sky image, baked once, linear (the red of its first texel is the written 2.0).
    assert_eq!(gpu.skies, [("hdri/noon.hdr".to_owned(), 16, 2.0)]);
    let environment = frame.scene.environment.expect("the sky image");
    assert_eq!(environment.map, handle(0));
    assert_eq!(
        (environment.intensity, environment.rotation_degrees),
        (0.75, 90.0)
    );
    // The baked probes, read from their file and uploaded once (ADR-0192).
    assert_eq!(frame.scene.probes, Some(handle(0)));
    let red = ferro_render::sh::uniform([0.75, 0.5, 0.25])[0][0];
    assert_eq!(
        gpu.probe_grids,
        [("baked/range.probes".to_owned(), [3, 2, 2], red)]
    );

    assert_eq!(
        frame.scene.lights.len(),
        2,
        "spot and lamp; `wide` and `dark` are out of range"
    );
    let Light::Spot(spot) = frame.scene.lights[0] else {
        panic!("the spot comes first in entity order");
    };
    assert_eq!(spot.position, Vec3::new(0.0, 4.0, 0.0));
    assert!(spot.direction.abs_diff_eq(Vec3::NEG_Y, 1e-6));
    assert_eq!(
        frame.scene.lights[1],
        Light::Point(ferro_render::PointLight {
            position: Vec3::new(1.0, 2.0, 3.0),
            color: [1.0; 3],
            intensity: 10.0,
            range: 4.0
        })
    );
    assert!(frame.scene.validate().is_ok(), "the renderer accepts it");

    // The look of the style file, with its LUT uploaded once.
    assert_eq!(frame.look.file, Some(asset("style/look.ron")));
    assert_eq!(frame.look.style.exposure_ev, -0.5);
    assert_eq!(gpu.luts, [("luts/warm.cube".to_owned(), 2)]);
    let settings = frame.look.settings(ferro_render::RenderSettings::default());
    assert_eq!(settings.tonemapper, Tonemapper::AcesFitted);
    assert_eq!(
        (settings.exposure_ev, settings.lut),
        (-0.5, Some(handle(0)))
    );

    let issues: Vec<(&str, Severity)> = frame
        .issues
        .iter()
        .map(|issue| (issue.target.as_str(), issue.severity))
        .collect();
    assert_eq!(
        issues,
        [
            ("wide:SpotLight.outer_angle_degrees", Severity::Error),
            ("dark:PointLight.intensity", Severity::Error),
        ]
    );
    let again = self::frame(&mut extract, &world, &mut gpu);
    assert_eq!(again.scene, frame.scene);
    assert_eq!(
        (gpu.skies.len(), gpu.luts.len(), gpu.probe_grids.len()),
        (1, 1, 1),
        "cached"
    );
}

#[test]
fn probe_files_that_cannot_be_used_are_errors_and_the_sky_lights_the_scene() {
    let fixture = Fixture::new();
    probes(fixture.root(), "baked/good.probes", 1.0);
    let mut damaged = fs::read(fixture.root().join("baked/good.probes")).expect("read");
    let last = damaged.len() - 1;
    damaged[last] ^= 0x10;
    write(fixture.root(), "baked/damaged.probes", damaged);
    write(
        fixture.root(),
        "baked/pointer.probes",
        "version https://git-lfs.github.com/spec/v1\noid sha256:00\nsize 1400\n",
    );
    let mut world = world();
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    for (file, field, expected) in [
        ("baked/damaged.probes", Some("payload_hash"), "damaged"),
        ("baked/pointer.probes", None, "git lfs pull"),
        ("baked/Good.probes", None, "letter case"),
        (
            "baked/goood.probes",
            None,
            "did you mean `baked/good.probes`?",
        ),
    ] {
        world.insert_resource(Environment {
            probes: Some(asset(file)),
            ..Environment::default()
        });
        let frame = frame(&mut extract, &world, &mut gpu);
        assert_eq!(frame.scene.probes, None, "{file}: the sky lights the scene");
        let issue = frame.errors().next().expect("an error");
        assert_eq!(issue.target, "Environment.probes");
        assert!(issue.message.contains(file), "{issue}");
        let diagnostic = &issue.diagnostics[0];
        assert_eq!(diagnostic.field.as_deref(), field, "{diagnostic}");
        let text = format!("{issue} {diagnostic}");
        assert!(text.contains(expected), "{file}: {text}");
        // A failure is not read again every frame.
        let again = self::frame(&mut extract, &world, &mut gpu);
        assert_eq!(again.issues, frame.issues);
    }
    assert!(gpu.probe_grids.is_empty(), "nothing reached the renderer");
}

#[test]
fn probe_files_reload_and_keep_the_last_good_grid() {
    let fixture = Fixture::new();
    probes(fixture.root(), "baked/range.probes", 1.0);
    let mut world = world();
    world.insert_resource(Environment {
        probes: Some(asset("baked/range.probes")),
        ..Environment::default()
    });
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let first = frame(&mut extract, &world, &mut gpu);
    assert_eq!(first.scene.probes, Some(handle(0)));

    // A new bake: uploaded again, the next frame has the new grid.
    probes(fixture.root(), "baked/range.probes", 2.0);
    let report = extract.reload(&[asset("baked/range.probes")], &mut gpu);
    assert_eq!(report.reloaded, [asset("baked/range.probes")]);
    let red = ferro_render::sh::uniform([2.0, 0.5, 0.25])[0][0];
    assert_eq!(gpu.probe_grids.len(), 2);
    assert_eq!(gpu.probe_grids[1].2, red, "the new grid");
    let rebaked = frame(&mut extract, &world, &mut gpu);
    assert_eq!(rebaked.scene.probes, Some(handle(1)));

    // A broken file keeps the last good grid, with the diagnostics of the file.
    write(fixture.root(), "baked/range.probes", "FERRO-PROBES 2\n");
    let report = extract.reload(&[asset("baked/range.probes")], &mut gpu);
    assert!(report.reloaded.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].file, asset("baked/range.probes"));
    assert_eq!(
        report.failed[0].diagnostics[0].message,
        "unsupported probe file version"
    );
    let kept = frame(&mut extract, &world, &mut gpu);
    assert!(kept.issues.is_empty(), "{:?}", kept.issues);
    assert_eq!(kept.scene.probes, Some(handle(1)), "the last good grid");

    // A probe file that appears after a failed first read is picked up by the reload.
    world.insert_resource(Environment {
        probes: Some(asset("baked/later.probes")),
        ..Environment::default()
    });
    let missing = frame(&mut extract, &world, &mut gpu);
    assert_eq!(missing.scene.probes, None);
    probes(fixture.root(), "baked/later.probes", 3.0);
    let report = extract.reload(&[asset("baked/later.probes")], &mut gpu);
    assert_eq!(report.reloaded, [asset("baked/later.probes")]);
    let found = frame(&mut extract, &world, &mut gpu);
    assert_eq!(found.scene.probes, Some(handle(2)));
    assert!(found.issues.is_empty(), "{:?}", found.issues);

    // A rebuilt world without probes drops them: using them again reads the file again.
    world.insert_resource(Environment::default());
    extract.world_rebuilt(&world);
    world.insert_resource(Environment {
        probes: Some(asset("baked/later.probes")),
        ..Environment::default()
    });
    frame(&mut extract, &world, &mut gpu);
    assert_eq!(gpu.probe_grids.len(), 4);
}

#[test]
fn broken_environments_sky_images_and_styles_fall_back_with_errors() {
    let fixture = Fixture::new();
    hdr(fixture.root(), "hdri/square.hdr", (8, 8), [1.0; 3]);
    write(
        fixture.root(),
        "style/bright.ron",
        "Style(\n    bloom: (intensity: 7.0),\n)\n",
    );
    write(
        fixture.root(),
        "style/no_lut.ron",
        "Style(exposure_ev: 1.0, lut: \"luts/missing.cube\")",
    );
    let mut world = world();
    world.insert_resource(Environment {
        sky_hdri: Some(asset("hdri/square.hdr")),
        sun: Sun {
            intensity: -1.0,
            ..Sun::default()
        },
        ..Environment::default()
    });
    world.insert_resource(Style {
        file: asset("style/bright.ron"),
    });
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let frame = frame(&mut extract, &world, &mut gpu);
    let targets: Vec<&str> = frame.issues.iter().map(|i| i.target.as_str()).collect();
    assert_eq!(
        targets,
        [
            "Environment.sun.intensity",
            "Environment.sky_hdri",
            "Style.file"
        ]
    );
    assert!(frame.issues.iter().all(|issue| issue.is_error()));
    assert_eq!(
        frame.scene.sun,
        ferro_render::Sun::default(),
        "the default sun"
    );
    assert_eq!(frame.scene.environment, None, "the procedural sky");
    assert!(
        frame.issues[1].message.contains("twice as wide as tall"),
        "{}",
        frame.issues[1]
    );
    // The style's own diagnostic: file, line and field of the bad value.
    let style = &frame.issues[2].diagnostics[0];
    assert_eq!(
        (style.file.as_deref(), style.line, style.field.as_deref()),
        (Some("style/bright.ron"), Some(2), Some("bloom.intensity"))
    );
    assert_eq!(
        frame.look.style,
        ferro_render::Style::default(),
        "the default look"
    );
    assert!(frame.scene.validate().is_ok());

    // A LUT that cannot be read leaves the rest of the style.
    world.insert_resource(Style {
        file: asset("style/no_lut.ron"),
    });
    let frame = self::frame(&mut extract, &world, &mut gpu);
    let issue = frame.errors().last().expect("the LUT");
    assert_eq!(issue.target, "Style.file");
    assert!(issue.message.contains("luts/missing.cube"), "{issue}");
    assert_eq!((frame.look.style.exposure_ev, frame.look.lut), (1.0, None));
}

#[test]
fn highlights_apply_to_the_entity_and_its_children() {
    let fixture = Fixture::new();
    let mut world = world();
    let bot = world
        .spawn((Name::new("bot"), Transform::IDENTITY, Highlight::default()))
        .expect("bot");
    let child = |world: &mut World, name: &str, highlight: Option<Highlight>| {
        let entity = drawn(
            world,
            name,
            primitive(Primitive::Cube, "materials/red.ron"),
            Transform::IDENTITY,
        );
        world
            .insert(
                entity,
                Attachment {
                    parent: bot,
                    local: Transform::IDENTITY,
                },
            )
            .expect("attach");
        if let Some(highlight) = highlight {
            world.insert(entity, highlight).expect("highlight");
        }
        entity
    };
    child(&mut world, "bot/body", None);
    let tinted = Highlight {
        tint: 0.5,
        outline_px: 0.0,
        ..Highlight::default()
    };
    child(&mut world, "bot/head", Some(tinted));
    child(
        &mut world,
        "bot/weapon",
        Some(Highlight {
            outline_px: 40.0,
            ..Highlight::default()
        }),
    );
    drawn(
        &mut world,
        "wall",
        primitive(Primitive::Cube, "materials/gray.ron"),
        Transform::IDENTITY,
    );
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let frame = frame(&mut extract, &world, &mut gpu);
    let highlights: Vec<Option<ferro_render::Highlight>> = frame
        .scene
        .instances
        .iter()
        .map(|instance| instance.highlight)
        .collect();
    assert_eq!(
        highlights,
        [
            Some(ferro_render::Highlight::default()),
            Some(ferro_render::Highlight {
                tint: 0.5,
                outline_px: 0.0,
                ..ferro_render::Highlight::default()
            }),
            None,
            None,
        ],
        "body: the bot's; head: its own; weapon: its own is out of range; wall: none"
    );
    let targets: Vec<&str> = frame.issues.iter().map(|i| i.target.as_str()).collect();
    assert_eq!(targets, ["bot/weapon:Highlight.outline_px"]);
    assert!(frame.scene.validate().is_ok());
}

#[test]
fn lights_beyond_the_budget_are_left_out_with_an_error() {
    let fixture = Fixture::new();
    let mut world = world();
    spawn_camera(&mut world, "cam", Vec3::Z);
    for index in 0..=MAX_LIGHTS {
        world
            .spawn((
                Name::new(format!("lamp_{index}")),
                PointLight::default(),
                Transform::from_translation(Vec3::new(index as f32, 0.0, 0.0)),
            ))
            .expect("spawn");
    }
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let frame = frame(&mut extract, &world, &mut gpu);
    assert_eq!(frame.scene.lights.len(), MAX_LIGHTS);
    let Light::Point(last) = frame.scene.lights[MAX_LIGHTS - 1] else {
        panic!("point lights");
    };
    assert_eq!(last.position.x, (MAX_LIGHTS - 1) as f32, "the first ones");
    let targets: Vec<&str> = frame.issues.iter().map(|i| i.target.as_str()).collect();
    assert_eq!(targets, ["lamp_1024:PointLight"]);
    assert!(
        frame.issues[0].message.contains("1025"),
        "{}",
        frame.issues[0]
    );
    assert!(frame.scene.validate().is_ok());
}

#[test]
fn camera_problems_stop_the_frame() {
    let fixture = Fixture::new();
    let mut world = world();
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    assert_eq!(
        extract
            .extract(&world, &mut gpu, &FrameRequest::default())
            .map(|frame| frame.camera_name),
        Err(ExtractError::NoCamera)
    );
    world
        .spawn((
            Name::new("wide"),
            Camera {
                fov_y_degrees: 190.0,
                ..Camera::default()
            },
            Transform::IDENTITY,
        ))
        .expect("spawn");
    world
        .spawn((Name::new("nowhere"), Camera::default()))
        .expect("spawn");
    let named = |name: &str| FrameRequest {
        camera: CameraChoice::Named(name.to_owned()),
        ..FrameRequest::default()
    };
    match extract.extract(&world, &mut gpu, &named("wide")) {
        Err(ExtractError::InvalidCamera { camera, field, .. }) => {
            assert_eq!(
                (camera.as_str(), field.as_str()),
                ("wide", "Camera.fov_y_degrees")
            );
        }
        other => panic!("expected an invalid camera, got {other:?}"),
    }
    match extract.extract(&world, &mut gpu, &named("nowhere")) {
        Err(ExtractError::InvalidCamera { field, .. }) => assert_eq!(field, "Transform"),
        other => panic!("expected a camera without transform, got {other:?}"),
    }
    match extract.extract(&world, &mut gpu, &named("nobody")) {
        Err(ExtractError::UnknownCamera { cameras, .. }) => {
            assert_eq!(cameras, ["wide", "nowhere"]);
        }
        other => panic!("expected an unknown camera, got {other:?}"),
    }
}

#[test]
fn reload_updates_materials_in_place_and_keeps_the_last_good_version() {
    let fixture = Fixture::new();
    png(fixture.root(), "textures/a.png", [255, 0, 0, 255]);
    write(
        fixture.root(),
        "materials/tex.ron",
        r#"Material(albedo: "textures/a.png")"#,
    );
    write(fixture.root(), "models/crate.glb", glb(1));
    let mut world = world();
    drawn(
        &mut world,
        "box",
        primitive(Primitive::Cube, "materials/red.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "sign",
        primitive(Primitive::Plane, "materials/tex.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "crate",
        mesh("models/crate.glb", "materials/red.ron"),
        Transform::IDENTITY,
    );
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let before = frame(&mut extract, &world, &mut gpu);
    assert!(before.issues.is_empty(), "{:?}", before.issues);
    let red: MaterialHandle = before.scene.instances[0].material;

    // A material file changed: updated in place, same handle.
    write(
        fixture.root(),
        "materials/red.ron",
        "Material(albedo_tint: (0.2, 0.9, 0.2))",
    );
    let report = extract.reload(&[asset("materials/red.ron")], &mut gpu);
    assert_eq!(report.reloaded, [asset("materials/red.ron")]);
    assert!(report.is_ok());
    assert_eq!(gpu.updates.len(), 1);
    assert_eq!(gpu.updates[0].0, red);
    assert_eq!(gpu.updates[0].1.albedo_tint, [0.2, 0.9, 0.2]);
    let after = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        after.scene.instances, before.scene.instances,
        "same handles"
    );

    // A broken save keeps the last good material and reports the problem with its position.
    write(
        fixture.root(),
        "materials/red.ron",
        "Material(albedo_tint: (0.2, 0.9,\n",
    );
    let report = extract.reload(&[asset("materials/red.ron")], &mut gpu);
    assert!(report.reloaded.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].file, asset("materials/red.ron"));
    assert!(report.failed[0].diagnostics[0].line.is_some());
    assert_eq!(gpu.updates.len(), 1, "nothing updated");
    let still = frame(&mut extract, &world, &mut gpu);
    assert!(
        still.issues.is_empty(),
        "the last good version is drawn: {:?}",
        still.issues
    );

    // A texture changed: uploaded again, the material using it updated in place.
    png(fixture.root(), "textures/a.png", [0, 0, 255, 255]);
    let textures = gpu.textures.len();
    let report = extract.reload(&[asset("textures/a.png")], &mut gpu);
    assert_eq!(
        report.reloaded,
        [asset("materials/tex.ron"), asset("textures/a.png")]
    );
    assert_eq!(gpu.textures.len(), textures + 1);
    let update = gpu.updates.last().expect("an update");
    assert_eq!(update.1.albedo, Some(handle(textures)));

    // A model changed: its meshes are uploaded again (new handles).
    write(fixture.root(), "models/crate.glb", glb(2));
    let meshes = gpu.meshes.len();
    let report = extract.reload(&[asset("models/crate.glb")], &mut gpu);
    assert_eq!(report.reloaded, [asset("models/crate.glb")]);
    assert_eq!(gpu.meshes.len(), meshes + 2);
    let remodeled = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        remodeled.scene.instances.len(),
        4,
        "box, sign and two crate parts"
    );

    // Files the renderer does not use are skipped.
    let report = extract.reload(&[asset("style/default.ron"), asset("notes.txt")], &mut gpu);
    assert_eq!(
        report.skipped,
        [asset("notes.txt"), asset("style/default.ron")]
    );
    assert!(report.reloaded.is_empty() && report.failed.is_empty());
}

#[test]
fn a_rebuilt_world_drops_what_it_no_longer_uses() {
    let fixture = Fixture::new();
    png(fixture.root(), "textures/a.png", [255, 0, 0, 255]);
    write(
        fixture.root(),
        "materials/tex.ron",
        r#"Material(albedo: "textures/a.png")"#,
    );
    let mut world = world();
    let sign = drawn(
        &mut world,
        "sign",
        primitive(Primitive::Plane, "materials/tex.ron"),
        Transform::IDENTITY,
    );
    drawn(
        &mut world,
        "ball",
        primitive(Primitive::Sphere, "materials/red.ron"),
        Transform::IDENTITY,
    );
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    frame(&mut extract, &world, &mut gpu);
    assert_eq!(extract.cached_counts(), (2, 1, 2));
    world.despawn(sign);
    extract.world_rebuilt(&world);
    assert_eq!(
        extract.cached_counts(),
        (1, 0, 1),
        "plane, texture and material dropped"
    );
    let frame = frame(&mut extract, &world, &mut gpu);
    assert_eq!(frame.scene.instances.len(), 1);
    assert_eq!(gpu.meshes.len(), 2, "the sphere is still cached");
}

#[test]
fn styles_luts_and_sky_images_reload_and_keep_the_last_good_version() {
    let fixture = Fixture::new();
    hdr(fixture.root(), "hdri/noon.hdr", (16, 8), [1.0; 3]);
    write(fixture.root(), "luts/warm.cube", IDENTITY_CUBE);
    write(
        fixture.root(),
        "style/look.ron",
        "Style(exposure_ev: -1.0, lut: \"luts/warm.cube\")",
    );
    let mut world = world();
    world.insert_resource(Environment {
        sky_hdri: Some(asset("hdri/noon.hdr")),
        ..Environment::default()
    });
    world.insert_resource(Style {
        file: asset("style/look.ron"),
    });
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let first = frame(&mut extract, &world, &mut gpu);
    assert!(first.issues.is_empty(), "{:?}", first.issues);

    // A style changed: read again, the next frame has its look.
    write(fixture.root(), "style/look.ron", "Style(exposure_ev: 0.5)");
    let report = extract.reload(&[asset("style/look.ron")], &mut gpu);
    assert_eq!(report.reloaded, [asset("style/look.ron")]);
    let changed = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        (changed.look.style.exposure_ev, changed.look.lut),
        (0.5, None)
    );

    // A broken save keeps the last good style, with the diagnostics of the file.
    write(fixture.root(), "style/look.ron", "Style(exposure_ev: 40.0)");
    let report = extract.reload(&[asset("style/look.ron")], &mut gpu);
    assert!(report.reloaded.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(
        report.failed[0].diagnostics[0].field.as_deref(),
        Some("exposure_ev")
    );
    let kept = frame(&mut extract, &world, &mut gpu);
    assert!(kept.issues.is_empty(), "{:?}", kept.issues);
    assert_eq!(kept.look.style.exposure_ev, 0.5, "the last good style");

    // The LUT and the sky image changed: uploaded again, new handles.
    write(
        fixture.root(),
        "style/look.ron",
        "Style(lut: \"luts/warm.cube\")",
    );
    extract.reload(&[asset("style/look.ron")], &mut gpu);
    frame(&mut extract, &world, &mut gpu);
    hdr(fixture.root(), "hdri/noon.hdr", (16, 8), [4.0; 3]);
    let report = extract.reload(&[asset("hdri/noon.hdr"), asset("luts/warm.cube")], &mut gpu);
    assert_eq!(
        report.reloaded,
        [asset("hdri/noon.hdr"), asset("luts/warm.cube")]
    );
    assert_eq!(gpu.skies.len(), 2);
    assert_eq!(gpu.skies[1].2, 4.0, "the new image");
    let reloaded = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        reloaded
            .scene
            .environment
            .map(|environment| environment.map),
        Some(handle(1))
    );
    assert_eq!(reloaded.look.lut, Some(handle(gpu.luts.len() - 1)));

    // A sky image that no longer loads keeps the last good one.
    write(fixture.root(), "hdri/noon.hdr", "not an image");
    let report = extract.reload(&[asset("hdri/noon.hdr")], &mut gpu);
    assert_eq!(report.failed[0].file, asset("hdri/noon.hdr"));
    let still = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        still.scene.environment.map(|environment| environment.map),
        Some(handle(1))
    );

    // A rebuilt world without them drops them: using them again uploads them again.
    let skies = gpu.skies.len();
    world.remove_resource::<Style>();
    world.insert_resource(Environment::default());
    extract.world_rebuilt(&world);
    hdr(fixture.root(), "hdri/noon.hdr", (16, 8), [1.0; 3]);
    world.insert_resource(Environment {
        sky_hdri: Some(asset("hdri/noon.hdr")),
        ..Environment::default()
    });
    frame(&mut extract, &world, &mut gpu);
    assert_eq!(gpu.skies.len(), skies + 1);
}

/// A `.gltf` with one triangle whose positions are in the external buffer `tri.bin`.
const TRIANGLE_GLTF: &str = r#"{
  "asset": {"version": "2.0"},
  "buffers": [{"uri": "tri.bin", "byteLength": 36}],
  "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
  "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                 "min": [0, 0, 0], "max": [2, 2, 0]}],
  "meshes": [{"name": "tri", "primitives": [{"attributes": {"POSITION": 0}}]}],
  "nodes": [{"mesh": 0}],
  "scenes": [{"nodes": [0]}],
  "scene": 0
}"#;

/// The buffer of [`TRIANGLE_GLTF`]: a triangle of side `size` in the XY plane.
fn triangle_bin(size: f32) -> Vec<u8> {
    [[0.0, 0.0, 0.0], [size, 0.0, 0.0], [0.0, size, 0.0]]
        .iter()
        .flat_map(|vertex: &[f32; 3]| vertex.iter().flat_map(|v| v.to_le_bytes()))
        .collect()
}

#[test]
fn a_changed_external_buffer_reloads_the_model_that_reads_it() {
    let fixture = Fixture::new();
    write(fixture.root(), "models/tri.gltf", TRIANGLE_GLTF);
    write(fixture.root(), "models/tri.bin", triangle_bin(1.0));
    let mut world = world();
    drawn(
        &mut world,
        "tri",
        mesh("models/tri.gltf", "materials/red.ron"),
        Transform::IDENTITY,
    );
    spawn_camera(&mut world, "cam", Vec3::Z);
    let mut gpu = Recorder::default();
    let mut extract = fixture.extract();
    let first = frame(&mut extract, &world, &mut gpu);
    assert!(first.issues.is_empty(), "{:?}", first.issues);
    assert_eq!(gpu.meshes.len(), 1);

    write(fixture.root(), "models/tri.bin", triangle_bin(2.0));
    let report = extract.reload(&[asset("models/tri.bin")], &mut gpu);
    assert_eq!(
        report.reloaded,
        [asset("models/tri.bin"), asset("models/tri.gltf")],
        "the buffer fed the model"
    );
    assert!(report.skipped.is_empty() && report.failed.is_empty());
    assert_eq!(gpu.meshes.len(), 2, "uploaded again");

    // A buffer of the wrong length keeps the last good mesh and names both files.
    write(fixture.root(), "models/tri.bin", [0_u8; 8]);
    let report = extract.reload(&[asset("models/tri.bin")], &mut gpu);
    let failed: Vec<&AssetPath> = report.failed.iter().map(|f| &f.file).collect();
    assert_eq!(
        failed,
        [&asset("models/tri.bin"), &asset("models/tri.gltf")]
    );
    let still = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        still.scene.instances.len(),
        1,
        "the last good mesh is drawn"
    );
    assert_eq!(still.scene.instances[0].mesh.index(), 1);
}
