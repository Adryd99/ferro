//! Which camera a frame is seen from (ADR-0110): a named one, else the first primary camera in
//! entity order, else the first camera.

use ferro_ecs::{Entity, World};
use ferro_scene::Camera;

use crate::render::error::ExtractError;

/// The camera of a frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CameraChoice {
    /// The first camera with `primary: true` in entity order, else the first camera.
    #[default]
    Default,
    /// The camera entity with this full name (`--camera cam_overview`).
    Named(String),
    /// This camera entity (one listed by [`camera_entities`], named or not).
    Entity(Entity),
}

impl CameraChoice {
    /// `Named` for `Some(name)`, `Default` for `None` (an optional `--camera`).
    pub fn from_name(name: Option<&str>) -> Self {
        name.map_or(Self::Default, |name| Self::Named(name.to_owned()))
    }
}

/// How an entity is named in messages: its full name, or its handle if it has none.
pub(crate) fn display_name(world: &World, entity: Entity) -> String {
    world
        .name_of(entity)
        .map_or_else(|| entity.to_string(), str::to_owned)
}

/// The camera entities of `world` with their `Camera`, in entity order.
fn cameras(world: &World) -> Vec<(Entity, Camera)> {
    let mut query = world.query::<&Camera>();
    query
        .iter()
        .map(|(entity, camera)| (entity, *camera))
        .collect()
}

/// The camera entities of `world`, in entity order.
pub fn camera_entities(world: &World) -> Vec<Entity> {
    cameras(world)
        .into_iter()
        .map(|(entity, _)| entity)
        .collect()
}

/// The names of the camera entities of `world` (unnamed ones as their handle), in entity order.
pub fn camera_names(world: &World) -> Vec<String> {
    camera_entities(world)
        .into_iter()
        .map(|entity| display_name(world, entity))
        .collect()
}

/// The camera entity `choice` selects in `world`, or why there is none.
pub fn select_camera(world: &World, choice: &CameraChoice) -> Result<Entity, ExtractError> {
    match choice {
        CameraChoice::Named(name) => {
            let Some(entity) = world.find_by_name(name) else {
                return Err(ExtractError::UnknownCamera {
                    name: name.clone(),
                    cameras: camera_names(world),
                });
            };
            if world.contains::<Camera>(entity) {
                Ok(entity)
            } else {
                Err(ExtractError::NotACamera {
                    name: name.clone(),
                    cameras: camera_names(world),
                })
            }
        }
        CameraChoice::Entity(entity) => {
            if world.is_alive(*entity) && world.contains::<Camera>(*entity) {
                Ok(*entity)
            } else {
                Err(ExtractError::NotACamera {
                    name: display_name(world, *entity),
                    cameras: camera_names(world),
                })
            }
        }
        CameraChoice::Default => {
            let all = cameras(world);
            all.iter()
                .find(|(_, camera)| camera.primary)
                .or_else(|| all.first())
                .map(|(entity, _)| *entity)
                .ok_or(ExtractError::NoCamera)
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_ecs::{Name, World};
    use ferro_scene::Camera;

    use super::{CameraChoice, camera_entities, camera_names, select_camera};
    use crate::render::error::ExtractError;

    fn world() -> World {
        let mut world = World::new();
        ferro_scene::register(&mut world).expect("register");
        world
    }

    #[test]
    fn the_primary_camera_wins_then_the_first_in_entity_order() {
        let mut world = world();
        let floor = world.spawn(Name::new("floor")).expect("spawn");
        let first = world
            .spawn((Name::new("cam_a"), Camera::default()))
            .expect("spawn");
        assert_eq!(select_camera(&world, &CameraChoice::Default), Ok(first));
        let primary = world
            .spawn((
                Name::new("cam_b"),
                Camera {
                    primary: true,
                    ..Camera::default()
                },
            ))
            .expect("spawn");
        let _second_primary = world
            .spawn((
                Name::new("cam_c"),
                Camera {
                    primary: true,
                    ..Camera::default()
                },
            ))
            .expect("spawn");
        assert_eq!(select_camera(&world, &CameraChoice::Default), Ok(primary));
        assert_eq!(
            select_camera(&world, &CameraChoice::from_name(Some("cam_a"))),
            Ok(first)
        );
        assert_eq!(camera_names(&world), ["cam_a", "cam_b", "cam_c"]);
        assert_eq!(
            select_camera(&world, &CameraChoice::from_name(Some("floor"))),
            Err(ExtractError::NotACamera {
                name: "floor".to_owned(),
                cameras: camera_names(&world)
            })
        );
        assert!(world.is_alive(floor));
        assert_eq!(
            select_camera(&world, &CameraChoice::from_name(Some("cam_d"))),
            Err(ExtractError::UnknownCamera {
                name: "cam_d".to_owned(),
                cameras: camera_names(&world)
            })
        );
    }

    #[test]
    fn a_world_without_cameras_says_how_to_add_one() {
        // Not even registered: builtin scenes have no engine content.
        let world = World::new();
        assert_eq!(
            select_camera(&world, &CameraChoice::Default),
            Err(ExtractError::NoCamera)
        );
        assert!(camera_names(&world).is_empty());
        let mut unnamed = self::world();
        let camera = unnamed.spawn(Camera::default()).expect("spawn");
        assert_eq!(camera_names(&unnamed), [camera.to_string()]);
        assert_eq!(camera_entities(&unnamed), [camera]);
        assert_eq!(
            select_camera(&unnamed, &CameraChoice::Entity(camera)),
            Ok(camera),
            "unnamed cameras are chosen by entity"
        );
        unnamed.despawn(camera);
        assert!(matches!(
            select_camera(&unnamed, &CameraChoice::Entity(camera)),
            Err(ExtractError::NotACamera { .. })
        ));
    }
}
