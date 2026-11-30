//! The effects in the extract without a GPU (ADR-0154, ADR-0155): a recording backend stands in
//! for the renderer, so the scene time, the runs of the emitters, the static decals and the
//! decal atlas, the instances and holes of the shots, broken files, caching and hot reload are
//! checked exactly.

use std::fs;
use std::path::Path;

use ferro_app::gameplay::{self, ShotEffectsState};
use ferro_app::render::{FrameRequest, RenderBackend, RenderExtract, RenderFrame};
use ferro_assets::{MeshData, TextureData, TextureFormat};
use ferro_core::math::{Mat4, Vec3};
use ferro_core::{AssetPath, ContentRoot, SimTime, Tick, TickRate, Transform};
use ferro_ecs::{Entity, Name, World};
use ferro_input::Aim;
use ferro_render::decals::AtlasDecal;
use ferro_render::{
    EnvironmentHandle, Lut3d, LutHandle, MaterialDesc, MaterialHandle, MeshHandle, ParticleAssets,
    ParticleEffect, ParticleEffectHandle, ParticleInstance, ProbeGrid, ProbeGridHandle,
    RenderError, TextureHandle,
};
use ferro_scene::{
    BulletHole, Camera, Decal, DecalCell, DecalImage, Environment, ParticleEmitter, ShotEffects,
};

/// A handle with index `index` (handles serialize as plain integers, ADR-0020).
fn handle<T: serde::de::DeserializeOwned>(index: usize) -> T {
    serde_json::from_value(serde_json::json!(index)).expect("handles are integers")
}

/// Records every upload of textures and particle effects, and the pipelines asked for.
#[derive(Debug, Default)]
struct Recorder {
    textures: Vec<(String, TextureFormat)>,
    /// Particle effects: label, emitters and the texture paths of their assets.
    effects: Vec<(String, usize, Vec<String>)>,
    /// In-place updates: the handle and the emitters of the new version.
    updates: Vec<(ParticleEffectHandle, usize)>,
    /// The effects of every pipeline warm-up (ADR-0193).
    warm_ups: Vec<Vec<ParticleEffectHandle>>,
    /// Warm-ups fail, as a GPU that cannot create a pipeline.
    refuse_warm_up: bool,
}

impl RenderBackend for Recorder {
    fn add_mesh(&mut self, _label: &str, _mesh: &MeshData) -> Result<MeshHandle, RenderError> {
        Ok(handle(0))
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
        _label: &str,
        _desc: &MaterialDesc,
    ) -> Result<MaterialHandle, RenderError> {
        Ok(handle(0))
    }

    fn update_material(
        &mut self,
        _handle: MaterialHandle,
        _desc: &MaterialDesc,
    ) -> Result<(), RenderError> {
        Ok(())
    }

    fn add_environment(
        &mut self,
        _label: &str,
        _image: &TextureData,
    ) -> Result<EnvironmentHandle, RenderError> {
        Ok(handle(0))
    }

    fn add_lut(&mut self, _label: &str, _lut: &Lut3d) -> Result<LutHandle, RenderError> {
        Ok(handle(0))
    }

    fn add_particle_effect(
        &mut self,
        label: &str,
        effect: &ParticleEffect,
        assets: &ParticleAssets,
    ) -> Result<ParticleEffectHandle, RenderError> {
        let textures = assets.textures.keys().map(ToString::to_string).collect();
        self.effects
            .push((label.to_owned(), effect.emitters.len(), textures));
        Ok(handle(self.effects.len() - 1))
    }

    fn update_particle_effect(
        &mut self,
        handle: ParticleEffectHandle,
        effect: &ParticleEffect,
        _assets: &ParticleAssets,
    ) -> Result<(), RenderError> {
        self.updates.push((handle, effect.emitters.len()));
        Ok(())
    }

    fn add_probe_grid(
        &mut self,
        _label: &str,
        _grid: &ProbeGrid,
    ) -> Result<ProbeGridHandle, RenderError> {
        Ok(handle(0))
    }

    fn warm_up(&mut self, effects: &[ParticleEffectHandle]) -> Result<(), RenderError> {
        self.warm_ups.push(effects.to_vec());
        if self.refuse_warm_up {
            return Err(RenderError::Gpu {
                operation: "preparing the particle pipelines",
                message: "out of memory".to_owned(),
            });
        }
        Ok(())
    }
}

impl Recorder {
    fn effect_labels(&self) -> Vec<&str> {
        self.effects
            .iter()
            .map(|(label, _, _)| label.as_str())
            .collect()
    }

    fn texture_labels(&self) -> Vec<&str> {
        self.textures
            .iter()
            .map(|(label, _)| label.as_str())
            .collect()
    }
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
    image::RgbaImage::from_pixel(8, 8, image::Rgba(rgba))
        .save(&path)
        .expect("write png");
}

