//! How far a piece of an open-world square is worth drawing, told by its own size and not by
//! the size of the object it belongs to.
//!
//! The cook gave every object one of three reaches by its bounding sphere: under 150 units
//! (`Tier::Small`) it went out of sight at 2,000, a door leading indoors, a mailbox or a
//! length of picket fence with the bottles and the rubble, though a door is still 40 pixels
//! high there; and a building's every bolt was drawn to the fog, a fraction of a pixel. Here
//! each connected piece of the baked geometry is measured ([`Piece::size`]), and moves to the
//! reach its size deserves. Nothing is added and nothing lost.
//!
//! [`sort`] does it to a cooked square, and to one done already changes nothing: `nvv-cook`
//! calls it as it writes, `nvv-shrink` for squares cooked before.
//!
//! What pays for it is the ground: its painted layers are cooked whole over each quarter of a
//! square, most of their triangles wholly clear (75% of them in a square outside Megaton,
//! 2026-12-27), every one of them worked out and blended over nothing. [`clear_ground`] lets
//! those go as a square is read. (Not in the file: whole layers pack to less than parts.)

use crate::{AlphaKind, Batch, CookedCell, Tier, POS_SCALE, VERTEX_BYTES};
use std::collections::HashMap;

/// A small object's pieces from this size on are drawn as far as a middling object's: at the
/// end of the small ones' reach (2,000 units) they are still 5 pixels across on the Vita. (A
/// slat of a picket fence is 14: under that the slats went and their rails stayed.)
pub const WORTH: f32 = 12.0;
/// A middling object's pieces under this size are drawn no farther than small ones (3 pixels
/// there), and a large object's under [`SCRAP_LARGE`] (2 pixels).
pub const SCRAP: f32 = 8.0;
pub const SCRAP_LARGE: f32 = 5.0;

/// A piece this big of this few triangles is drawn as far as anything in a loaded square: a
/// tree's crossed pictures are two of them, and went out of sight at 4,000 units.
pub const CARD: f32 = 80.0;
pub const CARD_TRIANGLES: usize = 4;

/// Units of a side of the chunks a square's batches are parted by (`nvv_cook::CHUNK`), and of
/// the span they are counted over.
pub const CHUNK: f32 = 1024.0;
const CHUNKS: i32 = 16;

/// One connected piece of a batch.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Its box (the square's own units).
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Its triangles, by their number in the batch, in order.
    pub triangles: Vec<u32>,
}

impl Piece {
    /// Half the side of the square as big as its two longest sides make: what of it can be
    /// seen, so a long thin rod is small and a door is not.
    pub fn size(&self) -> f32 {
        let mut d = [0, 1, 2].map(|k| self.max[k] - self.min[k]);
        d.sort_by(|a, b| b.total_cmp(a));
        (d[0] * d[1].max(1.0)).sqrt() * 0.5
    }
}

/// Vertex `i`'s place, in the format's own steps.
pub fn step(b: &Batch, i: usize) -> [i16; 3] {
    let o = i * VERTEX_BYTES;
    [0, 2, 4].map(|k| b.vertices.get(o + k..o + k + 2).map_or(0, |v| i16::from_le_bytes([v[0], v[1]])))
}

/// Vertex `i`'s place, in units.
pub fn place(b: &Batch, i: usize) -> [f32; 3] {
    step(b, i).map(|v| v as f32 * POS_SCALE)
}

fn root(of: &mut [u32], mut a: u32) -> u32 {
    while of[a as usize] != a {
        of[a as usize] = of[of[a as usize] as usize];
        a = of[a as usize];
    }
    a
}

