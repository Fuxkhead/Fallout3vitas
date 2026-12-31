//! Going somewhere far on foot. Fallout 3 has its people walk to where their quests send
//! them: Dad from Vault 112 to Rivet City and on to the Memorial with the scientists, the
//! slavers' captives home, the Outcasts and the Enclave round their long patrols. The Vita's
//! loaded area is too small for the game's AI to plan such a walk, so they used to be put at
//! its end once the player looked away (2026-12-10), or stood where they were. Now they walk:
//! the way is found over the cooked net (`roadnet`) and through the doors between
//! ([`through`]), and gone along here ([`Journey`]), by the game's clock out of the player's
//! sight and step by step in it.

use glam::Vec3;
use std::collections::{BinaryHeap, HashMap};

/// A place one walks in: a worldspace, or an interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ground {
    World(u32),
    Inside(u32),
}

/// A load door: where it stands, and where one comes out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Door {
    pub r: u32,
    pub ground: Ground,
    pub at: Vec3,
    pub to: Ground,
    pub out: Vec3,
    pub heading: f32,
    /// Locked, or not there as the game is placed: only where there is no other way.
    pub shut: bool,
}

/// What a door costs against a walk, and a shut one.
const DOOR: f32 = 400.0;
const SHUT: f32 = 60_000.0;

struct Open(f32, usize);
impl PartialEq for Open {
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0
    }
}
impl Eq for Open {}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.0.total_cmp(&self.0)
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

/// The doors one goes through from a place to another, in order (none: the same ground).
pub fn through(doors: &[Door], from: (Ground, Vec3), to: (Ground, Vec3)) -> Option<Vec<Door>> {
    let mut of: HashMap<Ground, Vec<usize>> = HashMap::new();
    for (k, d) in doors.iter().enumerate() {
        of.entry(d.ground).or_default().push(k);
    }
    // Node k: out of door k; the last one: the start.
    let start = doors.len();
    let mut best = vec![f32::INFINITY; doors.len() + 1];
    let mut came = vec![usize::MAX; doors.len() + 1];
    let mut open = BinaryHeap::from([Open(0.0, start)]);
    best[start] = 0.0;
    let mut end: Option<(f32, usize)> = None;
    while let Some(Open(c, k)) = open.pop() {
        if end.is_some_and(|(e, _)| c >= e) {
            break;
        }
        if c > best[k] {
            continue;
        }
        let (ground, at) = if k == start { from } else { (doors[k].to, doors[k].out) };
        if ground == to.0 {
            let all = c + at.distance(to.1);
            if end.is_none_or(|(e, _)| all < e) {
                end = Some((all, k));
            }
        }
        for &d in of.get(&ground).into_iter().flatten() {
            let cost = c + at.distance(doors[d].at) + if doors[d].shut { SHUT } else { DOOR };
            if cost < best[d] {
                best[d] = cost;
                came[d] = k;
                open.push(Open(cost, d));
            }
        }
    }
    let (_, mut k) = end?;
    let mut out = Vec::new();
    while k != start {
        out.push(doors[k]);
        k = came[k];
    }
    out.reverse();
    Some(out)
}

/// A stretch between two doors.
#[derive(Clone, Debug, PartialEq)]
pub struct Leg {
    pub ground: Ground,
    pub points: Vec<Vec3>,
    /// The door at its end, and where one comes out of it.
    pub door: Option<Door>,
}

/// One on the way: which leg, between which of its points and how far.
#[derive(Clone, Debug, PartialEq)]
pub struct Journey {
    pub legs: Vec<Leg>,
    pub leg: usize,
    /// The point it goes from, and the units gone since.
    pub from: usize,
    pub gone: f32,
}

/// A stretch between two points longer than this was not looked at when the way was cooked
/// (from where one stands to the net, through a room): its ground is the loaded area's.
pub const LOOKED_AT: f32 = 420.0;

/// Seconds a door takes.
const AT_DOOR: f32 = 1.0;