/// An effect of one burst of `count` particles, lasting `duration + lifetime` seconds.
fn burst(duration: f32, lifetime: f32, count: u32) -> String {
    format!(
        "ParticleEffect(emitters: [(duration: {duration}, spawn: (bursts: [(time: 0.0, count: \
         {count})]), lifetime: ({lifetime}, {lifetime}))])\n"
    )
}

/// An effect that loops until stopped.
const SMOKE: &str = "ParticleEffect(emitters: [(looping: true, spawn: (rate: 4.0))])\n";

/// A content folder with the effects of the tests: `burst` (ends 1 s after its start), `smoke`
/// (loops) and the shot effects `flash` (0.06 s), `tracer` (0.41 s), `sparks` and `blood`
/// (0.51 s).
fn content() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path();
    write(root, "particles/burst.ron", burst(0.5, 0.5, 4));
    write(root, "particles/smoke.ron", SMOKE);
    write(root, "particles/flash.ron", burst(0.01, 0.05, 3));
    write(root, "particles/tracer.ron", burst(0.01, 0.4, 1));
    write(root, "particles/sparks.ron", burst(0.01, 0.5, 18));
    write(root, "particles/blood.ron", burst(0.01, 0.5, 10));
    dir
}

/// A world with the engine's content and gameplay types, a camera and the clock at tick 0.
fn world() -> World {
    let mut world = World::new();
    ferro_scene::register(&mut world).expect("scene content");
    ferro_input::register(&mut world).expect("input");
    ferro_audio::register(&mut world).expect("audio");
    gameplay::register(&mut world).expect("gameplay");
    world.insert_resource(Environment::default());
    world.insert_resource(SimTime::new(TickRate::DEFAULT));
    world
        .spawn((
            Name::new("cam"),
            Camera::default(),
            Transform::from_translation(Vec3::new(0.0, 1.6, 5.0)),
        ))
        .expect("camera");
    world
}

/// Puts the clock after `ticks` ticks: the state after tick `ticks - 1`, shown at scene time
/// `ticks / 128` with alpha 1.
fn after(world: &mut World, ticks: u64) {
    world.resource_mut::<SimTime>().tick = Tick(ticks);
}

fn frame(extract: &mut RenderExtract, world: &World, gpu: &mut Recorder) -> RenderFrame {
    extract
        .extract(world, gpu, &FrameRequest::default())
        .expect("a camera")
}

fn emitter(world: &mut World, name: &str, emitter: ParticleEmitter, at: Vec3) -> Entity {
    world
        .spawn((Name::new(name), emitter, Transform::from_translation(at)))
        .expect("spawn")
}

fn started(instance: &ParticleInstance) -> (u32, f64, u32) {
    (instance.effect.index(), instance.start_time, instance.seed)
}

#[test]
fn emitters_play_their_runs_at_their_poses() {
    let dir = content();
    let mut world = world();
    let one_shot = ParticleEmitter {
        seed: 3,
        start_delay: 0.25,
        ..ParticleEmitter::new(asset("particles/burst.ron"))
    };
    emitter(&mut world, "burst", one_shot, Vec3::new(1.0, 2.0, 3.0));
    let prewarmed = ParticleEmitter {
        start_delay: -3.0,
        ..ParticleEmitter::new(asset("particles/smoke.ron"))
    };
    emitter(&mut world, "smoke", prewarmed, Vec3::ZERO);
    let repeated = ParticleEmitter {
        looping: true,
        seed: 10,
        ..ParticleEmitter::new(asset("particles/burst.ron"))
    };
    emitter(&mut world, "again", repeated, Vec3::X);
    let off = ParticleEmitter {
        autoplay: false,
        ..ParticleEmitter::new(asset("particles/sparks.ron"))
    };
    emitter(&mut world, "off", off, Vec3::Y);

    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let loaded = frame(&mut extract, &world, &mut gpu);
    assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
    assert_eq!(loaded.scene.time, 0.0, "the loaded state");
    let runs: Vec<(u32, f64, u32)> = loaded.scene.particles.iter().map(started).collect();
    assert_eq!(
        runs,
        [(1, -3.0, 0), (0, 0.0, 10)],
        "the burst starts at 0.25 s; an emitter that is off is not even loaded"
    );

    after(&mut world, 64);
    let half = frame(&mut extract, &world, &mut gpu);
    assert_eq!(half.scene.time, 0.5);
    let runs: Vec<(u32, f64, u32)> = half.scene.particles.iter().map(started).collect();
    assert_eq!(
        runs,
        [(0, 0.25, 3), (1, -3.0, 0), (0, 0.0, 10)],
        "entity order"
    );
    assert_eq!(
        half.scene.particles[0].transform,
        Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0))
    );

    after(&mut world, 192);
    let later = frame(&mut extract, &world, &mut gpu);
    let runs: Vec<(u32, f64, u32)> = later.scene.particles.iter().map(started).collect();
    assert_eq!(
        runs,
        [(1, -3.0, 0), (0, 1.0, 11)],
        "the burst is over; the looping one started its second run with the next seed"
    );
    assert_eq!(
        gpu.effect_labels(),
        [
            "particles/burst.ron",
            "particles/smoke.ron",
            "particles/sparks.ron"
        ],
        "each file uploaded once, by the preload of the first frame in path order: also the \
         effect of the emitter that is off, which a game may turn on (ADR-0193)"
    );
    assert_eq!(extract.cached_effects(), 3);
}

