//! Navigation over the cooked navmeshes (`nvv_cooked::nav`, made by `nvv-navcook` from
//! NVForever's nav graph): the cells around a point (3×3 outside, the whole interior
//! inside) read on workers, the triangle under a point, A* over triangles and the funnel
//! ("simple stupid funnel") to straighten the corridor into waypoints, and the navmesh's
//! height under a point (creatures walk on it, floors of interiors included).
//!
//! NVForever's own `fnv_nav` keeps the whole load order's graph; this keeps a few cells, as
//! the Vita's memory wants.

use glam::{Vec2, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::nav::{exterior_path, interior_path, NavFile, NONE};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

const CELL: f32 = 4096.0;

/// A quick hash for the triangle ids and cell keys (std's SipHash is made against
/// hostile keys and costs on the Vita: A* hashes three maps for each triangle it opens,
/// and a way not found opened 4000 of them, 2026-12-12).
#[derive(Default, Clone, Copy)]
struct Fx(u64);
const FX_K: u64 = 0x517c_c1b7_2722_0a95;
impl std::hash::Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(FX_K);
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.0 = (self.0.rotate_left(5) ^ n as u64).wrapping_mul(FX_K);
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = (self.0.rotate_left(5) ^ n as u64).wrapping_mul(FX_K);
    }
    fn write_i32(&mut self, n: i32) {
        self.write_u32(n as u32);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(FX_K);
    }
    fn write_isize(&mut self, n: isize) {
        self.write_u64(n as u64);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}
type FxBuild = std::hash::BuildHasherDefault<Fx>;
type FxMap<K, V> = HashMap<K, V, FxBuild>;
type FxSet<K> = HashSet<K, FxBuild>;
const BUCKET: f32 = 512.0;
/// Most triangles A* opens before giving up.
const MAX_OPEN: usize = 4000;
/// A point is on a triangle whose plane is within this below or above it.
const BELOW: f32 = 160.0;
const ABOVE: f32 = 80.0;
/// How far off the mesh a start or a goal may stand ([`NavWorld::path_for`]).
const OFF_MESH: f32 = 300.0;
/// How many corners ahead a way is straightened.
const SHORTCUT: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Ext(u32, i32, i32),
    Int(u32),
}

struct Tri {
    id: u32,
    p: [Vec3; 3],
    next: [u32; 3],
    centre: Vec3,
    /// Its corners that stand on the mesh's outline (a wall, a fence, a rock, a ledge).
    outline: [bool; 3],
}

/// A cell's triangles and a bucket grid over them for point lookups.
pub struct NavCell {
    tris: Vec<Tri>,
    origin: Vec2,
    cols: usize,
    rows: usize,
    buckets: Vec<Vec<u32>>,
}

impl NavCell {
    fn build(f: &NavFile) -> NavCell {
        let mut outer = vec![false; f.vertices.len()];
        for t in &f.tris {
            for k in (0..3).filter(|&k| t.next[k] == NONE) {
                outer[t.v[k] as usize] = true;
                outer[t.v[(k + 1) % 3] as usize] = true;
            }
        }
        let tris: Vec<Tri> = f
            .tris
            .iter()
            .map(|t| {
                let p = t.v.map(|v| Vec3::from(f.vertices[v as usize]));
                Tri { id: t.id, p, next: t.next, centre: (p[0] + p[1] + p[2]) / 3.0, outline: t.v.map(|v| outer[v as usize]) }
            })
            .collect();
        let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
        for t in &tris {
            for p in &t.p {
                lo = lo.min(p.truncate());
                hi = hi.max(p.truncate());
            }
        }
        if tris.is_empty() {
            lo = Vec2::ZERO;
            hi = Vec2::ZERO;
        }
        let cols = (((hi.x - lo.x) / BUCKET).ceil() as usize).clamp(1, 256);
        let rows = (((hi.y - lo.y) / BUCKET).ceil() as usize).clamp(1, 256);
        let mut buckets = vec![Vec::new(); cols * rows];
        for (i, t) in tris.iter().enumerate() {
            let (a, b) = (t.p.iter().fold(Vec2::splat(f32::MAX), |m, p| m.min(p.truncate())), t.p.iter().fold(Vec2::splat(f32::MIN), |m, p| m.max(p.truncate())));
            let c0 = (((a.x - lo.x) / BUCKET) as usize).min(cols - 1);
            let c1 = (((b.x - lo.x) / BUCKET) as usize).min(cols - 1);
            let r0 = (((a.y - lo.y) / BUCKET) as usize).min(rows - 1);
            let r1 = (((b.y - lo.y) / BUCKET) as usize).min(rows - 1);
            for r in r0..=r1 {
                for c in c0..=c1 {
                    buckets[r * cols + c].push(i as u32);
                }
            }
        }
        NavCell { tris, origin: lo, cols, rows, buckets }
    }

