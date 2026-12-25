//! What stands behind walls, found before it is drawn.
//!
//! The Vita's GPU does not shade what a nearer wall covers, but it still has to place every
//! triangle of it: in the city's streets that is most of the frame (Grayditch, facing the
//! buildings, 2026-12-24: 670 thousand triangles at 16 frames a second, 500 thousand being
//! what 30 take). So, on a core that has nothing to do while the frame is made ready, solid
//! walls of the loaded cells are drawn into a small depth picture of the view, and each lump
//! of a cell whose box lies wholly behind them is left out.
//!
//! It never hides what could be seen, as far as the small picture's samples tell: what covers
//! is some of the very triangles the game draws solid (never a part with holes), drawn from
//! the very eye the frame is, a sample's depth is taken at its farthest, and a box is looked
//! at a sample past its edges. A slit between two walls thinner than a sample (3 of the
//! screen's points) can be missed.
//!
//! Which walls: a street has some hundred thousand triangles, far more than a frame's time
//! holds. Now and then ([`choose`]) all of them are drawn into a wider picture on another
//! idle core and those that are seen in it, the most first, cover from then on. An old
//! choice hides less (the eye has turned a corner), never too much.

use glam::{Mat4, Vec3, Vec4};
use nvv_cooked::{AlphaKind, Batch, Tier, POS_SCALE, VERTEX_BYTES};

/// Whether the cells read from now on are made ready to be looked behind: their triangles put
/// in lumps with a box each, their walls picked out. Work for each cell read, so only when
/// the looks are on.
pub static WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The depth picture: samples across and down (3 of the screen's points each).
pub const W: usize = 320;
pub const H: usize = 184;
/// Its tiles, each with the farthest of its samples.
const T: usize = 8;
/// Nothing nearer than this covers (the view's near plane).
const NEAR: f32 = 10.0;
/// The least triangle that covers (square units), and the most a cell keeps.
const LEAST_AREA: f32 = 600.0;
const MOST: usize = 4000;
/// Triangles chosen to cover, at most, and the least samples one has to show in the choice.
pub const CHOSEN: usize = 3000;
const LEAST_SAMPLES: u32 = 1;
/// A triangle is looked at in the choice when this big from where the eye is: the side of a
/// square of its area over its distance.
const LEAST_SEEN: f32 = 0.004;
/// How much nearer than a box's nearest point a cover has to be (a share).
const MARGIN: f32 = 1.004;
/// The lumps a cell's pieces are looked at in: triangles, at most, and a size (units) not
/// worth parting.
pub const LUMP: usize = 300;
const LUMP_SMALL: f32 = 200.0;
/// Triangles in a row that have to be hidden to be left out from the middle of a piece: what
/// is before and after them takes a draw call each.
const WORTH: u32 = 150;

/// How much of the picture (a share, at each edge) is spared for the eye's move when what is
/// partly outside of it is told hidden.
const SPARE: f32 = 0.1;

/// What a look says of a box.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Behind {
    No,
    /// While the view is still well within the picture ([`steady`]).
    Steady,
    /// However the eye turns.
    Turned,
}

/// Whether the view `inv` (the inverse of its matrix) from `eye` is still so well within the
/// picture drawn through `picture` from `from` that what lies partly outside the picture and
/// was told hidden is.
pub fn steady(inv: &Mat4, eye: Vec3, picture: &Mat4, from: Vec3) -> bool {
    [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].iter().all(|&(x, y)| {
        let dir = (inv.project_point3(Vec3::new(x, y, 0.5)) - eye).normalize_or_zero();
        let v = *picture * (from + dir * 1000.0).extend(1.0);
        v.w > 1.0 && (v.x / v.w).abs() <= 1.0 - SPARE && (v.y / v.w).abs() <= 1.0 - SPARE
    })
}

/// A cell's solid triangles that can cover, by their size, and its lumps' boxes.
#[derive(Default)]
pub struct CellShade {
    origin: Vec3,
    /// Each as its nine steps of [`POS_SCALE`] from the origin, and its batch's texture.
    covers: Vec<[i16; 10]>,
    /// The boxes (world), numbered as the pieces' lumps are.
    pub boxes: Vec<[Vec3; 2]>,
}

