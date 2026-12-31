//! The long walks of the wasteland: Fallout 3's four caravan traders (Crow, Doc Hoff, Lucky
//! Harith, Crazy Wolfgang) go round one loop of eight settlements, all on one Patrol package
//! whose points are the settlements' trader posts, 22,000 to 113,000 units apart. The game's
//! AI plans a patrol's walk from one point to the next over the navmesh of the area that is
//! loaded, which on the Vita is the 5 x 5 cells about the player: the next settlement was
//! never in it, the walk was given up and the trader stood at his first post for good (in
//! every device log; found 2026-12-27).
//!
//! So the PC finds the roads (`nvv-navpieces`, which has the whole navmesh): the way along
//! the ground from post to post, a point every [`SAMPLE`] units, in `cooked/nav/roads.txt`.
//! - Out of the player's sight the walk is made here, by the game's clock ([`Traveller`]):
//!   so far along the road for so much time, with the wait each post asks for, through
//!   hours waited, slept and travelled too.
//! - By the player the game's own AI walks them: the road's markers ([`Road::markers`]) are
//!   put between the posts as patrol points, each in reach of the last.
//!
//! The file:
//!
//! ```text
//! road <first post's REF> <WORLD>
//! stop <REF> <which point> <seconds waited there>
//! to <x y z x y z ...>          (points, whole units, any number of lines)
//! ```

use glam::Vec3;

/// Units between two points of a road.
pub const SAMPLE: f32 = 256.0;
/// A patrol with a leg longer than this is a long walk: no loaded area holds it.
pub const LONG_LEG: f32 = 16_384.0;
/// Units a second at a walk [observed in the original by NVForever, `fnv_ai::process`: an
/// actor far from the player went a walk's worth along its route, 86.8 units a second].
pub const PACE: f32 = 86.8;
/// The most points of a patrol the game's AI follows is 256, the posts among them.
const MOST_MARKERS: usize = 250;
/// Units between two markers, at the least.
const MARKER_STEP: f32 = 2000.0;
/// How near a post one stands who is at it.
const AT_POST: f32 = 150.0;
/// The numbers given to the markers: a load order's place no plugin has.
pub const MARKER_IDS: u32 = 0xFD00_0000;

/// A post of a road: where the package stops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub r: u32,
    /// Which point of the road it is.
    pub point: usize,
    /// Seconds it waits there (the marker's idle time).
    pub wait: f32,
}

/// One round: from the first post through the others and back to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Road {
    pub world: u32,
    pub stops: Vec<Stop>,
    pub points: Vec<Vec3>,
    /// How far along each point is.
    along: Vec<f32>,
    /// The whole round, back at the first point.
    pub length: f32,
}

/// A patrol point of the road for the game's AI: a post, or a marker put between two.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    pub r: u32,
    pub post: bool,
    pub pos: Vec3,
    pub along: f32,
}

impl Road {
    /// None for one that goes nowhere.
    pub fn new(world: u32, stops: Vec<Stop>, points: Vec<Vec3>) -> Option<Road> {
        if stops.len() < 2 || points.len() < 2 || stops[0].point != 0 || !stops.windows(2).all(|w| w[0].point < w[1].point) || stops.iter().any(|s| s.point >= points.len()) || !points.iter().all(|p| p.is_finite()) {
            return None;
        }
        let mut along = Vec::with_capacity(points.len());
        let mut at = 0.0;
        for (k, p) in points.iter().enumerate() {
            if k > 0 {
                at += p.distance(points[k - 1]);
            }
            along.push(at);
        }
        let length = at + points[0].distance(points[points.len() - 1]);
        (length > 1.0).then_some(Road { world, stops, points, along, length })
    }

    pub fn first(&self) -> u32 {
        self.stops[0].r
    }

    pub fn stop_along(&self, k: usize) -> f32 {
        self.along[self.stops[k].point]
    }

    pub fn write(&self) -> String {
        let mut t = format!("road {:08X} {:08X}\n", self.first(), self.world);
        for s in &self.stops {
            t += &format!("stop {:08X} {} {}\n", s.r, s.point, s.wait);
        }
        for some in self.points.chunks(12) {
            t += "to";
            for p in some {
                t += &format!(" {:.0} {:.0} {:.0}", p.x, p.y, p.z);
            }
            t.push('\n');
        }
        t
    }