/// The connected pieces of `b`: triangles that share a corner's place, whatever normals or
/// texture places part its vertices. In the order of their first triangles.
pub fn pieces(b: &Batch) -> Vec<Piece> {
    let n = b.vertex_count();
    let mut known: HashMap<[i16; 3], u32> = HashMap::with_capacity(n);
    let corner: Vec<u32> = (0..n)
        .map(|i| {
            let next = known.len() as u32;
            *known.entry(step(b, i)).or_insert(next)
        })
        .collect();
    let mut of: Vec<u32> = (0..known.len() as u32).collect();
    let whole = |t: &[u16]| t.iter().all(|i| (*i as usize) < n);
    for t in b.indices.chunks_exact(3).filter(|t| whole(t)) {
        let a = root(&mut of, corner[t[0] as usize]);
        for &i in &t[1..] {
            let c = root(&mut of, corner[i as usize]);
            of[c as usize] = a;
        }
    }
    let mut at: HashMap<u32, usize> = HashMap::new();
    let mut out: Vec<Piece> = Vec::new();
    for (k, t) in b.indices.chunks_exact(3).enumerate().filter(|(_, t)| whole(t)) {
        let r = root(&mut of, corner[t[0] as usize]);
        let i = *at.entry(r).or_insert_with(|| {
            out.push(Piece { min: [f32::MAX; 3], max: [f32::MIN; 3], triangles: Vec::new() });
            out.len() - 1
        });
        let p = &mut out[i];
        p.triangles.push(k as u32);
        for &v in t {
            let v = place(b, v as usize);
            for k in 0..3 {
                p.min[k] = p.min[k].min(v[k]);
                p.max[k] = p.max[k].max(v[k]);
            }
        }
    }
    out
}

/// The reach a piece of `size` and `n` triangles deserves in an object of `tier`.
fn deserves(tier: Tier, size: f32, n: usize) -> Tier {
    match tier {
        Tier::Small | Tier::Medium if size >= CARD && n <= CARD_TRIANGLES => Tier::Large,
        Tier::Small if size >= WORTH => Tier::Medium,
        Tier::Medium if size < SCRAP => Tier::Small,
        Tier::Large if size < SCRAP_LARGE => Tier::Small,
        t => t,
    }
}

/// The triangles of `b` that `keep` says, with the vertices they use, both in the order they
/// had (the ground's grid packs to nothing in its own order and to a third more out of it),
/// and their bounds. None when none is kept.
pub fn part_of(b: &Batch, keep: impl Fn(usize) -> bool) -> Option<Batch> {
    let n = b.vertex_count();
    let whole = |t: &[u16]| t.iter().all(|i| (*i as usize) < n);
    let mut to = vec![u16::MAX; n];
    let mut indices = Vec::new();
    for (_, t) in b.indices.chunks_exact(3).enumerate().filter(|(k, t)| whole(t) && keep(*k)) {
        t.iter().for_each(|i| to[*i as usize] = 0);
        indices.extend_from_slice(t);
    }
    let mut vertices = Vec::new();
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (i, slot) in to.iter_mut().enumerate().filter(|(_, s)| **s == 0) {
        *slot = (vertices.len() / VERTEX_BYTES) as u16;
        vertices.extend_from_slice(&b.vertices[i * VERTEX_BYTES..(i + 1) * VERTEX_BYTES]);
        let p = place(b, i);
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    indices.iter_mut().for_each(|i| *i = to[*i as usize]);
    if indices.is_empty() {
        return None;
    }
    let center = [0, 1, 2].map(|k| (lo[k] + hi[k]) * 0.5);
    let radius = [0, 1, 2].map(|k| (hi[k] - lo[k]).powi(2)).iter().sum::<f32>().sqrt() * 0.5;
    Some(Batch { texture: b.texture, alpha: b.alpha, alpha_ref: b.alpha_ref, tier: b.tier, cell: b.cell, center, radius, vertices, indices })
}

/// What [`sort`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sorted {
    /// Triangles drawn farther than they were, and nearer.
    pub farther: usize,
    pub nearer: usize,
}

impl Sorted {
    pub fn changed(&self) -> bool {
        *self != Sorted::default()
    }
}

/// Triangles [`clear_ground`] let go of, for the log.
pub static CLEARED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Lets go of the wholly clear triangles of the ground's painted layers, and says how many.
/// What is drawn is the same to the pixel.
pub fn clear_ground(cell: &mut CookedCell) -> usize {
    let mut gone = 0;
    cell.batches.retain_mut(|b| {
        if b.tier != Tier::TerrainLayer || b.alpha != AlphaKind::Blend {
            return true;
        }
        let clear = |k: usize| b.indices[k * 3..k * 3 + 3].iter().all(|i| b.vertices.get(*i as usize * VERTEX_BYTES + 23) == Some(&0));
        let n = (0..b.indices.len() / 3).filter(|k| clear(*k)).count();
        gone += n;
        if n == 0 {
            return true;
        }
        match part_of(b, |k| !clear(k)) {
            Some(p) => {
                *b = p;
                true
            }
            None => false,
        }
    });
    CLEARED.fetch_add(gone, std::sync::atomic::Ordering::Relaxed);
    gone
}

