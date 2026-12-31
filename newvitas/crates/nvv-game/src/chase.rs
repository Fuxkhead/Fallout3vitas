//! The way a fighter runs: planned over the navmesh with its shoulders clear of the walls,
//! followed corner by corner, and kept on the floor it walks by sliding along an edge it
//! comes against.
//!
//! What it replaces let go of a corner within 30 units of it and then ran straight at the next
//! one, over the edge the corner stands on; a step off the navmesh was not taken at all, and
//! the way planned afresh from that spot began with the same corner. On Fallout 3's own
//! navmeshes 85 of 100 chases with a corner in them stopped there for good (bench `navb`,
//! 2026-12-26).

use crate::nav::NavWorld;
use glam::{Vec2, Vec3};

/// The least time between two searches for one fighter, seconds.
const REPLAN: f32 = 0.5;
/// After a search that found no way all the way there.
const REPLAN_LOST: f32 = 2.0;
/// A way this old is planned again though nothing changed.
const STALE: f32 = 4.0;
/// The goal has moved this far from where the way leads (or this share of the distance to
/// it): planned again.
const GOAL_MOVED: f32 = 48.0;
const GOAL_MOVED_SHARE: f32 = 0.15;
/// Got nowhere for this long: planned again.
const HELD_UP: f32 = 0.6;
/// A corner this near is let go of early when the next one can be walked to straight.
const NEAR_CORNER: f32 = 30.0;
/// How fast a runner turns, radians a second.
const TURN: f32 = 3.0 * std::f32::consts::PI;
/// The clearance kept from walls: the body's half width, within these.
const CLEAR: (f32, f32) = (14.0, 48.0);

#[derive(Debug, Default)]
pub struct Chase {
    pub way: Vec<Vec3>,
    /// Seconds to the next search allowed.
    pub repath: f32,
    age: f32,
    /// Where the way was planned to.
    goal: Vec3,
    still: f32,
}

impl Chase {
    /// Where to run now to get to `goal` from `pos` (feet; `radius` the body's half width,
    /// `step` how far it goes this frame), and whether a search was made and found a way.
    /// Straight at the goal where no way is known.
    pub fn towards(&mut self, nav: &NavWorld, pos: Vec3, goal: Vec3, radius: f32, step: f32, dt: f32) -> (Vec3, Option<bool>) {
        self.repath -= dt;
        self.age += dt;
        let moved = goal.distance(self.goal) > GOAL_MOVED.max(goal.distance(pos) * GOAL_MOVED_SHARE);
        let mut searched = None;
        if self.repath <= 0.0 && (self.way.is_empty() || moved || self.age > STALE || self.still > HELD_UP) {
            let found = nav.path_for(pos, goal, radius.clamp(CLEAR.0, CLEAR.1));
            self.repath = if matches!(found, Some((_, true))) { REPLAN } else { REPLAN_LOST };
            searched = Some(found.is_some());
            self.plan(found.map(|(w, _)| w).unwrap_or_default(), goal);
        }
        (self.next(nav, pos, step).unwrap_or(goal), searched)
    }

    /// A way planned elsewhere, to `goal`.
    pub fn plan(&mut self, way: Vec<Vec3>, goal: Vec3) {
        self.way = way;
        self.goal = goal;
        self.age = 0.0;
        self.still = 0.0;
    }

    /// The corner to run at from `pos`, those reached let go of.
    pub fn next(&mut self, nav: &NavWorld, pos: Vec3, step: f32) -> Option<Vec3> {
        while self.way.len() > 1 {
            let d = self.way[0].truncate().distance(pos.truncate());
            if d > step.max(2.0) && !(d < NEAR_CORNER && nav.walkable(pos, self.way[1])) {
                break;
            }
            self.way.remove(0);
        }
        self.way.first().copied()
    }

    /// It went `moved` of the `wanted` this frame.
    pub fn went(&mut self, moved: f32, wanted: f32, dt: f32) {
        self.still = if moved < wanted * 0.25 { self.still + dt } else { 0.0 };
    }
}

/// `step` taken from `from` over the navmesh: straight on where the floor goes on, else along
/// its edge, as far as that takes it the way it wants to go. The new feet, or None: no floor
/// that way. `lean` picks the side tried first where both are as good.
pub fn step_on(nav: &NavWorld, from: Vec3, step: Vec2, lean: bool) -> Option<Vec3> {
    // The floor nearest its feet, not one stacked over it: with the 40 units the other steps
    // look from, two caves' chases swapped floors back and forth.
    let probe = Vec3::Z * 8.0;
    let at = |s: Vec2| {
        let to = from + s.extend(0.0);
        nav.height_at(to + probe).map(|z| to.with_z(z))
    };
    if let Some(to) = at(step) {
        return Some(to);
    }
    let side = if lean { 1.0f32 } else { -1.0 };
    [0.35f32, 0.7, 1.05, 1.4].iter().flat_map(|a| [a * side, -a * side]).find_map(|a| at(Vec2::from_angle(a).rotate(step) * a.cos()))
}

/// The heading `from` (radians) turned towards `to`, as far as a runner turns in `dt`.
pub fn turned(from: f32, to: f32, dt: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let off = (to - from + PI).rem_euclid(TAU) - PI;
    from + off.clamp(-TURN * dt, TURN * dt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runner_turns_the_short_way_and_not_at_once() {
        let dt = 1.0 / 30.0;
        assert!((turned(0.1, -0.1, dt) + 0.1).abs() < 1e-5, "a small turn is made whole");
        let t = turned(3.0, -3.0, dt);
        assert!(t > 3.0 && t < 3.3, "over the half turn, not back round: {t}");
        assert!((turned(0.0, 2.0, dt) - TURN * dt).abs() < 1e-5);
    }

    /// Round the L's inner corner from every start, at every pace: never held up, never off
    /// the floor.
    #[test]
    fn a_chase_gets_round_a_corner() {
        let nav = crate::nav::ell_world();
        for speed in [120.0f32, 344.0, 700.0] {
            for x in [10.0f32, 50.0, 95.0] {
                let (mut pos, goal) = (Vec3::new(x, 20.0, 10.0), Vec3::new(380.0, 330.0, 10.0));
                let (mut c, dt) = (Chase::default(), 1.0 / 30.0);
                let mut t = 0.0;
                while pos.distance(goal) > 40.0 {
                    let far = speed * dt;
                    let (to, _) = c.towards(&nav, pos, goal, 20.0, far, dt);
                    let way = (to - pos).truncate();
                    let next = step_on(&nav, pos, way.normalize_or_zero() * far.min(way.length()), true).expect("floor to stand on");
                    c.went(next.distance(pos), far, dt);
                    pos = next;
                    t += dt;
                    assert!(t < 1200.0 / speed, "held up at {pos} from x {x} at {speed}");
                }
            }
        }
    }

    #[test]
    fn a_step_against_an_edge_slides_along_it() {
        let nav = crate::nav::ell_world();
        // Up and into the west wall: on, up along it.
        let to = step_on(&nav, Vec3::new(1.0, 100.0, 10.0), Vec2::new(-8.0, 8.0), true).unwrap();
        assert!(to.x >= 0.0 && to.y > 104.0, "{to}");
        // Out through the south edge's corner there is nowhere to go.
        assert!(step_on(&nav, Vec3::new(0.0, 0.0, 10.0), Vec2::new(-8.0, -8.0), true).is_none_or(|p| p.distance(Vec3::new(0.0, 0.0, 10.0)) < 2.0));
    }
}
