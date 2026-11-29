//! Cameras, lights, highlights and the environment in scene files (ADR-0110, ADR-0113): they
//! load with their defaults, and values outside their limits are reported at the field, in the
//! file where they are written.

mod common;

use common::{Content, asset, at, listing, world};
use ferro_scene::{Camera, Environment, Highlight, PointLight, Sky, SpotLight, load_scene};

#[test]
fn cameras_and_lights_load_with_their_defaults() {
    let content = Content::new();
    content.file(
        "scenes/lit.ron",
        r#"Scene(
    entities: [
        (name: "cam", components: { "Camera": (primary: true) },
         transform: (pos: (0, 1.6, 5))),
        (name: "lamp", components: { "PointLight": (intensity: 20) }),
        (name: "spot", components: { "SpotLight": () }, transform: (pitch_deg: -90)),
    ],
)
"#,
    );
    let mut world = world();
    let scene = load_scene(&content.root(), world.registry(), &asset("scenes/lit.ron"))
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    scene.spawn(&mut world).expect("spawn");
    let cam = world.find_by_name("cam").expect("camera");
    let camera = *world.get::<Camera>(cam).expect("a camera");
    assert!(camera.primary);
    assert_eq!(camera.fov_y_degrees, Camera::default().fov_y_degrees);
    let lamp = world.find_by_name("lamp").expect("lamp");
    assert_eq!(
        *world.get::<PointLight>(lamp).expect("a light"),
        PointLight {
            intensity: 20.0,
            ..PointLight::default()
        }
    );
    let spot = world.find_by_name("spot").expect("spot");
    assert_eq!(
        *world.get::<SpotLight>(spot).expect("a spot"),
        SpotLight::default()
    );
}

#[test]
fn out_of_range_values_are_reported_where_they_are_written() {
    let content = Content::new();
    content
        .file(
            "prefabs/lamp.ron",
            "Prefab(\n    components: { \"PointLight\": (range: 0) },\n)\n",
        )
        .file(
            "scenes/bad.ron",
            r#"Scene(
    entities: [
        (name: "cam", components: { "Camera": (fov_y_degrees: 200, near: 0.1, far: 0.05) }),
        (name: "lamp", prefab: "prefabs/lamp.ron", overrides: { "PointLight": (intensity: -1) }),
        (name: "spot", components: { "SpotLight": (outer_angle_degrees: 95) }),
    ],
)
"#,
        );
    let world = world();
    let error = load_scene(&content.root(), world.registry(), &asset("scenes/bad.ron"))
        .expect_err("out of range");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 5, "{}", listing(diagnostics));

    let fov = at(diagnostics, "scenes/bad.ron", 3, 63);
    assert_eq!(
        fov.message,
        "`Camera` field `fov_y_degrees` is out of range"
    );
    assert_eq!(
        fov.field.as_deref(),
        Some("entities[0].components.Camera.fov_y_degrees")
    );
    assert_eq!(
        fov.expected.as_deref(),
        Some("degrees between 0 and 180 (exclusive)")
    );
    assert_eq!(fov.found.as_deref(), Some("200"));
    let far = at(diagnostics, "scenes/bad.ron", 3, 84);
    assert_eq!(
        far.field.as_deref(),
        Some("entities[0].components.Camera.far")
    );

    // The prefab's own value is reported once, in the prefab; the override only for the
    // field it writes.
    let range = at(diagnostics, "prefabs/lamp.ron", 2, 41);
    assert_eq!(range.field.as_deref(), Some("components.PointLight.range"));
    let intensity = at(diagnostics, "scenes/bad.ron", 4, 91);
    assert_eq!(
        intensity.field.as_deref(),
        Some("entities[1].overrides.PointLight.intensity")
    );
    let outer = at(diagnostics, "scenes/bad.ron", 5, 73);
    assert_eq!(
        outer.field.as_deref(),
        Some("entities[2].components.SpotLight.outer_angle_degrees")
    );
}

