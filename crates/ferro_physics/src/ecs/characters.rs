//! The `physics_characters` system: movement intent, movement model and character controller
//! for every character (ADR-0041, ADR-0042).

use std::collections::BTreeMap;

use ferro_core::SimTime;
use ferro_ecs::{With, World};

use super::components::MoveIntent;
use super::ids::body_id;
use super::issues::{Found, log_fresh};
use crate::character::CharacterController;
use crate::movement::{self, MoveState, MovementParams};
use crate::world::PhysicsWorld;

/// Name of the system, as listed in `SYSTEMS` and in issues.
pub(crate) const CHARACTERS: &str = "physics_characters";

/// The `physics_characters` system (phase `Physics`, after `physics_sync`): for every entity
/// with a `CharacterController`, a [`MoveIntent`] and a character body, in entity order,
/// [`movement::plan_velocity`] from its [`MoveState`] and [`MovementParams`] (the defaults of
/// ADR-0041 when it has none), [`PhysicsWorld::move_character`] by `velocity * dt`, then
/// [`movement::resolve_move`] into its `MoveState` (added when missing). The body reaches the
/// new position at the step. A move the controller rejects (a non-finite plan) leaves the
/// character in place and becomes a [`PhysicsWorld::issues`] entry. Does nothing without the
/// [`PhysicsWorld`] resource; reads the `dt` of `SimTime`.
pub fn move_characters(world: &mut World) {
    let dt = world.resource::<SimTime>().dt();
    let mut added = Vec::new();
    let fresh = {
        let Some(mut physics) = world.get_resource_mut::<PhysicsWorld>() else {
            return;
        };
        let mut found = BTreeMap::new();
        let mut characters = world.query_filtered::<(
            &MoveIntent,
            Option<&MovementParams>,
            Option<&mut MoveState>,
        ), With<CharacterController>>();
        for (entity, (intent, params, state)) in &mut characters {
            let id = body_id(entity);
            if !physics.is_synced_character(id) {
                continue;
            }
            let params = params.copied().unwrap_or_default();
            let current = state.as_deref().copied().unwrap_or_default();
            let planned =
                movement::plan_velocity(current, &intent.input(), intent.yaw(), &params, dt);
            match physics.move_character(id, planned * dt, dt) {
                Ok(moved) => {
                    let next = movement::resolve_move(planned, &moved);
                    match state {
                        Some(state) => *state = next,
                        None => added.push((entity, next)),
                    }
                }
                Err(error) => {
                    found.insert(Some(id), Found::new(error, None));
                }
            }
        }
        physics.sync.issues.replace(CHARACTERS, found)
    };
    for (entity, state) in added {
        world
            .insert(entity, state)
            .expect("the character was just moved, so its entity is alive");
    }
    log_fresh(world, CHARACTERS, fresh);
}
