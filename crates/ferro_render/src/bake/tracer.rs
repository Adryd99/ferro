//! The path tracer of one probe (ADR-0190): stratified directions from the probe, Lambertian
//! paths with next-event estimation of the sun and the local lights, the environment on a miss,
//! and the projection of the incident radiance on SH L2.

use std::f32::consts::FRAC_1_PI;

use ferro_core::Rng;
use ferro_core::math::Vec3;

use super::bvh::Bvh;
use super::direct::{LocalLight, SunLight};
use super::environment::Environment;
use super::ray::{Ray, offset_origin};
use super::sampling::{Stratum, cosine_direction, strata};
use super::scene::{BakeMaterial, BakeScene};
use super::settings::BakeSettings;
use crate::sh::{self, ShCoefficients};

/// "No triangle to skip": the ray does not leave a surface.
const NO_TRIANGLE: u32 = u32::MAX;
/// Reflections after which Russian roulette may end a path.
const ROULETTE_START: u32 = 3;

/// A triangle prepared for shading.
#[derive(Debug, Clone, Copy)]
struct Surface {
    vertices: [Vec3; 3],
    /// Unit geometric normal of the front face (counter-clockwise winding).
    normal: Vec3,
    /// Shading normals of the vertices.
    normals: [Vec3; 3],
    material: usize,
}

impl Surface {
    fn point(&self, [a, b, c]: [f32; 3]) -> Vec3 {
        self.vertices[0] * a + self.vertices[1] * b + self.vertices[2] * c
    }

    /// The interpolated shading normal on the side of `geometric`, or `geometric` itself where
    /// the vertex normals do not give one.
    fn shading_normal(&self, [a, b, c]: [f32; 3], geometric: Vec3, flipped: bool) -> Vec3 {
        let mut n = self.normals[0] * a + self.normals[1] * b + self.normals[2] * c;
        if flipped {
            n = -n;
        }
        match n.try_normalize() {
            Some(n) if n.dot(geometric) > 0.0 => n,
            _ => geometric,
        }
    }
}

/// What one probe found.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct ProbeResult {
    /// SH L2 of the incident radiance.
    pub coefficients: ShCoefficients,
    /// Primary rays that hit the back face of a single-sided material.
    pub backfaces: u32,
    /// Rays traced: primary, bounce and shadow rays.
    pub rays: u64,
}

/// Radiance along one primary ray and whether it hit a back face.
struct PathSample {
    radiance: Vec3,
    backface: bool,
}

/// Everything the probes of one bake share: the tree, the surfaces, the lights, the sky.
pub(super) struct Tracer<'a> {
    bvh: Bvh,
    surfaces: Vec<Surface>,
    materials: &'a [BakeMaterial],
    sun: Option<SunLight>,
    lights: Vec<LocalLight>,
    environment: Environment,
    strata: Vec<Stratum>,
    bounces: u32,
}

impl<'a> Tracer<'a> {
    /// Prepares `scene` (already validated) for the probes of `settings`: triangles without area
    /// are left out, the tree is built.
    pub(super) fn new(scene: &'a BakeScene, settings: &BakeSettings) -> Self {
        let surfaces: Vec<Surface> = scene
            .triangles
            .iter()
            .filter_map(|triangle| {
                let vertices = triangle.positions.map(Vec3::from);
                let [a, b, c] = vertices;
                let normal = (b - a).cross(c - a).try_normalize()?;
                Some(Surface {
                    vertices,
                    normal,
                    normals: triangle.normals.map(Vec3::from),
                    material: triangle.material as usize,
                })
            })
            .collect();
        let vertices: Vec<[Vec3; 3]> = surfaces.iter().map(|s| s.vertices).collect();
        Self {
            bvh: Bvh::build(&vertices),
            surfaces,
            materials: &scene.materials,
            sun: SunLight::new(&scene.sun),
            lights: scene.lights.iter().filter_map(LocalLight::new).collect(),
            environment: Environment::new(&scene.environment),
            strata: strata(settings.samples_per_probe),
            bounces: settings.bounces,
        }
    }

    /// Triangles in the tree.
    pub(super) fn triangle_count(&self) -> usize {
        self.surfaces.len()
    }

    /// Nodes of the tree.
    pub(super) fn node_count(&self) -> usize {
        self.bvh.node_count()
    }

