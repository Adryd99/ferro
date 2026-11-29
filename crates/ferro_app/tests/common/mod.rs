//! A shooting range for the gameplay tests (ADR-0120): an app assembled from the subsystem
//! crates' registrations and systems (physics, input, gameplay), driven by its tick protocol
//! (ADR-0013), with scripted input installed as a replay (ADR-0052).

#![allow(dead_code)]

use ferro_app::gameplay::{self, Hitscan, Shot};
use ferro_app::{App, Phase};
use ferro_core::math::{Quat, Vec3};
use ferro_core::{SimTime, TickRate, Transform};
use ferro_ecs::{Component, EcsError, Entity, Name, World};
use ferro_input::{
    Bindings, InputControlled, InputRecording, LookSettings, ScriptedInput, ViewAngles,
};
use ferro_physics::{
    CharacterController, Collider, ColliderShape, CollisionLayers, Hitbox, Hitboxes, MoveIntent,
    Pose, PrimitiveShape,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Height of the bots' head center above their feet, and of the player's eye.
pub const HEAD_HEIGHT: f32 = 1.62;

/// Radius of the bots' head hitbox.
pub const HEAD_RADIUS: f32 = 0.12;

/// The player's eye when standing at the origin.
pub const EYE: Vec3 = Vec3::new(0.0, HEAD_HEIGHT, 0.0);

/// The actions the range scripts use (a subset of the trainer's bindings).
const BINDINGS: &str = r#"Bindings(
    actions: [
        (name: "Fire", kind: Button),
        (name: "Look", kind: Axis2),
    ],
    bindings: [
        (action: "Fire", input: MouseButton(Left)),
        (action: "Look", input: MouseMotion),
    ],
)"#;

/// The bindings of the range.
pub fn bindings() -> Bindings {
    Bindings::from_ron(BINDINGS, "input/bindings.ron").expect("valid bindings")
}

/// An empty script at 128 Hz with the default look settings (0.028° per count).
pub fn script() -> ScriptedInput {
    ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
}

/// The script as a recording made with the range's bindings.
pub fn recording(script: &ScriptedInput) -> InputRecording {
    script.build(&bindings()).expect("a valid script")
}

/// A test mover: slides the entity by `velocity` (meters per second) and turns it by
/// `spin_degrees` per second around +Y, every tick in `PreUpdate`.
#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Slide {
    /// Meters per second.
    pub velocity: [f32; 3],
    /// Degrees per second around +Y.
    pub spin_degrees: f32,
}

/// The `slide` system.
fn slide(world: &mut World) {
    let dt = world.resource::<SimTime>().dt();
    for (_, (slide, transform)) in &mut world.query::<(&Slide, &mut Transform)>() {
        transform.translation += Vec3::from_array(slide.velocity) * dt;
        let turn = Quat::from_rotation_y((slide.spin_degrees * dt).to_radians());
        transform.rotation = (turn * transform.rotation).normalize();
    }
}

/// The `ferro_app` phase called `name` (the subsystem crates name their phases).
pub fn phase(name: &str) -> Phase {
    Phase::ALL
        .into_iter()
        .find(|phase| phase.name() == name)
        .unwrap_or_else(|| panic!("no phase called {name}"))
}

/// An app with the physics, the input and the gameplay, the scene made by `scene` and the
/// scripted `input` as the replay source. Order of the tick: `gameplay_record_poses`, the input
/// systems, `slide` (`PreUpdate`), `gameplay_fire_hitscan`, the physics. The physics world is
/// rebuilt after the scene, so shots see the walls from tick 0.
pub fn range_app(
    scene: impl FnOnce(&mut World) -> Result<(), EcsError> + Send + 'static,
    input: InputRecording,
) -> App {
    let mut builder = App::builder();
    builder
        .register_with(ferro_physics::ecs::register)
        .register_with(ferro_input::register)
        .register::<Slide>();
    gameplay::add_gameplay(&mut builder);
    for &(name, phase_name, system) in ferro_input::SYSTEMS {
        builder.add_system(phase(phase_name), name, system);
    }
    builder.add_system(Phase::PreUpdate, "slide", slide);
    for system in ferro_physics::ecs::SYSTEMS {
        builder.add_system(phase(system.phase), system.name, system.run);
    }
    builder
        .add_startup("scene", scene)
        .add_startup("input", move |world| {
            ferro_input::install_replay(world, input).expect("the range runs at 128 Hz");
            Ok(())
        })
        .add_startup("physics", |world| {
            ferro_physics::ecs::rebuild(world);
            Ok(())
        });
    builder.build().expect("the range builds")
}