#[test]
fn broken_effects_name_the_entity_and_the_rest_is_drawn() {
    let dir = content();
    write(
        dir.path(),
        "particles/bad.ron",
        "ParticleEffect(emitters: [(\n    max_particles: 0,\n    spawn: (rate: 1.0),\n)])\n",
    );
    write(
        dir.path(),
        "particles/textured.ron",
        "ParticleEffect(emitters: [(spawn: (rate: 1.0), texture: \"textures/puff.png\")])\n",
    );
    write(
        dir.path(),
        "particles/untextured.ron",
        "ParticleEffect(emitters: [(spawn: (rate: 1.0), texture: \"textures/none.png\")])\n",
    );
    png(dir.path(), "textures/puff.png", [200, 200, 200, 128]);
    let mut world = world();
    let at = Vec3::ZERO;
    emitter(
        &mut world,
        "bad",
        ParticleEmitter::new(asset("particles/bad.ron")),
        at,
    );
    emitter(
        &mut world,
        "puff",
        ParticleEmitter::new(asset("particles/textured.ron")),
        at,
    );
    emitter(
        &mut world,
        "lost",
        ParticleEmitter::new(asset("particles/untextured.ron")),
        at,
    );
    emitter(
        &mut world,
        "late",
        ParticleEmitter {
            start_delay: f32::NAN,
            ..ParticleEmitter::new(asset("particles/burst.ron"))
        },
        at,
    );
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let drawn = frame(&mut extract, &world, &mut gpu);
    let targets: Vec<&str> = drawn
        .issues
        .iter()
        .map(|issue| issue.target.as_str())
        .collect();
    assert_eq!(
        targets,
        [
            "bad:ParticleEmitter.effect",
            "lost:ParticleEmitter.effect",
            "late:ParticleEmitter.start_delay"
        ]
    );
    let bad = &drawn.issues[0];
    assert!(bad.is_error());
    let problem = &bad.diagnostics[0];
    assert_eq!(problem.file.as_deref(), Some("particles/bad.ron"));
    assert_eq!(problem.line, Some(2), "{problem}");
    assert_eq!(problem.field.as_deref(), Some("emitters[0].max_particles"));
    assert!(
        drawn.issues[1].message.contains("textures/none.png"),
        "{}",
        drawn.issues[1].message
    );
    assert_eq!(
        drawn.scene.particles.len(),
        1,
        "the textured effect is drawn"
    );
    assert_eq!(
        gpu.textures,
        [(
            "textures/puff.png".to_owned(),
            TextureFormat::Rgba8UnormSrgb
        )],
        "particle colors are sRGB (ADR-0151)"
    );
    assert_eq!(
        gpu.effects,
        [
            ("particles/burst.ron".to_owned(), 1, Vec::new()),
            (
                "particles/textured.ron".to_owned(),
                1,
                vec!["textures/puff.png".to_owned()]
            )
        ],
        "the preload loads the effect of the emitter out of range too: it is the world's"
    );
    let again = frame(&mut extract, &world, &mut gpu);
    assert_eq!(again.issues, drawn.issues, "failures stay in the cache");
    assert_eq!(gpu.effects.len(), 2, "nothing read or uploaded twice");
}

fn decal(world: &mut World, name: &str, decal: Decal, transform: Transform) -> Entity {
    world
        .spawn((Name::new(name), decal, transform))
        .expect("spawn")
}

#[test]
fn static_decals_reach_the_frame_with_the_engine_atlas() {
    let dir = content();
    let mut world = world();
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let empty = frame(&mut extract, &world, &mut gpu);
    assert!(empty.scene.decals.is_empty() && empty.scene.decal_atlas.is_none());
    assert!(gpu.textures.is_empty(), "no atlas without decals");

    let arrow = Decal {
        size: [0.45, 0.3, 0.75],
        roughness: Some(0.55),
        ..Decal::new(DecalImage::Cell(DecalCell::Arrow))
    };
    let floor = Transform::from_translation(Vec3::new(0.55, 0.0, -0.75));
    decal(&mut world, "arrow", arrow, floor);
    let too_bright = Decal {
        opacity: 2.0,
        ..Decal::new(DecalImage::Cell(DecalCell::Dirt))
    };
    decal(&mut world, "bright", too_bright, Transform::IDENTITY);
    let flat = Transform::IDENTITY.with_scale(Vec3::new(1.0, 0.0, 1.0));
    decal(
        &mut world,
        "flat",
        Decal::new(DecalImage::Cell(DecalCell::Scorch)),
        flat,
    );
    let drawn = frame(&mut extract, &world, &mut gpu);
    let targets: Vec<&str> = drawn.issues.iter().map(|i| i.target.as_str()).collect();
    assert_eq!(targets, ["bright:Decal.opacity", "flat:Transform"]);
    assert_eq!(drawn.scene.decals.len(), 1);
    let desc = &drawn.scene.decals[0];
    assert_eq!(
        desc.transform,
        floor.matrix() * Mat4::from_scale(Vec3::new(0.45, 0.3, 0.75))
    );
    assert_eq!(desc.rect, AtlasDecal::Arrow.rect());
    assert_eq!((desc.roughness, desc.start_time), (Some(0.55), 0.0));
    let atlas = drawn.scene.decal_atlas.expect("an atlas");
    assert_eq!(
        gpu.textures,
        [
            (
                "engine decal atlas".to_owned(),
                TextureFormat::Rgba8UnormSrgb
            ),
            (
                "engine decal atlas normal".to_owned(),
                TextureFormat::Rgba8Unorm
            )
        ],
        "the engine's atlas: no textures/decal_atlas.png in the content"
    );
    assert_eq!(
        (atlas.albedo.index(), atlas.normal.map(|n| n.index())),
        (0, Some(1))
    );
    let again = frame(&mut extract, &world, &mut gpu);
    assert_eq!(again.scene.decal_atlas, Some(atlas));
    assert_eq!(gpu.textures.len(), 2, "uploaded once");
}

