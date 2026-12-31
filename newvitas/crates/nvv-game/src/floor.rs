//! The floor under people's feet. Their places keep to the navmesh, whose triangles are large
//! and flat: over a rise in the land they run through the hill (a raider wading knee-deep in
//! the ground, up again at the next triangle's edge), over a dip they hang above it. What is
//! drawn, shot and falls dead stands on the floor that is there: the land, or whatever solid
//! lies over it.

use glam::Vec3;

/// A solid floor is looked for from this far above the navmesh (a step's height: not a table
/// it stands beside) to this far below, game units.
pub const STEP_UP: f32 = 36.0;
pub const BELOW: f32 = 60.0;
/// The land, which has nothing lying on it to mistake, counts from this far above.
pub const LAND_UP: f32 = 100.0;
/// A solid floor this near the navmesh is the one the mesh was laid on: land more than
/// [`BURIED`] above it is the ground over a cutting or a stairwell, not under the feet.
const ITS_OWN: f32 = 16.0;
const BURIED: f32 = 45.0;
/// How fast the feet follow a change of floor, units a second.
pub const FOLLOW: f32 = 300.0;

/// How far above the navmesh's height `z` the feet stand: `land` the land's height there,
/// `solid` that of the topmost solid floor between [`STEP_UP`] above and [`BELOW`] below.
/// `known`: whether the solids there are loaded (else a floor may be missing, and the feet
/// only ever go up).
pub fn lift(z: f32, land: Option<f32>, solid: Option<f32>, known: bool) -> f32 {
    let solid = solid.map(|s| s - z).filter(|s| (-BELOW..=STEP_UP).contains(s));
    let land = land.map(|l| l - z).filter(|l| (-BELOW..=LAND_UP).contains(l)).filter(|l| *l > 0.0 || known);
    match (land, solid) {
        (Some(l), Some(s)) if s.abs() <= ITS_OWN && l > s + BURIED => s,
        (Some(l), Some(s)) => l.max(s),
        (l, s) => l.or(s).unwrap_or(0.0),
    }
}

/// The lift now, `dt` seconds on from `was` toward `want`.
pub fn follow(was: f32, want: f32, dt: f32) -> f32 {
    was + (want - was).clamp(-FOLLOW * dt, FOLLOW * dt)
}

/// The land's triangles over the square `reach` to each side of `c`, as they are drawn: its
/// vertices stand 128 units apart, each square cut from its south-west corner to its
/// north-east one. (A grid of heights of its own beside them cut its corners off: a body lay
/// up to a hand deep in a crest.)
pub fn land_triangles(height: &dyn Fn(f32, f32) -> Option<f32>, c: Vec3, reach: f32, out: &mut Vec<[Vec3; 3]>) {
    const STEP: f32 = 128.0;
    let first = |v: f32| ((v - reach) / STEP).floor() as i32;
    let last = |v: f32| ((v + reach) / STEP).ceil() as i32;
    let at = |i: i32, j: i32| {
        let (x, y) = (i as f32 * STEP, j as f32 * STEP);
        Some(Vec3::new(x, y, height(x, y)?))
    };
    for i in first(c.x)..last(c.x) {
        for j in first(c.y)..last(c.y) {
            if let (Some(sw), Some(se), Some(ne), Some(nw)) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)) {
                out.push([sw, se, ne]);
                out.push([sw, ne, nw]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feet_stand_on_the_land_the_navmesh_cuts_through() {
        assert_eq!(lift(1000.0, Some(1045.0), None, true), 45.0);
        assert_eq!(lift(1000.0, Some(980.0), None, true), -20.0);
        // Not let down onto the land while a bridge there may not be loaded yet.
        assert_eq!(lift(1000.0, Some(980.0), None, false), 0.0);
        // Far off the mesh is something else.
        assert_eq!(lift(1000.0, Some(1300.0), None, true), 0.0);
    }

    #[test]
    fn a_solid_floor_over_the_land_counts() {
        // A road slab, a platform over a hollow.
        assert_eq!(lift(1000.0, Some(990.0), Some(1012.0), true), 12.0);
        assert_eq!(lift(1000.0, Some(945.0), Some(1000.0), true), 0.0);
        // A table beside it does not lift it.
        assert_eq!(lift(1000.0, Some(1000.0), Some(1040.0), true), 0.0);
        // Down in a cutting, with the land drawn over it.
        assert_eq!(lift(1000.0, Some(1080.0), Some(1002.0), true), 2.0);
    }

    #[test]
    fn the_land_is_cut_as_it_is_drawn() {
        // A ridge along x = 128: its crest is in the triangles.
        let h = |x: f32, _: f32| Some(100.0 - (x - 128.0).abs() * 0.5);
        let mut t = Vec::new();
        land_triangles(&h, Vec3::new(100.0, 30.0, 0.0), 260.0, &mut t);
        assert!(t.iter().flatten().any(|p| p.x == 128.0 && p.z == 100.0));
        // They cover the whole reach.
        let (lo, hi) = t.iter().flatten().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
        assert!(lo.x <= -160.0 && hi.x >= 360.0 && lo.y <= -230.0 && hi.y >= 290.0);
    }
}