/// Some lumps of a piece: its indices' first and count, triangles, and its number among its
/// cell's boxes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lump {
    pub first: u32,
    pub count: u32,
}

fn step(b: &Batch, i: u16) -> [i16; 3] {
    let o = i as usize * VERTEX_BYTES;
    let v = |k: usize| b.vertices.get(o + k * 2..o + k * 2 + 2).map_or(0, |v| i16::from_le_bytes([v[0], v[1]]));
    [v(0), v(1), v(2)]
}

fn units(p: [i16; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32) * POS_SCALE
}

impl CellShade {
    pub fn new(origin: Vec3) -> CellShade {
        CellShade { origin, ..Default::default() }
    }

    /// Takes the solid triangles of `b` that can cover.
    pub fn covers_of(&mut self, b: &Batch) {
        if b.tier != Tier::Large || b.alpha != AlphaKind::Opaque || b.texture == nvv_cooked::NO_TEXTURE {
            return;
        }
        for t in b.indices.chunks_exact(3) {
            let p = [step(b, t[0]), step(b, t[1]), step(b, t[2])];
            let q = p.map(units);
            if (q[1] - q[0]).cross(q[2] - q[0]).length() * 0.5 >= LEAST_AREA {
                self.covers.push([p[0][0], p[0][1], p[0][2], p[1][0], p[1][1], p[1][2], p[2][0], p[2][1], p[2][2], b.texture as i16]);
            }
        }
    }

    /// Once every batch is in: the biggest only.
    pub fn done(&mut self) {
        if self.covers.len() > MOST {
            let area = |c: &[i16; 10]| {
                let q = [units([c[0], c[1], c[2]]), units([c[3], c[4], c[5]]), units([c[6], c[7], c[8]])];
                (q[1] - q[0]).cross(q[2] - q[0]).length_squared()
            };
            self.covers.select_nth_unstable_by(MOST, |a, b| area(b).total_cmp(&area(a)));
            self.covers.truncate(MOST);
        }
        self.covers.shrink_to_fit();
    }

    /// Those whose texture is not there are not drawn, and cover nothing.
    pub fn drawn_only(&mut self, there: impl Fn(u16) -> bool) {
        self.covers.retain(|c| there(c[9] as u16));
    }

    pub fn bytes(&self) -> usize {
        self.covers.capacity() * 20 + self.boxes.capacity() * 24
    }

    /// Parts a piece of `b` (its indices `first..first + count`) into lumps, its triangles put
    /// in the order of their places, with a box for each: (the first box's number, the lumps).
    pub fn lumps_of(&mut self, b: &mut Batch, first: u32, count: u32) -> (u32, Vec<Lump>) {
        let at = self.boxes.len() as u32;
        let list = lumps(b, first as usize, count as usize);
        for l in &list {
            self.boxes.push(box_of(b, l.first as usize, l.count as usize, self.origin));
        }
        (at, list)
    }
}

/// The box around a batch's triangles `first..first + count` (indices), a little more than
/// its vertices' rounding (world).
fn box_of(b: &Batch, first: usize, count: usize, origin: Vec3) -> [Vec3; 2] {
    let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
    for &i in b.indices.get(first..first + count).unwrap_or(&[]) {
        let p = origin + units(step(b, i));
        (lo, hi) = (lo.min(p), hi.max(p));
    }
    [lo - 1.0, hi + 1.0]
}

