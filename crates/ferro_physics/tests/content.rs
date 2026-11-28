//! Content formats: every physics type loads from RON with `ferro_core::from_ron` (unknown fields
//! rejected, optional fields defaulted), writes back losslessly and has a JSON Schema.

use ferro_core::{from_ron, to_ron};
use ferro_physics::{
    BodyKind, CharacterController, Collider, ColliderShape, CollisionLayers, Hitboxes, Layer,
    LayerMask, MovementParams, PhysicsConfig, RigidBody,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

const FILE: &str = "prefabs/bot.ron";

fn parse<T: DeserializeOwned>(text: &str) -> T {
    from_ron(text, FILE).unwrap_or_else(|err| panic!("{err}"))
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let text = to_ron(value).expect("write RON");
    let back: T = from_ron(&text, FILE).unwrap_or_else(|err| panic!("{err}\n{text}"));
    assert_eq!(&back, value, "{text}");
}

/// The physics parts of a bot prefab, as they will appear in `prefabs/*.ron`.
const BODY: &str = "RigidBody(kind: Kinematic)";
const COLLIDER: &str = "Collider(
    shape: Capsule(half_height: 0.6, radius: 0.3),
    offset: (translation: (0.0, 0.91, 0.0)),
    friction: 0.0,
)";
const LAYERS: &str = "CollisionLayers(membership: [Bot], filter: [World, Trigger, Debris])";
const HITBOXES: &str = r#"Hitboxes(parts: [
    (name: "head", shape: Sphere(radius: 0.12), offset: (translation: (0.0, 1.62, 0.0)), damage_multiplier: 4.0),
    (name: "body", shape: Box(half_extents: (0.22, 0.3, 0.14)), offset: (translation: (0.0, 1.2, 0.0))),
    (name: "legs", shape: Capsule(half_height: 0.3, radius: 0.14), offset: (translation: (0.0, 0.5, 0.0)), damage_multiplier: 0.75),
])"#;
const CONTROLLER: &str = "CharacterController(radius: 0.3, height: 1.8, step_height: 0.35)";
const MOVEMENT: &str =
    "MovementParams(run_speed: 6.75, walk_speed: 3.51, counter_strafe_stop: true)";
const CONFIG: &str = "PhysicsConfig(gravity: (0.0, -9.81, 0.0))";

#[test]
fn a_bot_prefab_loads_and_validates() {
    let body: RigidBody = parse(BODY);
    assert_eq!(body.kind, BodyKind::Kinematic);
    assert_eq!(body.gravity_scale, 1.0);
    let collider: Collider = parse(COLLIDER);
    assert_eq!(collider.friction, 0.0);
    assert!(matches!(collider.shape, ColliderShape::Capsule { .. }));
    let layers: CollisionLayers = parse(LAYERS);
    assert_eq!(layers, CollisionLayers::bot());
    let hitboxes: Hitboxes = parse(HITBOXES);
    assert_eq!(hitboxes.parts.len(), 3);
    let controller: CharacterController = parse(CONTROLLER);
    assert_eq!(controller, CharacterController::default());
    let movement: MovementParams = parse(MOVEMENT);
    assert_eq!(movement, MovementParams::default());
    let config: PhysicsConfig = parse(CONFIG);
    assert_eq!(config, PhysicsConfig::default());
    let problems = [
        body.validate(),
        collider.validate(),
        hitboxes.validate(),
        controller.validate(),
        movement.validate(),
        config.validate(),
    ];
    assert!(problems.iter().all(Vec::is_empty), "{problems:?}");
}

#[test]
fn every_type_round_trips_through_ron() {
    round_trip(&parse::<RigidBody>(BODY));
    round_trip(&parse::<Collider>(COLLIDER));
    round_trip(&parse::<CollisionLayers>(LAYERS));
    round_trip(&parse::<Hitboxes>(HITBOXES));
    round_trip(&CharacterController::default());
    round_trip(&MovementParams::default());
    round_trip(&PhysicsConfig::default());
    round_trip(&Collider::new(ColliderShape::TriMesh {
        vertices: vec![
            ferro_core::math::Vec3::ZERO,
            ferro_core::math::Vec3::X,
            ferro_core::math::Vec3::Z,
        ],
        indices: vec![[0, 1, 2]],
    }));
    round_trip(&CollisionLayers::new(LayerMask::NONE, LayerMask::ALL));
}

#[test]
fn errors_point_at_file_line_and_field() {
    let err = from_ron::<Collider>(
        "Collider(\n  shape: Sphere(radius: 1.0),\n  frction: 0.2,\n)",
        FILE,
    )
    .expect_err("typo");
    assert_eq!(err.file.as_deref(), Some(FILE));
    assert_eq!(err.line, Some(3));
    assert_eq!(err.field.as_deref(), Some("Collider.frction"));
    assert!(
        err.expected
            .as_deref()
            .is_some_and(|e| e.contains("`friction`"))
    );
    let err = from_ron::<CollisionLayers>("(membership: [Bots], filter: [])", FILE)
        .expect_err("unknown layer");
    assert!(
        err.expected.as_deref().is_some_and(|e| e.contains("`Bot`")),
        "{err}"
    );
    let invalid: Collider = parse("Collider(shape: Box(half_extents: (1.0, 0.0, 1.0)))");
    let diagnostics = invalid.validate();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].field.as_deref(), Some("shape.half_extents"));
    assert_eq!(diagnostics[0].found.as_deref(), Some("[1.0, 0.0, 1.0]"));
}

#[test]
fn json_schemas_describe_the_fields() {
    let schema = |value: serde_json::Value| value.to_string();
    let collider = schema(serde_json::to_value(schemars::schema_for!(Collider)).expect("json"));
    for field in [
        "shape",
        "offset",
        "friction",
        "restitution",
        "sensor",
        "TriMesh",
        "ConvexHull",
    ] {
        assert!(collider.contains(field), "Collider schema lacks {field}");
    }
    let hitboxes = schema(serde_json::to_value(schemars::schema_for!(Hitboxes)).expect("json"));
    assert!(hitboxes.contains("damage_multiplier") && hitboxes.contains("Capsule"));
    let layers =
        schema(serde_json::to_value(schemars::schema_for!(CollisionLayers)).expect("json"));
    for layer in Layer::ALL {
        assert!(
            layers.contains(layer.name()),
            "layer {} in the schema",
            layer.name()
        );
    }
    for text in [
        schema(serde_json::to_value(schemars::schema_for!(RigidBody)).expect("json")),
        schema(serde_json::to_value(schemars::schema_for!(CharacterController)).expect("json")),
        schema(serde_json::to_value(schemars::schema_for!(MovementParams)).expect("json")),
        schema(serde_json::to_value(schemars::schema_for!(PhysicsConfig)).expect("json")),
    ] {
        assert!(text.contains("\"properties\""), "{text}");
    }
}
