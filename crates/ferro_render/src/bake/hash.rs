//! The hash of a bake's input (ADR-0191): every value of the scene and of the settings but the
//! worker threads, by its bits, so that `ferro validate` can tell a stale probe file.

use ferro_core::{Hash64, StableHasher};

use super::scene::{BakeEnvironment, BakeScene};
use super::settings::BakeSettings;
use crate::lights::Light;

/// Domain prefix of the input hash; changing the bake's algorithm or input format changes it.
const DOMAIN: &[u8] = b"ferro.bake.v1";

/// Feeds values to a [`StableHasher`] as little-endian bytes.
struct Feed(StableHasher);

impl Feed {
    fn u32(&mut self, value: u32) {
        self.0.write(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.write(&value.to_le_bytes());
    }

    fn len(&mut self, value: usize) {
        self.u64(value as u64);
    }

    fn floats(&mut self, values: &[f32]) {
        for value in values {
            self.u32(value.to_bits());
        }
    }
}

/// XXH3-64 of everything `scene` and `settings` give a bake except `settings.threads`, which
/// does not change the result.
pub fn input_hash(scene: &BakeScene, settings: &BakeSettings) -> Hash64 {
    let mut feed = Feed(StableHasher::new());
    feed.0.write(DOMAIN);
    feed.len(scene.triangles.len());
    for triangle in &scene.triangles {
        feed.floats(triangle.positions.as_flattened());
        feed.floats(triangle.normals.as_flattened());
        feed.u32(triangle.material);
    }
    feed.len(scene.materials.len());
    for material in &scene.materials {
        feed.floats(&material.albedo);
        feed.floats(&material.emissive);
        feed.u32(u32::from(material.double_sided));
    }
    feed.floats(&scene.sun.direction.to_array());
    feed.floats(&scene.sun.color);
    feed.floats(&[scene.sun.intensity]);
    feed.len(scene.lights.len());
    for light in &scene.lights {
        match light {
            Light::Point(point) => {
                feed.u32(0);
                feed.floats(&point.position.to_array());
                feed.floats(&point.color);
                feed.floats(&[point.intensity, point.range]);
            }
            Light::Spot(spot) => {
                feed.u32(1);
                feed.floats(&spot.position.to_array());
                feed.floats(&spot.direction.to_array());
                feed.floats(&spot.color);
                feed.floats(&[
                    spot.intensity,
                    spot.range,
                    spot.inner_angle_degrees,
                    spot.outer_angle_degrees,
                ]);
            }
        }
    }
    match &scene.environment {
        BakeEnvironment::Sky(sky) => {
            feed.u32(0);
            feed.floats(&sky.zenith);
            feed.floats(&sky.horizon);
            feed.floats(&sky.ground);
            feed.floats(&[sky.intensity]);
        }
        BakeEnvironment::Map {
            image,
            intensity,
            rotation_degrees,
        } => {
            feed.u32(1);
            feed.u32(image.width);
            feed.u32(image.height);
            feed.len(image.texels.len());
            feed.floats(image.texels.as_flattened());
            feed.floats(&[*intensity, *rotation_degrees]);
        }
    }
    feed.floats(&settings.min);
    feed.floats(&settings.max);
    for count in settings.counts {
        feed.u32(count);
    }
    feed.u32(settings.samples_per_probe);
    feed.u32(settings.bounces);
    feed.u64(settings.seed);
    feed.0.finish()
}

#[cfg(test)]
mod tests {
    use ferro_core::math::Vec3;

    use super::input_hash;
    use crate::bake::scene::{BakeMaterial, BakeScene, BakeTriangle};
    use crate::bake::settings::BakeSettings;
    use crate::lights::{Light, PointLight};

    #[test]
    fn the_hash_follows_every_input_but_the_threads() {
        let scene = BakeScene {
            triangles: vec![BakeTriangle {
                positions: [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                normals: [[0.0, 1.0, 0.0]; 3],
                material: 0,
            }],
            materials: vec![BakeMaterial::default()],
            lights: vec![Light::Point(PointLight::default())],
            ..BakeScene::default()
        };
        let settings = BakeSettings::default();
        let base = input_hash(&scene, &settings);
        assert_eq!(base, input_hash(&scene.clone(), &settings), "repeatable");
        let threads = BakeSettings {
            threads: 7,
            ..settings
        };
        assert_eq!(input_hash(&scene, &threads), base);
        let seed = BakeSettings {
            seed: 1,
            ..settings
        };
        assert_ne!(input_hash(&scene, &seed), base);
        let mut moved = scene.clone();
        moved.triangles[0].positions[1][0] = 1.5;
        assert_ne!(input_hash(&moved, &settings), base);
        let mut brighter = scene.clone();
        brighter.sun.direction = Vec3::new(0.0, -1.0, 0.0);
        assert_ne!(input_hash(&brighter, &settings), base);
        let mut sided = scene;
        sided.materials[0].double_sided = true;
        assert_ne!(input_hash(&sided, &settings), base);
    }
}