/// Puts triangles `first..first + count` (indices) of `b` in the order of their places, and
/// gives the lumps they fall into: each at most [`LUMP`] triangles, or so small that parting
/// it further would not help.
fn lumps(b: &mut Batch, first: usize, count: usize) -> Vec<Lump> {
    let whole = vec![Lump { first: first as u32, count: count as u32 }];
    if count / 3 <= LUMP || first + count > b.indices.len() {
        return whole;
    }
    let mut tris: Vec<([u16; 3], Vec3)> = b.indices[first..first + count]
        .chunks_exact(3)
        .map(|t| ([t[0], t[1], t[2]], (units(step(b, t[0])) + units(step(b, t[1])) + units(step(b, t[2]))) / 3.0))
        .collect();
    let mut out = Vec::new();
    fn part(t: &mut [([u16; 3], Vec3)], first: usize, out: &mut Vec<Lump>) {
        let (lo, hi) = t.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), t| (a.min(t.1), b.max(t.1)));
        let e = hi - lo;
        if t.len() <= LUMP || e.max_element() < LUMP_SMALL {
            out.push(Lump { first: first as u32, count: t.len() as u32 * 3 });
            return;
        }
        let axis = if e.x >= e.y && e.x >= e.z { 0 } else if e.y >= e.z { 1 } else { 2 };
        let mid = (lo[axis] + hi[axis]) * 0.5;
        // Those before the middle first, each side in the order it had.
        t.sort_by_key(|t| t.1[axis] >= mid);
        let k = t.partition_point(|t| t.1[axis] < mid);
        let (a, b) = t.split_at_mut(k);
        part(a, first, out);
        part(b, first + k * 3, out);
    }
    part(&mut tris, first, &mut out);
    for (k, t) in tris.iter().enumerate() {
        b.indices[first + k * 3..first + k * 3 + 3].copy_from_slice(&t.0);
    }
    out
}

/// What is hidden of a cell's lumps, by their number.
#[derive(Clone, Default)]
pub struct Hidden(Vec<u64>);

impl Hidden {
    pub fn has(&self, n: u32) -> bool {
        self.0.get(n as usize / 64).is_some_and(|w| w >> (n % 64) & 1 != 0)
    }

    pub fn count(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }
}

/// The stretches (first index, count) of a piece's `lumps` (the first of them number `at`) to
/// draw, in order: what is hidden left out where that is worth a draw call.
pub fn stretches(lumps: &[Lump], at: u32, hidden: &Hidden, mut draw: impl FnMut(u32, u32)) {
    let mut from: Option<u32> = None;
    let mut end = 0;
    let mut k = 0;
    while k < lumps.len() {
        if !hidden.has(at + k as u32) {
            from = from.or(Some(lumps[k].first));
            end = lumps[k].first + lumps[k].count;
            k += 1;
            continue;
        }
        let mut n = 0;
        let start = k;
        while k < lumps.len() && hidden.has(at + k as u32) {
            n += lumps[k].count / 3;
            k += 1;
        }
        let edge = start == 0 || k == lumps.len();
        if n >= WORTH || edge {
            if let Some(f) = from.take() {
                draw(f, end - f);
            }
        } else {
            from = from.or(Some(lumps[start].first));
            end = lumps[k - 1].first + lumps[k - 1].count;
        }
    }
    if let Some(f) = from {
        draw(f, end - f);
    }
}

/// The depth picture: one over the distance along the view, 0 where nothing covers.
pub struct Picture {
    w: usize,
    h: usize,
    near: Vec<f32>,
    /// Whose each sample is (only in a choice).
    who: Vec<u32>,
    tile: Vec<f32>,
    /// The nearest of each tile's samples.
    tile_near: Vec<f32>,
    m: Mat4,
}

impl Picture {
    /// `w` by `h` samples (whole tiles).
    pub fn new(w: usize, h: usize) -> Picture {
        let (w, h) = (w.next_multiple_of(T), h.next_multiple_of(T));
        Picture { w, h, near: vec![0.0; w * h], who: Vec::new(), tile: vec![0.0; w / T * (h / T)], tile_near: vec![0.0; w / T * (h / T)], m: Mat4::IDENTITY }
    }

    fn begin(&mut self, viewproj: &Mat4) {
        self.near.fill(0.0);
        self.m = *viewproj;
    }

