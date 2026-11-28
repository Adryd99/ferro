//! Collision layers: a small fixed set of named layers, masks over them, and query filters.

use ferro_ecs::{Component, Entity};
use rapier3d::geometry::{Group, InteractionGroups, InteractionTestMode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One of the six named collision layers (written by name in RON: `World`, `Player`, ...).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub enum Layer {
    /// Level geometry: floors, walls, props. The character controller collides only with it.
    World,
    /// The player's movement collider.
    Player,
    /// Bots' movement colliders.
    Bot,
    /// Hitbox volumes: tested by hitscan only, never by movement (ADR-0040).
    Hitbox,
    /// Trigger volumes (sensors).
    Trigger,
    /// Small dynamic props.
    Debris,
}

impl Layer {
    /// Every layer, in bit order.
    pub const ALL: [Self; 6] = [
        Self::World,
        Self::Player,
        Self::Bot,
        Self::Hitbox,
        Self::Trigger,
        Self::Debris,
    ];

    /// The bit of this layer in a [`LayerMask`] (and in rapier's collision groups).
    pub const fn bit(self) -> u32 {
        1 << (self as u32)
    }

    /// The name used in RON and JSON.
    pub const fn name(self) -> &'static str {
        match self {
            Self::World => "World",
            Self::Player => "Player",
            Self::Bot => "Bot",
            Self::Hitbox => "Hitbox",
            Self::Trigger => "Trigger",
            Self::Debris => "Debris",
        }
    }
}

/// A set of layers. Written in RON as a list of names, e.g. `[World, Trigger]` (`[]` is empty).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(from = "Vec<Layer>", into = "Vec<Layer>")]
pub struct LayerMask(u32);

impl LayerMask {
    /// No layer.
    pub const NONE: Self = Self(0);
    /// Every layer.
    pub const ALL: Self = Self((1 << Layer::ALL.len()) - 1);

    /// A mask with exactly one layer.
    pub const fn from_layer(layer: Layer) -> Self {
        Self(layer.bit())
    }

    /// A mask with the given layers.
    pub fn from_layers(layers: &[Layer]) -> Self {
        layers.iter().copied().collect()
    }

    /// A mask from raw bits; bits beyond the named layers are dropped.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits & Self::ALL.0)
    }

    /// The raw bits (bit `n` is the `n`-th layer of [`Layer::ALL`]).
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// A copy with `layer` added.
    pub const fn with(self, layer: Layer) -> Self {
        Self(self.0 | layer.bit())
    }

    /// A copy with `layer` removed.
    pub const fn without(self, layer: Layer) -> Self {
        Self(self.0 & !layer.bit())
    }

    /// The layers in either mask.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// True if `layer` is in the mask.
    pub const fn contains(self, layer: Layer) -> bool {
        self.0 & layer.bit() != 0
    }

    /// True if the two masks share at least one layer.
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// True if no layer is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The layers in the mask, in bit order.
    pub fn layers(self) -> impl Iterator<Item = Layer> {
        Layer::ALL
            .into_iter()
            .filter(move |layer| self.contains(*layer))
    }

    /// The mask as rapier collision groups bits.
    pub(crate) fn group(self) -> Group {
        Group::from_bits_retain(self.0)
    }
}

impl From<Layer> for LayerMask {
    fn from(layer: Layer) -> Self {
        Self::from_layer(layer)
    }
}

impl FromIterator<Layer> for LayerMask {
    fn from_iter<I: IntoIterator<Item = Layer>>(iter: I) -> Self {
        iter.into_iter().fold(Self::NONE, Self::with)
    }
}

impl From<Vec<Layer>> for LayerMask {
    fn from(layers: Vec<Layer>) -> Self {
        layers.into_iter().collect()
    }
}

impl From<LayerMask> for Vec<Layer> {
    fn from(mask: LayerMask) -> Self {
        mask.layers().collect()
    }
}

/// Which layers a collider belongs to and which layers it collides with. Two colliders interact
/// only if each one's `filter` contains a layer of the other's `membership`. As a component it is
/// optional: bodies without it use [`CollisionLayers::world`], characters
/// [`CollisionLayers::player`] (ADR-0042).
#[derive(
    Component, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct CollisionLayers {
    /// Layers the collider belongs to (what queries and other colliders see).
    pub membership: LayerMask,
    /// Layers the collider collides with.
    pub filter: LayerMask,
}

