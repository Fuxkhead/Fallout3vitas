//! Which flat things of a cell lie on something else: posters, papers, painted signs, rugs,
//! cracks.
//!
//! A cooked cell keeps its vertices in steps of half a unit ([`nvv_cooked::POS_SCALE`]). A
//! poster hangs a fraction of a unit off its wall, so on any wall that is not square to the
//! grid the two are rounded apart and into each other, and the poster comes through in
//! patches that change with every step the player takes: the flicker that was left after the
//! ones told by their texture's name were pulled toward the eye ([`crate::sheet_pull`]). Here
//! they are told by what they are: an island of a few triangles in one plane, with nothing of
//! its own standing off it (a box's side is no poster), lying at most two units in front of a
//! bigger surface of another texture that faces the same way.

use nvv_cooked::{AlphaKind, Batch, Tier, POS_SCALE, VERTEX_BYTES};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// [`Batch::alpha_ref`] of a solid batch of such things: on solid walls, and on ones that are
/// themselves cut out (drawn nearer already). A cut-out one's is odd: every other cut-out
/// batch's is made even as it is read ([`tidy`]), a step of 1 in 255 nobody sees.
pub const SHEET: u8 = 2;
pub const SHEET_ON_CUT: u8 = 3;

/// Islands looked at: their area (square units) and triangles.
const AREA: std::ops::Range<f32> = 150.0..90_000.0;
const MOST_TRIANGLES: u32 = 128;
/// How far off its plane an island's vertices may be, rounded as they are (units).
const FLAT: f32 = 1.0;
/// How far in front of the surface it lies on, rounded: a little behind, to two units before.
const BEFORE: std::ops::RangeInclusive<f32> = -0.3..=2.0;
/// The surface is this much bigger than what lies on it, at least.
const BIGGER: f32 = 1.2;
/// The least area worth a batch of its own, and those a cell may get: each is a draw call.
const WORTH: f32 = 400.0;
pub const MOST_OUTSIDE: usize = 6;
pub const MOST_INSIDE: usize = 16;

type V = glam::Vec3;

/// Makes room for the mark: no cut-out batch is odd until [`part`] says so.
pub fn tidy(b: &mut Batch) {
    if b.alpha == AlphaKind::Test {
        b.alpha_ref = (b.alpha_ref & !1).max(2);
    }
}

/// How far `b` is pulled toward the eye ([`crate::GpuPart::pull`]) when it was parted as flat
/// things lying on others: a step more than what they lie on.
pub fn pull(b: &Batch) -> Option<u8> {
    match b.alpha {
        AlphaKind::Opaque if b.alpha_ref == SHEET => Some(1),
        AlphaKind::Opaque if b.alpha_ref == SHEET_ON_CUT => Some(2),
        AlphaKind::Test if b.alpha_ref & 1 == 1 => Some(2),
        _ => None,
    }
}

fn object(b: &Batch) -> bool {
    matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small) && matches!(b.alpha, AlphaKind::Opaque | AlphaKind::Test)
}

fn raw(b: &Batch, i: u16) -> [i16; 3] {
    let o = i as usize * VERTEX_BYTES;
    let at = |k: usize| b.vertices.get(o + k * 2..o + k * 2 + 2).map_or(0, |v| i16::from_le_bytes([v[0], v[1]]));
    [at(0), at(1), at(2)]
}

fn pos(p: [i16; 3]) -> V {
    V::new(p[0] as f32, p[1] as f32, p[2] as f32) * POS_SCALE
}

struct Tri {
    p: [V; 3],
    /// Its normal (zero for one with no area) and area.
    n: V,
    area: f32,
    island: u32,
}

struct Island {
    area: f32,
    count: u32,
    n: V,
    at: V,
    flat: bool,
    centre: V,
}