/// Gives every piece of an open-world square the reach its size deserves. Done again it
/// changes nothing.
pub fn sort(cell: &mut CookedCell) -> Sorted {
    let mut done = Sorted::default();
    let mut out = Vec::with_capacity(cell.batches.len() + cell.batches.len() / 4);
    for mut b in std::mem::take(&mut cell.batches) {
        let n = b.indices.len() / 3;
        match b.tier {
            Tier::TerrainBase | Tier::TerrainLayer => out.push(b),
            // What is blended is drawn in order: left as it is.
            _ if !matches!(b.alpha, AlphaKind::Opaque | AlphaKind::Test) => out.push(b),
            was => {
                let mut to = vec![was; n];
                for p in pieces(&b) {
                    let t = deserves(was, p.size(), p.triangles.len());
                    if t != was {
                        p.triangles.iter().for_each(|k| to[*k as usize] = t);
                    }
                }
                let moved = to.iter().filter(|t| **t != was).count();
                match moved {
                    0 => {
                        out.push(b);
                        continue;
                    }
                    _ => {
                        let near = to.iter().filter(|t| **t != was && **t == Tier::Small).count();
                        done.nearer += near;
                        done.farther += moved - near;
                    }
                }
                if moved == n {
                    b.tier = to[0];
                    out.push(b);
                    continue;
                }
                for tier in [Tier::Large, Tier::Medium, Tier::Small] {
                    out.extend(part_of(&b, |k| to[k] == tier).map(|p| Batch { tier, ..p }));
                }
            }
        }
    }
    cell.batches = out;
    done
}

/// How far `camera` is from the middle of a square's chunk `chunk` ([`Batch::cell`]), the
/// square's origin at `origin`: what a loaded square's middling things and their far
/// stand-ins (`mid`) change places by, so that one goes as the other comes. On the ground;
/// from high above, by the height too.
pub fn chunk_away(origin: [f32; 3], chunk: u8, camera: [f32; 3]) -> f32 {
    let mid = |k: i32| (k as f32 + 0.5 - CHUNKS as f32 * 0.5) * CHUNK;
    let (x, y) = (origin[0] + mid(chunk as i32 % CHUNKS) - camera[0], origin[1] + mid(chunk as i32 / CHUNKS) - camera[1]);
    let z = ((camera[2] - origin[2]).abs() - 1024.0).max(0.0);
    (x * x + y * y + z * z).sqrt()
}