#[test]
fn a_limit_between_two_fields_is_reported_at_the_field_written() {
    let content = Content::new();
    content
        .file(
            "prefabs/rig.ron",
            "Prefab(\n    components: {\n        \"Camera\": (),\n        \"SpotLight\": \
             (inner_angle_degrees: 25),\n    },\n)\n",
        )
        .file(
            "prefabs/bad_spot.ron",
            "Prefab(\n    components: { \"SpotLight\": (inner_angle_degrees: 40) },\n)\n",
        )
        .file(
            "scenes/rigs.ron",
            r#"Scene(
    entities: [
        (name: "a", prefab: "prefabs/rig.ron",
         overrides: { "Camera": (near: 2000), "SpotLight": (outer_angle_degrees: 20) }),
        (name: "b", components: { "Camera": (near: 2000) }),
        (name: "c", prefab: "prefabs/rig.ron",
         overrides: { "SpotLight": (inner_angle_degrees: 30, outer_angle_degrees: 28) }),
        (name: "d", prefab: "prefabs/bad_spot.ron", overrides: { "SpotLight": (intensity: 5) }),
    ],
)
"#,
        );
    let world = world();
    let error = load_scene(&content.root(), world.registry(), &asset("scenes/rigs.ron"))
        .expect_err("out of range");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 5, "{}", listing(diagnostics));

    // An override that writes only `near` breaks `far > near`: reported at `near`.
    let near = at(diagnostics, "scenes/rigs.ron", 4, 40);
    assert_eq!(
        near.to_string(),
        "scenes/rigs.ron:4:40: error: `Camera` field `near` puts `far` out of range (field \
         `entities[0].overrides.Camera.near`, expected `far`: a finite distance greater than \
         `near`, found `far` 1000 (`near` is 2000))"
    );
    let outer = at(diagnostics, "scenes/rigs.ron", 4, 82);
    assert_eq!(
        outer.message,
        "`SpotLight` field `outer_angle_degrees` puts `inner_angle_degrees` out of range"
    );
    assert_eq!(
        outer.field.as_deref(),
        Some("entities[0].overrides.SpotLight.outer_angle_degrees")
    );
    assert_eq!(
        outer.found.as_deref(),
        Some("`inner_angle_degrees` 25 (`outer_angle_degrees` is 20)")
    );
    // The same in `components`, where `far` takes its default.
    let defaults = at(diagnostics, "scenes/rigs.ron", 5, 52);
    assert_eq!(
        defaults.field.as_deref(),
        Some("entities[1].components.Camera.near")
    );
    // Both fields written: at the field the limit is about.
    let inner = at(diagnostics, "scenes/rigs.ron", 7, 58);
    assert_eq!(
        inner.message,
        "`SpotLight` field `inner_angle_degrees` is out of range"
    );
    assert_eq!(
        inner.found.as_deref(),
        Some("30 (`outer_angle_degrees` is 28)")
    );
    // A prefab's own broken value is reported once, in the prefab; an override that writes
    // neither field cannot have broken it.
    let prefab = at(diagnostics, "prefabs/bad_spot.ron", 2, 54);
    assert_eq!(
        prefab.field.as_deref(),
        Some("components.SpotLight.inner_angle_degrees")
    );
}