/// A batch's triangles and the islands they make (joined where they share a vertex).
fn islands(b: &Batch) -> (Vec<Tri>, Vec<Island>) {
    let nv = b.vertices.len() / VERTEX_BYTES;
    let mut up: Vec<u16> = (0..nv.min(65_536)).map(|i| i as u16).collect();
    fn root(up: &mut [u16], mut i: u16) -> u16 {
        while up[i as usize] != i {
            up[i as usize] = up[up[i as usize] as usize];
            i = up[i as usize];
        }
        i
    }
    let ok = |t: &[u16]| t.iter().all(|&i| (i as usize) < nv);
    for t in b.indices.chunks_exact(3).filter(|t| ok(t)) {
        let (a, c, d) = (root(&mut up, t[0]), root(&mut up, t[1]), root(&mut up, t[2]));
        let m = a.min(c).min(d);
        for r in [a, c, d] {
            up[r as usize] = m;
        }
    }
    let mut number = vec![u32::MAX; nv];
    let mut list: Vec<Island> = Vec::new();
    let mut tris = Vec::with_capacity(b.indices.len() / 3);
    for t in b.indices.chunks_exact(3) {
        if !ok(t) {
            tris.push(Tri { p: [V::ZERO; 3], n: V::ZERO, area: 0.0, island: u32::MAX });
            continue;
        }
        let p = [pos(raw(b, t[0])), pos(raw(b, t[1])), pos(raw(b, t[2]))];
        let c = (p[1] - p[0]).cross(p[2] - p[0]);
        let len = c.length();
        let (n, area) = if len > 1e-3 { (c / len, len * 0.5) } else { (V::ZERO, 0.0) };
        let r = root(&mut up, t[0]) as usize;
        if number[r] == u32::MAX {
            number[r] = list.len() as u32;
            list.push(Island { area: 0.0, count: 0, n: V::ZERO, at: p[0], flat: true, centre: V::ZERO });
        }
        let i = &mut list[number[r] as usize];
        i.area += area;
        i.count += 1;
        i.n += c;
        i.centre += (p[0] + p[1] + p[2]) / 3.0 * area;
        tris.push(Tri { p, n, area, island: number[r] });
    }
    for i in &mut list {
        i.n = i.n.normalize_or_zero();
        i.centre = if i.area > 0.0 { i.centre / i.area } else { i.at };
        i.flat = i.n != V::ZERO;
    }
    for t in tris.iter().filter(|t| t.area > 0.0) {
        let i = &mut list[t.island as usize];
        // Small slivers turn a good deal by their rounding: only their place counts.
        i.flat &= (t.area < 30.0 || t.n.dot(i.n) > 0.97) && t.p.iter().all(|p| (*p - i.centre).dot(i.n).abs() <= FLAT);
    }
    (tris, list)
}

struct Candidate {
    batch: usize,
    island: u32,
    texture: u16,
    n: V,
    area: f32,
    /// Points on it, and which lie on something bigger.
    points: Vec<V>,
    on: u32,
    /// Something it lies on is cut out.
    on_cut: bool,
}

fn inside(p: V, t: &Tri) -> bool {
    (0..3).all(|k| {
        let (a, b) = (t.p[k], t.p[(k + 1) % 3]);
        (b - a).cross(p - a).dot(t.n) >= -1.0
    })
}

const GRID: f32 = 128.0;

fn square(p: V) -> (i32, i32, i32) {
    ((p.x / GRID).floor() as i32, (p.y / GRID).floor() as i32, (p.z / GRID).floor() as i32)
}