#[test]
fn the_content_atlas_replaces_the_engine_one_and_follows_its_files() {
    let dir = content();
    png(dir.path(), "textures/decal_atlas.png", [90, 80, 70, 255]);
    let mut world = world();
    decal(
        &mut world,
        "dirt",
        Decal::new(DecalImage::Cell(DecalCell::Dirt)),
        Transform::IDENTITY,
    );
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let first = frame(&mut extract, &world, &mut gpu);
    let atlas = first.scene.decal_atlas.expect("an atlas");
    assert_eq!(gpu.texture_labels(), ["textures/decal_atlas.png"]);
    assert_eq!(
        (atlas.albedo.index(), atlas.normal),
        (0, None),
        "no normal map"
    );

    // A normal map appears and the color changes: the atlas is decided and uploaded again.
    png(dir.path(), "textures/decal_atlas.png", [10, 20, 30, 255]);
    png(
        dir.path(),
        "textures/decal_atlas_normal.png",
        [128, 128, 255, 255],
    );
    let changed = [
        asset("textures/decal_atlas.png"),
        asset("textures/decal_atlas_normal.png"),
    ];
    let report = extract.reload(&changed, &mut gpu);
    assert!(report.is_ok(), "{:?}", report.failed);
    assert_eq!(report.reloaded, changed);
    let second = frame(&mut extract, &world, &mut gpu);
    let atlas = second.scene.decal_atlas.expect("an atlas");
    assert_eq!(
        gpu.textures[1..],
        [
            (
                "textures/decal_atlas.png".to_owned(),
                TextureFormat::Rgba8UnormSrgb
            ),
            (
                "textures/decal_atlas_normal.png".to_owned(),
                TextureFormat::Rgba8Unorm
            )
        ]
    );
    assert_eq!(
        (atlas.albedo.index(), atlas.normal.map(|n| n.index())),
        (1, Some(2))
    );

    // Without the content images the engine's atlas comes back.
    fs::remove_file(dir.path().join("textures/decal_atlas.png")).expect("remove");
    fs::remove_file(dir.path().join("textures/decal_atlas_normal.png")).expect("remove");
    extract.reload(&changed, &mut gpu);
    let third = frame(&mut extract, &world, &mut gpu);
    assert!(third.scene.decal_atlas.is_some());
    assert_eq!(
        gpu.texture_labels()[3..],
        ["engine decal atlas", "engine decal atlas normal"]
    );
}

/// A shooter with the effects of a rifle: flash, tracer, sparks, blood and holes.
fn shooter(world: &mut World) -> Entity {
    let effects = ShotEffects {
        muzzle: vec![asset("particles/flash.ron")],
        muzzle_offset: [0.1, -0.1, -0.5],
        tracer: Some(asset("particles/tracer.ron")),
        impact: vec![asset("particles/sparks.ron")],
        blood: vec![asset("particles/blood.ron")],
        hole: Some(BulletHole {
            roughness: Some(0.95),
            ..BulletHole::default()
        }),
        ..ShotEffects::default()
    };
    world
        .spawn((Name::new("player"), Transform::IDENTITY, effects))
        .expect("shooter")
}

/// Fires the shot of `tick` at the fraction `at`, hitting `impact`, as the gameplay does: the
/// event, then the shot effects system of the same tick.
fn fire(
    world: &mut World,
    shooter: Entity,
    (tick, at): (u64, f32),
    impact: Option<gameplay::ShotImpact>,
) {
    world.resource_mut::<SimTime>().tick = Tick(tick);
    world.clear_events();
    let aim = Aim {
        yaw: 0.0,
        pitch: 0.0,
        forward: Vec3::NEG_Z,
        at,
        shown_tick: Some(Tick(tick.saturating_sub(1))),
        alpha: 1.0,
    };
    let eye = Vec3::new(0.0, 1.62, 0.0);
    world.send_event(gameplay::Shot::new(shooter, Tick(tick), &aim, eye, impact));
    gameplay::shot_effects(world);
    world.resource_mut::<SimTime>().advance();
}

