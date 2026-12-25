//! How a creature's rig stands in a fight, turns on the spot and swims (the `s:` and `m:` lines
//! of `actors/creature_attacks.txt`, cooked from its own folder).
//!
//! An alerted creature plays its `h2hequip` once and holds its `h2haim` until it is calm
//! again, then its `h2hunequip` (NVForever docs/spec-notes/actors.md §8.10, "Alert look"):
//! a mirelurk brings its claws up before its shell. Where two clips move a bone the one of
//! the higher priority does: standing, the stance has the whole body; walking or running, the
//! bones cooked as `over` its run, the rest the run's.

/// A clip and the bones it moves over the rig's run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerClip {
    pub clip: String,
    pub len: f32,
    /// Bone numbers; None: all of them.
    pub over: Option<Vec<u16>>,
}

impl LayerClip {
    /// The bones it moves over the run, of a skeleton of `bones`.
    pub fn mask(&self, bones: usize) -> Vec<bool> {
        match &self.over {
            None => vec![true; bones],
            Some(o) => {
                let mut m = vec![false; bones];
                for &b in o {
                    if let Some(x) = m.get_mut(b as usize) {
                        *x = true;
                    }
                }
                m
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RigMoves {
    pub equip: Option<LayerClip>,
    pub aim: Option<LayerClip>,
    pub unequip: Option<LayerClip>,
    /// Its walk, for an actor cooked without one (a deathclaw's is spelt `mtfoward.kf`).
    pub walk: Option<String>,
    /// Turning on the spot: to its left, to its right.
    pub turn: [Option<String>; 2],
    /// Swimming where it is, slowly, fast.
    pub swim: [Option<String>; 3],
    /// Its strikes' clips: the bones each moves over the run (a mirelurk's claws, while its
    /// legs run on).
    pub strikes: Vec<LayerClip>,
}

impl RigMoves {
    /// What the stance shows `t` seconds after it was taken up (`up`) or let go: the clip, the
    /// time into it, whether it goes round. None once it is put away.
    pub fn stance(&self, up: bool, t: f32) -> Option<(&LayerClip, f32, bool)> {
        let once = if up { &self.equip } else { &self.unequip };
        if let Some(c) = once.as_ref().filter(|c| t < c.len) {
            return Some((c, t, false));
        }
        let aim = self.aim.as_ref().filter(|_| up)?;
        Some((aim, t - self.equip.as_ref().map_or(0.0, |c| c.len), true))
    }

    /// The swimming clip for a creature that stands, walks or runs (the nearest it has).
    pub fn swim_for(&self, moving: Option<bool>) -> Option<&str> {
        let [still, slow, fast] = &self.swim;
        match moving {
            None => still.as_deref(),
            Some(false) => slow.as_deref().or(fast.as_deref()).or(still.as_deref()),
            Some(true) => fast.as_deref().or(slow.as_deref()).or(still.as_deref()),
        }
    }
}

/// An actor turning on the spot, told from the way it faces: its turn clip shows while it
/// turns faster than [`TURN_LEAST`] and a moment after.
#[derive(Clone, Copy, Debug)]
pub struct Turning {
    last: f32,
    hold: f32,
    right: bool,
    pub t: f32,
}

/// Radians a second.
const TURN_LEAST: f32 = 0.35;
const TURN_HOLD: f32 = 0.25;
/// A bigger change in one frame is no turn (put to face someone, drawn again after a while).
const TURN_JUMP: f32 = 0.5;

impl Turning {
    pub fn new(rot: f32) -> Turning {
        Turning { last: rot, hold: 0.0, right: false, t: 0.0 }
    }

    /// One frame facing `rot` (clockwise from north): Some(true) while it turns to its right,
    /// Some(false) to its left.
    pub fn step(&mut self, rot: f32, dt: f32) -> Option<bool> {
        use std::f32::consts::{PI, TAU};
        let d = (rot - self.last + PI).rem_euclid(TAU) - PI;
        self.last = rot;
        if dt > 0.0 && d.abs() < TURN_JUMP && d.abs() / dt > TURN_LEAST {
            let right = d > 0.0;
            if self.hold <= 0.0 || right != self.right {
                self.t = 0.0;
            }
            (self.right, self.hold) = (right, TURN_HOLD);
        } else {
            self.hold -= dt;
        }
        self.t += dt;
        (self.hold > 0.0).then_some(self.right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(name: &str, len: f32) -> Option<LayerClip> {
        Some(LayerClip { clip: name.into(), len, over: Some(vec![1, 3, 90]) })
    }

    #[test]
    fn the_guard_goes_up_once_is_held_and_comes_down() {
        let m = RigMoves { equip: clip("up", 1.0), aim: clip("aim", 2.0), unequip: clip("down", 0.5), ..Default::default() };
        assert_eq!(m.stance(true, 0.4).map(|(c, t, r)| (c.clip.as_str(), t, r)), Some(("up", 0.4, false)));
        assert_eq!(m.stance(true, 1.5).map(|(c, t, r)| (c.clip.as_str(), t, r)), Some(("aim", 0.5, true)));
        assert_eq!(m.stance(false, 0.2).map(|(c, ..)| c.clip.as_str()), Some("down"));
        assert_eq!(m.stance(false, 0.6), None);
        // A rig with nothing but an aim holds it at once, and lets it go at once.
        let m = RigMoves { aim: clip("aim", 2.0), ..Default::default() };
        assert_eq!(m.stance(true, 0.0).map(|(c, ..)| c.clip.as_str()), Some("aim"));
        assert_eq!(m.stance(false, 0.0), None);
        assert_eq!(m.aim.as_ref().unwrap().mask(5), [false, true, false, true, false]);
    }

    #[test]
    fn a_turn_on_the_spot_is_seen_and_a_jump_is_not() {
        let dt = 1.0 / 30.0;
        let mut t = Turning::new(3.1);
        assert_eq!(t.step(3.1, dt), None);
        // Through south, to the right.
        assert_eq!(t.step(3.16, dt), Some(true));
        assert_eq!(t.step(-3.06, dt), Some(true));
        // Kept a moment after it stops, then over.
        assert_eq!(t.step(-3.06, dt), Some(true));
        assert_eq!((0..20).map(|_| t.step(-3.06, dt)).last(), Some(None));
        assert_eq!(t.step(-3.12, dt), Some(false));
        let mut t = Turning::new(0.0);
        assert_eq!(t.step(2.0, dt), None);
    }

    #[test]
    fn the_nearest_swim_it_has() {
        let m = RigMoves { swim: [Some("idle".into()), None, Some("fast".into())], ..Default::default() };
        assert_eq!([m.swim_for(None), m.swim_for(Some(false)), m.swim_for(Some(true))], [Some("idle"), Some("fast"), Some("fast")]);
        assert_eq!(RigMoves::default().swim_for(Some(true)), None);
    }
}