    /// Draws one triangle; false when it is out of the view.
    fn cover<const WHO: bool>(&mut self, p: [Vec3; 3], who: u32) -> bool {
        let v = p.map(|p| self.m * p.extend(1.0));
        if (v[0].w < NEAR && v[1].w < NEAR && v[2].w < NEAR) || v.iter().all(|v| v.x > v.w) || v.iter().all(|v| v.x < -v.w) || v.iter().all(|v| v.y > v.w) || v.iter().all(|v| v.y < -v.w) {
            return false;
        }
        if v[0].w >= NEAR && v[1].w >= NEAR && v[2].w >= NEAR {
            self.fill::<WHO>(v[0], v[1], v[2], who);
            return true;
        }
        // Cut at the near plane: three or four corners.
        let mut q = [Vec4::ZERO; 4];
        let mut n = 0;
        for k in 0..3 {
            let (a, b) = (v[k], v[(k + 1) % 3]);
            if a.w >= NEAR {
                q[n] = a;
                n += 1;
            }
            if (a.w >= NEAR) != (b.w >= NEAR) {
                q[n] = a + (b - a) * ((NEAR - a.w) / (b.w - a.w));
                n += 1;
            }
        }
        for k in 1..n.saturating_sub(1) {
            self.fill::<WHO>(q[0], q[k], q[k + 1], who);
        }
        true
    }

    fn fill<const WHO: bool>(&mut self, a: Vec4, b: Vec4, c: Vec4, who: u32) {
        let s = |v: Vec4| {
            let i = 1.0 / v.w;
            Vec3::new((v.x * i * 0.5 + 0.5) * self.w as f32, (0.5 - v.y * i * 0.5) * self.h as f32, i)
        };
        let (a, b, c) = (s(a), s(b), s(c));
        let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
        if !area.is_finite() || area.abs() < 0.5 {
            return;
        }
        // One over the distance is a plane over the screen; taken at its least within a
        // sample, so the cover is never nearer than it is, nor nearer than its nearest corner
        // (a wall seen along its length).
        let dx = ((b.z - a.z) * (c.y - a.y) - (c.z - a.z) * (b.y - a.y)) / area;
        let dy = ((c.z - a.z) * (b.x - a.x) - (b.z - a.z) * (c.x - a.x)) / area;
        let z0 = a.z - dx * a.x - dy * a.y - 0.5 * (dx.abs() + dy.abs()) + 0.5 * (dx + dy);
        let most = a.z.max(b.z).max(c.z);
        let mut v = [a, b, c];
        v.sort_unstable_by(|p, q| p.y.total_cmp(&q.y));
        let [p, q, r] = v;
        let y0 = (p.y - 0.5).ceil().max(0.0) as usize;
        let y1 = ((r.y - 0.5).ceil().max(0.0) as usize).min(self.h);
        let slope = |p: Vec3, q: Vec3| if q.y - p.y > 1e-6 { (q.x - p.x) / (q.y - p.y) } else { 0.0 };
        let (long, top, low) = (slope(p, r), slope(p, q), slope(q, r));
        for y in y0..y1 {
            let yc = y as f32 + 0.5;
            let x_long = p.x + (yc - p.y) * long;
            let x_short = if yc < q.y { p.x + (yc - p.y) * top } else { q.x + (yc - q.y) * low };
            let (l, h) = if x_long < x_short { (x_long, x_short) } else { (x_short, x_long) };
            let x0 = (l - 0.5).ceil().max(0.0) as usize;
            let x1 = ((h - 0.5).ceil().max(0.0) as usize).min(self.w);
            if x0 >= x1 {
                continue;
            }
            let start = z0 + dy * y as f32 + dx * x0 as f32;
            let row = &mut self.near[y * self.w + x0..y * self.w + x1];
            if WHO {
                for ((k, s), w) in row.iter_mut().enumerate().zip(&mut self.who[y * self.w + x0..y * self.w + x1]) {
                    let z = (start + dx * k as f32).min(most);
                    if z > *s {
                        (*s, *w) = (z, who);
                    }
                }
            } else {
                for (k, s) in row.iter_mut().enumerate() {
                    let z = (start + dx * k as f32).min(most);
                    *s = if z > *s { z } else { *s };
                }
            }
        }
    }