/// By batch, by triangle: whether it is of something flat lying on something else (batches
/// with none: empty), and whether any of that is cut out. `known` are the textures told by their name already.
fn find(batches: &[Batch], known: &dyn Fn(u16) -> bool) -> Vec<(Vec<bool>, bool)> {
    let look: Vec<Option<(Vec<Tri>, Vec<Island>)>> = batches.iter().map(|b| (object(b) || b.tier == Tier::TerrainBase).then(|| islands(b))).collect();
    let mut found: Vec<Candidate> = Vec::new();
    for (k, b) in batches.iter().enumerate().filter(|(_, b)| object(b) && !known(b.texture)) {
        let Some((tris, list)) = &look[k] else { continue };
        let may: Vec<bool> = list.iter().map(|i| i.flat && AREA.contains(&i.area) && i.count <= MOST_TRIANGLES).collect();
        if !may.iter().any(|m| *m) {
            continue;
        }
        // The corners of what may be flat, and which are shared with a triangle standing off
        // it: the side of a box or a plank, not a poster.
        let mut corners: HashMap<[i16; 3], (u32, bool), Quick> = HashMap::default();
        for (t, ix) in tris.iter().zip(b.indices.chunks_exact(3)).filter(|(t, _)| t.island != u32::MAX && may[t.island as usize]) {
            for &i in ix {
                corners.entry(raw(b, i)).or_insert((t.island, false));
            }
        }
        for (t, ix) in tris.iter().zip(b.indices.chunks_exact(3)).filter(|(t, _)| t.area > 1.0) {
            for &i in ix {
                if let Some(c) = corners.get_mut(&raw(b, i)) {
                    c.1 |= list[c.0 as usize].n.dot(t.n).abs() < 0.9;
                }
            }
        }
        let mut touched = vec![(0u32, 0u32); list.len()];
        for (i, t) in corners.values() {
            touched[*i as usize].0 += 1;
            touched[*i as usize].1 += u32::from(*t);
        }
        let mut points: BTreeMap<u32, Vec<V>> = BTreeMap::new();
        for t in tris.iter().filter(|t| t.area > 0.0 && may[t.island as usize]) {
            let v = points.entry(t.island).or_default();
            if v.len() < 8 {
                v.push((t.p[0] + t.p[1] + t.p[2]) / 3.0);
            }
        }
        for (i, points) in points {
            let (all, off) = touched[i as usize];
            if off * 2 < all.max(1) {
                let l = &list[i as usize];
                found.push(Candidate { batch: k, island: i, texture: b.texture, n: l.n, area: l.area, points, on: 0, on_cut: false });
            }
        }
    }
    let mut out: Vec<(Vec<bool>, bool)> = vec![(Vec::new(), false); batches.len()];
    if found.is_empty() {
        return out;
    }
    let mut squares: HashMap<(i32, i32, i32), Vec<(u32, u8)>, Quick> = HashMap::default();
    let mut points = 0usize;
    for (c, f) in found.iter().enumerate() {
        for (j, p) in f.points.iter().enumerate() {
            squares.entry(square(*p)).or_default().push((c as u32, j as u8));
            points += 1;
        }
    }
    for (k, b) in batches.iter().enumerate() {
        let Some((tris, list)) = &look[k] else { continue };
        let ground = b.tier == Tier::TerrainBase;
        let cut = !ground && (b.alpha == AlphaKind::Test || b.alpha_ref == crate::cutout::WAS_CUTOUT);
        for t in tris.iter().filter(|t| t.area > 20.0) {
            let area = if ground { f32::MAX } else { list[t.island as usize].area };
            let mut check = |c: u32, j: u8| {
                let f = &mut found[c as usize];
                if f.on & (1 << j) != 0 || (!ground && f.texture == b.texture) || area < f.area * BIGGER || t.n.dot(f.n) < if ground { 0.95 } else { 0.985 } {
                    return;
                }
                let p = f.points[j as usize];
                if BEFORE.contains(&(p - t.p[0]).dot(t.n)) && inside(p, t) {
                    f.on |= 1 << j;
                    f.on_cut |= cut;
                }
            };
            let (lo, hi) = (t.p[0].min(t.p[1]).min(t.p[2]) - 2.0, t.p[0].max(t.p[1]).max(t.p[2]) + 2.0);
            let (a, z) = (square(lo), square(hi));
            let many = (z.0 - a.0 + 1) as usize * (z.1 - a.1 + 1) as usize * (z.2 - a.2 + 1) as usize;
            if many > points {
                for list in squares.values() {
                    for &(c, j) in list {
                        check(c, j);
                    }
                }
                continue;
            }
            for x in a.0..=z.0 {
                for y in a.1..=z.1 {
                    for w in a.2..=z.2 {
                        if let Some(list) = squares.get(&(x, y, w)) {
                            for &(c, j) in list {
                                check(c, j);
                            }
                        }
                    }
                }
            }
        }
    }
    for f in found.iter().filter(|f| f.on.count_ones() as usize * 2 >= f.points.len()) {
        let Some((tris, _)) = &look[f.batch] else { continue };
        let (m, on_cut) = &mut out[f.batch];
        *on_cut |= f.on_cut;
        if m.is_empty() {
            m.resize(tris.len(), false);
        }
        for (t, m) in tris.iter().zip(m.iter_mut()) {
            *m |= t.island == f.island;
        }
    }
    out
}