/// A hit on the wall 25 m ahead.
fn wall_hit(world: &mut World) -> gameplay::ShotImpact {
    let wall = world.spawn(Name::new("wall")).expect("wall");
    gameplay::ShotImpact {
        entity: wall,
        part: None,
        point: Vec3::new(0.0, 1.62, -25.0),
        normal: Vec3::Z,
        distance: 25.0,
    }
}

/// The effect labels of the instances of `frame`, in order.
fn effects_of(frame: &RenderFrame, gpu: &Recorder) -> Vec<String> {
    frame
        .scene
        .particles
        .iter()
        .map(|instance| gpu.effects[instance.effect.index() as usize].0.clone())
        .collect()
}

#[test]
fn a_shot_shows_its_effects_until_they_end_and_leaves_a_hole() {
    let dir = content();
    let mut world = world();
    let player = shooter(&mut world);
    let impact = wall_hit(&mut world);
    fire(&mut world, player, (10, 0.5), Some(impact));
    let state = world.resource::<ShotEffectsState>().clone();
    let record = state.shots().next().expect("a record").clone();
    let arrival = record.arrival.expect("a hit");
    let shot_time = 10.5 / 128.0;
    assert_eq!(record.time, shot_time);
    assert_eq!(state.holes().len(), 1);

    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    // The state after tick 10: 0.5 / 128 s after the press.
    let fired = frame(&mut extract, &world, &mut gpu);
    assert!(fired.issues.is_empty(), "{:?}", fired.issues);
    assert_eq!(fired.scene.time, 11.0 / 128.0);
    assert_eq!(
        effects_of(&fired, &gpu),
        ["particles/flash.ron", "particles/tracer.ron"]
    );
    let flash = &fired.scene.particles[0];
    assert_eq!((flash.start_time, flash.seed), (shot_time, 0));
    assert!(
        flash
            .transform
            .transform_point3(Vec3::ZERO)
            .abs_diff_eq(Vec3::new(0.1, 1.52, -0.5), 1e-6),
        "at the muzzle"
    );
    let tracer = &fired.scene.particles[1];
    let way = tracer.transform.transform_vector3(Vec3::NEG_Z);
    assert!(
        way.abs_diff_eq(
            (Vec3::new(0.0, 1.62, -25.0) - record.muzzle).normalize(),
            1e-5
        ),
        "towards the point hit: {way}"
    );
    assert_eq!(fired.scene.bullet_holes, *state.holes());
    let hole = fired.scene.bullet_holes.newest().expect("a hole");
    assert_eq!(hole.start_time, arrival);
    assert_eq!(
        hole.opacity_at(fired.scene.time),
        0.0,
        "the round is in flight"
    );
    assert!(
        fired.scene.decal_atlas.is_some(),
        "the hole needs the atlas"
    );

    // After the arrival (24.5 m at 250 m/s): the tracer is gone, the sparks fly.
    let ticks_after = (arrival * 128.0).ceil() as u64 + 1;
    after(&mut world, ticks_after);
    let hit = frame(&mut extract, &world, &mut gpu);
    assert_eq!(effects_of(&hit, &gpu), ["particles/sparks.ron"]);
    let sparks = &hit.scene.particles[0];
    assert_eq!((sparks.start_time, sparks.seed), (arrival, 0));
    let up = sparks.transform.transform_vector3(Vec3::Y);
    assert!(up.abs_diff_eq(Vec3::Z, 1e-6), "+Y along the wall's normal");
    assert_eq!(
        hit.scene
            .bullet_holes
            .newest()
            .map(|h| h.opacity_at(hit.scene.time)),
        Some(1.0)
    );

    // Long after: every effect has ended; the hole stays.
    after(&mut world, 10 * 128);
    let calm = frame(&mut extract, &world, &mut gpu);
    assert!(calm.scene.particles.is_empty());
    assert_eq!(calm.scene.bullet_holes.len(), 1);
    assert_eq!(
        gpu.effect_labels(),
        [
            "particles/blood.ron",
            "particles/flash.ron",
            "particles/sparks.ron",
            "particles/tracer.ron"
        ],
        "every effect of the shooter, preloaded with the first frame (ADR-0193)"
    );
}

