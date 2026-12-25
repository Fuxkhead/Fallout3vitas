//! The player on foot: collision meshes of the cooked cells and interiors
//! (`nvv_cooked::collision`), streamed around the player, and a character made of three
//! spheres stacked into a capsule that walks, falls, jumps and slides along what it touches.
//! The landscape comes in as a height function (the cooked cells' heights). Pure Rust: runs
//! the same on the Vita and on the PC.

use glam::{Vec2, Vec3};
use nvv_cooked::collision::CollisionFile;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Side of the buckets triangles are sorted into.
const BUCKET: f32 = 256.0;
/// The length of the pieces a long segment is looked through in (`first_of`).
const PIECE: f32 = 512.0;

pub struct Mesh {
    tris: Vec<[Vec3; 3]>,
    /// Triangles from this index on are see-through (`CollisionFile::see_through`).
    solid: u32,
    buckets: HashMap<(i32, i32), Vec<u32>>,
    /// The lowest and highest bucket this mesh has anything in, so a query box nowhere near
    /// it is turned away before the grid is touched at all. `gather_for` walks every loaded
    /// cell and every toggled piece once per 256-unit step of a ray, so in the Capital
    /// Wasteland (113 toggled pieces) one 4,096-unit sight ray made some two thousand of
    /// these calls and cost 6-8 ms; in Megaton (3 pieces) the same ray cost 0.6 ms
    /// (device log 2026-12-19).
    blo: (i32, i32),
    bhi: (i32, i32),
}

impl Mesh {
    pub fn from_file(f: &CollisionFile) -> Mesh {
        let o = Vec3::from(f.origin);
        let tris: Vec<[Vec3; 3]> = f.triangles.iter().map(|t| t.map(|p| Vec3::from(p) + o)).collect();
        Self::from_tris(tris, f.see_through)
    }

    /// A cooked collision file's bytes straight into a mesh: its triangles are made once,
    /// not first as the file's and then again as the mesh's (a Capital Wasteland cell with
    /// its canyon rocks holds 100,000 and more, 3.6 MiB a copy; the heap ran out beside
    /// Vault 101 on 2026-12-06).
    pub fn from_bytes(bytes: &[u8]) -> Option<Mesh> {
        let raw = nvv_cooked::unpack(bytes).ok()?;
        let v2 = raw.len() >= 24 && &raw[..4] == b"NVX2";
        if !v2 && (raw.len() < 20 || &raw[..4] != b"NVX1") {
            return None;
        }
        let f = |o: usize| f32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let u = |o: usize| u32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let o = Vec3::new(f(4), f(8), f(12));
        let n = u(16) as usize;
        let (see_through, start) = if v2 { (u(20), 24) } else { (0, 20) };
        if raw.len() < start + n * 36 || see_through as usize > n {
            return None;
        }
        let v = |at: usize| Vec3::new(f(at), f(at + 4), f(at + 8)) + o;
        let tris: Vec<[Vec3; 3]> = (0..n).map(|i| {
            let at = start + i * 36;
            [v(at), v(at + 12), v(at + 24)]
        }).collect();
        drop(raw);
        Some(Self::from_tris(tris, see_through))
    }

    fn from_tris(tris: Vec<[Vec3; 3]>, see_through: u32) -> Mesh {
        let mut buckets: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, t) in tris.iter().enumerate() {
            let lo = t[0].min(t[1]).min(t[2]);
            let hi = t[0].max(t[1]).max(t[2]);
            let (x0, y0) = ((lo.x / BUCKET).floor() as i32, (lo.y / BUCKET).floor() as i32);
            let (x1, y1) = ((hi.x / BUCKET).floor() as i32, (hi.y / BUCKET).floor() as i32);
            if (x1 - x0) * (y1 - y0) > 4096 {
                continue; // a degenerate giant
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    buckets.entry((x, y)).or_default().push(i as u32);
                }
            }
        }
        // The buckets' lists at their size (each grew by doubling).
        for b in buckets.values_mut() {
            b.shrink_to_fit();
        }
        buckets.shrink_to_fit();
        let solid = tris.len().saturating_sub(see_through as usize) as u32;
        let blo = buckets.keys().fold((i32::MAX, i32::MAX), |a, k| (a.0.min(k.0), a.1.min(k.1)));
        let bhi = buckets.keys().fold((i32::MIN, i32::MIN), |a, k| (a.0.max(k.0), a.1.max(k.1)));
        Mesh { tris, solid, buckets, blo, bhi }
    }

    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    /// Triangles whose buckets overlap the box (each at most once); for `sight`, not the
    /// see-through ones.
    fn near(&self, lo: Vec3, hi: Vec3, sight: bool, out: &mut Vec<[Vec3; 3]>, seen: &mut HashSet<u32>) {
        let (x0, y0) = ((lo.x / BUCKET).floor() as i32, (lo.y / BUCKET).floor() as i32);
        let (x1, y1) = ((hi.x / BUCKET).floor() as i32, (hi.y / BUCKET).floor() as i32);
        // Nothing of this mesh is in the box: away before the grid or `seen` are touched.
        if x1 < self.blo.0 || x0 > self.bhi.0 || y1 < self.blo.1 || y0 > self.bhi.1 {
            return;
        }
        // Clearing costs what the set can hold, not what it holds, and one wide query grows
        // it for every call after: cleared only when it has something in it.
        if !seen.is_empty() {
            seen.clear();
        }
        for x in x0..=x1 {
            for y in y0..=y1 {
                let Some(b) = self.buckets.get(&(x, y)) else { continue };
                for &i in b {
                    if !(sight && i >= self.solid) && seen.insert(i) {
                        let t = self.tris[i as usize];
                        let tlo = t[0].min(t[1]).min(t[2]);
                        let thi = t[0].max(t[1]).max(t[2]);
                        if tlo.cmple(hi).all() && thi.cmpge(lo).all() {
                            out.push(t);
                        }
                    }
                }
            }
        }
    }
}

/// Where the player is: outside (collision streamed per cell) or in one interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Exterior(u32),
    Interior(u32),
}

type Load = ((i32, i32), Option<Mesh>, Vec<(u32, bool, Arc<Mesh>)>);

