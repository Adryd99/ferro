//! Distance attenuation and stereo panning of 3D sounds, computed by Ferro (ADR-0062) so that
//! the event log, the null backend and kira all see the same numbers.
//!
//! Conventions are the engine's (design §3): meters, +Y up, the listener looks along its -Z and
//! its right is +X.

use ferro_core::Transform;
use ferro_core::math::Vec3;

use crate::definition::{Rolloff, Spatial};

/// Where a 3D sound is heard from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spatialized {
    /// Distance from the listener in meters.
    pub distance: f32,
    /// Linear gain from the distance, in `[0, 1]`.
    pub attenuation: f32,
    /// Stereo position in `[-1, 1]`: -1 left, 0 center, 1 right.
    pub pan: f32,
}

/// Gain of a sound at `distance`: 1 up to `min_distance`, 0 from `max_distance`, and the
/// [`Rolloff`] curve in between.
pub fn attenuation(distance: f32, spatial: &Spatial) -> f32 {
    let (min, max) = (spatial.min_distance, spatial.max_distance);
    if distance <= min {
        return 1.0;
    }
    if distance >= max {
        return 0.0;
    }
    match spatial.rolloff {
        Rolloff::Linear => (max - distance) / (max - min),
        Rolloff::Inverse => {
            let floor = min / max;
            (min / distance - floor) / (1.0 - floor)
        }
    }
}

/// Pan of a sound at `position` for `listener`: the listener-space X of the direction, divided
/// by the distance but never by less than `min_distance`, so that it is the sine of the azimuth
/// far away and fades to the center close to the listener.
pub fn pan(listener: &Transform, position: Vec3, min_distance: f32) -> f32 {
    let offset = position - listener.translation;
    let local = listener.rotation.conjugate() * offset;
    let reach = offset.length().max(min_distance);
    if reach > 0.0 {
        (local.x / reach).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Distance, attenuation and pan of a sound at `position` heard by `listener`.
pub fn spatialize(listener: &Transform, position: Vec3, spatial: &Spatial) -> Spatialized {
    let distance = (position - listener.translation).length();
    Spatialized {
        distance,
        attenuation: attenuation(distance, spatial),
        pan: pan(listener, position, spatial.min_distance),
    }
}

#[cfg(test)]
mod tests {
    use ferro_core::Transform;
    use ferro_core::math::Vec3;

    use super::{attenuation, pan, spatialize};
    use crate::definition::{Rolloff, Spatial};

    fn spatial(rolloff: Rolloff) -> Spatial {
        Spatial {
            min_distance: 2.0,
            max_distance: 42.0,
            rolloff,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn linear_rolloff_is_a_straight_line() {
        let s = spatial(Rolloff::Linear);
        assert_eq!(attenuation(0.0, &s), 1.0);
        assert_eq!(attenuation(2.0, &s), 1.0);
        assert!(close(attenuation(12.0, &s), 0.75));
        assert!(close(attenuation(22.0, &s), 0.5));
        assert_eq!(attenuation(42.0, &s), 0.0);
        assert_eq!(attenuation(1000.0, &s), 0.0);
    }

    #[test]
    fn inverse_rolloff_follows_one_over_distance_and_reaches_zero() {
        let s = spatial(Rolloff::Inverse);
        assert_eq!(attenuation(2.0, &s), 1.0);
        // min/d = 0.5 at d = 4; offset by min/max = 1/21 and rescaled.
        let floor = 2.0 / 42.0;
        assert!(close(attenuation(4.0, &s), (0.5 - floor) / (1.0 - floor)));
        assert!(attenuation(4.0, &s) < 0.5 && attenuation(4.0, &s) > 0.45);
        assert!(attenuation(41.999, &s) < 1e-4);
        assert_eq!(attenuation(42.0, &s), 0.0);
    }

    #[test]
    fn attenuation_is_continuous_and_never_increases() {
        for rolloff in [Rolloff::Linear, Rolloff::Inverse] {
            let s = spatial(rolloff);
            let mut previous = attenuation(0.0, &s);
            for step in 1..=5000 {
                let d = step as f32 * 0.01;
                let gain = attenuation(d, &s);
                assert!(gain <= previous, "{rolloff:?} rises at {d}");
                assert!(previous - gain < 0.01, "{rolloff:?} jumps at {d}");
                previous = gain;
            }
        }
    }

    #[test]
    fn pan_follows_the_direction_in_listener_space() {
        let listener = Transform::IDENTITY; // looks along -Z, right is +X
        assert!(close(pan(&listener, Vec3::new(10.0, 0.0, 0.0), 1.0), 1.0));
        assert!(close(pan(&listener, Vec3::new(-10.0, 0.0, 0.0), 1.0), -1.0));
        assert!(close(pan(&listener, Vec3::new(0.0, 0.0, -10.0), 1.0), 0.0));
        assert!(close(pan(&listener, Vec3::new(0.0, 0.0, 10.0), 1.0), 0.0));
        assert!(close(pan(&listener, Vec3::new(0.0, 10.0, 0.0), 1.0), 0.0));
        let diagonal = pan(&listener, Vec3::new(5.0, 0.0, -5.0), 1.0);
        assert!(
            close(diagonal, std::f32::consts::FRAC_1_SQRT_2),
            "{diagonal}"
        );
    }

    #[test]
    fn pan_turns_with_the_listener_and_ignores_its_position_offset() {
        // Turned 90 degrees left (towards -X): a source at -X is now straight ahead, one at -Z
        // is on the right.
        let listener = Transform {
            translation: Vec3::new(100.0, 5.0, 100.0),
            ..Transform::from_yaw_degrees(90.0)
        };
        let at = |x: f32, z: f32| listener.translation + Vec3::new(x, 0.0, z);
        assert!(close(pan(&listener, at(-10.0, 0.0), 1.0), 0.0));
        assert!(close(pan(&listener, at(0.0, -10.0), 1.0), 1.0));
        assert!(close(pan(&listener, at(0.0, 10.0), 1.0), -1.0));
    }

    #[test]
    fn pan_fades_to_the_center_close_to_the_listener() {
        let listener = Transform::IDENTITY;
        assert_eq!(pan(&listener, Vec3::ZERO, 1.0), 0.0);
        assert!(close(pan(&listener, Vec3::new(0.5, 0.0, 0.0), 2.0), 0.25));
        assert!(close(pan(&listener, Vec3::new(2.0, 0.0, 0.0), 2.0), 1.0));
        assert_eq!(pan(&listener, Vec3::ZERO, 0.0), 0.0);
    }

    #[test]
    fn spatialize_combines_distance_gain_and_pan() {
        let listener = Transform::from_translation(Vec3::new(0.0, 1.7, 0.0));
        let heard = spatialize(
            &listener,
            Vec3::new(12.0, 1.7, 0.0),
            &spatial(Rolloff::Linear),
        );
        assert!(close(heard.distance, 12.0));
        assert!(close(heard.attenuation, 0.75));
        assert!(close(heard.pan, 1.0));
    }
}
