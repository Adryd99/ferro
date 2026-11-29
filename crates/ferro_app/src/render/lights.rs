//! The local lights of a frame (ADR-0100, ADR-0110, ADR-0113): the `PointLight` and `SpotLight`
//! components in entity order, at their interpolated poses, within the renderer's budget.

use ferro_core::Transform;
use ferro_ecs::{Entity, World};
use ferro_render::{Light, MAX_LIGHTS};
use ferro_scene::{FieldIssue, PointLight, SpotLight};

use crate::render::camera::display_name;
use crate::render::convert;
use crate::render::error::ExtractIssue;
use crate::render::poses::Poses;

/// A light found in the world, with the component it comes from.
struct Found {
    entity: Entity,
    component: &'static str,
    light: Light,
}

/// The renderer's lights of the entities of `world` that `keep` accepts (the bake keeps those
/// that do not move, ADR-0192), in entity order (a point before a spot of the same entity), at
/// their poses blended by `alpha`. Lights with a field out of range are left out with an error
/// each, in entity order; beyond [`MAX_LIGHTS`] the first ones are kept and the first one left
/// out is an error that says how many there are.
pub(crate) fn lights(
    world: &World,
    poses: &Poses,
    alpha: f32,
    issues: &mut Vec<ExtractIssue>,
    keep: &dyn Fn(Entity) -> bool,
) -> Vec<Light> {
    let mut found: Vec<Found> = Vec::new();
    let mut problems: Vec<(Entity, ExtractIssue)> = Vec::new();
    {
        let mut points = world.query::<(&PointLight, &Transform)>();
        for (entity, (light, transform)) in points.iter().filter(|(entity, _)| keep(*entity)) {
            match light.issues().into_iter().next() {
                Some(issue) => {
                    problems.push((entity, light_issue(world, entity, "PointLight", &issue)));
                }
                None => found.push(Found {
                    entity,
                    component: "PointLight",
                    light: convert::point_light(light, &poses.pose(entity, transform, alpha)),
                }),
            }
        }
    }
    {
        let mut spots = world.query::<(&SpotLight, &Transform)>();
        for (entity, (light, transform)) in spots.iter().filter(|(entity, _)| keep(*entity)) {
            match light.issues().into_iter().next() {
                Some(issue) => {
                    problems.push((entity, light_issue(world, entity, "SpotLight", &issue)));
                }
                None => found.push(Found {
                    entity,
                    component: "SpotLight",
                    light: convert::spot_light(light, &poses.pose(entity, transform, alpha)),
                }),
            }
        }
    }
    // Points before spots for the same entity: both sorts are stable.
    problems.sort_by_key(|(entity, _)| *entity);
    issues.extend(problems.into_iter().map(|(_, issue)| issue));
    found.sort_by_key(|light| light.entity);
    if let Some(first_out) = found.get(MAX_LIGHTS) {
        issues.push(ExtractIssue::entity_error(
            &display_name(world, first_out.entity),
            first_out.component,
            format!(
                "over the budget of {MAX_LIGHTS} local lights (ADR-0100): the scene has {}; \
                 this light and the ones after it in entity order are not lit",
                found.len()
            ),
        ));
        found.truncate(MAX_LIGHTS);
    }
    found.into_iter().map(|light| light.light).collect()
}

/// The issue of a light field out of range.
fn light_issue(world: &World, entity: Entity, component: &str, issue: &FieldIssue) -> ExtractIssue {
    ExtractIssue::entity_error(
        &display_name(world, entity),
        &format!("{component}.{}", issue.field),
        format!(
            "light field out of range: expected {}, found {}",
            issue.expected, issue.found
        ),
    )
}