/// Collision meshes around the player.
pub struct CollisionWorld {
    dir: PathBuf,
    space: Space,
    cells: HashMap<(i32, i32), Option<Arc<Mesh>>>,
    /// The references the game may switch on and off, by cell: each its own mesh, which
    /// blocks only while it is not in `off` (`nvv_cooked::collision::ToggledCollision`).
    toggled: HashMap<(i32, i32), Vec<(u32, bool, Arc<Mesh>)>>,
    /// Toggled references the game has disabled now (set by the caller).
    pub off: HashSet<u32>,
    pending: HashSet<(i32, i32)>,
    tx: Sender<(u64, Load)>,
    rx: Receiver<(u64, Load)>,
    /// Bumped on every space change: loads for an old space are dropped.
    epoch: u64,
    scratch: Vec<[Vec3; 3]>,
    seen: HashSet<u32>,
}

impl CollisionWorld {
    pub fn new(dir: &Path, space: Space) -> CollisionWorld {
        let (tx, rx) = channel();
        CollisionWorld { dir: dir.to_path_buf(), space, cells: HashMap::new(), toggled: HashMap::new(), off: HashSet::new(), pending: HashSet::new(), tx, rx, epoch: 0, scratch: Vec::new(), seen: HashSet::new() }
    }

    pub fn space(&self) -> Space {
        self.space
    }

    /// Switches to another space (a door); its collision streams in from `update`.
    pub fn set_space(&mut self, space: Space) {
        if space != self.space {
            self.space = space;
            self.cells.clear();
            self.toggled.clear();
            self.pending.clear();
            self.epoch += 1;
        }
    }

    fn key(&self, p: Vec3) -> (i32, i32) {
        match self.space {
            Space::Exterior(_) => ((p.x / 4096.0).floor() as i32, (p.y / 4096.0).floor() as i32),
            Space::Interior(_) => (0, 0),
        }
    }

    /// Whether the collision where `p` stands is in (or known to be empty).
    pub fn ready(&self, p: Vec3) -> bool {
        self.cells.contains_key(&self.key(p))
    }

    /// Asks for the cells around `p` (3 × 3 outside, the interior inside) and takes in the
    /// ones read since; frees the far ones. `spawn` runs a job on a worker.
    pub fn update(&mut self, p: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        while let Ok((epoch, (g, mesh, toggled))) = self.rx.try_recv() {
            if epoch == self.epoch {
                self.pending.remove(&g);
                self.cells.insert(g, mesh.map(Arc::new));
                if toggled.is_empty() {
                    self.toggled.remove(&g);
                } else {
                    self.toggled.insert(g, toggled);
                }
            }
        }
        let c = self.key(p);
        let reach = if matches!(self.space, Space::Exterior(_)) { 1 } else { 0 };
        self.cells.retain(|g, _| (g.0 - c.0).abs() <= reach + 1 && (g.1 - c.1).abs() <= reach + 1);
        let cells = &self.cells;
        self.toggled.retain(|g, _| cells.contains_key(g));
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let g = (c.0 + dx, c.1 + dy);
                if self.cells.contains_key(&g) || self.pending.contains(&g) {
                    continue;
                }
                self.pending.insert(g);
                let path = match self.space {
                    Space::Exterior(w) => nvv_cooked::collision::cell_path(&self.dir, w, g),
                    Space::Interior(cell) => nvv_cooked::collision::interior_path(&self.dir, cell),
                };
                let (tx, epoch) = (self.tx.clone(), self.epoch);
                spawn(Box::new(move || {
                    let mesh = std::fs::read(&path).ok().and_then(|b| Mesh::from_bytes(&b));
                    let toggled = std::fs::read(nvv_cooked::collision::toggled_path(&path))
                        .ok()
                        .and_then(|b| nvv_cooked::collision::ToggledCollision::from_bytes(&b))
                        .map(|t| {
                            t.refs
                                .into_iter()
                                .map(|(r, off, tris)| (r, off, Arc::new(Mesh::from_tris(tris.into_iter().map(|t| t.map(Vec3::from)).collect(), 0))))
                                .collect()
                        })
                        .unwrap_or_default();
                    let _ = tx.send((epoch, (g, mesh, toggled)));
                }));
            }
        }
    }

    /// The toggled references loaded, with whether each is placed disabled: the caller
    /// keeps [`Self::off`] to the game's state of them.
    pub fn toggled_refs(&self) -> Vec<(u32, bool)> {
        self.toggled.values().flatten().map(|(r, d, _)| (*r, *d)).collect()
    }

    /// Triangles loaded, for the log.
    pub fn triangle_count(&self) -> usize {
        self.cells.values().flatten().map(|m| m.triangle_count()).sum()
    }

    /// Whether the segment from `a` to `b` crosses no loaded collision triangle (a line of
    /// sight; the landscape is not in the collision and is left to the caller).
    ///
    /// Walked in pieces of a bucket's length, each against the triangles of its own box,
    /// until one is blocked: the box of a whole long diagonal took in most of a town
    /// (Goodsprings: 6 ms a ray at 500 MHz, device log 2026-12-02).
    pub fn segment_clear(&mut self, a: Vec3, b: Vec3) -> bool {
        self.clear_of(a, b, false)
    }

    /// [`Self::segment_clear`] for a shot or a look: through the see-through triangles
    /// (chain-link fences, grating), as Havok's TRANSPARENT_SMALL layer lets them by.
    pub fn sight_clear(&mut self, a: Vec3, b: Vec3) -> bool {
        self.clear_of(a, b, true)
    }

    /// [`Self::segment_first`] for a shot: through the see-through triangles.
    pub fn sight_first(&mut self, a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
        self.first_of(a, b, true)
    }

    /// [`Self::clearance_fraction`] of a sight ray (radius zero): through the see-through
    /// triangles.
    pub fn sight_fraction(&mut self, a: Vec3, b: Vec3, extra: &[[Vec3; 3]]) -> f32 {
        self.fraction_of(a, b, 0.0, extra, true)
    }

    fn clear_of(&mut self, a: Vec3, b: Vec3, sight: bool) -> bool {
        let d = b - a;
        let steps = (d.length() / BUCKET).ceil().max(1.0) as usize;
        let mut blocked = false;
        for k in 0..steps {
            let (p, q) = (a + d * (k as f32 / steps as f32), a + d * ((k + 1) as f32 / steps as f32));
            let tris = self.gather_for(p.min(q) - Vec3::splat(1.0), p.max(q) + Vec3::splat(1.0), sight);
            blocked = tris.iter().any(|t| segment_hits(a, d, t));
            self.scratch = tris;
            if blocked {
                break;
            }
        }
        !blocked
    }

    /// Where the segment from `a` to `b` first crosses a loaded collision triangle: the
    /// fraction of the way (0 to 1) and the triangle's unit normal turned against the
    /// segment (a projectile's bounce, a blast's surface). The landscape is the caller's.
    pub fn segment_first(&mut self, a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
        self.first_of(a, b, false)
    }

    /// Looked through in pieces along the segment, nearest first, stopping at the piece
    /// that holds the first crossing: one box around a long diagonal segment gathered
    /// nearly every triangle loaded (109,000 outside, a 4 MiB list that ran the heap out
    /// on the march to the Purifier, 2026-12-12).
    fn first_of(&mut self, a: Vec3, b: Vec3, sight: bool) -> Option<(f32, Vec3)> {
        let d = b - a;
        let steps = (d.length() / PIECE).ceil().max(1.0) as usize;
        let mut best: Option<(f32, Vec3)> = None;
        for j in 0..steps {
            let (p, q) = (a + d * (j as f32 / steps as f32), a + d * ((j + 1) as f32 / steps as f32));
            let tris = self.gather_for(p.min(q) - Vec3::splat(1.0), p.max(q) + Vec3::splat(1.0), sight);
            for t in &tris {
                if let Some(k) = segment_at(a, d, t) {
                    if best.is_none_or(|x| k < x.0) {
                        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Z);
                        best = Some((k, if n.dot(d) > 0.0 { -n } else { n }));
                    }
                }
            }
            self.scratch = tris;
            if best.is_some_and(|x| x.0 <= (j + 1) as f32 / steps as f32) {
                break;
            }
        }
        best
    }

    /// First obstruction along the centre line or the edges of the camera's clearance.
    /// A radius of zero is a sight ray. Extra solids are the moving objects near the player.
    pub fn clearance_fraction(&mut self, a: Vec3, b: Vec3, radius: f32, extra: &[[Vec3; 3]]) -> f32 {
        self.fraction_of(a, b, radius, extra, false)
    }

    fn fraction_of(&mut self, a: Vec3, b: Vec3, radius: f32, extra: &[[Vec3; 3]], sight: bool) -> f32 {
        // In pieces along the segment, as `first_of`.
        let pad = Vec3::splat(radius.max(1.0));
        let d = b - a;
        let side = d.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = side.cross(d).normalize_or(Vec3::Z);
        let offsets = [Vec3::ZERO, side * radius, -side * radius, up * radius, -up * radius];
        let rays = if radius > 0.0 { &offsets[..] } else { &offsets[..1] };
        let mut first = 1.0f32;
        for t in extra {
            for &offset in rays {
                if let Some(at) = segment_at(a, d + offset, t) {
                    first = first.min(at);
                }
            }
        }
        let steps = (d.length() / PIECE).ceil().max(1.0) as usize;
        for j in 0..steps {
            let (p, q) = (a + d * (j as f32 / steps as f32), a + d * ((j + 1) as f32 / steps as f32));
            let tris = self.gather_for(p.min(q) - pad, p.max(q) + pad, sight);
            for t in &tris {
                for &offset in rays {
                    if let Some(at) = segment_at(a, d + offset, t) {
                        first = first.min(at);
                    }
                }
            }
            self.scratch = tris;
            if first <= (j + 1) as f32 / steps as f32 {
                break;
            }
        }
        first
    }

    /// The loaded collision triangles touching the box `lo`..`hi` (the ground a ragdoll
    /// falls on; the landscape is not among them).
    pub fn triangles_in(&mut self, lo: Vec3, hi: Vec3) -> Vec<[Vec3; 3]> {
        // Handed over whole (it was cloned and the original kept as the scratch: two
        // copies of a box's triangles, the scratch held at its largest for good).
        let mut t = self.gather(lo, hi);
        t.shrink_to_fit();
        t
    }

    fn gather(&mut self, lo: Vec3, hi: Vec3) -> Vec<[Vec3; 3]> {
        self.gather_for(lo, hi, false)
    }

    fn gather_for(&mut self, lo: Vec3, hi: Vec3, sight: bool) -> Vec<[Vec3; 3]> {
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        // A scratch grown large by one big box is let go rather than kept (up to 1 MiB).
        if out.capacity() > 30_000 {
            out = Vec::new();
        }
        for m in self.cells.values().flatten() {
            m.near(lo, hi, sight, &mut out, &mut self.seen);
        }
        for (r, _, m) in self.toggled.values().flatten() {
            if !self.off.contains(r) {
                m.near(lo, hi, sight, &mut out, &mut self.seen);
            }
        }
        out
    }
}

