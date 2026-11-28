//! Scene builders shared by the integration tests.

#![allow(dead_code)]

use ferro_core::math::Vec3;
use ferro_physics::{
    CharacterController, Collider, ColliderShape, CollisionLayers, MoveInput, MoveState,
    MovementParams, PhysicsWorld, Pose, RigidBody, movement,
};

/// The fixed tick (design §4: 128 Hz).
pub const DT: f32 = 1.0 / 128.0;

/// Yaw facing +X (forward is `(-sin(yaw), 0, -cos(yaw))`).
pub const FACE_X: f32 = -std::f32::consts::FRAC_PI_2;

/// A static box of half size `half` centered at `center`.
pub fn static_box(
    world: &mut PhysicsWorld,
    id: u64,
    center: Vec3,
    half: Vec3,
    layers: CollisionLayers,
) {
    world
        .add_body(
            id,
            Pose::from_translation(center),
            &RigidBody::fixed(),
            &[Collider::new(ColliderShape::Box { half_extents: half })],
            layers,
        )
        .expect("static box");
}

/// A world with a 40 x 40 m floor whose top is at y = 0 (body id 1).
pub fn floor_world() -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    static_box(
        &mut world,
        1,
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(20.0, 0.5, 20.0),
        CollisionLayers::world(),
    );
    world
}

/// A player-controlled character: input → movement model → controller, once per tick.
pub struct Player {
    /// Body id in the world.
    pub id: u64,
    /// Movement state carried between ticks.
    pub state: MoveState,
    /// Movement tuning.
    pub params: MovementParams,
}

impl Player {
    /// Adds the character to `world` with its feet at `feet`.
    pub fn spawn(world: &mut PhysicsWorld, id: u64, feet: Vec3) -> Self {
        world
            .add_character(
                id,
                feet,
                &CharacterController::default(),
                CollisionLayers::player(),
            )
            .expect("character");
        Self {
            id,
            state: MoveState::default(),
            params: MovementParams::default(),
        }
    }

    /// One tick of gameplay movement (the physics step is the caller's).
    pub fn tick(&mut self, world: &mut PhysicsWorld, input: &MoveInput, yaw: f32) {
        let planned = movement::plan_velocity(self.state, input, yaw, &self.params, DT);
        let desired = planned * DT;
        let moved = world
            .move_character(self.id, desired, DT)
            .expect("move character");
        self.state = movement::resolve_move(planned, desired, &moved, DT);
    }
}
