//! Where Fallout 3's Gene Projector lies on the Vita's screen: shared by what draws its
//! picture (`nvv-f3menu`) and what draws over it. The model's own units, x to the right and
//! z up, seen straight on.

pub const WIDTH: f32 = 960.0;
pub const HEIGHT: f32 = 544.0;
/// Pixels a unit: the set as wide as the screen, its glass and lamps all on it. (The original
/// shows it a little smaller with a blurred room round it; the small screen's words could not
/// be read at that size here.)
pub const SCALE: f32 = 29.0;
/// The height at the screen's middle.
const MIDDLE: f32 = 0.84;

/// A place of the model on the screen.
pub fn at(x: f32, z: f32) -> (f32, f32) {
    (WIDTH * 0.5 + x * SCALE, HEIGHT * 0.5 - (z - MIDDLE) * SCALE)
}