#[test]
fn hits_on_characters_bleed_and_every_shot_has_its_seed() {
    let dir = content();
    let mut world = world();
    let player = shooter(&mut world);
    let bot = world.spawn(Name::new("bot")).expect("bot");
    let head = gameplay::ShotImpact {
        entity: bot,
        part: Some("head".to_owned()),
        point: Vec3::new(0.0, 1.62, -2.0),
        normal: Vec3::Z,
        distance: 2.0,
    };
    fire(&mut world, player, (4, 0.0), Some(head.clone()));
    fire(&mut world, player, (5, 0.0), Some(head));
    let state = world.resource::<ShotEffectsState>().clone();
    assert!(state.holes().is_empty(), "characters keep no holes");
    assert_eq!(state.fired(), 2);
    after(&mut world, 9);
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let drawn = frame(&mut extract, &world, &mut gpu);
    let blood: Vec<u32> = drawn
        .scene
        .particles
        .iter()
        .filter(|instance| gpu.effects[instance.effect.index() as usize].0 == "particles/blood.ron")
        .map(|instance| instance.seed)
        .collect();
    assert_eq!(
        blood,
        [0, 1],
        "one instance per shot, seeded with its number"
    );
    assert!(
        drawn.scene.decal_atlas.is_some(),
        "no decal yet, but the shooter makes holes: the atlas is ready"
    );
}

#[test]
fn out_of_range_holes_and_speeds_are_reported_and_every_frame_stays_drawable() {
    // Values that bypass the loader's limits (`ferro render --set`): a hole of 0.1 mm, whose
    // box the renderer would refuse, and rounds so slow that they would arrive at an infinite
    // time. The shots fall back to what is safe and the frame passes the renderer's checks.
    let dir = content();
    let mut world = world();
    let effects = ShotEffects {
        impact: vec![asset("particles/sparks.ron")],
        tracer_speed: 1e-40,
        hole: Some(BulletHole {
            size: 1e-4,
            ..BulletHole::default()
        }),
        ..ShotEffects::default()
    };
    let player = world
        .spawn((Name::new("player"), Transform::IDENTITY, effects))
        .expect("shooter");
    let impact = wall_hit(&mut world);
    fire(&mut world, player, (1, 0.0), Some(impact));
    let state = world.resource::<ShotEffectsState>().clone();
    assert!(
        state.holes().is_empty(),
        "no hole the renderer would refuse"
    );
    let arrival = state
        .shots()
        .next()
        .and_then(|record| record.arrival)
        .expect("a hit");
    assert!(
        arrival.is_finite() && arrival < 1.0,
        "at 250 m/s: {arrival}"
    );
    after(&mut world, 16);
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let drawn = frame(&mut extract, &world, &mut gpu);
    let targets: Vec<&str> = drawn.issues.iter().map(|i| i.target.as_str()).collect();
    assert_eq!(
        targets,
        ["player:ShotEffects.tracer_speed"],
        "the first field out of range, named as written"
    );
    assert_eq!(effects_of(&drawn, &gpu), ["particles/sparks.ron"]);
    assert!(drawn.scene.bullet_holes.is_empty());
    drawn
        .scene
        .validate()
        .unwrap_or_else(|error| panic!("the renderer would refuse the frame: {error}"));
}

#[test]
fn looping_or_broken_shot_effects_are_errors_once_per_frame() {
    let dir = content();
    let mut world = world();
    let effects = ShotEffects {
        muzzle: vec![asset("particles/smoke.ron")],
        impact: vec![asset("particles/missing.ron")],
        tracer_speed: -1.0,
        ..ShotEffects::default()
    };
    let player = world
        .spawn((Name::new("player"), Transform::IDENTITY, effects))
        .expect("shooter");
    let impact = wall_hit(&mut world);
    fire(&mut world, player, (1, 0.0), Some(impact.clone()));
    fire(&mut world, player, (2, 0.0), Some(impact));
    after(&mut world, 3);
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let drawn = frame(&mut extract, &world, &mut gpu);
    let targets: Vec<&str> = drawn.issues.iter().map(|i| i.target.as_str()).collect();
    assert_eq!(
        targets,
        [
            "player:ShotEffects.tracer_speed",
            "player:ShotEffects.muzzle[0]",
            "player:ShotEffects.impact[0]"
        ],
        "two shots, each file reported once"
    );
    assert!(drawn.issues[1].message.contains("loops"));
    assert!(drawn.scene.particles.is_empty());
}