/// The chunk a point `local` units from its square's origin lies in.
pub fn chunk_at(local: [f32; 2]) -> u8 {
    let k = |v: f32| ((v / CHUNK).floor() as i32 + CHUNKS / 2).clamp(0, CHUNKS - 1);
    (k(local[1]) * CHUNKS + k(local[0])) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{pack_vertex, NO_TEXTURE};

    /// A batch of flat rectangles, each `(corner, across, up)`.
    fn batch(tier: Tier, alpha: AlphaKind, quads: &[([f32; 3], [f32; 3], [f32; 3], [u8; 4])]) -> Batch {
        let mut b = Batch { texture: NO_TEXTURE, alpha, alpha_ref: 0, tier, cell: 0x77, center: [0.0; 3], radius: 0.0, vertices: Vec::new(), indices: Vec::new() };
        for (at, a, u, alphas) in quads {
            let base = b.vertex_count() as u16;
            for (k, (x, y)) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].into_iter().enumerate() {
                pack_vertex(&mut b.vertices, [0, 1, 2].map(|i| at[i] + a[i] * x + u[i] * y), [0.0, 0.0, 1.0], [x, y], [255, 255, 255, alphas[k]]);
            }
            b.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        }
        b
    }

    fn triangles(c: &CookedCell, tier: Tier) -> usize {
        c.batches.iter().filter(|b| b.tier == tier).map(|b| b.indices.len() / 3).sum()
    }

    #[test]
    fn a_door_is_drawn_farther_and_a_buildings_bolts_are_not_and_nothing_is_lost() {
        let s = [255; 4];
        let door = ([0.0, 0.0, 0.0], [90.0, 0.0, 0.0], [0.0, 0.0, 190.0], s);
        let bottle = ([300.0, 0.0, 0.0], [8.0, 0.0, 0.0], [0.0, 0.0, 24.0], s);
        let bolt = ([0.0, 50.0, 0.0], [6.0, 0.0, 0.0], [0.0, 0.0, 6.0], s);
        let wall = ([0.0, 80.0, 0.0], [900.0, 0.0, 0.0], [0.0, 0.0, 600.0], s);
        let mut c = CookedCell {
            batches: vec![batch(Tier::Small, AlphaKind::Opaque, &[bottle, door]), batch(Tier::Large, AlphaKind::Test, &[wall, bolt]), batch(Tier::Small, AlphaKind::Blend, &[door])],
            ..Default::default()
        };
        let did = sort(&mut c);
        assert_eq!(did, Sorted { farther: 2, nearer: 2 });
        assert_eq!((triangles(&c, Tier::Large), triangles(&c, Tier::Medium), triangles(&c, Tier::Small)), (2, 2, 2 + 2 + 2));
        let far = c.batches.iter().find(|b| b.tier == Tier::Medium).unwrap();
        assert_eq!((far.center, far.cell, far.vertex_count()), ([45.0, 0.0, 95.0], 0x77, 4));
        // A tree's picture, as far as the walls.
        let mut tree = CookedCell { batches: vec![batch(Tier::Medium, AlphaKind::Test, &[([0.0; 3], [300.0, 0.0, 0.0], [0.0, 0.0, 420.0], s)])], ..Default::default() };
        assert_eq!((sort(&mut tree), tree.batches[0].tier), (Sorted { farther: 2, nearer: 0 }, Tier::Large));
        // The same again: as it was.
        let was = c.batches.iter().map(|b| (b.tier, b.vertices.clone(), b.indices.clone())).collect::<Vec<_>>();
        assert!(!sort(&mut c).changed());
        assert_eq!(was, c.batches.iter().map(|b| (b.tier, b.vertices.clone(), b.indices.clone())).collect::<Vec<_>>());
    }

    #[test]
    fn only_what_of_the_ground_is_wholly_clear_goes() {
        let q = |x: f32, a: [u8; 4]| ([x, 0.0, 0.0], [128.0, 0.0, 0.0], [0.0, 128.0, 0.0], a);
        let mut c = CookedCell {
            batches: vec![batch(Tier::TerrainLayer, AlphaKind::Blend, &[q(0.0, [0; 4]), q(128.0, [0, 1, 0, 0]), q(256.0, [9; 4])]), batch(Tier::TerrainLayer, AlphaKind::Blend, &[q(0.0, [0; 4])])],
            ..Default::default()
        };
        // The second's triangle without its one faint corner is clear too.
        assert!(!sort(&mut c).changed());
        assert_eq!(clear_ground(&mut c), 2 + 1 + 2);
        assert_eq!((c.batches.len(), triangles(&c, Tier::TerrainLayer)), (1, 3));
        // Those left lie where they did.
        assert_eq!((c.batches[0].center, clear_ground(&mut c)), ([256.0, 64.0, 0.0], 0));
    }

    #[test]
    fn chunks_are_where_the_cook_puts_them() {
        assert_eq!(chunk_at([-2048.0, -2048.0]), 6 * 16 + 6);
        assert_eq!(chunk_at([2047.0, 0.0]), 8 * 16 + 9);
        let o = [2048.0, 2048.0, 100.0];
        assert_eq!(chunk_away(o, chunk_at([-2000.0, -2000.0]), [512.0, 512.0, 900.0]), 0.0);
        assert_eq!(chunk_away(o, chunk_at([2000.0, -2000.0]), [512.0, 512.0, 900.0]), 3072.0);
        assert!(chunk_away(o, chunk_at([-2000.0, -2000.0]), [512.0, 512.0, 6124.0]) == 5000.0);
    }
}
