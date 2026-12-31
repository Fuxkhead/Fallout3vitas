//! The parts of each place the player has been near: what the Pip-Boy's local map shows.
//! The rest of it is dark, as on the original's [documented: Fallout wiki, Pip-Boy 3000,
//! the local map "shows only places you've already explored"; GECK wiki ToggleFogOfWar].
//! How near is not known: [`NEAR_INSIDE`], [`NEAR_OUTSIDE`] [design].

use glam::Vec2;
use nvv_cooked::interiors::Place;
use std::collections::{BTreeMap, HashMap};

/// The squares a place is kept by, units a side: indoors, outdoors.
const SQUARE_INSIDE: f32 = 128.0;
const SQUARE_OUTSIDE: f32 = 512.0;
/// What is this near the player is seen.
const NEAR_INSIDE: f32 = 1_100.0;
const NEAR_OUTSIDE: f32 = 3_500.0;

fn sizes(p: Place) -> (f32, f32) {
    match p {
        Place::Interior(_) => (SQUARE_INSIDE, NEAR_INSIDE),
        Place::Exterior(_) => (SQUARE_OUTSIDE, NEAR_OUTSIDE),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Explored {
    /// The squares seen of each place: of each row the runs of columns, in order, apart.
    places: HashMap<Place, BTreeMap<i16, Vec<(i16, i16)>>>,
    /// Where the player last looked round.
    last: Option<(Place, i16, i16)>,
    /// Goes up when more is seen.
    pub version: u32,
}

fn square(at: Vec2, size: f32) -> (i16, i16) {
    let of = |v: f32| (v / size).floor().clamp(-32_000.0, 32_000.0) as i16;
    (of(at.y), of(at.x))
}

/// Columns `a` to `b` added to a row's runs; whether that is anything new.
fn add(runs: &mut Vec<(i16, i16)>, a: i16, b: i16) -> bool {
    // Those it touches or meets end to end become one with it.
    let first = runs.partition_point(|r| i32::from(r.1) + 1 < i32::from(a));
    let after = runs.partition_point(|r| i32::from(r.0) <= i32::from(b) + 1);
    if runs[first..after].iter().any(|r| r.0 <= a && r.1 >= b) {
        return false;
    }
    let all = runs[first..after].iter().fold((a, b), |m, r| (m.0.min(r.0), m.1.max(r.1)));
    runs.splice(first..after, [all]);
    true
}

fn holds(runs: &[(i16, i16)], c: i16) -> bool {
    runs.get(runs.partition_point(|r| r.1 < c)).is_some_and(|r| r.0 <= c)
}

impl Explored {
    /// The player is at `at`: what is near is seen. Costs nothing until they are on another
    /// square.
    pub fn look(&mut self, place: Place, at: Vec2) {
        if !at.is_finite() {
            return;
        }
        let (size, near) = sizes(place);
        let (row, col) = square(at, size);
        if self.last == Some((place, row, col)) {
            return;
        }
        self.last = Some((place, row, col));
        let seen = self.places.entry(place).or_default();
        let n = (near / size).ceil() as i16;
        let mut more = false;
        for r in -n..=n {
            let across = (near * near - (f32::from(r) * size).powi(2)).max(0.0).sqrt();
            if f32::from(r.abs()) * size <= near {
                let c = (across / size) as i16;
                more |= add(seen.entry(row.saturating_add(r)).or_default(), col.saturating_sub(c), col.saturating_add(c));
            }
        }
        if more {
            self.version = self.version.wrapping_add(1);
        }
    }

    /// A round part of a place, seen before this was kept (a marker found).
    pub fn seen_before(&mut self, place: Place, at: Vec2) {
        self.look(place, at);
        self.last = None;
    }

    pub fn is_seen(&self, place: Place, at: Vec2) -> bool {
        let (row, col) = square(at, sizes(place).0);
        self.places.get(&place).and_then(|s| s.get(&row)).is_some_and(|runs| holds(runs, col))
    }

    /// The least square round all that is seen of a place: its south-west and north-east.
    pub fn bounds(&self, place: Place) -> Option<(Vec2, Vec2)> {
        let size = sizes(place).0;
        let rows = self.places.get(&place)?;
        let (south, north) = (rows.keys().next()?, rows.keys().next_back()?);
        let west = rows.values().filter_map(|r| r.first()).map(|r| r.0).min()?;
        let east = rows.values().filter_map(|r| r.last()).map(|r| r.1).max()?;
        Some((Vec2::new(f32::from(west), f32::from(*south)) * size, (Vec2::new(f32::from(east), f32::from(*north)) + 1.0) * size))
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// The dark over a square picture of `place` (`n` × `n` white texels, their alpha how
    /// dark), its middle at `centre`, `half` units to its edges, north at the top.
    pub fn dark(&self, place: Place, centre: Vec2, half: f32, n: usize) -> Vec<u8> {
        let step = 2.0 * half / n as f32;
        let size = sizes(place).0;
        let rows = self.places.get(&place);
        let mut seen: Vec<bool> = Vec::with_capacity(n * n);
        for y in 0..n {
            let (row, _) = square(centre + Vec2::new(0.0, half - (y as f32 + 0.5) * step), size);
            let runs = rows.and_then(|s| s.get(&row)).map_or(&[][..], |r| &r[..]);
            for x in 0..n {
                let (_, col) = square(Vec2::new(centre.x + (x as f32 + 0.5) * step - half, 0.0), size);
                seen.push(holds(runs, col));
            }
        }
        // Soft at its edge: each texel the mean of those round it.
        let mut out = Vec::with_capacity(n * n * 4);
        for k in 0..n * n {
            let (x, y) = ((k % n) as i32, (k / n) as i32);
            let (mut dark, mut all) = (0u32, 0u32);
            for (dx, dy) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let (a, b) = (x + dx, y + dy);
                if (0..n as i32).contains(&a) && (0..n as i32).contains(&b) {
                    all += 1;
                    dark += u32::from(!seen[b as usize * n + a as usize]);
                }
            }
            out.extend_from_slice(&[255, 255, 255, (dark * 255 / all.max(1)) as u8]);
        }
        out
    }

    /// For the save: a line for each row of a place, its runs of columns.
    pub fn lines(&self, place_text: impl Fn(Place) -> String) -> Vec<String> {
        let mut places: Vec<(String, &BTreeMap<i16, Vec<(i16, i16)>>)> = self.places.iter().map(|(p, s)| (place_text(*p), s)).collect();
        places.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = Vec::new();
        for (p, rows) in places {
            for (r, runs) in rows {
                let runs: Vec<String> = runs.iter().map(|(a, b)| format!("{a}:{b}")).collect();
                out.push(format!("{p} {r} {}", runs.join(" ")));
            }
        }
        out
    }

    /// A line of [`Explored::lines`] back: its place read by the caller, the rest here.
    pub fn read(&mut self, place: Place, row: &str, runs: &[&str]) {
        let Ok(row) = row.parse::<i16>() else { return };
        for r in runs {
            let Some((a, b)) = r.split_once(':').and_then(|(a, b)| Some((a.parse::<i16>().ok()?, b.parse::<i16>().ok()?))) else { continue };
            if a <= b {
                add(self.places.entry(place).or_default().entry(row).or_default(), a, b);
            }
        }
        self.version = self.version.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_near_is_seen_and_stays_seen() {
        let (room, street) = (Place::Interior(5), Place::Exterior(9));
        let mut e = Explored::default();
        e.look(room, Vec2::new(0.0, 0.0));
        assert!(e.is_seen(room, Vec2::new(900.0, 0.0)) && !e.is_seen(room, Vec2::new(1500.0, 0.0)) && !e.is_seen(street, Vec2::ZERO));
        let v = e.version;
        e.look(room, Vec2::new(30.0, 30.0));
        assert_eq!(e.version, v, "the same square");
        e.look(room, Vec2::new(1000.0, 0.0));
        assert!(e.version != v && e.is_seen(room, Vec2::new(1500.0, 0.0)) && e.is_seen(room, Vec2::new(-900.0, 0.0)));
        e.look(street, Vec2::new(-70_000.0, 90_000.0));
        let (sw, ne) = e.bounds(room).unwrap();
        assert!(sw.x < -900.0 && sw.x > -1300.0 && ne.x > 1900.0 && ne.x < 2300.0 && ne.y > 900.0 && ne.y < 1300.0, "{sw} {ne}");
        assert_eq!(e.bounds(Place::Interior(6)), None);
        // Through a save.
        let text = |p: Place| match p {
            Place::Interior(c) => format!("I{c}"),
            Place::Exterior(w) => format!("W{w}"),
        };
        let lines = e.lines(text);
        let mut back = Explored::default();
        for l in &lines {
            let f: Vec<&str> = l.split_whitespace().collect();
            back.read(if f[0] == "I5" { room } else { street }, f[1], &f[2..]);
        }
        assert_eq!(back.places, e.places);
        assert!(lines.len() < 45 && lines.iter().all(|l| l.len() < 60), "{} lines", lines.len());
    }

    #[test]
    fn runs_join_when_they_meet() {
        let mut r = Vec::new();
        assert!(add(&mut r, 5, 7) && add(&mut r, 20, 22) && add(&mut r, -4, -2));
        assert!(!add(&mut r, 6, 7) && !add(&mut r, 20, 22));
        assert_eq!(r, [(-4, -2), (5, 7), (20, 22)]);
        assert!(add(&mut r, 8, 9) && add(&mut r, 3, 4));
        assert_eq!(r, [(-4, -2), (3, 9), (20, 22)]);
        assert!(add(&mut r, -3, 30));
        assert_eq!(r, [(-4, 30)]);
        assert!(holds(&r, -4) && holds(&r, 30) && !holds(&r, 31) && !holds(&r, -5) && !holds(&[], 0));
        // Against a plain list of squares.
        let (mut r, mut plain) = (Vec::new(), [false; 200]);
        let mut n = 7u32;
        for _ in 0..300 {
            n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let a = (n >> 16) as usize % 190;
            let b = a + (n >> 8) as usize % 9;
            let new = plain[a..=b].iter().any(|p| !p);
            plain[a..=b].iter_mut().for_each(|p| *p = true);
            assert_eq!(add(&mut r, a as i16, b as i16), new);
            assert!((0..200).all(|c| holds(&r, c) == plain[c as usize]));
            assert!(r.windows(2).all(|w| w[0].1 + 1 < w[1].0));
        }
    }

    #[test]
    fn the_dark_is_where_the_player_has_not_been() {
        let room = Place::Interior(5);
        let mut e = Explored::default();
        e.look(room, Vec2::new(-2000.0, 1000.0));
        // North up: the player's corner is the picture's top left.
        let d = e.dark(room, Vec2::ZERO, 3000.0, 64);
        let at = |x: usize, y: usize| d[(y * 64 + x) * 4 + 3];
        assert_eq!((d.len(), at(10, 21), at(60, 60), at(10, 60)), (64 * 64 * 4, 0, 255, 255));
        assert!(d.chunks(4).any(|t| t[3] > 0 && t[3] < 255), "soft at its edge");
    }

    /// A long walk through the wasteland stays small in a save.
    #[test]
    fn a_long_walk_is_a_small_save() {
        let mut e = Explored::default();
        for k in 0..4000 {
            let t = k as f32 * 0.02;
            e.look(Place::Exterior(1), Vec2::new(t.sin() * 90_000.0, (t * 1.7).cos() * 90_000.0));
        }
        let bytes: usize = e.lines(|_| "W0001A25F".into()).iter().map(|l| l.len() + 6).sum();
        assert!(bytes < 120_000, "{bytes}");
    }
}