impl Journey {
    /// None for one without a point to go to.
    pub fn new(legs: Vec<Leg>) -> Option<Journey> {
        let ok = !legs.is_empty() && legs.iter().all(|l| !l.points.is_empty() && l.points.iter().all(|p| p.is_finite())) && legs[..legs.len() - 1].iter().all(|l| l.door.is_some());
        ok.then_some(Journey { legs, leg: 0, from: 0, gone: 0.0 })
    }

    pub fn ground(&self) -> Ground {
        self.legs[self.leg].ground
    }

    /// Where it is, and the heading it goes there (the records' z rotation).
    pub fn at(&self) -> (Vec3, f32) {
        let p = &self.legs[self.leg].points;
        let a = p[self.from.min(p.len() - 1)];
        // (The way it goes on, where two points are in one place.)
        let Some(b) = p.get(self.from + 1) else {
            let before = p.iter().rev().find(|q| q.distance(a) > 1.0).copied().unwrap_or(a);
            return (a, if before == a { 0.0 } else { (a.x - before.x).atan2(a.y - before.y) });
        };
        let way = *b - a;
        (a + way * (self.gone / way.length().max(1e-3)).clamp(0.0, 1.0), way.x.atan2(way.y))
    }

    /// The point it goes to on this leg.
    pub fn next(&self) -> Option<Vec3> {
        self.legs[self.leg].points.get(self.from + 1).copied()
    }

    /// Where this leg is `far` units on (its end, nearer than that to it).
    pub fn ahead(&self, mut far: f32) -> Vec3 {
        let p = &self.legs[self.leg].points;
        let mut at = self.at().0;
        for q in p.iter().skip(self.from + 1) {
            let long = at.distance(*q);
            if long >= far {
                return at + (*q - at) * (far / long.max(1e-3));
            }
            far -= long;
            at = *q;
        }
        at
    }

    /// Units left on this leg.
    pub fn left_here(&self) -> f32 {
        let p = &self.legs[self.leg].points;
        (p[self.from.min(p.len() - 1)..].windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() - self.gone).max(0.0)
    }

    /// Units left altogether.
    pub fn left(&self) -> f32 {
        self.left_here() + self.legs[self.leg + 1..].iter().map(|l| l.points.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>()).sum::<f32>()
    }

    /// Where its way in the open ends, for the last time: at its end, or at the door it goes
    /// in by.
    pub fn open_end(&self) -> Option<(Ground, Vec3)> {
        self.legs.iter().rev().find(|l| matches!(l.ground, Ground::World(_))).and_then(|l| Some((l.ground, *l.points.last()?)))
    }

    pub fn last_leg(&self) -> bool {
        self.leg + 1 >= self.legs.len()
    }

    /// Goes `far` units on along this leg; what is left of it at the leg's end.
    pub fn step(&mut self, mut far: f32) -> f32 {
        let p = &self.legs[self.leg].points;
        while far > 0.0 && self.from + 1 < p.len() {
            let long = p[self.from].distance(p[self.from + 1]);
            let here = (long - self.gone).max(0.0);
            if far < here {
                self.gone += far;
                return 0.0;
            }
            far -= here;
            self.from += 1;
            self.gone = 0.0;
        }
        far
    }

    /// Through the door at this leg's end; false at the last one's.
    pub fn through_the_door(&mut self) -> bool {
        if self.last_leg() {
            return false;
        }
        self.leg += 1;
        (self.from, self.gone) = (0, 0.0);
        true
    }

    /// `secs` go by at `pace` units a second, doors and all. The seconds left once it is
    /// there; None while it is on its way.
    pub fn go(&mut self, secs: f32, pace: f32) -> Option<f32> {
        let mut far = secs.max(0.0) * pace;
        loop {
            far = self.step(far);
            if self.left_here() > 0.01 {
                return None;
            }
            if self.last_leg() {
                return Some(far / pace.max(1e-3));
            }
            if far < AT_DOOR * pace {
                return None;
            }
            far -= AT_DOOR * pace;
            self.through_the_door();
        }
    }