    /// Every road of a `roads.txt`.
    pub fn read(text: &str) -> Vec<Road> {
        let hex = |s: Option<&str>| s.and_then(|s| u32::from_str_radix(s, 16).ok());
        let mut out = Vec::new();
        let mut now: Option<(u32, Vec<Stop>, Vec<Vec3>)> = None;
        let mut done = |r: Option<(u32, Vec<Stop>, Vec<Vec3>)>| out.extend(r.and_then(|(w, s, p)| Road::new(w, s, p)));
        for l in text.lines() {
            let mut f = l.split_whitespace();
            match f.next() {
                Some("road") => {
                    let _ = f.next();
                    done(now.take());
                    now = hex(f.next()).map(|w| (w, Vec::new(), Vec::new()));
                }
                Some("stop") => {
                    if let (Some((_, stops, _)), Some(r), Some(point), Some(wait)) = (now.as_mut(), hex(f.next()), f.next().and_then(|x| x.parse().ok()), f.next().and_then(|x| x.parse().ok())) {
                        stops.push(Stop { r, point, wait });
                    }
                }
                Some("to") => {
                    if let Some((_, _, points)) = now.as_mut() {
                        let n: Vec<f32> = f.filter_map(|x| x.parse().ok()).collect();
                        points.extend(n.chunks_exact(3).map(|c| Vec3::new(c[0], c[1], c[2])));
                    }
                }
                _ => {}
            }
        }
        done(now);
        out
    }

    /// Where the road is `along` it, and the heading it goes there (the records' z rotation).
    pub fn at(&self, along: f32) -> (Vec3, f32) {
        let along = along.rem_euclid(self.length);
        let k = self.along.partition_point(|a| *a <= along).max(1) - 1;
        let (a, b) = (self.points[k], self.points[(k + 1) % self.points.len()]);
        let end = self.along.get(k + 1).copied().unwrap_or(self.length);
        let way = b - a;
        let t = if end > self.along[k] { ((along - self.along[k]) / (end - self.along[k])).clamp(0.0, 1.0) } else { 0.0 };
        (a + way * t, way.x.atan2(way.y))
    }

    /// How far on from `a` it is to `b`, going round.
    pub fn onward(&self, a: f32, b: f32) -> f32 {
        (b - a).rem_euclid(self.length)
    }

    /// How far along the road the nearest place on it to `pos` is, and how far off that is.
    /// `about`: only within so much of so far along (where two legs share a road, the one it
    /// is on).
    pub fn nearest(&self, pos: Vec3, about: Option<(f32, f32)>) -> (f32, f32) {
        let n = self.points.len();
        let mut best = (0.0, f32::INFINITY);
        for k in 0..n {
            let from = self.along[k];
            let end = self.along.get(k + 1).copied().unwrap_or(self.length);
            if let Some((at, reach)) = about {
                let off = |x: f32| self.onward(at, x).min(self.onward(x, at));
                if off(from) > reach + SAMPLE && off(end) > reach + SAMPLE {
                    continue;
                }
            }
            let (a, b) = (self.points[k], self.points[(k + 1) % n]);
            let way = b - a;
            let t = if way.length_squared() > 1e-3 { ((pos - a).dot(way) / way.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            let d = pos.distance(a + way * t);
            if d < best.1 {
                best = (from + (end - from) * t, d);
            }
        }
        best
    }

    /// The patrol points for the game's AI, from the first post on round: the posts, and
    /// between them markers in reach of one another. `first`: the number of the road's first
    /// marker.
    pub fn markers(&self, first: u32) -> Vec<Marker> {
        let step = MARKER_STEP.max(self.length / MOST_MARKERS.saturating_sub(self.stops.len()).max(1) as f32);
        let mut out = Vec::new();
        let mut id = first;
        for k in 0..self.stops.len() {
            let at = self.stop_along(k);
            out.push(Marker { r: self.stops[k].r, post: true, pos: self.points[self.stops[k].point], along: at });
            let end = if k + 1 < self.stops.len() { self.stop_along(k + 1) } else { self.length };
            let n = ((end - at) / step).floor() as usize;
            let mut last = self.stops[k].point;
            for i in 1..=n {
                // One of the road's own points: those are on the ground the AI walks.
                let want = at + (end - at) * i as f32 / (n + 1) as f32;
                let p = self.along.partition_point(|a| *a <= want).max(1) - 1;
                let next_stop = self.stops.get(k + 1).map_or(self.points.len(), |s| s.point);
                if p <= last || p >= next_stop {
                    continue;
                }
                last = p;
                out.push(Marker { r: id, post: false, pos: self.points[p], along: self.along[p] });
                id += 1;
            }
        }
        out
    }

    /// The post after `along`, and how far on it is.
    fn next_stop(&self, along: f32) -> (usize, f32) {
        (0..self.stops.len())
            .map(|k| (k, self.onward(along, self.stop_along(k))))
            .map(|(k, d)| (k, if d < 0.5 { self.length } else { d }))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, self.length))
    }
}

/// One on a road: how far along it is, and its wait at a post.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Traveller {
    pub along: f32,
    /// The post it stands at, and the seconds it has waited there.
    pub post: Option<usize>,
    pub waited: f32,
}

