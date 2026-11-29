//! The game-neutral event of every hitscan shot (ADR-0120): logged in `events.jsonl`.

use ferro_core::Tick;
use ferro_core::math::Vec3;
use ferro_ecs::{Entity, Event};
use ferro_input::Aim;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::shot::ShotImpact;

/// A shot was fired: who fired, what it met first (if anything) and the ray, with the tick and
/// the sub-tick time of the press. Damage and kills are game rules that read it.
#[derive(Event, Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    /// The shooter.
    #[event(by)]
    pub by: Entity,
    /// What the shot met first: a target or a piece of world geometry; `None` if nothing
    /// within range.
    #[event(entity)]
    pub entity: Option<Entity>,
    /// The hitbox hit (`head`); `None` for world geometry and misses.
    pub part: Option<String>,
    /// World-space impact point; `None` for a miss.
    #[schemars(with = "Option<[f32; 3]>")]
    pub point: Option<Vec3>,
    /// World-space surface normal at the impact (zero if the ray started inside the volume);
    /// `None` for a miss.
    #[schemars(with = "Option<[f32; 3]>")]
    pub normal: Option<Vec3>,
    /// Distance from `origin` to `point` in meters; `None` for a miss.
    pub distance: Option<f32>,
    /// The tick of the press.
    pub tick: Tick,
    /// Fraction of the tick elapsed at the press, in [0, 1] (ADR-0009).
    pub at: f32,
    /// Where the shot started: the shooter's eye where the screen showed it.
    #[schemars(with = "[f32; 3]")]
    pub origin: Vec3,
    /// Unit direction of the shot: the view at the press.
    #[schemars(with = "[f32; 3]")]
    pub direction: Vec3,
}

impl Shot {
    /// The shot of `by` for the press `aim` of `tick`, fired from `origin`, that met `impact`.
    pub fn new(
        by: Entity,
        tick: Tick,
        aim: &Aim,
        origin: Vec3,
        impact: Option<ShotImpact>,
    ) -> Self {
        let (entity, part, point, normal, distance) = match impact {
            Some(impact) => (
                Some(impact.entity),
                impact.part,
                Some(impact.point),
                Some(impact.normal),
                Some(impact.distance),
            ),
            None => (None, None, None, None, None),
        };
        Self {
            by,
            entity,
            part,
            point,
            normal,
            distance,
            tick,
            at: aim.at,
            origin,
            direction: aim.forward,
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Tick;
    use ferro_core::math::Vec3;
    use ferro_ecs::{Entity, Event, World};
    use ferro_input::Aim;
    use serde_json::json;

    use super::Shot;
    use crate::gameplay::shot::ShotImpact;

    fn aim() -> Aim {
        Aim {
            yaw: 0.0,
            pitch: 0.0,
            forward: Vec3::NEG_Z,
            at: 0.25,
            shown_tick: Some(Tick(6)),
            alpha: 0.5,
        }
    }

    #[test]
    fn hits_and_misses_name_their_entities_in_the_log() {
        let mut world = World::new();
        world.register_event::<Shot>().expect("register");
        let player = world.spawn(ferro_ecs::Name::new("player")).expect("spawn");
        let bot = world.spawn(ferro_ecs::Name::new("bot_1")).expect("spawn");
        let origin = Vec3::new(0.0, 1.5, 0.0);
        let impact = ShotImpact {
            entity: bot,
            part: Some("head".to_owned()),
            point: Vec3::new(0.0, 1.5, -9.75),
            normal: Vec3::Z,
            distance: 9.75,
        };
        let hit = Shot::new(player, Tick(7), &aim(), origin, Some(impact));
        assert_eq!((hit.entity(), hit.by()), (Some(bot), Some(player)));
        world.send_event(hit);
        world.send_event(Shot::new(player, Tick(7), &aim(), origin, None));
        let records = world.event_records().expect("records");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].kind, "Shot");
        assert_eq!(
            (
                records[0].entity_name.as_deref(),
                records[0].by_name.as_deref()
            ),
            (Some("bot_1"), Some("player"))
        );
        assert_eq!(
            records[0].data,
            json!({
                "by": "0v0", "entity": "1v0", "part": "head",
                "point": [0.0, 1.5, -9.75], "normal": [0.0, 0.0, 1.0], "distance": 9.75,
                "tick": 7, "at": 0.25, "origin": [0.0, 1.5, 0.0], "direction": [0.0, 0.0, -1.0]
            })
        );
        assert_eq!((records[1].entity, records[1].by), (None, Some(player)));
        assert_eq!(records[1].data["entity"], json!(null));
        assert_eq!(records[1].data["point"], json!(null));
        assert!(world.registry().event_schema("Shot").is_ok());
        let back: Shot = serde_json::from_value(records[0].data.clone()).expect("plain data");
        assert_eq!(back.part.as_deref(), Some("head"));
        assert_eq!(Entity::from_raw(1, 0), bot);
    }
}