    /// Off the way at `at` (a fight, a talk, pushed): on from there to the nearest point
    /// of the next few.
    pub fn from_here(&mut self, at: Vec3) {
        let (from, leg) = (self.from, self.leg);
        let p = &mut self.legs[leg].points;
        let last = p.len() - 1;
        let some = (from + 1).min(last)..(from + 40).min(last + 1);
        let near = some.min_by(|&a, &b| p[a].distance(at).total_cmp(&p[b].distance(at))).unwrap_or(last);
        // Past that one when the next is as good to go to.
        let on = if near < last && p[near + 1].distance(at) < p[near].distance(at) + p[near].distance(p[near + 1]) * 0.7 { near + 1 } else { near };
        p.drain(..on);
        p.insert(0, at);
        (self.from, self.gone) = (0, 0.0);
    }

    /// The stretch it is on, when nobody has looked at its ground: from where it is to its
    /// next point.
    pub fn unlooked(&self) -> Option<(Vec3, Vec3)> {
        let p = &self.legs[self.leg].points;
        let (a, b) = (*p.get(self.from)?, *p.get(self.from + 1)?);
        (a.distance(b) > LOOKED_AT).then(|| (self.at().0, b))
    }

    /// The ground's way for that stretch: `points` from where it is to its next point.
    pub fn looked(&mut self, points: &[Vec3]) {
        let here = self.at().0;
        let (from, leg) = (self.from, self.leg);
        let p = &mut self.legs[leg].points;
        // No two of them farther apart than what counts as looked at.
        let mut fine: Vec<Vec3> = vec![here];
        for q in points.iter().copied().chain(p.get(from + 1).copied()) {
            let last = fine[fine.len() - 1];
            let n = (last.distance(q) / (LOOKED_AT * 0.8)).ceil() as usize;
            fine.extend((1..=n).map(|i| last.lerp(q, i as f32 / n as f32)));
        }
        fine.dedup_by(|a, b| a.distance(*b) < 1.0);
        p.splice(..(from + 2).min(p.len()), fine);
        (self.from, self.gone) = (0, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAULT: Ground = Ground::Inside(1);
    const GARAGE: Ground = Ground::Inside(2);
    const WASTE: Ground = Ground::World(3);
    const SHIP: Ground = Ground::Inside(4);

    fn door(r: u32, ground: Ground, at: Vec3, to: Ground, out: Vec3) -> Door {
        Door { r, ground, at, to, out, heading: 1.0, shut: false }
    }

    fn doors() -> Vec<Door> {
        let v = Vec3::new;
        vec![
            door(10, VAULT, v(900.0, 0.0, 0.0), GARAGE, v(0.0, 0.0, 0.0)),
            door(11, GARAGE, v(0.0, 0.0, 0.0), VAULT, v(900.0, 0.0, 0.0)),
            door(12, GARAGE, v(500.0, 0.0, 0.0), WASTE, v(-80_000.0, 0.0, 0.0)),
            door(13, WASTE, v(-80_000.0, 0.0, 0.0), GARAGE, v(500.0, 0.0, 0.0)),
            // A shut door at the ship's near side, an open one round the back.
            Door { shut: true, ..door(14, WASTE, v(70_000.0, 0.0, 0.0), SHIP, v(0.0, 0.0, 0.0)) },
            door(15, WASTE, v(72_000.0, 3000.0, 0.0), SHIP, v(100.0, 900.0, 0.0)),
        ]
    }

    #[test]
    fn the_doors_from_a_vault_to_a_ship() {
        let d = doors();
        let way = through(&d, (VAULT, Vec3::ZERO), (SHIP, Vec3::ZERO)).unwrap();
        assert_eq!(way.iter().map(|d| d.r).collect::<Vec<_>>(), [10, 12, 15]);
        // The same ground: none. Nowhere: no way.
        assert_eq!(through(&d, (WASTE, Vec3::ZERO), (WASTE, Vec3::X)).unwrap(), []);
        assert!(through(&d, (SHIP, Vec3::ZERO), (WASTE, Vec3::ZERO)).is_none());
        // Only a shut one: that.
        let only = &d[..5];
        assert_eq!(through(only, (WASTE, Vec3::ZERO), (SHIP, Vec3::ZERO)).unwrap()[0].r, 14);
    }

    fn there() -> Journey {
        let d = doors();
        let v = Vec3::new;
        Journey::new(vec![
            Leg { ground: GARAGE, points: vec![Vec3::ZERO, d[2].at], door: Some(d[2]) },
            Leg { ground: WASTE, points: (0..=100).map(|k| v(-80_000.0 + k as f32 * 250.0, 0.0, 0.0)).chain([v(-54_000.0, 0.0, 0.0)]).collect(), door: Some(d[5]) },
            Leg { ground: SHIP, points: vec![d[5].out, v(100.0, 0.0, 0.0)], door: None },
        ])
        .unwrap()
    }

    #[test]
    fn it_goes_by_the_clock_through_doors() {
        let mut j = there();
        let all = 500.0 + 26_000.0 + 900.0;
        assert!((j.left() - all).abs() < 1.0);
        assert_eq!(j.open_end(), Some((WASTE, Vec3::new(-54_000.0, 0.0, 0.0))));
        assert_eq!(j.go(2.0, 100.0), None);
        assert_eq!(j.at(), (Vec3::new(200.0, 0.0, 0.0), std::f32::consts::FRAC_PI_2));
        // Out of the garage: a second for the door.
        assert_eq!(j.go(5.0, 100.0), None);
        assert_eq!((j.ground(), j.at().0.x), (WASTE, -79_900.0));
        assert_eq!((j.ahead(100.0).x, j.ahead(1.0e6).x), (-79_800.0, -54_000.0));
        // Hours at once are the same as step by step.
        let mut k = j.clone();
        assert_eq!(j.go(100.0, 100.0), None);
        for _ in 0..1000 {
            assert_eq!(k.go(0.1, 100.0), None);
        }
        assert!(j.at().0.distance(k.at().0) < 2.0);
        let over = j.go(1.0e5, 100.0).expect("there");
        assert!(over > 9.0e4);
        assert_eq!((j.ground(), j.at().0), (SHIP, Vec3::new(100.0, 0.0, 0.0)));
        assert_eq!(j.left(), 0.0);
    }

    #[test]
    fn off_the_way_and_back_on_it() {
        let mut j = there();
        j.go(60.0, 100.0);
        let was = j.left();
        // A fight took it aside: on from there, not back to where it left the way.
        let at = j.at().0 + Vec3::new(300.0, 600.0, 0.0);
        j.from_here(at);
        assert_eq!(j.at().0, at);
        assert!(j.next().unwrap().x > at.x - 1.0, "{:?} from {at:?}", j.next());
        assert!(j.left() < was + 700.0);
        // The stretch back is not looked at: the loaded ground's way goes in its place.
        let (a, b) = j.unlooked().expect("a long hop");
        assert_eq!(a, at);
        j.looked(&[a, Vec3::new(b.x, a.y, 0.0), b]);
        assert_eq!((j.unlooked(), j.at().0), (None, at));
        // (The last hop, to the ship's door, is still to be looked at.)
        let p = &j.legs[1].points;
        assert!(p[..p.len() - 1].windows(2).all(|w| w[0].distance(w[1]) <= LOOKED_AT && w[0] != w[1]));
        assert_eq!(j.go(1.0e4, 100.0).map(|s| s > 0.0), Some(true));
        // At its very end: nothing breaks.
        j.from_here(Vec3::new(400.0, 0.0, 0.0));
        assert_eq!(j.next(), Some(Vec3::new(100.0, 0.0, 0.0)));
        assert!(Journey::new(vec![]).is_none() && Journey::new(vec![Leg { ground: SHIP, points: vec![], door: None }]).is_none());
    }
}