    /// The buckets (columns c0..=c1, rows r0..=r1) a square of half-side `r` around `p`
    /// overlaps; None when it misses the cell.
    fn bucket_range(&self, p: Vec2, r: f32) -> Option<(usize, usize, usize, usize)> {
        let (lo, hi) = (p - Vec2::splat(r) - self.origin, p + Vec2::splat(r) - self.origin);
        let size = Vec2::new(self.cols as f32, self.rows as f32) * BUCKET;
        if hi.x < 0.0 || hi.y < 0.0 || lo.x > size.x || lo.y > size.y {
            return None;
        }
        let c0 = ((lo.x.max(0.0) / BUCKET) as usize).min(self.cols - 1);
        let c1 = ((hi.x.max(0.0) / BUCKET) as usize).min(self.cols - 1);
        let r0 = ((lo.y.max(0.0) / BUCKET) as usize).min(self.rows - 1);
        let r1 = ((hi.y.max(0.0) / BUCKET) as usize).min(self.rows - 1);
        Some((c0, c1, r0, r1))
    }

    fn bucket(&self, p: Vec2) -> Option<&[u32]> {
        let d = p - self.origin;
        if d.x < 0.0 || d.y < 0.0 {
            return None;
        }
        let (c, r) = ((d.x / BUCKET) as usize, (d.y / BUCKET) as usize);
        (c < self.cols && r < self.rows).then(|| self.buckets[r * self.cols + c].as_slice())
    }
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// Where along a-b (0 to 1) it crosses c-d.
fn crossing(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> Option<f32> {
    let (r, q, w) = (b - a, d - c, c - a);
    let den = cross(r, q);
    if den.abs() < 1e-9 {
        return None;
    }
    let (s, u) = (cross(w, q) / den, cross(w, r) / den);
    const E: f32 = 1e-4;
    ((-E..=1.0 + E).contains(&s) && (-E..=1.0 + E).contains(&u)).then_some(s)
}

/// The distance between the segments a-b and c-d.
fn apart(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> f32 {
    if crossing(a, b, c, d).is_some() {
        return 0.0;
    }
    let to = |p: Vec2, s: Vec2, e: Vec2| {
        let v = e - s;
        p.distance(s + v * ((p - s).dot(v) / v.length_squared().max(1e-9)).clamp(0.0, 1.0))
    };
    to(a, c, d).min(to(b, c, d)).min(to(c, a, b)).min(to(d, a, b))
}

/// Height of the triangle's plane at `p` (x, y).
fn plane_z(t: &[Vec3; 3], p: Vec2) -> f32 {
    let n = (t[1] - t[0]).cross(t[2] - t[0]);
    if n.z.abs() < 1e-6 {
        return t[0].z.max(t[1].z).max(t[2].z);
    }
    t[0].z - (n.x * (p.x - t[0].x) + n.y * (p.y - t[0].y)) / n.z
}

fn inside(t: &[Vec3; 3], p: Vec2) -> bool {
    let (a, b, c) = (t[0].truncate(), t[1].truncate(), t[2].truncate());
    let (d1, d2, d3) = (cross(b - a, p - a), cross(c - b, p - b), cross(a - c, p - c));
    let neg = d1 < -1e-3 || d2 < -1e-3 || d3 < -1e-3;
    let pos = d1 > 1e-3 || d2 > 1e-3 || d3 > 1e-3;
    !(neg && pos)
}

type Loaded = (Key, Option<NavCell>);

pub struct NavWorld {
    dir: PathBuf,
    cells: FxMap<Key, NavCell>,
    /// Triangle id → (cell, index in it).
    index: FxMap<u32, (Key, u32)>,
    pending: FxSet<Key>,
    missing: FxSet<Key>,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
    /// Read on the calling thread (tests, the PC examples).
    pub sync: bool,
}

/// What A* found: waypoints from the start to the goal (the start left out).
pub type Waypoints = Vec<Vec3>;

impl NavWorld {
    pub fn new(dir: &Path) -> NavWorld {
        let (tx, rx) = channel();
        NavWorld { dir: dir.to_path_buf(), cells: FxMap::default(), index: FxMap::default(), pending: FxSet::default(), missing: FxSet::default(), tx, rx, sync: false }
    }

    /// Whether any navmesh was cooked.
    pub fn available(dir: &Path) -> bool {
        dir.join(nvv_cooked::nav::NAV_DIR).is_dir()
    }

    pub fn triangle_count(&self) -> usize {
        self.cells.values().map(|c| c.tris.len()).sum()
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    /// The centre of every triangle loaded (the PC's benches).
    pub fn centres(&self) -> Vec<Vec3> {
        self.cells.values().flat_map(|c| c.tris.iter().map(|t| t.centre)).collect()
    }

    fn read(dir: &Path, key: Key) -> Option<NavCell> {
        let rel = match key {
            Key::Ext(w, x, y) => exterior_path(w, x, y),
            Key::Int(c) => interior_path(c),
        };
        let bytes = std::fs::read(dir.join(rel)).ok()?;
        NavFile::from_bytes(&bytes).ok().map(|f| NavCell::build(&f))
    }

    fn insert(&mut self, key: Key, cell: Option<NavCell>) {
        self.pending.remove(&key);
        match cell {
            Some(c) => {
                for (i, t) in c.tris.iter().enumerate() {
                    self.index.insert(t.id, (key, i as u32));
                }
                self.cells.insert(key, c);
            }
            None => {
                self.missing.insert(key);
            }
        }
    }

    /// Keeps the cells around `pos` in `place` (3×3 outside, the interior inside) and frees
    /// the others; new ones are read with `spawn` (or here when `sync`).
    pub fn update(&mut self, place: Place, pos: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        while let Ok((k, c)) = self.rx.try_recv() {
            self.insert(k, c);
        }
        let want: Vec<Key> = match place {
            Place::Interior(c) => vec![Key::Int(c)],
            Place::Exterior(w) => {
                let (gx, gy) = ((pos.x / CELL).floor() as i32, (pos.y / CELL).floor() as i32);
                (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| Key::Ext(w, gx + dx, gy + dy))).collect()
            }
        };
        let gone: Vec<Key> = self.cells.keys().copied().filter(|k| !want.contains(k)).collect();
        for k in gone {
            if let Some(c) = self.cells.remove(&k) {
                for t in &c.tris {
                    self.index.remove(&t.id);
                }
            }
        }
        self.missing.retain(|k| want.contains(k));
        for k in want {
            if self.cells.contains_key(&k) || self.pending.contains(&k) || self.missing.contains(&k) {
                continue;
            }
            if self.sync {
                let c = Self::read(&self.dir, k);
                self.insert(k, c);
            } else {
                self.pending.insert(k);
                let (dir, tx) = (self.dir.clone(), self.tx.clone());
                spawn(Box::new(move || {
                    let _ = tx.send((k, Self::read(&dir, k)));
                }));
            }
        }
    }

    fn tri(&self, id: u32) -> Option<&Tri> {
        let (k, i) = self.index.get(&id)?;
        self.cells.get(k).map(|c| &c.tris[*i as usize])
    }

    /// The triangle under `pos` (its plane within a step below or above), the nearest in
    /// height when several are.
    pub fn tri_at(&self, pos: Vec3) -> Option<u32> {
        let p = pos.truncate();
        let mut best: Option<(u32, f32)> = None;
        for c in self.cells.values() {
            let Some(list) = c.bucket(p) else { continue };
            for &i in list {
                let t = &c.tris[i as usize];
                if !inside(&t.p, p) {
                    continue;
                }
                let dz = plane_z(&t.p, p) - pos.z;
                if dz > ABOVE || dz < -BELOW {
                    continue;
                }
                if best.is_none_or(|(_, b)| dz.abs() < b) {
                    best = Some((t.id, dz.abs()));
                }
            }
        }
        best.map(|b| b.0)
    }

    /// The triangle nearest `pos` within `radius` (by its centre), for a goal off the mesh.
    /// Only the buckets within `radius` are looked through: it went through every
    /// triangle of the 3 x 3 cells (17,643 by Raven Rock) for each goal off the mesh.
    pub fn nearest(&self, pos: Vec3, radius: f32) -> Option<u32> {
        let mut best: Option<(u32, f32)> = None;
        for c in self.cells.values() {
            let Some((c0, c1, r0, r1)) = c.bucket_range(pos.truncate(), radius) else { continue };
            for r in r0..=r1 {
                for col in c0..=c1 {
                    for &i in &c.buckets[r * c.cols + col] {
                        let t = &c.tris[i as usize];
                        let d = t.centre.distance(pos);
                        if d < radius && best.is_none_or(|(_, b)| d < b) {
                            best = Some((t.id, d));
                        }
                    }
                }
            }
        }
        best.map(|b| b.0)
    }

    /// The spot on the mesh nearest `pos` within `radius` seen from above, just inside its
    /// edge, and its triangle: for a start or a goal that stands off it.
    fn nearest_point(&self, pos: Vec3, radius: f32) -> Option<(u32, Vec3)> {
        let p = pos.truncate();
        let mut best: Option<(f32, u32, Vec3)> = None;
        for c in self.cells.values() {
            let Some((c0, c1, r0, r1)) = c.bucket_range(p, radius) else { continue };
            for r in r0..=r1 {
                for col in c0..=c1 {
                    for &i in &c.buckets[r * c.cols + col] {
                        let t = &c.tris[i as usize];
                        // Along its edges (the inside was asked for by `tri_at`).
                        for k in 0..3 {
                            let (a, b) = (t.p[k], t.p[(k + 1) % 3]);
                            let ab = (b - a).truncate();
                            let s = ((p - a.truncate()).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
                            let q = a.lerp(b, s);
                            let d = q.truncate().distance(p);
                            if d < radius && q.z - pos.z < ABOVE && q.z - pos.z > -BELOW && best.is_none_or(|(b, ..)| d < b) {
                                let into = (t.centre - q).clamp_length_max(2.0);
                                best = Some((d, t.id, q + into));
                            }
                        }
                    }
                }
            }
        }
        best.map(|(_, t, q)| (t, q))
    }

    /// Whether one can walk straight from `a` to `b` over the mesh.
    pub fn walkable(&self, a: Vec3, b: Vec3) -> bool {
        self.straight(a, b, 0.0)
    }

    /// [`NavWorld::walkable`] with `clear` units to every outline edge of the triangles the
    /// line crosses and of their neighbours (after NVForever's `NavGraph::walkable_line`).
    fn straight(&self, a: Vec3, b: Vec3, clear: f32) -> bool {
        let (Some(mut cur), Some(end)) = (self.tri_at(a), self.tri_at(b)) else { return false };
        let (from, to) = (a.truncate(), b.truncate());
        let mut prev = NONE;
        for _ in 0..256 {
            let Some(t) = self.tri(cur) else { return false };
            if clear > 0.0 {
                let near = |t: &Tri| (0..3).any(|k| t.next[k] == NONE && apart(from, to, t.p[k].truncate(), t.p[(k + 1) % 3].truncate()) < clear);
                if near(t) || t.next.iter().filter(|&&n| n != NONE).filter_map(|&n| self.tri(n)).any(near) {
                    return false;
                }
            }
            if cur == end || inside(&t.p, to) {
                // The surface it came along, not one above or below it.
                return cur == end || (plane_z(&t.p, to) - b.z).abs() < ABOVE;
            }
            let out = (0..3)
                .filter(|&k| t.next[k] == NONE || t.next[k] != prev)
                .filter_map(|k| crossing(from, to, t.p[k].truncate(), t.p[(k + 1) % 3].truncate()).map(|s| (s, k)))
                .max_by(|x, y| x.0.total_cmp(&y.0));
            let Some((_, k)) = out else { return false };
            if t.next[k] == NONE {
                return false;
            }
            prev = cur;
            cur = t.next[k];
        }
        false
    }

    /// The navmesh's height under `pos`, if a triangle is there.
    pub fn height_at(&self, pos: Vec3) -> Option<f32> {
        let t = self.tri(self.tri_at(pos)?)?;
        Some(plane_z(&t.p, pos.truncate()))
    }

    /// A path from `from` to `to` over the loaded navmesh: waypoints (the start left out,
    /// the goal last). None when either end is off the mesh or no way joins them.
    pub fn path(&self, from: Vec3, to: Vec3) -> Option<Waypoints> {
        let start = self.tri_at(from)?;
        let goal = self.tri_at(to).or_else(|| self.nearest(to, 300.0))?;
        let (corridor, true) = self.astar(start, goal, to)? else { return None };
        let goal_pos = if self.tri_at(to) == Some(goal) { to } else { self.tri(goal)?.centre };
        Some(self.funnel(&corridor, from, goal_pos, 0.0))
    }

    /// [`NavWorld::path`] for a body `radius` wide to each side: its corners stand that far
    /// off the walls where there is room. From and to the nearest spots on the mesh when an
    /// end stands off it; as near as it gets (false) when no way leads all the way.
    pub fn path_for(&self, from: Vec3, to: Vec3, radius: f32) -> Option<(Waypoints, bool)> {
        let on = |p: Vec3| self.tri_at(p).map(|t| (t, p)).or_else(|| self.nearest_point(p, OFF_MESH));
        let ((start, first), (goal, last)) = (on(from)?, on(to)?);
        let (corridor, whole) = self.astar(start, goal, last)?;
        let end = if whole { last } else { self.tri(*corridor.last()?)?.centre };
        let mut way = self.funnel(&corridor, first, end, radius);
        // What the corridor bent is straightened where there is room to: as far ahead of the
        // start as it goes, the rest when it is planned again.
        let far = (1..way.len().min(SHORTCUT)).rev().find(|&j| self.straight(first, way[j], radius * 0.75));
        if let Some(j) = far {
            way.drain(..j);
        }
        if first != from {
            way.insert(0, first);
        }
        Some((way, whole))
    }

    /// A* over triangles (cost and estimate: distances between centres): the triangles from
    /// `start` to `goal` and true, or to the one nearest it that was come to and false.
    fn astar(&self, start: u32, goal: u32, to: Vec3) -> Option<(Vec<u32>, bool)> {
        #[derive(PartialEq)]
        struct Open(f32, u32);
        impl Eq for Open {}
        impl PartialOrd for Open {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Open {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        let mut open = BinaryHeap::new();
        let mut came: FxMap<u32, u32> = FxMap::with_capacity_and_hasher(512, FxBuild::default());
        let mut cost: FxMap<u32, f32> = FxMap::with_capacity_and_hasher(512, FxBuild::default());
        cost.insert(start, 0.0);
        open.push(Open(0.0, start));
        let mut opened = 0;
        let trace = |came: &FxMap<u32, u32>, end: u32| {
            let mut out = vec![end];
            let mut c = end;
            while let Some(&p) = came.get(&c) {
                out.push(p);
                c = p;
            }
            out.reverse();
            out
        };
        let mut nearest = (self.tri(start)?.centre.distance(to), start);
        while let Some(Open(_, cur)) = open.pop() {
            if cur == goal {
                return Some((trace(&came, goal), true));
            }
            opened += 1;
            if opened > MAX_OPEN {
                break;
            }
            let Some(t) = self.tri(cur) else { continue };
            let left = t.centre.distance(to);
            if left < nearest.0 {
                nearest = (left, cur);
            }
            let g = cost[&cur];
            for &n in &t.next {
                if n == NONE {
                    continue;
                }
                let Some(nt) = self.tri(n) else { continue };
                let ng = g + t.centre.distance(nt.centre);
                if cost.get(&n).is_none_or(|&c| ng < c) {
                    cost.insert(n, ng);
                    came.insert(n, cur);
                    open.push(Open(ng + nt.centre.distance(to), n));
                }
            }
        }
        Some((trace(&came, nearest.1), false))
    }

    /// The shared edge of `a` and `b` as (left, right) for one walking from `a` into `b`; an
    /// end on the outline is moved in by `radius`, at most to 45% of the edge (after
    /// NVForever's `NavGraph::shrunk_portal`).
    fn portal(&self, a: u32, b: u32, radius: f32) -> Option<(Vec3, Vec3)> {
        let ta = self.tri(a)?;
        let k = ta.next.iter().position(|&n| n == b)?;
        let (mut u, mut v) = (ta.p[k], ta.p[(k + 1) % 3]);
        let long = u.distance(v);
        if radius > 0.0 && long > 1e-3 {
            let s = (radius / long).min(0.45);
            let (u0, v0) = (u, v);
            if ta.outline[k] {
                u = u0.lerp(v0, s);
            }
            if ta.outline[(k + 1) % 3] {
                v = v0.lerp(u0, s);
            }
        }
        let tb = self.tri(b)?;
        let d = (tb.centre - ta.centre).truncate();
        // Left of the way: positive cross product (x east, y north).
        Some(if cross(d, (u - ta.centre).truncate()) >= cross(d, (v - ta.centre).truncate()) { (u, v) } else { (v, u) })
    }

    /// Straightens a corridor of triangles into waypoints (the simple stupid funnel).
    fn funnel(&self, corridor: &[u32], from: Vec3, to: Vec3, radius: f32) -> Waypoints {
        let mut portals: Vec<(Vec3, Vec3)> = vec![(from, from)];
        for w in corridor.windows(2) {
            if let Some(p) = self.portal(w[0], w[1], radius) {
                portals.push(p);
            }
        }
        portals.push((to, to));
        // area > 0: c is left of a→b.
        let area = |a: Vec3, b: Vec3, c: Vec3| cross((b - a).truncate(), (c - a).truncate());
        let mut out = Vec::new();
        let (mut apex, mut left, mut right) = (from, from, from);
        let (mut left_i, mut right_i) = (0usize, 0usize);
        let mut i = 1;
        while i < portals.len() {
            let (l, r) = portals[i];
            // Tighten the right side.
            if area(apex, right, r) >= 0.0 {
                if apex.truncate() == right.truncate() || area(apex, left, r) < 0.0 {
                    right = r;
                    right_i = i;
                } else {
                    // The right crossed the left: the left is a corner.
                    out.push(left);
                    apex = left;
                    right = apex;
                    right_i = left_i;
                    i = left_i + 1;
                    continue;
                }
            }
            // Tighten the left side.
            if area(apex, left, l) <= 0.0 {
                if apex.truncate() == left.truncate() || area(apex, right, l) > 0.0 {
                    left = l;
                    left_i = i;
                } else {
                    out.push(right);
                    apex = right;
                    left = apex;
                    left_i = right_i;
                    i = right_i + 1;
                    continue;
                }
            }
            i += 1;
        }
        if out.last().is_none_or(|p| p.truncate() != to.truncate()) {
            out.push(to);
        }
        // Corners at the navmesh's height there.
        out.iter().map(|p| Vec3::new(p.x, p.y, self.height_at(*p + Vec3::Z * 20.0).unwrap_or(p.z))).collect()
    }

    /// Builds a world from navmesh files already in memory (tests).
    #[cfg(test)]
    fn from_files(files: Vec<NavFile>) -> NavWorld {
        let mut w = NavWorld::new(Path::new("."));
        for (k, f) in files.iter().enumerate() {
            w.insert(Key::Int(k as u32), Some(NavCell::build(f)));
        }
        w
    }
}

#[cfg(test)]
pub(crate) fn ell_world() -> NavWorld {
    NavWorld::from_files(vec![tests::ell()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_cooked::nav::NavTri;

    /// An L of 100-unit squares (two triangles each): up the x = 0 column from y 0 to 400,
    /// then east along y 300..400 to x 400. Triangle ids are their order.
    pub(super) fn ell() -> NavFile {
        let squares: Vec<(f32, f32)> = vec![(0.0, 0.0), (0.0, 100.0), (0.0, 200.0), (0.0, 300.0), (100.0, 300.0), (200.0, 300.0), (300.0, 300.0)];
        let mut f = NavFile::default();
        let mut vid: HashMap<(i32, i32), u16> = HashMap::new();
        let mut v = |f: &mut NavFile, x: f32, y: f32| -> u16 {
            *vid.entry((x as i32, y as i32)).or_insert_with(|| {
                f.vertices.push([x, y, 10.0]);
                (f.vertices.len() - 1) as u16
            })
        };
        for &(x, y) in &squares {
            let (a, b, c, d) = (v(&mut f, x, y), v(&mut f, x + 100.0, y), v(&mut f, x + 100.0, y + 100.0), v(&mut f, x, y + 100.0));
            let n = f.tris.len() as u32;
            f.tris.push(NavTri { id: n, v: [a, b, c], next: [NONE; 3], flags: 0 });
            f.tris.push(NavTri { id: n + 1, v: [a, c, d], next: [NONE; 3], flags: 0 });
        }
        // Join triangles that share an edge.
        let edges: Vec<[(u16, u16); 3]> = f.tris.iter().map(|t| [(t.v[0], t.v[1]), (t.v[1], t.v[2]), (t.v[2], t.v[0])]).collect();
        for i in 0..f.tris.len() {
            for k in 0..3 {
                let (a, b) = edges[i][k];
                for (j, e) in edges.iter().enumerate() {
                    if j != i && e.iter().any(|&(c, d)| (c == a && d == b) || (c == b && d == a)) {
                        f.tris[i].next[k] = j as u32;
                    }
                }
            }
        }
        f
    }

    #[test]
    fn a_body_keeps_off_the_corner() {
        let w = NavWorld::from_files(vec![ell()]);
        let (from, to) = (Vec3::new(50.0, 20.0, 10.0), Vec3::new(380.0, 350.0, 10.0));
        let (p, whole) = w.path_for(from, to, 20.0).expect("a path");
        assert!(whole);
        assert!(p.iter().all(|c| c.truncate().distance(Vec2::new(100.0, 300.0)) > 13.0), "{p:?}");
        assert!(p.last().unwrap().distance(to) < 1e-3);
        // From beside the floor: onto it first. To a place no way leads to: as near as it gets.
        let (p, _) = w.path_for(Vec3::new(160.0, 100.0, 10.0), to, 20.0).expect("a path");
        assert!(p[0].truncate().distance(Vec2::new(99.0, 100.0)) < 4.0, "{p:?}");
        assert!(w.walkable(from, Vec3::new(60.0, 380.0, 10.0)) && !w.walkable(from, to));
    }

    #[test]
    fn no_way_there_ends_as_near_as_it_gets() {
        // The L with its last square cut off.
        let mut f = ell();
        for t in &mut f.tris {
            for n in &mut t.next {
                if matches!(*n, 12 | 13) && t.id < 12 {
                    *n = NONE;
                }
            }
        }
        for t in f.tris.iter_mut().filter(|t| t.id >= 12) {
            for n in &mut t.next {
                if *n < 12 {
                    *n = NONE;
                }
            }
        }
        let w = NavWorld::from_files(vec![f]);
        let (p, whole) = w.path_for(Vec3::new(50.0, 20.0, 10.0), Vec3::new(380.0, 350.0, 10.0), 20.0).expect("a path");
        assert!(!whole);
        assert!(p.last().unwrap().x > 200.0, "{p:?}");
    }

    #[test]
    fn finds_the_triangle_and_height() {
        let w = NavWorld::from_files(vec![ell()]);
        assert!(w.tri_at(Vec3::new(50.0, 50.0, 10.0)).is_some());
        assert_eq!(w.tri_at(Vec3::new(250.0, 50.0, 10.0)), None, "outside the L");
        assert_eq!(w.tri_at(Vec3::new(50.0, 50.0, 500.0)), None, "far above");
        assert!((w.height_at(Vec3::new(50.0, 350.0, 30.0)).unwrap() - 10.0).abs() < 1e-3);
    }

    #[test]
    fn the_path_turns_at_the_inner_corner() {
        let w = NavWorld::from_files(vec![ell()]);
        let p = w.path(Vec3::new(50.0, 20.0, 10.0), Vec3::new(380.0, 350.0, 10.0)).expect("a path");
        // One corner, the L's inner corner (100, 300), then the goal.
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].truncate().distance(Vec2::new(100.0, 300.0)) < 1e-3, "{p:?}");
        assert!(p[1].truncate().distance(Vec2::new(380.0, 350.0)) < 1e-3);
    }

    #[test]
    fn straight_where_it_can() {
        let w = NavWorld::from_files(vec![ell()]);
        let p = w.path(Vec3::new(50.0, 20.0, 10.0), Vec3::new(60.0, 380.0, 10.0)).expect("a path");
        assert_eq!(p.len(), 1, "{p:?}");
    }

    #[test]
    fn no_path_off_the_mesh() {
        let w = NavWorld::from_files(vec![ell()]);
        assert!(w.path(Vec3::new(250.0, 50.0, 10.0), Vec3::new(50.0, 50.0, 10.0)).is_none());
    }
}