impl Traveller {
    /// One found at `pos`, not known before.
    pub fn found(road: &Road, pos: Vec3) -> Traveller {
        // At a post it is at that one, whatever other leg goes by.
        let post = (0..road.stops.len()).map(|k| (k, road.points[road.stops[k].point].distance(pos))).min_by(|a, b| a.1.total_cmp(&b.1)).filter(|p| p.1 < 1200.0);
        match post {
            Some((k, _)) => Traveller { along: road.stop_along(k), post: Some(k), waited: 0.0 },
            None => Traveller { along: road.nearest(pos, None).0, post: None, waited: 0.0 },
        }
    }

    /// `secs` go by at `pace` units a second. True when it is somewhere else for it.
    pub fn go(&mut self, road: &Road, secs: f32, pace: f32) -> bool {
        let was = self.along;
        let mut left = secs.max(0.0);
        // (A bound for roads whose posts ask for no wait: never round more than the time takes.)
        for _ in 0..4096 {
            if let Some(k) = self.post {
                let wait = (road.stops.get(k).map_or(0.0, |s| s.wait) - self.waited).max(0.0);
                if wait > left {
                    self.waited += left;
                    break;
                }
                left -= wait;
                (self.post, self.waited) = (None, 0.0);
            }
            if left <= 0.0 || pace <= 0.0 {
                break;
            }
            let (k, far) = road.next_stop(self.along);
            let need = far / pace;
            if need > left {
                self.along = (self.along + left * pace).rem_euclid(road.length);
                break;
            }
            left -= need;
            self.along = road.stop_along(k);
            (self.post, self.waited) = (Some(k), 0.0);
        }
        self.along != was
    }

    /// The game's own AI walks it: it is at `pos` now, `secs` after the last look.
    pub fn walked(&mut self, road: &Road, pos: Vec3, secs: f32) {
        let (along, off) = road.nearest(pos, Some((self.along, 4000.0)));
        // Off after somebody, or pushed: where it left the road.
        if off < 1500.0 {
            self.along = along;
        }
        match self.post {
            Some(k) => {
                let gone = road.points[road.stops[k].point].distance(pos) > AT_POST && road.onward(road.stop_along(k), self.along) < road.length * 0.5;
                if gone {
                    (self.post, self.waited) = (None, 0.0);
                } else {
                    self.waited += secs.max(0.0);
                }
            }
            None => {
                let here = (0..road.stops.len()).find(|&k| road.points[road.stops[k].point].distance(pos) < AT_POST * 0.5);
                if let Some(k) = here.filter(|&k| road.onward(self.along, road.stop_along(k)) < AT_POST) {
                    (self.post, self.waited) = (Some(k), 0.0);
                }
            }
        }
    }