#[test]
fn effect_files_reload_in_place_and_keep_the_last_good_version() {
    let dir = content();
    write(
        dir.path(),
        "particles/puffs.ron",
        "ParticleEffect(emitters: [(spawn: (rate: 1.0), texture: \"textures/puff.png\")])\n",
    );
    png(dir.path(), "textures/puff.png", [200, 200, 200, 128]);
    let mut world = world();
    emitter(
        &mut world,
        "burst",
        ParticleEmitter::new(asset("particles/burst.ron")),
        Vec3::ZERO,
    );
    emitter(
        &mut world,
        "puffs",
        ParticleEmitter::new(asset("particles/puffs.ron")),
        Vec3::ZERO,
    );
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let first = frame(&mut extract, &world, &mut gpu);
    assert_eq!(first.scene.particles.len(), 2);

    // A second emitter in the file: updated in place, the instances keep the handle.
    write(
        dir.path(),
        "particles/burst.ron",
        "ParticleEffect(emitters: [(spawn: (rate: 2.0)), (spawn: (rate: 3.0))])\n",
    );
    let report = extract.reload(&[asset("particles/burst.ron")], &mut gpu);
    assert_eq!(report.reloaded, [asset("particles/burst.ron")]);
    assert_eq!(gpu.updates, [(handle(0), 2)]);
    let second = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        second.scene.particles[0].effect,
        first.scene.particles[0].effect
    );

    // A broken save keeps the last good version.
    write(
        dir.path(),
        "particles/burst.ron",
        "ParticleEffect(emiters: [])\n",
    );
    let report = extract.reload(&[asset("particles/burst.ron")], &mut gpu);
    assert_eq!(report.failed.len(), 1);
    let failure = &report.failed[0];
    assert_eq!(failure.file, asset("particles/burst.ron"));
    assert_eq!(
        failure.diagnostics[0].file.as_deref(),
        Some("particles/burst.ron")
    );
    let third = frame(&mut extract, &world, &mut gpu);
    assert!(third.issues.is_empty(), "{:?}", third.issues);
    assert_eq!(third.scene.particles.len(), 2);

    // A changed texture of an effect: uploaded again and the effect updated with it.
    png(dir.path(), "textures/puff.png", [10, 10, 10, 255]);
    let report = extract.reload(&[asset("textures/puff.png")], &mut gpu);
    assert_eq!(
        report.reloaded,
        [asset("particles/puffs.ron"), asset("textures/puff.png")]
    );
    assert_eq!(gpu.updates.last(), Some(&(handle(1), 1)));
    assert_eq!(
        gpu.texture_labels(),
        ["textures/puff.png", "textures/puff.png"]
    );
}

#[test]
fn a_rebuilt_world_keeps_the_effects_it_uses() {
    let dir = content();
    let mut world = world();
    emitter(
        &mut world,
        "burst",
        ParticleEmitter::new(asset("particles/burst.ron")),
        Vec3::ZERO,
    );
    emitter(
        &mut world,
        "smoke",
        ParticleEmitter::new(asset("particles/smoke.ron")),
        Vec3::ZERO,
    );
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    frame(&mut extract, &world, &mut gpu);
    assert_eq!(extract.cached_effects(), 2);

    let mut rebuilt = self::world();
    emitter(
        &mut rebuilt,
        "smoke",
        ParticleEmitter::new(asset("particles/smoke.ron")),
        Vec3::ZERO,
    );
    shooter(&mut rebuilt);
    extract.world_rebuilt(&rebuilt);
    assert_eq!(extract.cached_effects(), 1, "the burst is no longer used");
    let drawn = frame(&mut extract, &rebuilt, &mut gpu);
    assert_eq!(drawn.scene.particles.len(), 1);
    assert_eq!(
        gpu.effect_labels(),
        [
            "particles/burst.ron",
            "particles/smoke.ron",
            "particles/blood.ron",
            "particles/flash.ron",
            "particles/sparks.ron",
            "particles/tracer.ron"
        ],
        "the smoke was kept, not uploaded again; the new world's shot effects are preloaded \
         with its first frame (ADR-0193)"
    );
    assert_eq!(gpu.warm_ups.len(), 2, "one warm-up per world");
    assert_eq!(
        gpu.warm_ups[1].len(),
        5,
        "the smoke and the four shot effects"
    );
}

/// The handles of the effect files `labels`, by the order the recorder uploaded them.
fn handles_of(gpu: &Recorder, labels: &[&str]) -> Vec<ParticleEffectHandle> {
    labels
        .iter()
        .map(|label| {
            let index = gpu
                .effects
                .iter()
                .position(|(uploaded, _, _)| uploaded == label)
                .unwrap_or_else(|| panic!("{label} was not uploaded"));
            handle(index)
        })
        .collect()
}

#[test]
fn the_first_frame_preloads_every_effect_so_the_first_shot_uploads_nothing() {
    let dir = content();
    let mut world = world();
    let player = shooter(&mut world);
    let off = ParticleEmitter {
        autoplay: false,
        ..ParticleEmitter::new(asset("particles/burst.ron"))
    };
    emitter(&mut world, "off", off, Vec3::ZERO);
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let loaded = frame(&mut extract, &world, &mut gpu);
    assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
    assert!(loaded.scene.particles.is_empty(), "nothing fired yet");
    let all = [
        "particles/blood.ron",
        "particles/burst.ron",
        "particles/flash.ron",
        "particles/sparks.ron",
        "particles/tracer.ron",
    ];
    assert_eq!(gpu.effect_labels(), all, "every effect, in path order");
    assert_eq!(extract.cached_effects(), 5);
    assert_eq!(
        gpu.warm_ups,
        [handles_of(&gpu, &all)],
        "the pipelines of all of them, asked once"
    );
    assert_eq!(
        gpu.texture_labels(),
        ["engine decal atlas", "engine decal atlas normal"],
        "the shots leave holes: the atlas is ready"
    );

    // The frame of the first shot, and the one of its impact, upload and ask for nothing.
    let impact = wall_hit(&mut world);
    fire(&mut world, player, (40, 0.25), Some(impact));
    let fired = frame(&mut extract, &world, &mut gpu);
    assert_eq!(
        effects_of(&fired, &gpu),
        ["particles/flash.ron", "particles/tracer.ron"]
    );
    after(&mut world, 60);
    let hit = frame(&mut extract, &world, &mut gpu);
    assert_eq!(effects_of(&hit, &gpu), ["particles/sparks.ron"]);
    assert_eq!(gpu.effects.len(), 5, "no effect uploaded by a shot");
    assert_eq!(gpu.textures.len(), 2, "no texture either");
    assert_eq!(gpu.warm_ups.len(), 1, "no pipeline asked for again");
}