impl Default for CollisionLayers {
    /// Level geometry: [`CollisionLayers::world`].
    fn default() -> Self {
        Self::world()
    }
}

impl CollisionLayers {
    /// Explicit membership and filter.
    pub const fn new(membership: LayerMask, filter: LayerMask) -> Self {
        Self { membership, filter }
    }

    /// Level geometry: in `World`, collides with every layer.
    pub const fn world() -> Self {
        Self::new(LayerMask::from_layer(Layer::World), LayerMask::ALL)
    }

    /// The player's movement collider: in `Player`, collides with `World`, `Trigger`, `Debris`.
    pub const fn player() -> Self {
        Self::new(
            LayerMask::from_layer(Layer::Player),
            LayerMask::from_layer(Layer::World)
                .with(Layer::Trigger)
                .with(Layer::Debris),
        )
    }

    /// A bot's movement collider: in `Bot`, collides with `World`, `Trigger`, `Debris`.
    pub const fn bot() -> Self {
        Self::new(
            LayerMask::from_layer(Layer::Bot),
            LayerMask::from_layer(Layer::World)
                .with(Layer::Trigger)
                .with(Layer::Debris),
        )
    }

    /// A trigger volume: in `Trigger`, sees `Player` and `Bot`.
    pub const fn trigger() -> Self {
        Self::new(
            LayerMask::from_layer(Layer::Trigger),
            LayerMask::from_layer(Layer::Player).with(Layer::Bot),
        )
    }

    /// A small dynamic prop: in `Debris`, collides with `World`, `Player`, `Bot` and `Debris`.
    pub const fn debris() -> Self {
        Self::new(
            LayerMask::from_layer(Layer::Debris),
            LayerMask::from_layer(Layer::World)
                .with(Layer::Player)
                .with(Layer::Bot)
                .with(Layer::Debris),
        )
    }

    /// True if colliders with these two layer settings collide (the test is symmetric).
    pub const fn interacts_with(self, other: Self) -> bool {
        self.membership.intersects(other.filter) && other.membership.intersects(self.filter)
    }

    /// The same rule as rapier interaction groups (AND test mode).
    pub(crate) fn groups(self) -> InteractionGroups {
        InteractionGroups::new(
            self.membership.group(),
            self.filter.group(),
            InteractionTestMode::And,
        )
    }
}

/// Which colliders a query sees: the solid ones whose membership intersects `layers`, minus
/// every collider of the body `exclude` (typically the shooter or the querying character), plus
/// the sensors among them if `sensors` is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct QueryFilter {
    /// Layers to hit.
    pub layers: LayerMask,
    /// A body whose colliders are ignored.
    pub exclude: Option<u64>,
    /// Also see sensors (trigger volumes); off by default, so rays and sweeps only meet solid
    /// colliders. Shots never stop on sensors ([`crate::PhysicsWorld::hitscan`]).
    #[serde(default)]
    pub sensors: bool,
}

impl Default for QueryFilter {
    /// Every layer, nothing excluded, no sensors.
    fn default() -> Self {
        Self::new(LayerMask::ALL)
    }
}

impl QueryFilter {
    /// A filter on `layers` that excludes nothing and skips sensors.
    pub const fn new(layers: LayerMask) -> Self {
        Self {
            layers,
            exclude: None,
            sensors: false,
        }
    }

    /// A copy that also ignores every collider of body `id`.
    pub const fn excluding(self, id: u64) -> Self {
        Self {
            exclude: Some(id),
            ..self
        }
    }

    /// A copy that also ignores every collider (and the hitboxes) of the body of `entity`, e.g.
    /// the shooter ([`crate::ecs::body_id`]).
    pub const fn excluding_entity(self, entity: Entity) -> Self {
        self.excluding(crate::ecs::body_id(entity))
    }

    /// A copy that also sees sensors, e.g. to find the trigger volumes around a point.
    pub const fn with_sensors(self) -> Self {
        Self {
            sensors: true,
            ..self
        }
    }

    /// True if a collider of body `id` with `membership`, a sensor or not, passes the filter.
    pub fn accepts(&self, id: u64, membership: LayerMask, sensor: bool) -> bool {
        self.exclude != Some(id) && membership.intersects(self.layers) && (self.sensors || !sensor)
    }
}