    /// Bakes the probe `index` of the grid at `position` with the random numbers of
    /// `(seed, index)`.
    pub(super) fn probe(&self, index: usize, position: Vec3, seed: u64) -> ProbeResult {
        let mut rng = Rng::derive(seed, &format!("ferro.bake.probe.{index}"));
        let mut sums = [[0.0f64; 3]; 9];
        let mut backfaces = 0;
        let mut rays = 0;
        for stratum in &self.strata {
            let direction = stratum.direction(rng.unit_f32(), rng.unit_f32());
            let sample = self.path(&mut rng, position, direction, &mut rays);
            backfaces += u32::from(sample.backface);
            let radiance = sample.radiance.to_array().map(f64::from);
            for (sum, y) in sums.iter_mut().zip(sh::basis(direction)) {
                let weight = f64::from(stratum.weight) * f64::from(y);
                for (channel, value) in sum.iter_mut().zip(radiance) {
                    *channel += weight * value;
                }
            }
        }
        ProbeResult {
            coefficients: sums.map(|sum| sum.map(|channel| channel as f32)),
            backfaces,
            rays,
        }
    }

    /// The radiance arriving at `origin` from `direction`, traced along one path.
    fn path(&self, rng: &mut Rng, origin: Vec3, direction: Vec3, rays: &mut u64) -> PathSample {
        let mut ray = Ray::new(origin, direction);
        let mut skip = NO_TRIANGLE;
        let mut throughput = Vec3::ONE;
        let mut radiance = Vec3::ZERO;
        let mut reflections = 0;
        loop {
            *rays += 1;
            let Some(hit) = self.bvh.closest(&ray, f32::INFINITY, skip) else {
                radiance += throughput * self.environment.radiance(ray.direction);
                break;
            };
            let surface = &self.surfaces[hit.triangle as usize];
            let material = &self.materials[surface.material];
            let front = surface.normal.dot(ray.direction) < 0.0;
            if !front && !material.double_sided {
                // Inside a solid: black, and a sign that the probe may be in there too.
                return PathSample {
                    radiance,
                    backface: reflections == 0,
                };
            }
            radiance += throughput * Vec3::from(material.emissive);
            let albedo = Vec3::from(material.albedo);
            // A black surface reflects nothing: no shadow rays, no bounce.
            if reflections == self.bounces || albedo == Vec3::ZERO {
                break;
            }
            let geometric = if front {
                surface.normal
            } else {
                -surface.normal
            };
            let barycentrics = hit.hit.barycentrics;
            let normal = surface.shading_normal(barycentrics, geometric, !front);
            let point = surface.point(barycentrics);
            let start = offset_origin(point, geometric);
            let direct = self.direct_light(start, point, geometric, normal, hit.triangle, rays);
            radiance += throughput * albedo * direct * FRAC_1_PI;
            throughput *= albedo;
            reflections += 1;
            if throughput == Vec3::ZERO {
                break;
            }
            if reflections >= ROULETTE_START {
                let survival = throughput.max_element().min(1.0);
                if rng.unit_f32() >= survival {
                    break;
                }
                throughput /= survival;
            }
            let next = cosine_direction(normal, rng.unit_f32(), rng.unit_f32());
            if next.dot(geometric) <= 0.0 {
                break;
            }
            ray = Ray::new(start, next);
            skip = hit.triangle;
        }
        PathSample {
            radiance,
            backface: false,
        }
    }

    /// Irradiance of the sun and the local lights at `point` (shadow rays from `start`, skipping
    /// the triangle `skip`) on a surface with the unit `geometric` and shading `normal`.
    fn direct_light(
        &self,
        start: Vec3,
        point: Vec3,
        geometric: Vec3,
        normal: Vec3,
        skip: u32,
        rays: &mut u64,
    ) -> Vec3 {
        let mut irradiance = Vec3::ZERO;
        if let Some(sun) = &self.sun {
            let cos = normal.dot(sun.to_sun);
            if cos > 0.0 && geometric.dot(sun.to_sun) > 0.0 {
                *rays += 1;
                if !self
                    .bvh
                    .occluded(&Ray::new(start, sun.to_sun), f32::INFINITY, skip)
                {
                    irradiance += sun.irradiance * cos;
                }
            }
        }
        for light in &self.lights {
            let arriving = light.irradiance(point);
            if arriving == Vec3::ZERO {
                continue;
            }
            let to_light = light.position - start;
            let distance = to_light.length();
            let Some(l) = to_light.try_normalize() else {
                continue;
            };
            let cos = normal.dot(l);
            if cos <= 0.0 || geometric.dot(l) <= 0.0 {
                continue;
            }
            *rays += 1;
            if !self.bvh.occluded(&Ray::new(start, l), distance, skip) {
                irradiance += arriving * cos;
            }
        }
        irradiance
    }
}
