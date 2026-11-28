//! Names of the actions the gameplay helpers read (ADR-0052): the angle trainer's actions, as
//! declared in `tests/data/bindings.ron`. The engine gives no action a special meaning in the
//! frames (ADR-0050); a game that uses these names gets aim and movement from
//! [`crate::fire_aims`] and [`crate::move_intent`], one with other names reads its frames itself.

/// `Button`: shoots; every press has a sub-tick aim ([`crate::Aim`], ADR-0009). Also the action
/// [`crate::ScriptedInput::fire`] clicks.
pub const FIRE: &str = "Fire";

/// `Button`: jumps when pressed during a tick (a wheel notch is a press too); holding it does not
/// jump again.
pub const JUMP: &str = "Jump";

/// `Button`: crouches while held.
pub const CROUCH: &str = "Crouch";

/// `Button`: walks (slower and silent) while held.
pub const WALK: &str = "Walk";

/// `Axis1` in [-1, 1]: +1 moves forward, -1 back.
pub const MOVE_FORWARD: &str = "MoveForward";

/// `Axis1` in [-1, 1]: +1 strafes right, -1 left.
pub const MOVE_RIGHT: &str = "MoveRight";

/// `Axis2` bound to `MouseMotion`: carries the tick's raw mouse counts, the same as
/// [`crate::InputFrame::mouse`], which turn the view.
pub const LOOK: &str = "Look";

#[cfg(test)]
mod tests {
    use super::{CROUCH, FIRE, JUMP, LOOK, MOVE_FORWARD, MOVE_RIGHT, WALK};
    use crate::bindings::ActionKind;
    use crate::fixtures;

    #[test]
    fn the_sample_bindings_declare_every_documented_action_with_its_kind() {
        let bindings = fixtures::bindings();
        for (name, kind) in [
            (FIRE, ActionKind::Button),
            (JUMP, ActionKind::Button),
            (CROUCH, ActionKind::Button),
            (WALK, ActionKind::Button),
            (MOVE_FORWARD, ActionKind::Axis1),
            (MOVE_RIGHT, ActionKind::Axis1),
            (LOOK, ActionKind::Axis2),
        ] {
            assert_eq!(bindings.kind(name), Some(kind), "{name}");
        }
        assert_eq!(bindings.mouse_motion_action(), Some(LOOK));
    }
}