impl From<Layer> for QueryFilter {
    fn from(layer: Layer) -> Self {
        Self::new(LayerMask::from_layer(layer))
    }
}

impl From<LayerMask> for QueryFilter {
    fn from(layers: LayerMask) -> Self {
        Self::new(layers)
    }
}

#[cfg(test)]
mod tests {
    use super::{CollisionLayers, Layer, LayerMask, QueryFilter};

    #[test]
    fn masks_hold_named_layers() {
        let mask = LayerMask::from_layers(&[Layer::World, Layer::Trigger, Layer::World]);
        assert!(mask.contains(Layer::World));
        assert!(mask.contains(Layer::Trigger));
        assert!(!mask.contains(Layer::Player));
        assert_eq!(
            mask.layers().collect::<Vec<_>>(),
            vec![Layer::World, Layer::Trigger]
        );
        assert_eq!(
            mask.without(Layer::World),
            LayerMask::from_layer(Layer::Trigger)
        );
        assert_eq!(LayerMask::ALL.layers().count(), Layer::ALL.len());
        assert_eq!(LayerMask::from_bits(u32::MAX), LayerMask::ALL);
        assert!(LayerMask::NONE.is_empty());
        for (index, layer) in Layer::ALL.into_iter().enumerate() {
            assert_eq!(layer.bit(), 1 << index, "{}", layer.name());
        }
    }

    #[test]
    fn presets_follow_the_design() {
        let world = CollisionLayers::world();
        let player = CollisionLayers::player();
        let bot = CollisionLayers::bot();
        let trigger = CollisionLayers::trigger();
        let debris = CollisionLayers::debris();
        assert!(player.interacts_with(world));
        assert!(bot.interacts_with(world));
        assert!(trigger.interacts_with(player) && trigger.interacts_with(bot));
        assert!(debris.interacts_with(debris) && debris.interacts_with(player));
        assert!(
            !player.interacts_with(bot),
            "movement colliders pass through each other"
        );
        assert!(!trigger.interacts_with(world));
        assert!(!trigger.interacts_with(debris));
        // The symmetric rule is exactly rapier's AND test.
        for a in [world, player, bot, trigger, debris] {
            for b in [world, player, bot, trigger, debris] {
                assert_eq!(a.interacts_with(b), a.groups().test(b.groups()));
                assert_eq!(a.interacts_with(b), b.interacts_with(a));
            }
        }
    }

    #[test]
    fn query_filters_use_membership_exclusion_and_sensors() {
        let world = LayerMask::from_layer(Layer::World);
        let filter = QueryFilter::from(Layer::World).excluding(7);
        assert!(filter.accepts(1, world, false));
        assert!(!filter.accepts(7, world, false));
        assert!(!filter.accepts(1, LayerMask::from_layer(Layer::Bot), false));
        assert!(QueryFilter::default().accepts(9, LayerMask::from_layer(Layer::Debris), false));
        // Sensors only when asked for.
        assert!(!filter.accepts(1, world, true));
        assert!(filter.with_sensors().accepts(1, world, true));
        assert!(!filter.with_sensors().accepts(7, world, true));
    }

    #[test]
    fn ron_and_json_use_layer_names() {
        let layers: CollisionLayers = ferro_core::from_ron(
            "CollisionLayers(membership: [Player], filter: [World, Trigger])",
            "player.ron",
        )
        .expect("layers parse");
        assert_eq!(layers.membership, LayerMask::from_layer(Layer::Player));
        assert_eq!(
            layers.filter,
            LayerMask::from_layers(&[Layer::World, Layer::Trigger])
        );
        let json = serde_json::to_value(layers).expect("json");
        assert_eq!(
            json,
            serde_json::json!({"membership": ["Player"], "filter": ["World", "Trigger"]})
        );
        let err = ferro_core::from_ron::<CollisionLayers>(
            "(membership: [Wrold], filter: [])",
            "player.ron",
        )
        .expect_err("unknown layer");
        assert!(
            err.expected
                .as_deref()
                .is_some_and(|e| e.contains("`World`")),
            "{err}"
        );
        let text = ferro_core::to_ron(&layers).expect("ron");
        assert_eq!(
            ferro_core::from_ron::<CollisionLayers>(&text, "x.ron").expect("round trip"),
            layers
        );
    }
}