    /// The tiles, once everything that covers is in.
    fn finish(&mut self) {
        for ty in 0..(self.h / T) {
            for tx in 0..(self.w / T) {
                let (mut m, mut n) = (f32::MAX, 0.0f32);
                for y in 0..T {
                    let o = (ty * T + y) * self.w + tx * T;
                    for &v in &self.near[o..o + T] {
                        m = if v < m { v } else { m };
                        n = if v > n { v } else { n };
                    }
                }
                self.tile[ty * (self.w / T) + tx] = m;
                self.tile_near[ty * (self.w / T) + tx] = n;
            }
        }
    }

    /// Whether the box is wholly behind what covers (never for one out of the view, which is
    /// left to the view's own test, nor for one that comes up to the eye), for an eye that may
    /// since have moved up to `drift` units any way.
    ///
    /// The eye moving by `drift` sees the box past a cover `w` away along a line that is at
    /// most `drift x (1/w - 1/box)` (as a slope) from the box in this picture: so far around
    /// it everything has to be covered too. And it may have turned, which changes nothing of
    /// what a wall hides, only what the picture holds: a box not wholly in it is hidden for a
    /// view that is [`SPARE`] inside the picture still ([`steady`]).
    pub fn hidden(&self, lo: Vec3, hi: Vec3, drift: f32) -> Behind {
        let m = &self.m;
        // The corners from one and three edges: cheaper than eight products.
        let base = *m * lo.extend(1.0);
        let e = hi - lo;
        let (ex, ey, ez) = (m.x_axis * e.x, m.y_axis * e.y, m.z_axis * e.z);
        let (mut x0, mut x1, mut y0, mut y1, mut nearest) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN, f32::MAX);
        for k in 0..8 {
            let mut v = base;
            if k & 1 != 0 {
                v += ex;
            }
            if k & 2 != 0 {
                v += ey;
            }
            if k & 4 != 0 {
                v += ez;
            }
            if v.w < NEAR + drift {
                return Behind::No;
            }
            let i = 1.0 / v.w;
            let (x, y) = (v.x * i, v.y * i);
            (x0, x1, y0, y1, nearest) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y), nearest.min(v.w));
        }
        let (w, h) = (self.w as f32, self.h as f32);
        let sx = |x: f32| (x * 0.5 + 0.5) * w;
        let sy = |y: f32| (0.5 - y * 0.5) * h;
        // A sample past each edge.
        let (l, r) = ((sx(x0) - 1.5).floor(), (sx(x1) + 1.5).ceil());
        let (t, d) = ((sy(y1) - 1.5).floor(), (sy(y0) + 1.5).ceil());
        let z = MARGIN / (nearest - drift);
        // Samples to a slope of one, across and down.
        let slope = drift * 0.5 * (w * m.row(0).truncate().length()).max(h * m.row(1).truncate().length());
        // As far around as the nearest cover found there asks for, which can ask for more.
        let mut around = 0.0f32;
        for _ in 0..4 {
            let (l, r, t, d) = (l - around, r + around, t - around, d + around);
            let whole = l >= 0.0 && t >= 0.0 && r <= w && d <= h;
            let (l, r, t, d) = (l.max(0.0), r.min(w), t.max(0.0), d.min(h));
            if l >= r || t >= d {
                return Behind::No;
            }
            let Some(cover) = self.covered(l as usize, r as usize, t as usize, d as usize, z) else { return Behind::No };
            let need = (slope * (cover - 1.0 / nearest)).ceil();
            if need <= around {
                return match whole {
                    true => Behind::Turned,
                    // The cover's own shift has to stay within what is spared at the edges.
                    false if slope * cover <= SPARE * 0.5 * w.min(h) => Behind::Steady,
                    false => Behind::No,
                };
            }
            around = need;
        }
        Behind::No
    }

    /// The nearest cover (one over its distance) among the samples of a rectangle, when all
    /// of them are nearer than `z`.
    fn covered(&self, l: usize, r: usize, t: usize, d: usize, z: f32) -> Option<f32> {
        let mut most = 0.0f32;
        for ty in t / T..=(d - 1) / T {
            for tx in l / T..=(r - 1) / T {
                let k = ty * (self.w / T) + tx;
                if self.tile[k] > z {
                    most = most.max(self.tile_near[k]);
                    continue;
                }
                let (a, b) = ((tx * T).max(l), ((tx + 1) * T).min(r));
                for y in (ty * T).max(t)..((ty + 1) * T).min(d) {
                    for &s in &self.near[y * self.w + a..y * self.w + b] {
                        if s <= z {
                            return None;
                        }
                        most = most.max(s);
                    }
                }
            }
        }
        Some(most)
    }

    /// Draws `walls` as seen through `viewproj` and gives, by cell, which lumps they hide, from
    /// there and from up to `drift` units around ([`Picture::hidden`]): those hidden however
    /// the eye turns, and those hidden for a view still within the picture ([`steady`]).
    pub fn look<'a>(&mut self, viewproj: &Mat4, walls: &[[Vec3; 3]], cells: impl Iterator<Item = &'a CellShade>, drift: f32) -> Vec<[Hidden; 2]> {
        self.begin(viewproj);
        for w in walls {
            self.cover::<false>(*w, 0);
        }
        self.finish();
        cells
            .map(|c| {
                let mut bits = [vec![0u64; c.boxes.len().div_ceil(64)], vec![0u64; c.boxes.len().div_ceil(64)]];
                for (k, b) in c.boxes.iter().enumerate() {
                    let how = self.hidden(b[0], b[1], drift);
                    if how == Behind::Turned {
                        bits[0][k / 64] |= 1 << (k % 64);
                    }
                    if how != Behind::No {
                        bits[1][k / 64] |= 1 << (k % 64);
                    }
                }
                bits.map(Hidden)
            })
            .collect()
    }

    /// The walls that cover the most of the view through `viewproj` from `eye`, of all the
    /// `cells` have within `reach`: at most `most`.
    pub fn choose<'a>(&mut self, viewproj: &Mat4, eye: Vec3, reach: f32, cells: impl Iterator<Item = &'a CellShade> + Clone, most: usize) -> Vec<[Vec3; 3]> {
        self.begin(viewproj);
        self.who.resize(self.w * self.h, 0);
        let corners = |c: &CellShade, t: &[i16; 10]| [[t[0], t[1], t[2]], [t[3], t[4], t[5]], [t[6], t[7], t[8]]].map(|p| c.origin + units(p));
        let mut base = 0u32;
        for c in cells.clone() {
            for (k, t) in c.covers.iter().enumerate() {
                let p = corners(c, t);
                let side = ((p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5).sqrt();
                let d = ((p[0] + p[1] + p[2]) / 3.0).distance(eye) - side;
                if d < reach && side >= LEAST_SEEN * d {
                    self.cover::<true>(p, base + k as u32);
                }
            }
            base += c.covers.len() as u32;
        }
        let mut shown = vec![0u32; base as usize];
        for (z, w) in self.near.iter().zip(&self.who) {
            if *z > 0.0 {
                shown[*w as usize] += 1;
            }
        }
        let mut order: Vec<u32> = (0..base).filter(|k| shown[*k as usize] >= LEAST_SAMPLES).collect();
        order.sort_unstable_by_key(|k| std::cmp::Reverse(shown[*k as usize]));
        order.truncate(most);
        order.sort_unstable();
        let mut out = Vec::with_capacity(order.len());
        let mut next = order.into_iter().peekable();
        let mut base = 0u32;
        for c in cells {
            let end = base + c.covers.len() as u32;
            while let Some(k) = next.next_if(|k| *k < end) {
                out.push(corners(c, &c.covers[(k - base) as usize]));
            }
            base = end;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(eye: Vec3, dir: Vec3) -> Mat4 {
        Mat4::perspective_rh_gl(65f32.to_radians(), 960.0 / 544.0, 10.0, 20_000.0) * Mat4::look_at_rh(eye, eye + dir, Vec3::Z)
    }

    /// A wall facing along y: two triangles from (x0, z0) to (x1, z1).
    fn wall(b: &mut Batch, y: f32, x: [f32; 2], z: [f32; 2]) {
        let at = (b.vertices.len() / VERTEX_BYTES) as u16;
        for (x, z) in [(x[0], z[0]), (x[1], z[0]), (x[1], z[1]), (x[0], z[1])] {
            nvv_cooked::pack_vertex(&mut b.vertices, [x, y, z], [0.0, -1.0, 0.0], [0.0; 2], [255; 4]);
        }
        b.indices.extend([0, 1, 2, 0, 2, 3].map(|i| at + i));
    }

    fn batch() -> Batch {
        Batch { texture: 0, alpha: AlphaKind::Opaque, alpha_ref: 0, tier: Tier::Large, cell: 0, center: [0.0; 3], radius: 4000.0, vertices: Vec::new(), indices: Vec::new() }
    }

    #[test]
    fn a_wall_hides_what_is_behind_it_and_nothing_else() {
        let mut b = batch();
        // The wall 1000 ahead, with a gap 40 wide in it; behind it, what stands left, before
        // the gap, right, in front, and far out to a side.
        wall(&mut b, 1000.0, [-900.0, -20.0], [-200.0, 600.0]);
        wall(&mut b, 1000.0, [20.0, 900.0], [-200.0, 600.0]);
        let mut s = CellShade::new(Vec3::ZERO);
        s.covers_of(&b);
        s.done();
        let around = |x: f32, y: f32, r: f32| [Vec3::new(x - r, y - r, 0.0), Vec3::new(x + r, y + r, 200.0)];
        s.boxes = vec![around(-300.0, 2000.0, 60.0), around(0.0, 2000.0, 60.0), around(300.0, 2000.0, 60.0), around(300.0, 500.0, 60.0), around(3000.0, 2600.0, 200.0), around(300.0, 1001.0, 60.0)];
        let eye = Vec3::new(0.0, 0.0, 100.0);
        let vp = view(eye, Vec3::Y);
        let mut p = Picture::new(W, H);
        let walls = p.choose(&vp, eye, 20_000.0, [&s].into_iter(), CHOSEN);
        assert_eq!(walls.len(), 4);
        let [_, h] = p.look(&vp, &walls, [&s].into_iter(), 0.0).pop().unwrap();
        assert_eq!((0..6).map(|k| h.has(k)).collect::<Vec<_>>(), [true, false, true, false, false, false]);
        assert_eq!(h.count(), 2);
        // From behind the wall nothing of that side is hidden by it.
        let eye = Vec3::new(0.0, 1500.0, 100.0);
        let [_, h] = p.look(&view(eye, Vec3::Y), &walls, [&s].into_iter(), 0.0).pop().unwrap();
        assert_eq!(h.count(), 0);
        // One whose texture is not there covers nothing; nor does a part with holes.
        let mut gone = CellShade::new(Vec3::ZERO);
        gone.covers_of(&b);
        gone.covers_of(&Batch { alpha: AlphaKind::Test, ..b.clone() });
        assert_eq!(gone.covers.len(), 4);
        gone.drawn_only(|t| t != 0);
        assert!(gone.covers.is_empty());
    }

    /// What a look hides with a drift stays hidden for an eye that has moved so far since; a
    /// box near the wall's edge is not told hidden, and one partly out of the picture only for
    /// a view still within it.
    #[test]
    fn a_look_holds_while_the_eye_moves_a_little() {
        let mut b = batch();
        wall(&mut b, 1000.0, [-1900.0, 0.0], [-900.0, 1200.0]);
        let mut s = CellShade::new(Vec3::ZERO);
        s.covers_of(&b);
        s.done();
        let around = |x: f32, y: f32, r: f32| [Vec3::new(x - r, y - r, 0.0), Vec3::new(x + r, y + r, 200.0)];
        // Well behind it; just hidden by its edge (the eye's line past it is x 0); across the
        // picture's left edge (x -2248 at 2000).
        s.boxes = vec![around(-700.0, 2000.0, 60.0), around(-90.0, 2000.0, 60.0), around(-2200.0, 2000.0, 100.0)];
        let eye = Vec3::new(0.0, 0.0, 100.0);
        let vp = view(eye, Vec3::Y);
        let mut p = Picture::new(W, H);
        let wide = view(eye, Vec3::Y);
        let walls = p.choose(&wide, eye, 20_000.0, [&s].into_iter(), CHOSEN);
        let mut on = |vp: &Mat4, drift: f32| {
            let [t, h] = p.look(vp, &walls, [&s].into_iter(), drift).pop().unwrap();
            [0, 1, 2].map(|k| [h.has(k), t.has(k)])
        };
        let (yes, no, steady_only) = ([true, true], [false, false], [true, false]);
        assert_eq!(on(&vp, 0.0), [yes, yes, steady_only]);
        assert_eq!(on(&vp, 48.0), [yes, no, steady_only]);
        // Indeed, moved to the right, the second comes into sight past the edge.
        assert_eq!(on(&view(eye + Vec3::new(48.0, 0.0, 0.0), Vec3::Y), 0.0)[1], no);
        assert_eq!(on(&view(eye - Vec3::new(48.0, 0.0, 0.0), Vec3::Y), 0.0)[0], yes);
        assert_eq!(on(&view(eye + Vec3::new(48.0, 0.0, 0.0), Vec3::Y), 0.0)[0], yes);
        // A view is within a picture a quarter wider until it has turned a few degrees.
        let picture = Mat4::from_scale(Vec3::new(0.8, 0.8, 1.0)) * vp;
        let within = |deg: f32| {
            let (y, x) = deg.to_radians().sin_cos();
            steady(&view(eye, Vec3::new(y, x, 0.0)).inverse(), eye, &picture, eye)
        };
        assert!(within(0.0) && within(2.0) && !within(9.0) && !within(180.0));
    }

    #[test]
    fn lumps_keep_every_triangle_and_box_them() {
        let mut b = batch();
        for k in 0..900 {
            let (x, y) = ((k * 37 % 60) as f32 * 60.0, (k * 7 % 15) as f32 * 200.0);
            wall(&mut b, y, [x, x + 50.0], [0.0, 50.0]);
        }
        let set = |b: &Batch| {
            let mut t: Vec<[u16; 3]> = b.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
            t.sort();
            t
        };
        let before = set(&b);
        let mut s = CellShade::new(Vec3::ZERO);
        let all = b.indices.len() as u32;
        let (at, list) = s.lumps_of(&mut b, 0, all);
        assert_eq!((at, set(&b) == before, list.len() == s.boxes.len(), list.len() > 6), (0, true, true, true));
        let mut next = 0;
        for (l, bx) in list.iter().zip(&s.boxes) {
            assert_eq!(l.first, next);
            next += l.count;
            for i in l.first..l.first + l.count {
                let p = units(step(&b, b.indices[i as usize]));
                assert!(p.cmpge(bx[0]).all() && p.cmple(bx[1]).all());
            }
        }
        assert_eq!(next, all);
    }

    #[test]
    fn only_stretches_worth_a_draw_call_are_left_out() {
        let l = |first: u32, n: u32| Lump { first, count: n * 3 };
        // 100, 60 hidden, 100, 200 hidden, 100, 40 hidden at the end.
        let lumps = [l(0, 100), l(300, 60), l(480, 100), l(780, 200), l(1380, 100), l(1680, 40)];
        let hidden = Hidden(vec![(1 << 11) | (1 << 13) | (1 << 15)]);
        let mut drawn = Vec::new();
        stretches(&lumps, 10, &hidden, |f, n| drawn.push((f, n)));
        assert_eq!(drawn, [(0, 780), (1380, 300)]);
        drawn.clear();
        stretches(&lumps, 10, &Hidden(vec![0]), |f, n| drawn.push((f, n)));
        assert_eq!(drawn, [(0, 1800)]);
        drawn.clear();
        stretches(&lumps, 10, &Hidden(vec![u64::MAX]), |f, n| drawn.push((f, n)));
        assert!(drawn.is_empty());
    }
}