#[test]
fn an_explicit_preload_reports_what_is_ready_and_the_first_frame_does_not_repeat_it() {
    let dir = content();
    let mut world = world();
    let effects = ShotEffects {
        muzzle: vec![asset("particles/flash.ron")],
        impact: vec![asset("particles/missing.ron")],
        ..ShotEffects::default()
    };
    world
        .spawn((Name::new("player"), Transform::IDENTITY, effects))
        .expect("shooter");
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    let report = extract.preload(&world, &mut gpu);
    assert_eq!(report.effects, [asset("particles/flash.ron")]);
    assert_eq!(report.failed.len(), 1);
    let failure = &report.failed[0];
    assert_eq!(failure.file, asset("particles/missing.ron"));
    assert!(
        failure.message.contains("missing.ron"),
        "{}",
        failure.message
    );
    assert!(!report.atlas, "no holes, no decals: no atlas");
    assert_eq!(report.warm_up, None);
    assert!(!report.is_ok(), "a file failed");
    assert_eq!(gpu.warm_ups.len(), 1);

    let first = frame(&mut extract, &world, &mut gpu);
    assert!(
        first.issues.is_empty(),
        "an effect nothing draws yet is not a problem of the frame: {:?}",
        first.issues
    );
    assert_eq!(gpu.warm_ups.len(), 1, "the world is already preloaded");
    assert_eq!(gpu.effects.len(), 1);

    // A GPU that cannot create the pipelines: the report says why, the frames still draw.
    let mut refusing = Recorder {
        refuse_warm_up: true,
        ..Recorder::default()
    };
    let mut other = RenderExtract::new(ContentRoot::new(dir.path()));
    let report = other.preload(&world, &mut refusing);
    let reason = report.warm_up.expect("the warm-up failed");
    assert!(reason.contains("out of memory"), "{reason}");
    assert_eq!(report.effects, [asset("particles/flash.ron")]);
    frame(&mut other, &world, &mut refusing);
}

#[test]
fn a_preloaded_effect_reloads_in_place_before_and_after_its_first_use() {
    let dir = content();
    let mut world = world();
    let player = shooter(&mut world);
    let mut gpu = Recorder::default();
    let mut extract = RenderExtract::new(ContentRoot::new(dir.path()));
    frame(&mut extract, &world, &mut gpu);
    let flash = handles_of(&gpu, &["particles/flash.ron"])[0];

    // Saved before the first shot: the preloaded effect is updated in place.
    write(
        dir.path(),
        "particles/flash.ron",
        "ParticleEffect(emitters: [(duration: 0.01, spawn: (bursts: [(time: 0.0, count: 2)]), \
         lifetime: (0.05, 0.05)), (duration: 0.01, spawn: (bursts: [(time: 0.0, count: 1)]), \
         lifetime: (0.05, 0.05))])\n",
    );
    let report = extract.reload(&[asset("particles/flash.ron")], &mut gpu);
    assert_eq!(report.reloaded, [asset("particles/flash.ron")]);
    assert_eq!(gpu.updates, [(flash, 2)], "same handle, two emitters now");
    let impact = wall_hit(&mut world);
    fire(&mut world, player, (8, 0.0), Some(impact));
    let fired = frame(&mut extract, &world, &mut gpu);
    assert_eq!(fired.scene.particles[0].effect, flash);
    assert_eq!(gpu.effects.len(), 4, "nothing uploaded again");

    // Saved after it: the same, and a broken save keeps the last good version.
    write(dir.path(), "particles/flash.ron", burst(0.01, 0.05, 5));
    let report = extract.reload(&[asset("particles/flash.ron")], &mut gpu);
    assert_eq!(report.reloaded, [asset("particles/flash.ron")]);
    assert_eq!(gpu.updates.last(), Some(&(flash, 1)));
    write(
        dir.path(),
        "particles/flash.ron",
        "ParticleEffect(emiters: [])\n",
    );
    let report = extract.reload(&[asset("particles/flash.ron")], &mut gpu);
    assert_eq!(report.failed.len(), 1);
    let again = frame(&mut extract, &world, &mut gpu);
    assert!(again.issues.is_empty(), "{:?}", again.issues);
    assert_eq!(again.scene.particles[0].effect, flash);
}