/// The bots' hitboxes, feet at the origin: head (4x), body (1x) and legs (0.75x).
pub fn bot_hitboxes() -> Hitboxes {
    let part = |name: &str, shape, y: f32, damage_multiplier| Hitbox {
        name: name.to_owned(),
        shape,
        offset: Pose::from_translation(Vec3::new(0.0, y, 0.0)),
        damage_multiplier,
    };
    Hitboxes {
        parts: vec![
            part(
                "head",
                PrimitiveShape::Sphere {
                    radius: HEAD_RADIUS,
                },
                HEAD_HEIGHT,
                4.0,
            ),
            part(
                "body",
                PrimitiveShape::Box {
                    half_extents: Vec3::new(0.22, 0.3, 0.14),
                },
                1.2,
                1.0,
            ),
            part(
                "legs",
                PrimitiveShape::Capsule {
                    half_height: 0.3,
                    radius: 0.14,
                },
                0.5,
                0.75,
            ),
        ],
    }
}

/// The player: feet at `feet`, looking along `view`, with a 100 m hitscan weapon.
pub fn spawn_player(world: &mut World, feet: Vec3, view: ViewAngles) -> Result<Entity, EcsError> {
    world.spawn((
        Name::new("player"),
        Transform::from_translation(feet),
        InputControlled {},
        view,
        Hitscan::new(100.0),
    ))
}

/// A bot with hitboxes and its feet at `feet`.
pub fn spawn_bot(world: &mut World, name: &str, feet: Vec3) -> Result<Entity, EcsError> {
    world.spawn((
        Name::new(name),
        Transform::from_translation(feet),
        bot_hitboxes(),
    ))
}

/// A bot that is also a physics character, moving with `intent` (ADR-0042).
pub fn spawn_walker(
    world: &mut World,
    name: &str,
    feet: Vec3,
    intent: MoveIntent,
) -> Result<Entity, EcsError> {
    world.spawn((
        Name::new(name),
        Transform::from_translation(feet),
        bot_hitboxes(),
        CharacterController::default(),
        CollisionLayers::bot(),
        intent,
    ))
}

/// A static box of world geometry.
pub fn spawn_wall(
    world: &mut World,
    name: &str,
    center: Vec3,
    half_extents: Vec3,
) -> Result<Entity, EcsError> {
    world.spawn((
        Name::new(name),
        Transform::from_translation(center),
        Collider::new(ColliderShape::Box { half_extents }),
    ))
}

/// A 40 x 40 m floor whose top is at y = 0.
pub fn spawn_floor(world: &mut World) -> Result<Entity, EcsError> {
    spawn_wall(
        world,
        "floor",
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(20.0, 0.5, 20.0),
    )
}

/// The entity called `name`.
pub fn entity(app: &App, name: &str) -> Entity {
    app.world()
        .find_by_name(name)
        .unwrap_or_else(|| panic!("no entity called {name}"))
}

/// The translation of `entity`.
pub fn feet(app: &App, entity: Entity) -> Vec3 {
    app.world()
        .get::<Transform>(entity)
        .map(|transform| transform.translation)
        .expect("a transform")
}

/// The shots of the last tick, in order.
pub fn shots(app: &App) -> Vec<Shot> {
    app.world().events::<Shot>().to_vec()
}

/// The view from `eye` towards `target` (yaw positive to the left, 0 along -Z).
pub fn look_at(eye: Vec3, target: Vec3) -> ViewAngles {
    let direction = (target - eye).normalize();
    let yaw = (-direction.x)
        .atan2(-direction.z)
        .to_degrees()
        .rem_euclid(360.0);
    ViewAngles::new(yaw, direction.y.asin().to_degrees())
}

/// Turns the view of `entity` between two ticks (as a scenario's `look_at` does).
pub fn set_view(app: &mut App, entity: Entity, view: ViewAngles) {
    *app.world_mut()
        .get_mut::<ViewAngles>(entity)
        .expect("a view") = view;
}