/// Where along the segment `a`..`a + d` (0 to 1) it crosses triangle `t`, if it does
/// (Möller–Trumbore, both faces).
/// Where the segment from `a` along `d` crosses triangle `t`, as a fraction of `d`.
pub fn segment_at(a: Vec3, d: Vec3, t: &[Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv = 1.0 / det;
    let s = a - t[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let k = e2.dot(q) * inv;
    (0.0..=1.0).contains(&k).then_some(k)
}

/// Whether the segment `a`..`a + d` crosses triangle `t` (Möller–Trumbore, both faces).
fn segment_hits(a: Vec3, d: Vec3, t: &[Vec3; 3]) -> bool {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return false;
    }
    let inv = 1.0 / det;
    let s = a - t[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let k = e2.dot(q) * inv;
    (0.0..=1.0).contains(&k)
}

/// The closest point of a triangle to `p` [documented: Ericson, Real-Time Collision
/// Detection, 5.1.5].
fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// The player's body.
#[derive(Clone, Copy, Debug)]
pub struct Character {
    /// Feet.
    pub pos: Vec3,
    pub vel: Vec3,
    pub on_ground: bool,
    pub swimming: bool,
    step_lift: StepLift,
    /// The player's scale (SetScale), for the eye's height; 1 for a grown-up.
    pub scale: f32,
    /// How long it has hung still off the ground (wedged in rubble's steep faces, which
    /// hold it but are no ground to jump from), seconds.
    wedged: f32,
    /// The highest it has been since its feet last left the ground or were held; None while
    /// it stands or swims. The body's own, so one put down elsewhere (a door, fast travel, a
    /// script, a save) starts anew: kept by the game it outlived the move, and a door used
    /// in the air measured the next landing from the other place's height, which killed
    /// [owner 2026-12-25].
    peak: Option<f32>,
    /// Put down where it is and not on the ground since.
    arriving: bool,
}

/// A fall that ended on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landing {
    pub drop: f32,
    /// The first ground after being put down there: no fall of the player's own.
    pub arrived: bool,
}

/// Water depths from NVForever's character controller. The separate wading threshold
/// lets a swimmer put their feet down on a bank without immediately starting to swim again.
const SWIM_DEPTH: f32 = 100.0;
const WADE_DEPTH: f32 = 115.0;
const FLOAT_DEPTH: f32 = 102.5;
const SINK_SPEED: f32 = 12.1;
pub const SWIM_SPEED: f32 = 339.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct SwimInput {
    /// Requested velocity with the view's pitch applied, in world units per second.
    pub velocity: Vec3,
    /// Held jump brings the swimmer to the surface.
    pub ascend: bool,
}

/// The rendered height over a step. Adapted from NVForever's three-stage StepLift.
/// Collision, interaction rays and footstep distances still use the physical position.
#[derive(Clone, Copy, Debug, Default)]
struct StepLift {
    stages: [f32; 3],
    slope_speed: f32,
}

impl StepLift {
    fn update(&mut self, delta: Vec3, grounded: bool, dt: f32) {
        if delta.z.abs() > 48.0 || !grounded {
            *self = Self::default();
            return;
        }
        let horizontal = delta.truncate().length();
        let expected = self.slope_speed * dt;
        for stage in &mut self.stages {
            *stage = (*stage - (delta.z - expected)).clamp(-48.0, 48.0);
        }
        let u = (22.0 * horizontal / dt / 250.0).clamp(10.0, 22.0) * dt;
        let decay = (-u).exp();
        let [a, b, c] = self.stages;
        self.stages = [a * decay, (b + u * a) * decay, (c + u * b + u * u * 0.5 * a) * decay];
        let limit = horizontal * 0.4;
        let sample = delta.z.clamp(expected - limit, expected + limit) / dt;
        let bound = 2.0 * horizontal / dt;
        self.slope_speed = (self.slope_speed + (sample - self.slope_speed) * (dt / 0.2).min(1.0)).clamp(-bound, bound);
    }
}

/// Sizes and speeds (game units, seconds).
pub const RADIUS: f32 = 20.0;
pub const HEIGHT: f32 = 128.0;
pub const EYE: f32 = 118.0;
/// Running forward, game units a second: 344 measured in the game (a level-1 character,
/// Speed Mult 100) [observed by NVForever, engine/nvf-play/src/player.rs `MoveSpeeds`].
pub const RUN_SPEED: f32 = 344.0;
/// Backwards and crouched, shares of the speed: 272.8 and 197.7 against 344 measured in the
/// game [observed by NVForever, player.rs `BACK_SPEED_FRACTION`, `SNEAK_SPEED_FRACTION`].
pub const BACK_FRACTION: f32 = 272.8 / 344.0;
pub const SNEAK_FRACTION: f32 = 197.7 / 344.0;
/// 9.8 m/s² at ~70 game units a metre.
pub const GRAVITY: f32 = 686.0;
/// How long hanging still off the ground counts as standing, for a jump (seconds).
const WEDGED_JUMP: f32 = 0.25;
/// How far above a jump from inside collision may look for room (game units).
const CLIMB_OUT: f32 = 160.0;

/// Take-off speed for a ~64-unit jump.
pub const JUMP_SPEED: f32 = 296.0;
/// Down slopes and steps up to this are followed without leaving the ground.
pub const SNAP: f32 = 24.0;
/// Obstacles up to this high are stepped onto (stairs, porches, kerbs).
pub const STEP_UP: f32 = 30.0;
/// Faces whose normal rises more than this (z) are ground; steeper ones are walls.
const GROUND_NZ: f32 = 0.65;

/// The capsule's spheres, as heights of their centres above the feet.
pub const SPHERES: [f32; 3] = [RADIUS, HEIGHT * 0.5, HEIGHT - RADIUS];

/// The 12 triangles of a box about `centre` whose half sizes lie along `axes` (each axis
/// scaled by its half size): a loose object the player walks against.
pub fn box_triangles(centre: Vec3, axes: [Vec3; 3], out: &mut Vec<[Vec3; 3]>) {
    let corner = |sx: f32, sy: f32, sz: f32| centre + axes[0] * sx + axes[1] * sy + axes[2] * sz;
    // Each face as its four corners, in order round it.
    for k in 0..3 {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        for side in [-1.0f32, 1.0] {
            let mut q = [Vec3::ZERO; 4];
            for (n, (u, w)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].into_iter().enumerate() {
                let mut c = [0.0f32; 3];
                c[k] = side;
                c[a] = u;
                c[b] = w;
                q[n] = corner(c[0], c[1], c[2]);
            }
            out.push([q[0], q[1], q[2]]);
            out.push([q[0], q[2], q[3]]);
        }
    }
}

/// The point of a box (as [`box_triangles`] takes it) nearest `p`.
pub fn box_closest(p: Vec3, centre: Vec3, axes: [Vec3; 3]) -> Vec3 {
    let d = p - centre;
    let mut q = centre;
    for a in axes {
        let len2 = a.length_squared();
        if len2 < 1e-8 {
            continue;
        }
        // Along this axis, in units of its half size, held within the box.
        let t = (d.dot(a) / len2).clamp(-1.0, 1.0);
        q += a * t;
    }
    q
}

/// Pushes the capsule out of the triangles: ground faces lift it (and stop its fall), walls
/// and steep faces push it only sideways or down, taking the velocity into them away.
/// Returns the contacts.
fn resolve(pos: &mut Vec3, tris: &[[Vec3; 3]], vel: &mut Vec3, on_ground: &mut bool) -> u32 {
    let mut contacts = 0;
    for _ in 0..3 {
        let mut pushed = false;
        for z in SPHERES {
            for t in tris {
                let c = *pos + Vec3::new(0.0, 0.0, z);
                let q = closest_on_triangle(c, t[0], t[1], t[2]);
                let d = c - q;
                let dist = d.length();
                if dist >= RADIUS || dist < 1e-4 {
                    continue;
                }
                let n = d / dist;
                contacts += 1;
                pushed = true;
                if n.z > GROUND_NZ {
                    *pos += n * (RADIUS - dist);
                    *on_ground = true;
                    vel.z = vel.z.max(0.0);
                } else {
                    let mut corr = n * (RADIUS - dist);
                    corr.z = corr.z.min(0.0);
                    *pos += corr;
                    let into = vel.dot(n);
                    if into < 0.0 {
                        *vel -= n * into;
                    }
                }
            }
        }
        if !pushed {
            break;
        }
    }
    contacts
}

/// Whether the capsule at `pos` overlaps any triangle.
fn penetrates(pos: Vec3, tris: &[[Vec3; 3]]) -> bool {
    SPHERES.iter().any(|&z| {
        let c = pos + Vec3::new(0.0, 0.0, z);
        tris.iter().any(|t| (c - closest_on_triangle(c, t[0], t[1], t[2])).length_squared() < (RADIUS - 0.5).powi(2))
    })
}

/// Probe a short drop, stopping at the first support the capsule can stand on.
fn support_below(from: Vec3, drop: f32, tris: &[[Vec3; 3]], terrain: &dyn Fn(f32, f32) -> Option<f32>) -> Option<Vec3> {
    let probes = (drop / 6.0).ceil() as u32;
    for k in 1..=probes {
        let mut feet = from - Vec3::Z * (drop * k as f32 / probes as f32);
        let mut grounded = false;
        let mut velocity = Vec3::ZERO;
        resolve(&mut feet, tris, &mut velocity, &mut grounded);
        if let Some(z) = terrain(feet.x, feet.y).filter(|&z| z <= from.z && feet.z <= z) {
            feet.z = z;
            grounded = true;
        }
        if grounded && feet.z <= from.z + 0.5 && !penetrates(feet, tris) {
            return Some(feet);
        }
    }
    None
}

/// What one step did (for the log).
#[derive(Clone, Copy, Debug, Default)]
pub struct StepInfo {
    pub contacts: u32,
    pub triangles: u32,
    /// The step had pushed the capsule into a wall (walls closer than its radius on both
    /// sides, where it was not before) and was undone: from here, to there.
    pub walled: Option<(Vec3, Vec3)>,
}

/// Whether the capsule at `feet` stands inside a wall: `tris` closer than its radius on
/// both sides along x or along y, at its middle. The cooked walls are hollow slabs with no
/// floor inside; a capsule pushed into one falls through (Doc Mitchell's house, 2026-12-02).
fn walled_in(feet: Vec3, tris: &[[Vec3; 3]]) -> bool {
    let c = feet + Vec3::Z * (HEIGHT * 0.5);
    let r = RADIUS + 1.0;
    let shut = |d: Vec3| tris.iter().any(|t| segment_hits(c, d * r, t));
    (shut(Vec3::X) && shut(-Vec3::X)) || (shut(Vec3::Y) && shut(-Vec3::Y))
}

impl Character {
    pub fn new(feet: Vec3) -> Character {
        Character { pos: feet, vel: Vec3::ZERO, on_ground: false, swimming: false, step_lift: StepLift::default(), scale: 1.0, wedged: 0.0, peak: None, arriving: true }
    }

    /// Follows the fall, once a frame after its step: how far it came down when it lands.
    /// Coming down in water ends a fall and is no landing.
    pub fn landing(&mut self) -> Option<Landing> {
        if !self.on_ground && !self.swimming {
            // Held by steep faces it falls from there, not from where it first slipped.
            let held = self.wedged > 0.0;
            self.peak = Some(self.peak.filter(|_| !held).map_or(self.pos.z, |p| p.max(self.pos.z)));
            return None;
        }
        let arrived = std::mem::take(&mut self.arriving);
        let peak = self.peak.take()?;
        (!self.swimming).then_some(Landing { drop: peak - self.pos.z, arrived })
    }

    /// The eye: [`EYE`] above the feet at the player's scale (SetScale: Fallout 3's Vault
    /// 101 makes the player 0.4 as a toddler; the view stood at a grown-up's height).
    pub fn eye(&self) -> Vec3 {
        self.pos + Vec3::new(0.0, 0.0, EYE * self.scale)
    }

    pub fn draw_offset(&self) -> Vec3 {
        Vec3::Z * self.step_lift.stages[2]
    }

    /// Moves for `dt` seconds wanting horizontal velocity `want` (game units a second) and a
    /// jump. `ground(x, y)` gives the landscape's height where it is known. Without the
    /// collision or the ground where it stands loaded, it does not fall.
    pub fn step(&mut self, world: &mut CollisionWorld, ground: &dyn Fn(f32, f32) -> Option<f32>, want: Vec2, jump: bool, dt: f32) -> StepInfo {
        self.step_among(world, &[], ground, want, jump, dt)
    }

    /// [`Character::step`] with `extra` triangles that stand in the way as well (the boxes
    /// of the loose objects near the player: barrels, crates).
    pub fn step_among(&mut self, world: &mut CollisionWorld, extra: &[[Vec3; 3]], ground: &dyn Fn(f32, f32) -> Option<f32>, want: Vec2, jump: bool, dt: f32) -> StepInfo {
        self.step_with_water(world, extra, ground, &|_, _| None, want, jump, SwimInput::default(), dt)
    }

    /// Uses the same collision geometry on land and in water. The water query is independent
    /// of the floor: a flooded cell can contain both deep pools and dry ground.
    #[allow(clippy::too_many_arguments)]
    pub fn step_with_water(
        &mut self, world: &mut CollisionWorld, extra: &[[Vec3; 3]],
        ground: &dyn Fn(f32, f32) -> Option<f32>, water: &dyn Fn(f32, f32) -> Option<f32>,
        want: Vec2, jump: bool, swim: SwimInput, dt: f32,
    ) -> StepInfo {
        let mut info = StepInfo::default();
        if dt <= 0.0 {
            return info;
        }
        let dt = dt.min(0.1);
        let before = self.pos;
        let interior = matches!(world.space, Space::Interior(_));
        let terrain = |x: f32, y: f32| if interior { None } else { ground(x, y) };
        let loaded = world.ready(self.pos) && (interior || terrain(self.pos.x, self.pos.y).is_some());
        if !loaded {
            self.step_lift = StepLift::default();
            self.vel = if self.swimming { Vec3::ZERO } else { want.extend(0.0) };
            self.pos += self.vel * dt;
            return info;
        }
        let surface = water(self.pos.x, self.pos.y);
        let depth = surface.map_or(f32::NEG_INFINITY, |z| z - self.pos.z);
        let swim_here = if self.on_ground { depth >= WADE_DEPTH } else { self.swimming || depth >= SWIM_DEPTH };
        self.swimming = surface.is_some() && swim_here;
        if let Some(surface) = surface.filter(|_| self.swimming) {
            let to_float = surface - FLOAT_DEPTH - self.pos.z;
            self.vel = swim.velocity;
            if swim.ascend {
                self.vel.z = self.vel.z.max(120.0);
            }
            if self.vel.z > 0.0 {
                self.vel.z = self.vel.z.min(to_float.max(0.0) / dt);
            }
            if self.vel.z >= 0.0 && to_float < 0.0 {
                self.vel.z = (to_float / dt).max(-SINK_SPEED);
            }
        } else {
            self.vel.x = want.x;
            self.vel.y = want.y;
            // Wedged still counts as standing: one held in rubble's steep faces jumps too
            // (Taft Tunnel's rubble kept the player where TRIANGLE did nothing, 2026-12-11).
            if (self.on_ground || self.wedged > WEDGED_JUMP) && jump {
                // Inside the rubble's shape (its collision is not its look): the jump
                // takes it up to the first place above where it fits, as a climb out.
                let reach = Vec3::new(RADIUS + 8.0, RADIUS + 8.0, 0.0);
                let tris = world.gather(self.pos - reach - Vec3::Z * 8.0, self.pos + reach + Vec3::Z * (HEIGHT + CLIMB_OUT + 8.0));
                if penetrates(self.pos, &tris) {
                    let free = (1..=(CLIMB_OUT / 8.0) as usize).map(|i| self.pos + Vec3::Z * (i as f32 * 8.0)).find(|p| !penetrates(*p, &tris) && !walled_in(*p, &tris));
                    if let Some(p) = free {
                        self.pos = p;
                    }
                }
                world.scratch = tris;
                self.vel.z = JUMP_SPEED;
                self.on_ground = false;
                self.wedged = 0.0;
            }
            self.vel.z -= GRAVITY * dt;
        }
        let was_on_ground = self.on_ground && !self.swimming;
        let travel = self.vel * dt;
        let steps = ((travel.length() / (RADIUS * 0.5)).ceil() as usize).clamp(1, 16);
        // Triangles around the whole move.
        let lo = self.pos.min(self.pos + travel) - Vec3::new(RADIUS + 8.0, RADIUS + 8.0, SNAP + 8.0);
        let hi = self.pos.max(self.pos + travel) + Vec3::new(RADIUS + 8.0, RADIUS + 8.0, HEIGHT + STEP_UP + 8.0);
        let mut tris = world.gather(lo, hi);
        tris.extend(extra.iter().filter(|t| {
            let (a, b) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
            a.cmple(hi).all() && b.cmpge(lo).all()
        }));
        info.triangles = tris.len() as u32;
        self.on_ground = false;
        let hstep = Vec3::new(travel.x, travel.y, 0.0) / steps as f32;
        let vstep = travel.z / steps as f32;
        for _ in 0..steps {
            // Across: walls and steep faces stop it; a low obstacle is stepped onto.
            let start = self.pos;
            let mut p = start + hstep;
            if self.swimming && terrain(p.x, p.y).is_some_and(|z| z - start.z > STEP_UP) {
                p = start;
            }
            let mut v = self.vel;
            info.contacts += resolve(&mut p, &tris, &mut v, &mut self.on_ground);
            let along = (p - start).dot(hstep);
            if was_on_ground && hstep.length_squared() > 0.01 && along < 0.5 * hstep.length_squared() {
                let raised = start + Vec3::Z * STEP_UP;
                let across = raised + hstep;
                let clear = (1..=3).all(|i| !penetrates(start.lerp(raised, i as f32 / 3.0), &tris))
                    && !penetrates(across, &tris);
                if clear {
                    if let Some(top) = support_below(across, STEP_UP, &tris, &terrain) {
                        if top.z > start.z + 0.5 && (top - start).dot(hstep) > along {
                            p = top;
                            v = self.vel;
                            self.on_ground = true;
                        }
                    }
                }
            }
            self.pos = p;
            self.vel = v;
            // Down (or up): ground holds it, steep faces let it slide.
            self.pos.z += vstep;
            info.contacts += resolve(&mut self.pos, &tris, &mut self.vel, &mut self.on_ground);
            if let Some(h) = terrain(self.pos.x, self.pos.y) {
                if self.pos.z <= h {
                    self.pos.z = h;
                    self.on_ground = true;
                    self.vel.z = self.vel.z.max(0.0);
                }
            }
        }
        // Stay on the ground going down slopes and small steps.
        if was_on_ground && !self.on_ground && self.vel.z <= 0.0 {
            if let Some(feet) = support_below(self.pos, SNAP, &tris, &terrain) {
                self.pos = feet;
                self.on_ground = true;
                self.vel.z = 0.0;
            }
        }
        let depth = water(self.pos.x, self.pos.y).map(|z| z - self.pos.z);
        self.swimming = depth.is_some_and(|depth| {
            if self.on_ground { depth >= WADE_DEPTH } else { self.swimming || depth >= SWIM_DEPTH }
        });
        // Pushed into a wall (by something moving into it: the walls cannot be walked into)?
        // Back where it was, before it falls through the hollow inside.
        if self.pos != before && walled_in(self.pos, &tris) && !walled_in(before, &tris) {
            info.walled = Some((before, self.pos));
            self.pos = before;
            self.vel = Vec3::new(0.0, 0.0, self.vel.z.max(0.0));
            self.on_ground = was_on_ground;
        }
        self.step_lift.update(self.pos - before, !self.swimming && was_on_ground && self.on_ground, dt);
        // Off the ground yet not falling (held by steep faces): wedged.
        if !self.on_ground && !self.swimming && (self.pos.z - before.z).abs() < 0.5 {
            self.wedged += dt;
        } else {
            self.wedged = 0.0;
        }
        world.scratch = tris;
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_segment_through_a_wall_is_blocked() {
        // A wall in the plane y = 0, from x -100 to 100, z 0 to 200.
        let wall = [[Vec3::new(-100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 200.0)], [Vec3::new(-100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 200.0), Vec3::new(-100.0, 0.0, 200.0)]];
        let through = |a: Vec3, b: Vec3| wall.iter().any(|t| segment_hits(a, b - a, t));
        assert!(through(Vec3::new(0.0, -50.0, 100.0), Vec3::new(0.0, 50.0, 100.0)));
        assert!(!through(Vec3::new(0.0, -50.0, 300.0), Vec3::new(0.0, 50.0, 300.0)), "over it");
        assert!(!through(Vec3::new(0.0, -50.0, 100.0), Vec3::new(0.0, -10.0, 100.0)), "short of it");
        assert!(!through(Vec3::new(200.0, -50.0, 100.0), Vec3::new(200.0, 50.0, 100.0)), "beside it");
    }

    #[test]
    fn a_long_sight_line_is_walked_in_pieces() {
        let mut w = floor_world();
        // 900 units across the wall at x = 100: four pieces, the wall in the third.
        assert!(!w.segment_clear(Vec3::new(-450.0, -200.0, 100.0), Vec3::new(450.0, 200.0, 120.0)));
        assert!(!w.segment_clear(Vec3::new(450.0, 200.0, 120.0), Vec3::new(-450.0, -200.0, 100.0)), "either way");
        assert!(w.segment_clear(Vec3::new(-450.0, -200.0, 350.0), Vec3::new(450.0, 200.0, 360.0)), "over it");
        assert!(w.segment_clear(Vec3::new(-450.0, -200.0, 100.0), Vec3::new(90.0, 200.0, 120.0)), "short of it");
    }

    #[test]
    fn camera_edge_detects_an_offset_moving_obstacle() {
        let mut w = floor_world();
        let mut door = Vec::new();
        box_triangles(Vec3::new(55.0, 5.0, 100.0), [Vec3::X, Vec3::Y, Vec3::Z * 45.0], &mut door);
        let a = Vec3::new(0.0, 0.0, 100.0);
        let b = Vec3::new(90.0, 0.0, 100.0);
        assert_eq!(w.clearance_fraction(a, b, 0.0, &door), 1.0);
        assert!(w.clearance_fraction(a, b, 10.0, &door) < 0.65);
    }

    #[test]
    fn closest_point_inside_and_at_corner() {
        let (a, b, c) = (Vec3::ZERO, Vec3::X * 10.0, Vec3::Y * 10.0);
        assert!((closest_on_triangle(Vec3::new(2.0, 2.0, 5.0), a, b, c) - Vec3::new(2.0, 2.0, 0.0)).length() < 1e-5);
        assert!((closest_on_triangle(Vec3::new(-5.0, -5.0, 1.0), a, b, c) - a).length() < 1e-5);
    }

    fn floor_world() -> CollisionWorld {
        let f = CollisionFile {
            origin: [0.0; 3],
            triangles: vec![
                [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
                [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
                // A wall across x = 100.
                [[100.0, -500.0, 0.0], [100.0, 500.0, 0.0], [100.0, 500.0, 300.0]],
                [[100.0, -500.0, 0.0], [100.0, 500.0, 300.0], [100.0, -500.0, 300.0]],
            ],
            see_through: 0,
        };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        w
    }

    #[test]
    fn inside_a_hollow_wall_is_told_from_beside_it() {
        // A wall 34 thick across y = 0..34 (its two faces), 300 high.
        let mut tris = Vec::new();
        for y in [0.0, 34.0] {
            tris.push([Vec3::new(-500.0, y, 0.0), Vec3::new(500.0, y, 0.0), Vec3::new(500.0, y, 300.0)]);
            tris.push([Vec3::new(-500.0, y, 0.0), Vec3::new(500.0, y, 300.0), Vec3::new(-500.0, y, 300.0)]);
        }
        assert!(walled_in(Vec3::new(0.0, 17.0, 0.0), &tris));
        assert!(!walled_in(Vec3::new(0.0, -20.0, 0.0), &tris));
        assert!(!walled_in(Vec3::new(0.0, 54.0, 0.0), &tris));
    }

    #[test]
    fn a_chain_link_fence_stops_the_player_but_not_a_shot() {
        let f = CollisionFile {
            origin: [0.0; 3],
            triangles: vec![
                [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
                [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
                // A see-through fence across x = 100.
                [[100.0, -500.0, 0.0], [100.0, 500.0, 0.0], [100.0, 500.0, 300.0]],
                [[100.0, -500.0, 0.0], [100.0, 500.0, 300.0], [100.0, -500.0, 300.0]],
            ],
            see_through: 2,
        };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        let (a, b) = (Vec3::new(0.0, 0.0, 100.0), Vec3::new(300.0, 0.0, 100.0));
        assert!(!w.segment_clear(a, b));
        assert!(w.sight_clear(a, b));
        assert!(w.segment_first(a, b).is_some());
        assert!(w.sight_first(a, b).is_none());
        assert!(w.sight_fraction(a, b, &[]) >= 1.0);
        // The floor still stops a shot.
        assert!(w.sight_first(a, Vec3::new(0.0, 0.0, -50.0)).is_some());
        let mut c = Character::new(Vec3::new(0.0, 0.0, 1.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..90 {
            c.step(&mut w, &none, Vec2::new(200.0, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x < 100.0 - RADIUS + 1.0, "walked through the fence: {:?}", c.pos);
    }

    #[test]
    fn a_box_stops_the_player_and_holds_it_up() {
        let mut w = floor_world();
        let none = |_: f32, _: f32| None;
        // A barrel-sized box (half 30, 30, 45) standing on the floor at x = 0, y = 60.
        let mut boxes = Vec::new();
        box_triangles(Vec3::new(0.0, 60.0, 45.0), [Vec3::X * 30.0, Vec3::Y * 30.0, Vec3::Z * 45.0], &mut boxes);
        assert_eq!(boxes.len(), 12);
        let mut c = Character::new(Vec3::new(0.0, -100.0, 1.0));
        for _ in 0..90 {
            c.step_among(&mut w, &boxes, &none, Vec2::new(0.0, 200.0), false, 1.0 / 30.0);
        }
        // Stopped at its near face (y = 30) less the radius, not walked through.
        assert!(c.pos.y < 30.0 - RADIUS + 1.0 && c.pos.y > -30.0, "{:?}", c.pos);
        // Dropped onto its top, it stands there.
        let mut c = Character::new(Vec3::new(0.0, 60.0, 120.0));
        for _ in 0..60 {
            c.step_among(&mut w, &boxes, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!((c.pos.z - 90.0).abs() < 2.0 && c.on_ground, "{:?}", c.pos);
    }

    #[test]
    fn closest_point_of_a_turned_box() {
        let r = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let axes = [r * Vec3::X * 10.0, r * Vec3::Y * 10.0, Vec3::Z * 5.0];
        let q = box_closest(Vec3::new(100.0, 0.0, 0.0), Vec3::ZERO, axes);
        // The corner along +x of a square turned 45 degrees is 10 * sqrt 2 out.
        assert!((q.x - 10.0 * 2f32.sqrt()).abs() < 1e-3 && q.y.abs() < 1e-3, "{q:?}");
        assert_eq!(box_closest(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, axes), Vec3::new(1.0, 1.0, 1.0));
    }

    #[test]
    fn climbs_stairs_of_15_units() {
        let mut tris = vec![
            [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
            [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
        ];
        // Five steps, 15 high and 30 deep, from x = 50.
        for k in 0..5 {
            let (x0, x1, z) = (50.0 + 30.0 * k as f32, 500.0, 15.0 * (k + 1) as f32);
            tris.push([[x0, -200.0, z], [x1, -200.0, z], [x1, 200.0, z]]);
            tris.push([[x0, -200.0, z], [x1, 200.0, z], [x0, 200.0, z]]);
            tris.push([[x0, -200.0, z - 15.0], [x0, 200.0, z - 15.0], [x0, 200.0, z]]);
            tris.push([[x0, -200.0, z - 15.0], [x0, 200.0, z], [x0, -200.0, z]]);
        }
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&CollisionFile { origin: [0.0; 3], triangles: tris, see_through: 0 }))));
        let mut c = Character::new(Vec3::new(0.0, 0.0, 1.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..90 {
            c.step(&mut w, &none, Vec2::new(150.0, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x > 250.0 && (c.pos.z - 75.0).abs() < 2.0, "{:?}", c.pos);
    }

    #[test]
    fn small_drop_onto_an_interior_floor_stays_grounded() {
        let mut w = floor_world();
        let mut platform = Vec::new();
        box_triangles(Vec3::new(-200.0, 0.0, 9.0), [Vec3::X * 35.0, Vec3::Y * 80.0, Vec3::Z * 9.0], &mut platform);
        let mut c = Character::new(Vec3::new(-200.0, 0.0, 18.0));
        let none = |_: f32, _: f32| None;
        c.step_among(&mut w, &platform, &none, Vec2::ZERO, false, 1.0 / 30.0);
        assert!(c.on_ground);
        for _ in 0..12 {
            c.step_among(&mut w, &platform, &none, Vec2::new(240.0, 0.0), false, 1.0 / 30.0);
            assert!(c.on_ground, "lost footing at {:?}", c.pos);
        }
        assert!((c.pos.z).abs() < 0.5);
        assert!(c.draw_offset().z > 0.0, "the lowered feet and the camera should be at different heights");
    }

    #[test]
    fn diving_and_ascending_use_the_same_water_surface() {
        let mut w = CollisionWorld::new(Path::new("."), Space::Exterior(1));
        w.cells.insert((0, 0), None);
        let terrain = |_, _| Some(-300.0);
        let water = |_, _| Some(120.0);
        let mut c = Character::new(Vec3::new(100.0, 100.0, 70.0));
        for _ in 0..30 {
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, SwimInput::default(), 1.0 / 30.0);
        }
        assert!(c.swimming);
        let start = c.pos.z;
        for _ in 0..30 {
            let dive = SwimInput { velocity: -Vec3::Z * 100.0, ascend: false };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, dive, 1.0 / 30.0);
        }
        assert!(c.pos.z < start - 90.0 && c.eye().z < 120.0);
        for _ in 0..60 {
            let ascend = SwimInput { velocity: Vec3::ZERO, ascend: true };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, ascend, 1.0 / 30.0);
        }
        assert!(c.swimming && c.eye().z > 120.0);
        assert!((c.pos.z - (120.0 - FLOAT_DEPTH)).abs() < 0.1);
    }

    #[test]
    fn a_swimmer_can_walk_out_via_a_shallow_bank() {
        let mut w = CollisionWorld::new(Path::new("."), Space::Exterior(1));
        w.cells.insert((0, 0), None);
        let terrain = |x: f32, _| Some((x - 215.0) * 0.4);
        let water = |x: f32, _| (x < 275.0).then_some(120.0);
        let mut c = Character::new(Vec3::new(100.0, 100.0, 120.0 - FLOAT_DEPTH));
        for _ in 0..51 {
            let forward = SwimInput { velocity: Vec3::X * 140.0, ascend: false };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::X * 140.0, false, forward, 1.0 / 30.0);
        }
        assert!(c.pos.x > 300.0 && c.on_ground && !c.swimming, "{:?}", c.pos);
    }

    #[test]
    fn falls_onto_floor_and_stops_at_wall() {
        let mut w = floor_world();
        let mut c = Character::new(Vec3::new(0.0, 0.0, 50.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!(c.on_ground && c.pos.z.abs() < 1.0, "{:?}", c.pos);
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::new(RUN_SPEED, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x <= 100.0 - RADIUS + 0.5 && c.pos.x > 70.0, "{:?}", c.pos);
        // Jumps and lands.
        c.step(&mut w, &none, Vec2::ZERO, true, 1.0 / 30.0);
        assert!(c.pos.z > 5.0 && !c.on_ground);
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!(c.on_ground && c.pos.z.abs() < 1.0);
    }

    /// Steps `c` for `n` frames of a thirtieth; the landings on the way.
    fn landings(c: &mut Character, w: &mut CollisionWorld, n: usize, jump: bool) -> Vec<Landing> {
        let none = |_: f32, _: f32| None;
        (0..n)
            .filter_map(|k| {
                c.step(w, &none, Vec2::ZERO, jump && k == 0, 1.0 / 30.0);
                c.landing()
            })
            .collect()
    }

    /// A door used while falling: the fall stays behind. The next jump and the next real
    /// drop count as ever.
    #[test]
    fn a_door_used_in_the_air_leaves_the_fall_behind() {
        let mut w = floor_world();
        // Off Rivet City's deck, high over everything.
        let mut c = Character::new(Vec3::new(0.0, 0.0, 11_700.0));
        assert!(landings(&mut c, &mut w, 20, false).is_empty() && c.pos.z < 11_650.0 && !c.on_ground);
        // Through a door to a room near height 0, put down 4 units over its floor.
        c = Character::new(Vec3::new(0.0, 0.0, 4.0));
        let first = landings(&mut c, &mut w, 30, false);
        assert!(first.len() == 1 && first[0].arrived && first[0].drop < 6.0, "{first:?}");
        // A jump there.
        let jump = landings(&mut c, &mut w, 60, true);
        assert!(jump.len() == 1 && !jump[0].arrived && (40.0..90.0).contains(&jump[0].drop), "{jump:?}");
        // A real drop there still counts, whole.
        c.pos.z = 900.0;
        c.on_ground = false;
        let real = landings(&mut c, &mut w, 90, false);
        assert!(real.len() == 1 && !real[0].arrived && (870.0..=901.0).contains(&real[0].drop), "{real:?}");
    }

    /// Put down high over the ground (a floor not there yet): the first landing is told
    /// apart, whatever its height, and only the first.
    #[test]
    fn the_first_landing_after_arriving_is_told_apart() {
        let mut w = floor_world();
        let mut c = Character::new(Vec3::new(0.0, 0.0, 900.0));
        let first = landings(&mut c, &mut w, 90, false);
        assert!(first.len() == 1 && first[0].arrived && first[0].drop > 850.0, "{first:?}");
        c.pos.z = 900.0;
        c.on_ground = false;
        assert!(landings(&mut c, &mut w, 90, false).iter().all(|l| !l.arrived));
    }
}