/// A quick hash for the small keys here (the default one costs the Vita several times more).
#[derive(Default, Clone)]
pub struct QuickHash(u64);

impl std::hash::Hasher for QuickHash {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 29)
    }
    fn write(&mut self, b: &[u8]) {
        for c in b.chunks(8) {
            let mut v = [0u8; 8];
            v[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(v));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(23) ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    fn write_i32(&mut self, v: i32) {
        self.write_u64(v as u32 as u64);
    }
    fn write_i16(&mut self, v: i16) {
        self.write_u64(v as u16 as u64);
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
}

pub type Quick = std::hash::BuildHasherDefault<QuickHash>;

/// The textures found to lie on others and how many triangles of them, since the start.
static FOUND: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// Those of [`part`]'s finds not told yet: texture and triangles.
pub fn take_found() -> Vec<(String, usize)> {
    let mut f = FOUND.lock().unwrap_or_else(|p| p.into_inner());
    let new: Vec<(String, usize)> = f.iter().filter(|(_, n)| **n > 0).map(|(k, n)| (k.clone(), *n)).collect();
    // Kept with nothing left to tell, so each is told once.
    f.values_mut().for_each(|n| *n = 0);
    new
}

fn note(name: &str, triangles: usize) {
    let mut f = FOUND.lock().unwrap_or_else(|p| p.into_inner());
    if !f.contains_key(name) && f.len() < 400 {
        f.insert(name.to_string(), triangles);
    }
}

/// Parts the flat things that lie on others from the rest of a cell's batches (`names` its
/// textures), those with the most to show first, at most `most` textures of them; a batch
/// that is nothing else is marked whole.
pub fn part(batches: Vec<Batch>, names: &[String], most: usize) -> Vec<Batch> {
    let known = |t: u16| names.get(t as usize).is_none_or(|n| crate::sheet_pull(n, crate::Alpha::Opaque) > 1);
    let marks = find(&batches, &known);
    if marks.iter().all(|m| m.0.is_empty()) {
        return batches;
    }
    // What each texture has to show.
    let mut area: BTreeMap<u16, f32> = BTreeMap::new();
    for (b, m) in batches.iter().zip(&marks).filter(|(_, m)| !m.0.is_empty()) {
        let sum: f32 = b.indices.chunks_exact(3).zip(&m.0).filter(|(_, m)| **m).map(|(t, _)| {
            let p = [pos(raw(b, t[0])), pos(raw(b, t[1])), pos(raw(b, t[2]))];
            (p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5
        }).sum();
        *area.entry(b.texture).or_default() += sum;
    }
    let mut order: Vec<(u16, f32)> = area.into_iter().filter(|(_, a)| *a >= WORTH).collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));
    order.truncate(most);
    let mut out = Vec::with_capacity(batches.len() + order.len());
    for (mut b, (m, on_cut)) in batches.into_iter().zip(marks) {
        let n = m.iter().filter(|m| **m).count();
        if n == 0 || !order.iter().any(|o| o.0 == b.texture) {
            out.push(b);
            continue;
        }
        if let Some(name) = names.get(b.texture as usize) {
            note(name, n);
        }
        let mark = |b: &mut Batch| match b.alpha {
            AlphaKind::Test => b.alpha_ref |= 1,
            _ => b.alpha_ref = if on_cut || b.alpha_ref == crate::cutout::WAS_CUTOUT { SHEET_ON_CUT } else { SHEET },
        };
        if n == m.len() {
            mark(&mut b);
            out.push(b);
            continue;
        }
        let take = |want: bool| {
            let mut to = vec![u16::MAX; b.vertices.len() / VERTEX_BYTES];
            let (mut vertices, mut indices) = (Vec::new(), Vec::new());
            for (t, _) in b.indices.chunks_exact(3).zip(&m).filter(|(_, m)| **m == want) {
                for &i in t {
                    let Some(slot) = to.get_mut(i as usize) else { continue };
                    if *slot == u16::MAX {
                        *slot = (vertices.len() / VERTEX_BYTES) as u16;
                        vertices.extend_from_slice(&b.vertices[i as usize * VERTEX_BYTES..(i as usize + 1) * VERTEX_BYTES]);
                    }
                    indices.push(*slot);
                }
            }
            (vertices, indices)
        };
        let ((fv, fi), (rv, ri)) = (take(true), take(false));
        let mut flat = Batch { texture: b.texture, alpha: b.alpha, alpha_ref: b.alpha_ref, tier: b.tier, cell: b.cell, center: b.center, radius: b.radius, vertices: fv, indices: fi };
        mark(&mut flat);
        (b.vertices, b.indices) = (rv, ri);
        out.push(b);
        out.push(flat);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quad `w` by `h` about `at`, facing `n`, its vertices rounded as a cooked cell's.
    fn quad(v: &mut Vec<u8>, ix: &mut Vec<u16>, at: V, n: V, w: f32, h: f32) {
        let side = V::Z.cross(n).normalize_or(V::X);
        let up = n.cross(side);
        let base = (v.len() / VERTEX_BYTES) as u16;
        for (x, y) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            let p = at + side * (x * w) + up * (y * h);
            nvv_cooked::pack_vertex(v, p.to_array(), n.to_array(), [x, y], [255; 4]);
        }
        ix.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }

    fn batch(texture: u16, quads: &[(V, V, f32, f32)]) -> Batch {
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for &(at, n, w, h) in quads {
            quad(&mut vertices, &mut indices, at, n, w, h);
        }
        Batch { texture, alpha: AlphaKind::Opaque, alpha_ref: 0, tier: Tier::Large, cell: 0, center: [0.0; 3], radius: 500.0, vertices, indices }
    }

    fn names() -> Vec<String> {
        ["textures\\wall.dds", "textures\\notice.dds", "textures\\crate.dds"].map(String::from).to_vec()
    }

    #[test]
    fn a_notice_on_a_slanted_wall_is_found_and_nothing_else_is() {
        let n = V::new(0.36, 0.9, 0.1).normalize();
        let at = V::new(310.0, -220.0, 128.0);
        let wall = batch(0, &[(at, n, 512.0, 256.0)]);
        // A notice 0.4 units off it, one 6 off, one behind it, and one off its edge.
        let side = V::Z.cross(n).normalize();
        let notices = batch(1, &[
            (at + n * 0.4 + side * 40.0, n, 40.0, 60.0),
            (at + n * 6.0 - side * 60.0, n, 40.0, 60.0),
            (at - n * 1.5 - side * 130.0, n, 40.0, 60.0),
            (at + n * 0.4 + side * 330.0, n, 40.0, 60.0),
        ]);
        let m = find(&[wall.clone(), notices.clone()], &|_| false);
        assert!(m[0].0.is_empty());
        assert_eq!(m[1].0, [true, true, false, false, false, false, false, false]);
        let out = part(vec![wall, notices], &names(), 6);
        assert_eq!(out.iter().map(|b| (b.texture, b.indices.len() / 3, pull(b).is_some())).collect::<Vec<_>>(), [(0, 2, false), (1, 6, false), (1, 2, true)]);
        // On solid a step nearer, on a cut-out wall (drawn a step nearer itself) two.
        assert_eq!(pull(&out[2]), Some(1));
        let wall = Batch { alpha_ref: crate::cutout::WAS_CUTOUT, ..out[0].clone() };
        assert_eq!(part(vec![wall, out[2].clone()], &names(), 6).last().and_then(pull), Some(2));
        assert!(take_found().iter().any(|(n, _)| n.contains("notice")));
    }

    #[test]
    fn a_boxs_side_flush_with_a_wall_is_no_sheet() {
        // Six sides about (0, 30, 50), one of them in the wall's plane and facing as it does.
        let wall = batch(0, &[(V::new(0.0, 0.0, 100.0), V::Y, 400.0, 200.0)]);
        let c = V::new(0.0, -29.5, 50.0);
        let box_ = batch(2, &[V::X, V::Y, V::Z, -V::X, -V::Y, -V::Z].map(|n| (c + n * 30.0, n, 60.0, 60.0)));
        assert!(find(&[wall, box_], &|_| false)[1].0.is_empty());
    }

    #[test]
    fn a_rug_on_the_ground_is_and_a_floor_of_the_same_make_is_not() {
        let mut land = batch(0, &[(V::ZERO, V::Z, 1024.0, 1024.0)]);
        land.tier = Tier::TerrainBase;
        let rug = batch(1, &[(V::new(100.0, 50.0, 0.3), V::Z, 120.0, 80.0)]);
        assert_eq!(find(&[land, rug.clone()], &|_| false)[1].0, [true, true]);
        // Two plates of one texture that overlap: nothing to tell apart.
        let floor = batch(1, &[(V::ZERO, V::Z, 1024.0, 1024.0)]);
        assert!(find(&[floor, rug.clone()], &|_| false).iter().all(|m| m.0.is_empty()));
        // One told by its name already is left alone; a cut-out one is marked by its odd ref.
        assert!(find(&[batch(0, &[(V::ZERO, V::Z, 1024.0, 1024.0)]), rug.clone()], &|t| t == 1)[1].0.is_empty());
        let mut cut = Batch { alpha: AlphaKind::Test, alpha_ref: 127, ..rug };
        tidy(&mut cut);
        assert!(pull(&cut).is_none() && cut.alpha_ref == 126);
        let out = part(vec![batch(0, &[(V::ZERO, V::Z, 1024.0, 1024.0)]), cut], &names(), 6);
        assert!(out.len() == 2 && pull(&out[1]) == Some(2) && out[1].alpha_ref == 127);
    }

    /// Prints how long a big cell takes here (the Vita is some twenty times slower).
    #[test]
    fn a_big_cell_is_looked_through_quickly() {
        let mut walls = Vec::new();
        let mut notes = Vec::new();
        for i in 0..6000 {
            let n = V::new((i as f32 * 0.7).cos(), (i as f32 * 0.7).sin(), 0.0);
            let at = V::new((i % 70) as f32 * 55.0 - 1900.0, (i / 70) as f32 * 45.0 - 1900.0, 100.0);
            walls.push((at, n, 200.0, 200.0));
            if i % 8 == 0 {
                notes.push((at + n * 0.4, n, 30.0, 40.0));
            }
        }
        let b = [batch(0, &walls), batch(1, &notes)];
        let t = std::time::Instant::now();
        let m = find(&b, &|_| false);
        let found = m[1].0.iter().filter(|m| **m).count();
        println!("{} triangles, {} found, {:.2} ms", (walls.len() + notes.len()) * 2, found, t.elapsed().as_secs_f32() * 1000.0);
        assert!(found > notes.len());
    }
}