    /// Which of `markers` ([`Road::markers`]) it walks to next.
    pub fn next(&self, road: &Road, markers: &[Marker]) -> usize {
        let waiting = self.post.filter(|&k| self.waited < road.stops[k].wait);
        if let Some(i) = waiting.and_then(|k| markers.iter().position(|m| m.post && m.r == road.stops[k].r)) {
            return i;
        }
        // (Not one it is as good as at: it would turn back to it.)
        (0..markers.len()).min_by(|&a, &b| road.onward(self.along + 40.0, markers[a].along).total_cmp(&road.onward(self.along + 40.0, markers[b].along))).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of road 40,000 to a side with a post at each corner; the way back shares no
    /// ground with the way out.
    fn square() -> Road {
        let side = 40_000.0;
        let corner = [Vec3::ZERO, Vec3::new(side, 0.0, 0.0), Vec3::new(side, side, 0.0), Vec3::new(0.0, side, 0.0)];
        let (mut points, mut stops) = (Vec::new(), Vec::new());
        for k in 0..4 {
            stops.push(Stop { r: 0x0A00_0100 + k as u32, point: points.len(), wait: 180.0 });
            let (a, b) = (corner[k], corner[(k + 1) % 4]);
            points.extend((0..156).map(|i| a.lerp(b, i as f32 / 156.0)));
        }
        Road::new(0x0A07_EA1F, stops, points).unwrap()
    }

    #[test]
    fn a_road_is_written_and_read_back() {
        let r = square();
        let mut two = r.clone();
        two.stops[0].r = 5;
        let back = Road::read(&(r.write() + &two.write()));
        assert_eq!(back.len(), 2);
        assert_eq!((back[0].stops.clone(), back[0].world, back[0].points.len()), (r.stops.clone(), r.world, r.points.len()));
        assert!((back[0].length - r.length).abs() < 60.0 && back[1].first() == 5);
        assert!(Road::read("").is_empty() && Road::read("road 1 2\nstop 5 0 180\nto 1 2 3").is_empty(), "one that goes nowhere");
    }

    /// Crow's day: he waits at his post, walks to the next, waits there; hours slept take him
    /// as far as walking them would have.
    #[test]
    fn a_trader_waits_walks_and_goes_round() {
        let r = square();
        let mut t = Traveller::found(&r, Vec3::new(30.0, 40.0, 0.0));
        assert_eq!((t.post, t.along), (Some(0), 0.0));
        assert!(!t.go(&r, 100.0, PACE) && t.waited == 100.0, "still at his post");
        assert!(t.go(&r, 90.0, PACE));
        assert!((t.along - 10.0 * PACE).abs() < 0.1 && t.post.is_none());
        let leg = 40_000.0 / PACE;
        t.go(&r, leg - 10.0 + 20.0, PACE);
        assert_eq!((t.post, t.along), (Some(1), 40_000.0));
        assert!((t.waited - 20.0).abs() < 0.1);
        // The same time in one go or in steps.
        let (mut one, mut many) = (t, t);
        one.go(&r, 5000.0, PACE);
        for _ in 0..500 {
            many.go(&r, 10.0, PACE);
        }
        assert!((one.along - many.along).abs() < 30.0 && one.post == many.post, "{one:?} {many:?}");
        // Once round and back at the post he began at.
        let round = 4.0 * (leg + 180.0);
        let mut t = Traveller { along: 0.0, post: Some(0), waited: 0.0 };
        t.go(&r, round - 1.0, PACE);
        assert!(r.length - t.along < 2.0 * PACE);
        t.go(&r, 2.0, PACE);
        assert_eq!((t.post, t.along), (Some(0), 0.0));
        // A week asleep is no trouble.
        t.go(&r, 7.0 * 24.0 * 120.0, PACE);
        assert!(t.along.is_finite() && t.along < r.length);
    }

    #[test]
    fn the_markers_are_in_reach_of_one_another() {
        let r = square();
        let m = r.markers(MARKER_IDS);
        assert!(m.len() > 60 && m.len() <= MOST_MARKERS + 4);
        assert_eq!(m.iter().filter(|m| m.post).count(), 4);
        assert!((m[0].post, m[0].r) == (true, r.first()));
        for (a, b) in m.iter().zip(m.iter().skip(1).chain(m.first())) {
            let d = a.pos.distance(b.pos);
            assert!(d > 1000.0 && d < 2600.0, "{d}");
        }
        assert!(m.iter().filter(|m| !m.post).map(|m| m.r).collect::<std::collections::HashSet<_>>().len() == m.len() - 4);
        // A road five times as long keeps to the count the AI takes.
        let long = Road::new(1, r.stops.clone(), r.points.iter().map(|p| *p * 5.0).collect()).unwrap();
        assert!(long.markers(0).len() <= MOST_MARKERS + 1);
        // Which is next: the post while the wait there lasts, then the one after it.
        let t = Traveller { along: r.stop_along(1), post: Some(1), waited: 20.0 };
        let at = m.iter().position(|x| x.r == r.stops[1].r).unwrap();
        assert_eq!((t.next(&r, &m), Traveller { waited: 181.0, ..t }.next(&r, &m)), (at, at + 1));
        let last = Traveller { along: r.length - 30.0, post: None, waited: 0.0 };
        assert_eq!(last.next(&r, &m), 1, "on past the first post, not back to it");
    }

    /// Walked by the game's AI near the player: known along the road, its wait counted once.
    #[test]
    fn one_the_game_walks_is_kept_track_of() {
        let r = square();
        let mut t = Traveller { along: 39_000.0, post: None, waited: 0.0 };
        t.walked(&r, Vec3::new(39_800.0, 60.0, 0.0), 1.0);
        assert!((t.along - 39_800.0).abs() < 1.0 && t.post.is_none());
        t.walked(&r, Vec3::new(39_990.0, 10.0, 0.0), 1.0);
        assert_eq!(t.post, Some(1));
        for _ in 0..180 {
            t.walked(&r, Vec3::new(39_990.0, 10.0, 0.0), 1.0);
        }
        assert!(t.waited >= 180.0);
        t.walked(&r, Vec3::new(40_000.0, 400.0, 0.0), 1.0);
        assert!(t.post.is_none() && (t.along - 40_400.0).abs() < 1.0);
        // Not taken for being at it again as it goes.
        t.walked(&r, Vec3::new(40_000.0, 480.0, 0.0), 1.0);
        assert!(t.post.is_none());
        // Chased off the road: where it left it.
        t.walked(&r, Vec3::new(43_000.0, 480.0, 0.0), 1.0);
        assert!((t.along - 40_480.0).abs() < 1.0);
        // The other legs, however near, are not taken for this one.
        let (along, _) = r.nearest(Vec3::new(20_000.0, 39_000.0, 0.0), Some((20_000.0, 4000.0)));
        assert!((along - 20_000.0).abs() < 4300.0);
    }
}
