//! People and creatures kept out of each other: two whose bodies overlap are moved apart, a
//! little each frame.
//!
//! NVForever has a rule of its own (`fnv_ai::apart`), for the actors its character controller
//! does not walk; New Vitas never called it, and nothing else kept its walkers apart: Harkness
//! and Commander Danvers came through the same door of Rivet City's market and stood in each
//! other for good (owner and device log 2026-12-25). Taken as it is, two who meet head on
//! push each other back as fast as they walk; here who walks steps to the side.

use glam::Vec2;

/// A person's radius, game units: standing shoulder to shoulder at twice that.
pub const PERSON: f32 = 20.0;
/// The most a body is moved aside, game units a second (about a walk).
pub const SPEED: f32 = 80.0;
/// Bodies this far apart in height are on different floors.
const FLOOR: f32 = 100.0;
/// Who walks past somebody standing takes this share of the way out of him.
const WALKER: f32 = 0.85;

#[derive(Clone, Copy, Debug)]
pub struct Body {
    pub id: u32,
    pub at: Vec2,
    pub height: f32,
    pub radius: f32,
    /// May be moved (else only the others are, away from it).
    pub movable: bool,
    /// The way it is walking (a unit), if it is.
    pub going: Option<Vec2>,
}

/// How each body is moved in `dt` seconds, and whether it touches one that stands.
pub fn separate(bodies: &[Body], dt: f32) -> Vec<(Vec2, bool)> {
    let most = SPEED * dt;
    let mut out = vec![(Vec2::ZERO, false); bodies.len()];
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            let (a, b) = (&bodies[i], &bodies[j]);
            let room = a.radius + b.radius;
            let d = a.at - b.at;
            if d.x.abs() >= room || d.y.abs() >= room || (a.height - b.height).abs() > FLOOR {
                continue;
            }
            let dist = d.length();
            if dist >= room {
                continue;
            }
            // On the very same spot: a way apart that is theirs alone.
            let away = if dist > 0.5 { d / dist } else { Vec2::from_angle(((a.id ^ b.id) % 360) as f32 * std::f32::consts::PI / 180.0) };
            let (sa, sb) = match (a.movable, b.movable) {
                (true, true) => match (a.going.is_some(), b.going.is_some()) {
                    (true, false) => (WALKER, 1.0 - WALKER),
                    (false, true) => (1.0 - WALKER, WALKER),
                    _ => (0.5, 0.5),
                },
                (true, false) => (1.0, 0.0),
                (false, true) => (0.0, 1.0),
                (false, false) => (0.0, 0.0),
            };
            let over = room - dist;
            out[i].0 += aside(a, away) * (over * sa).min(most);
            out[j].0 += aside(b, -away) * (over * sb).min(most);
            out[i].1 |= b.going.is_none();
            out[j].1 |= a.going.is_none();
        }
    }
    for m in &mut out {
        m.0 = m.0.clamp_length_max(most);
    }
    out
}

/// The way `b` gets out of one who is the other way from `away`: straight away from him, but
/// round him when he is ahead on its walk (on the side it is already, else to its right, so
/// that two who meet head on pass each other).
fn aside(b: &Body, away: Vec2) -> Vec2 {
    let Some(dir) = b.going else { return away };
    if dir.dot(-away) < 0.2 {
        return away;
    }
    let right = Vec2::new(dir.y, -dir.x);
    let side = if right.dot(away) < -0.25 { -right } else { right };
    (side + away * 0.35).normalize_or_zero()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stands(id: u32, x: f32, y: f32) -> Body {
        Body { id, at: Vec2::new(x, y), height: 0.0, radius: PERSON, movable: true, going: None }
    }

    /// Runs `bodies` for `seconds` at `fps`; each with a goal walks to it at a walk. Back: the
    /// longest any two were deep in each other (closer than one radius), and where they are.
    fn run(mut bodies: Vec<(Body, Option<Vec2>)>, seconds: f32, fps: f32) -> (f32, Vec<Vec2>) {
        let dt = 1.0 / fps;
        let (mut deep, mut worst) = (0.0f32, 0.0f32);
        for _ in 0..(seconds * fps) as usize {
            for (b, goal) in &mut bodies {
                let to = goal.map(|g| g - b.at).filter(|t| t.length() > 8.0);
                b.going = to.map(|t| t.normalize());
                if let Some(d) = b.going {
                    b.at += d * 85.3 * dt;
                }
            }
            let all: Vec<Body> = bodies.iter().map(|b| b.0).collect();
            for (b, m) in bodies.iter_mut().zip(separate(&all, dt)) {
                b.0.at += m.0;
            }
            let near = (0..bodies.len()).any(|i| (i + 1..bodies.len()).any(|j| bodies[i].0.at.distance(bodies[j].0.at) < PERSON * 0.9));
            deep = if near { deep + dt } else { 0.0 };
            worst = worst.max(deep);
        }
        (worst, bodies.iter().map(|b| b.0.at).collect())
    }

    #[test]
    fn two_on_one_spot_stand_side_by_side() {
        for fps in [20.0, 30.0, 60.0] {
            let (_, at) = run(vec![(stands(0x0A01_DB54, 5.0, 5.0), None), (stands(0x0A01_E748, 5.0, 5.0), None)], 1.0, fps);
            assert!((at[0].distance(at[1]) - 2.0 * PERSON).abs() < 1.0, "{at:?} at {fps}");
        }
    }

    #[test]
    fn a_crowd_at_a_door_spreads_out() {
        let (_, at) = run((0..7).map(|k| (stands(k * 37 + 11, 0.0, 0.0), None)).collect(), 4.0, 30.0);
        for i in 0..at.len() {
            for j in i + 1..at.len() {
                assert!(at[i].distance(at[j]) > 1.7 * PERSON, "{i} and {j}: {}", at[i].distance(at[j]));
            }
        }
    }

    #[test]
    fn two_who_meet_head_on_pass_each_other() {
        for fps in [20.0, 30.0, 60.0] {
            for off in [0.0, 4.0, -4.0, 15.0] {
                let a = (stands(1, -200.0, off), Some(Vec2::new(200.0, off)));
                let b = (stands(2, 200.0, 0.0), Some(Vec2::new(-200.0, 0.0)));
                let (deep, at) = run(vec![a, b], 7.0, fps);
                assert!(at[0].x > 185.0 && at[1].x < -185.0, "{at:?} ({off} off, {fps})");
                assert!(deep < 0.35, "in each other for {deep} s ({off} off, {fps})");
            }
        }
    }

    #[test]
    fn a_walker_goes_round_one_who_stands() {
        let (deep, at) = run(vec![(stands(1, -200.0, 0.0), Some(Vec2::new(200.0, 0.0))), (stands(2, 0.0, 0.0), None)], 7.0, 30.0);
        assert!(at[0].x > 185.0, "{at:?}");
        assert!(at[1].length() < 30.0, "pushed along: {at:?}");
        assert!(deep < 0.35, "{deep}");
    }

    #[test]
    fn who_may_not_be_moved_is_not_and_floors_are_apart() {
        let mut a = stands(1, 0.0, 0.0);
        a.movable = false;
        let m = separate(&[a, stands(2, 10.0, 0.0)], 1.0 / 30.0);
        assert_eq!(m[0].0, Vec2::ZERO);
        assert!(m[1].0.x > 0.0 && m[1].1);
        let mut up = stands(3, 0.0, 0.0);
        up.height = 200.0;
        assert!(separate(&[a, up], 1.0 / 30.0).iter().all(|m| *m == (Vec2::ZERO, false)));
    }
}
