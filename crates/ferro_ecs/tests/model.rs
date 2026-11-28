//! Model-based test: random spawns, despawns, inserts and removes, checked after every step
//! against a plain `BTreeMap` model (query results, order, filters, counts, snapshots).

use std::collections::BTreeMap;

use ferro_core::Rng;
use ferro_ecs::{Component, Entity, With, Without, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
struct A(i32);

#[derive(Component, Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
struct B(i32);

/// What each live entity has, in the model.
type Model = BTreeMap<Entity, (Option<i32>, Option<i32>)>;

fn check(world: &World, model: &Model) {
    assert_eq!(world.entity_count(), model.len());
    assert_eq!(
        world.entities().collect::<Vec<_>>(),
        model.keys().copied().collect::<Vec<_>>()
    );

    let both: Vec<(Entity, i32, i32)> = world
        .query::<(&A, &B)>()
        .iter()
        .map(|(e, (a, b))| (e, a.0, b.0))
        .collect();
    let expected: Vec<(Entity, i32, i32)> = model
        .iter()
        .filter_map(|(&e, &(a, b))| Some((e, a?, b?)))
        .collect();
    assert_eq!(both, expected, "(&A, &B) in entity order");

    let only_a = world.query_filtered::<&A, Without<B>>().entities();
    let expected: Vec<Entity> = model
        .iter()
        .filter(|(_, (a, b))| a.is_some() && b.is_none())
        .map(|(&e, _)| e)
        .collect();
    assert_eq!(only_a, expected, "&A without B");

    let with_b = world.query_filtered::<Option<&A>, With<B>>().entities();
    let expected: Vec<Entity> = model
        .iter()
        .filter(|(_, (_, b))| b.is_some())
        .map(|(&e, _)| e)
        .collect();
    assert_eq!(with_b, expected, "Option<&A> with B");

    assert_eq!(
        world.component_count::<A>(),
        model.values().filter(|(a, _)| a.is_some()).count()
    );
}

#[test]
fn random_operations_match_the_model() {
    let mut rng = Rng::derive(2026, "model");
    let mut world = World::new();
    world.register::<A>().expect("register");
    world.register::<B>().expect("register");
    let mut model = Model::new();
    let mut dead = Vec::new();

    for step in 0..3_000 {
        let live: Vec<Entity> = model.keys().copied().collect();
        let pick = |rng: &mut Rng| live.get(rng.index(live.len().max(1))).copied();
        match rng.range(0..8u32) {
            0 | 1 => {
                let entity = world.spawn_empty();
                model.insert(entity, (None, None));
            }
            2 => {
                if let Some(entity) = pick(&mut rng) {
                    assert!(world.despawn(entity));
                    model.remove(&entity);
                    dead.push(entity);
                }
            }
            3 | 4 => {
                if let Some(entity) = pick(&mut rng) {
                    let value = rng.range(-100..100);
                    world.insert(entity, A(value)).expect("alive");
                    model.get_mut(&entity).expect("model").0 = Some(value);
                }
            }
            5 => {
                if let Some(entity) = pick(&mut rng) {
                    let value = rng.range(-100..100);
                    world.insert(entity, B(value)).expect("alive");
                    model.get_mut(&entity).expect("model").1 = Some(value);
                }
            }
            6 => {
                if let Some(entity) = pick(&mut rng) {
                    let removed = world.remove::<A>(entity).map(|a| a.0);
                    assert_eq!(removed, model.get_mut(&entity).expect("model").0.take());
                }
            }
            _ => {
                // Mutation through a query reaches exactly the matching entities.
                for (_, (a, _)) in &mut world.query::<(&mut A, &B)>() {
                    a.0 += 1;
                }
                for (a, b) in model.values_mut() {
                    if let (Some(a), Some(_)) = (a.as_mut(), b) {
                        *a += 1;
                    }
                }
            }
        }
        check(&world, &model);
        for stale in &dead {
            assert!(
                !world.is_alive(*stale),
                "stale handle {stale} at step {step}"
            );
        }
    }
    let snapshot = world.snapshot().expect("snapshot");
    let ids: Vec<Entity> = snapshot.entities.iter().map(|e| e.id).collect();
    assert_eq!(ids, model.keys().copied().collect::<Vec<_>>());
    assert!(
        dead.len() > 100,
        "the run must despawn a lot: {}",
        dead.len()
    );
    assert!(model.len() > 100, "and keep many entities: {}", model.len());
}
