//! Where the input of a tick comes from: the player, a recording or a bot (design §4, phase 1).

use ferro_core::Tick;

use crate::frame::InputFrame;

/// A source of one [`InputFrame`] per tick. The game loop asks for ticks in increasing order;
/// live input ([`crate::InputAccumulator`]), replays ([`crate::ReplaySource`]) and bots all
/// implement it, so the simulation cannot tell them apart.
pub trait InputSource {
    /// The input of `tick`.
    fn frame(&mut self, tick: Tick) -> InputFrame;
}
