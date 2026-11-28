//! An ECS world driven by hand through the tick protocol of ADR-0013, and scene builders made of
//! components (ADR-0042).

use ferro_core::math::Vec3;
use ferro_core::{Hash64, SimTime, Transform};
use ferro_ecs::{CommandReport, Entity, Name, World};
use ferro_physics::ecs::{self, PHYSICS_PHASE};
use ferro_physics::{
    CharacterController, Collider, ColliderShape, CollisionLayers, Hitbox, Hitboxes, MoveIntent,
    Pose, PrimitiveShape,
};

/// Yaw in degrees that faces +X (`Transform::from_yaw_degrees` convention).
pub const FACE_X_DEGREES: f32 = -90.0;

/// A world with the physics registered and a `SimTime` at tick 0, advanced one tick at a time
/// exactly as `ferro_app` does it (ADR-0013).
pub struct Sim {
    /// The world.
    pub world: World,
    /// `World::event_seq` at the end of the previous tick.
    mark: u64,
}

impl Sim {
    /// An empty world at tick 0 (128 Hz) with the physics registered.
    pub fn new() -> Self {
        let mut world = World::new();
        world
            .register_resource::<SimTime>()
            .expect("register SimTime");
        world.insert_resource(SimTime::default());
        ecs::register(&mut world).expect("register the physics");
        Self::from_world(world)
    }

    /// Continues `world` (for example one restored from a snapshot) from its current state.
    pub fn from_world(world: World) -> Self {
        let mark = world.event_seq();
        Self { world, mark }
    }

    /// One tick: the events of the previous tick are dropped, `gameplay` runs (the test's
    /// `Input` and `Gameplay` systems), then the physics systems of the `Physics` phase in their
    /// order, the command buffer (`Commands`) and the clock. `Extract` does not run (headless).
    pub fn tick(&mut self, gameplay: impl FnOnce(&mut World)) -> CommandReport {
        self.world.clear_events_before(self.mark);
        gameplay(&mut self.world);
        for system in ecs::SYSTEMS
            .iter()
            .filter(|system| system.phase == PHYSICS_PHASE)
        {
            (system.run)(&mut self.world);
        }
        let report = self.world.apply_commands();
        assert!(report.errors.is_empty(), "commands failed: {report:?}");
        self.world.resource_mut::<SimTime>().advance();
        self.mark = self.world.event_seq();
        report
    }

    /// Index of the next tick (`SimTime.tick`).
    pub fn tick_index(&self) -> u64 {
        self.world.resource::<SimTime>().tick.0
    }

    /// The state hash of the world now (ADR-0011).
    pub fn hash(&self) -> Hash64 {
        self.world.state_hash().expect("state hash")
    }

    /// The entity called `name`.
    pub fn entity(&self, name: &str) -> Entity {
        self.world
            .find_by_name(name)
            .unwrap_or_else(|| panic!("no entity called {name}"))
    }

    /// The translation of the entity called `name`.
    pub fn position(&self, name: &str) -> Vec3 {
        self.world
            .get::<Transform>(self.entity(name))
            .map(|transform| transform.translation)
            .unwrap_or_else(|| panic!("{name} has no Transform"))
    }
}

/// A static box (a `Collider` without `RigidBody` or `CollisionLayers`: static, `World` layer).
pub fn static_box(world: &mut World, name: &str, center: Vec3, half: Vec3) -> Entity {
    world
        .spawn((
            Name::new(name),
            Transform::from_translation(center),
            Collider::new(ColliderShape::Box { half_extents: half }),
        ))
        .expect("static box")
}

/// A 40 x 40 m floor whose top is at y = 0, called `floor`.
pub fn floor(world: &mut World) -> Entity {
    static_box(
        world,
        "floor",
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(20.0, 0.5, 20.0),
    )
}

/// A character with its feet at `feet`, default controller and movement, an idle intent and the
/// given layers.
pub fn character(world: &mut World, name: &str, feet: Vec3, layers: CollisionLayers) -> Entity {
    world
        .spawn((
            Name::new(name),
            Transform::from_translation(feet),
            CharacterController::default(),
            layers,
            MoveIntent::default(),
        ))
        .expect("character")
}

/// A bot's hitboxes, feet at the entity origin: head 4x, body 1x, legs 0.75x (CS2-like).
pub fn bot_hitboxes() -> Hitboxes {
    let part = |name: &str, shape, y: f32, damage_multiplier| Hitbox {
        name: name.to_owned(),
        shape,
        offset: Pose::from_translation(Vec3::new(0.0, y, 0.0)),
        damage_multiplier,
    };
    Hitboxes {
        parts: vec![
            part("head", PrimitiveShape::Sphere { radius: 0.12 }, 1.62, 4.0),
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

/// Writes the movement intent of `entity`.
pub fn set_intent(world: &mut World, entity: Entity, intent: MoveIntent) {
    *world
        .get_mut::<MoveIntent>(entity)
        .expect("the character has an intent") = intent;
}