#[test]
fn the_environment_and_highlights_load_and_their_ranges_are_checked() {
    let content = Content::new();
    content.file(
        "scenes/sky.ron",
        r#"Scene(
    environment: Environment(
        hdri_intensity: 0.5,
        hdri_rotation_degrees: 45,
        sky: Sky(zenith: (0.1, 0.2, 0.5), intensity: 1.5),
    ),
    entities: [
        (name: "bot", components: { "Highlight": (tint: 0.25) }),
    ],
)
"#,
    );
    let mut world = world();
    let scene = load_scene(&content.root(), world.registry(), &asset("scenes/sky.ron"))
        .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    assert_eq!(
        scene.environment,
        Environment {
            hdri_intensity: 0.5,
            hdri_rotation_degrees: 45.0,
            sky: Sky {
                zenith: [0.1, 0.2, 0.5],
                intensity: 1.5,
                ..Sky::default()
            },
            ..Environment::default()
        }
    );
    scene.spawn(&mut world).expect("spawn");
    let bot = world.find_by_name("bot").expect("bot");
    assert_eq!(
        *world.get::<Highlight>(bot).expect("a highlight"),
        Highlight {
            tint: 0.25,
            ..Highlight::default()
        }
    );

    content.file(
        "scenes/bad_sky.ron",
        r#"Scene(
    environment: Environment(
        hdri_intensity: -1,
        sky: Sky(intensity: -2),
        sun: Sun(direction: (0, 0, 0)),
    ),
    entities: [
        (name: "bot", components: { "Highlight": (outline_px: 20) }),
    ],
)
"#,
    );
    let error = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/bad_sky.ron"),
    )
    .expect_err("out of range");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 4, "{}", listing(diagnostics));
    let intensity = at(diagnostics, "scenes/bad_sky.ron", 3, 25);
    assert_eq!(
        intensity.message,
        "`Environment` field `hdri_intensity` is out of range"
    );
    assert_eq!(
        intensity.field.as_deref(),
        Some("environment.hdri_intensity")
    );
    let sky = at(diagnostics, "scenes/bad_sky.ron", 4, 29);
    assert_eq!(sky.field.as_deref(), Some("environment.sky.intensity"));
    let sun = at(diagnostics, "scenes/bad_sky.ron", 5, 29);
    assert_eq!(sun.field.as_deref(), Some("environment.sun.direction"));
    let outline = at(diagnostics, "scenes/bad_sky.ron", 8, 63);
    assert_eq!(
        outline.field.as_deref(),
        Some("entities[0].components.Highlight.outline_px")
    );
    assert_eq!(outline.expected.as_deref(), Some("pixels between 0 and 16"));
}

#[test]
fn probe_volumes_load_and_their_limits_are_checked_at_the_field() {
    let content = Content::new();
    content.file(
        "scenes/baked.ron",
        r#"Scene(
    environment: Environment(
        probe_volume: ProbeVolume(min: (-4, -0.25, -4), max: (4, 3, 4), spacing: 0.5),
    ),
)
"#,
    );
    let world = world();
    let scene = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/baked.ron"),
    )
    .unwrap_or_else(|error| panic!("{}", listing(&error.diagnostics)));
    let volume = scene.environment.probe_volume.expect("a volume");
    assert_eq!(volume.counts(volume.spacing), [17, 8, 17]);

    content.file(
        "scenes/bad_volume.ron",
        r#"Scene(
    environment: Environment(
        probe_volume: ProbeVolume(
            min: (-4, 0, -4),
            max: (4, -1, 4),
            spacing: 0,
        ),
    ),
)
"#,
    );
    let error = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/bad_volume.ron"),
    )
    .expect_err("out of range");
    let diagnostics = &error.diagnostics;
    assert_eq!(diagnostics.len(), 2, "{}", listing(diagnostics));
    let max = at(diagnostics, "scenes/bad_volume.ron", 5, 18);
    assert_eq!(max.field.as_deref(), Some("environment.probe_volume.max"));
    assert_eq!(
        max.found.as_deref(),
        Some("[4.0, -1.0, 4.0] (`min` is [-4.0, 0.0, -4.0])")
    );
    let spacing = at(diagnostics, "scenes/bad_volume.ron", 6, 22);
    assert_eq!(
        spacing.field.as_deref(),
        Some("environment.probe_volume.spacing")
    );

    // Too many probes for the renderer's grid (ADR-0102): reported at the spacing.
    content.file(
        "scenes/dense.ron",
        "Scene(environment: Environment(probe_volume: (min: (0, 0, 0), max: (40, 40, 40), \
         spacing: 0.5)))\n",
    );
    let error = load_scene(
        &content.root(),
        world.registry(),
        &asset("scenes/dense.ron"),
    )
    .expect_err("too dense");
    let dense = &error.diagnostics[0];
    assert_eq!(
        dense.field.as_deref(),
        Some("environment.probe_volume.spacing")
    );
    assert_eq!(
        dense.found.as_deref(),
        Some("0.5 (531441 probes, 81 x 81 x 81)")
    );
}
