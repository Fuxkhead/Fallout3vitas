//! The ways over a whole worldspace, for those who walk across it: Fallout 3's Dad from Vault
//! 112 to Rivet City, the scientists to the Jefferson Memorial, Leroy Walker to the Temple of
//! the Union. The Vita holds the navmesh of the cells about the player only
//! (`nvv-navpieces`), so nobody could plan a walk past them. The PC, which has all of it, cooks
//! a net: a place on the ground every half cell or so, and from each to its neighbours the
//! way a walker goes, point by point (`cooked/nav/net.bin`). A trip is planned over the net on
//! a worker ([`route`]) and read from the card there: only its points stay in memory.
//!
//! The file, little-endian:
//!
//! ```text
//! "NVNET1\0\0"  u32 worlds, each: u32 id, u32 nodes, u32 links, u64 where its tables start
//! tables: nodes x 3 i32 (x y z), nodes + 1 u32 (each node's first link), links x 12 bytes:
//!         u32 to, u32 length (units), u32 the way (its number of points in the low 8 bits,
//!         bit 8 walked backwards, the rest its place in the ways' part, in points)
//! u64 where the ways' part starts, at the file's end: points of 3 i16 from the node the
//!         way was cooked from
//! ```

use glam::Vec3;
use std::collections::BinaryHeap;
use std::io::{Read, Seek, SeekFrom, Write};

const MAGIC: &[u8; 8] = b"NVNET1\0\0";

/// A link while it is made: from, to, its length, the points between the two nodes.
pub struct Way {
    pub from: usize,
    pub to: usize,
    pub length: f32,
    pub points: Vec<Vec3>,
}

/// One world's net while it is made.
pub struct Net {
    pub world: u32,
    pub nodes: Vec<Vec3>,
    pub ways: Vec<Way>,
}

/// Writes the nets of `nets`.
pub fn write(nets: &[Net], out: &mut (impl Write + Seek)) -> std::io::Result<()> {
    let mut points: Vec<[i16; 3]> = Vec::new();
    let mut tables: Vec<Vec<u8>> = Vec::new();
    let mut counts = Vec::new();
    for n in nets {
        let mut links: Vec<Vec<(u32, u32, u32)>> = vec![Vec::new(); n.nodes.len()];
        for w in &n.ways {
            let (from, at) = (n.nodes[w.from], points.len());
            // (A way of more points than its count holds keeps the first and leaves out some.)
            let every = w.points.len().div_ceil(255).max(1);
            points.extend(w.points.iter().step_by(every).map(|p| {
                let d = *p - from;
                [d.x, d.y, d.z].map(|v| v.round().clamp(-32768.0, 32767.0) as i16)
            }));
            let way = ((at as u32) << 9) | (points.len() - at) as u32;
            links[w.from].push((w.to as u32, w.length.round() as u32, way));
            links[w.to].push((w.from as u32, w.length.round() as u32, way | 0x100));
        }
        let mut t = Vec::new();
        for p in &n.nodes {
            for v in [p.x, p.y, p.z] {
                t.extend_from_slice(&(v.round() as i32).to_le_bytes());
            }
        }
        let mut at = 0u32;
        for l in &links {
            t.extend_from_slice(&at.to_le_bytes());
            at += l.len() as u32;
        }
        t.extend_from_slice(&at.to_le_bytes());
        for (to, len, way) in links.iter().flatten() {
            for v in [to, len, way] {
                t.extend_from_slice(&v.to_le_bytes());
            }
        }
        counts.push((n.world, n.nodes.len() as u32, at));
        tables.push(t);
    }
    out.write_all(MAGIC)?;
    out.write_all(&(nets.len() as u32).to_le_bytes())?;
    let mut at = 12 + 20 * nets.len() as u64;
    for ((world, nodes, links), t) in counts.iter().zip(&tables) {
        for v in [world, nodes, links] {
            out.write_all(&v.to_le_bytes())?;
        }
        out.write_all(&at.to_le_bytes())?;
        at += t.len() as u64;
    }
    for t in &tables {
        out.write_all(t)?;
    }
    for p in &points {
        for v in p {
            out.write_all(&v.to_le_bytes())?;
        }
    }
    out.write_all(&at.to_le_bytes())
}

struct Tables {
    nodes: Vec<Vec3>,
    first: Vec<u32>,
    links: Vec<[u32; 3]>,
    /// Where the ways' part starts in the file.
    ways: u64,
}

fn u32s(b: &[u8]) -> impl Iterator<Item = u32> + '_ {
    b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
}

fn tables(f: &mut (impl Read + Seek), world: u32) -> std::io::Result<Option<Tables>> {
    let mut head = [0u8; 12];
    f.seek(SeekFrom::Start(0))?;
    f.read_exact(&mut head)?;
    if &head[..8] != MAGIC {
        return Ok(None);
    }
    let n = u32::from_le_bytes([head[8], head[9], head[10], head[11]]) as usize;
    let mut list = vec![0u8; 20 * n.min(4096)];
    f.read_exact(&mut list)?;
    let Some(w) = list.chunks_exact(20).find(|w| u32s(&w[..4]).next() == Some(world)) else { return Ok(None) };
    let v: Vec<u32> = u32s(&w[4..12]).collect();
    let at = u64::from_le_bytes(w[12..20].try_into().expect("8 bytes"));
    let (nodes, links) = (v[0] as usize, v[1] as usize);
    if nodes > 1 << 20 || links > 1 << 22 {
        return Ok(None);
    }
    f.seek(SeekFrom::End(-8))?;
    let mut end = [0u8; 8];
    f.read_exact(&mut end)?;
    f.seek(SeekFrom::Start(at))?;
    let mut b = vec![0u8; nodes * 12 + (nodes + 1) * 4 + links * 12];
    f.read_exact(&mut b)?;
    let (p, rest) = b.split_at(nodes * 12);
    let (first, l) = rest.split_at((nodes + 1) * 4);
    let nodes = p.chunks_exact(12).map(|c| { let v: Vec<i32> = u32s(c).map(|x| x as i32).collect(); Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32) }).collect();
    Ok(Some(Tables { nodes, first: u32s(first).collect(), links: l.chunks_exact(12).map(|c| { let v: Vec<u32> = u32s(c).collect(); [v[0], v[1], v[2]] }).collect(), ways: u64::from_le_bytes(end) }))
}

#[derive(PartialEq)]
struct Open(f32, u32);
impl Eq for Open {}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

/// How far from the net one may stand who is taken to it (a trader's post, a town's square).
const TO_NET: f32 = 6000.0;
/// What a step off the net costs against one along it.
const OFF_NET: f32 = 3.0;
/// Heights count this many times over in what is near: a place under a bridge is not near it.
const HEIGHT: f32 = 3.0;

impl Tables {
    /// The nodes about `p`, the nearest first.
    fn about(&self, p: Vec3, most: usize) -> Vec<(u32, f32)> {
        let mut v: Vec<(u32, f32)> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (i as u32, (*n - p).truncate().length() + HEIGHT * (n.z - p.z).abs()))
            // (Three times what it is: nobody has looked what stands between the two, so the
            // nearest place on the net is better than a short cut to one farther along.)
            .map(|(i, d)| (i, OFF_NET * d))
            .filter(|(i, d)| *d < OFF_NET * TO_NET && self.first[*i as usize] < self.first[*i as usize + 1])
            .collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v.truncate(most);
        v
    }

    /// The links of the shortest way from one of `from` to one of `to` (each with what it
    /// costs to get there), and the node it starts at.
    fn path(&self, from: &[(u32, f32)], to: &[(u32, f32)]) -> Option<(u32, Vec<[u32; 3]>)> {
        let goal = self.nodes[to.first()?.0 as usize];
        let left = |i: u32| self.nodes[i as usize].distance(goal) - TO_NET;
        let mut best = vec![f32::INFINITY; self.nodes.len()];
        let mut came: Vec<(u32, u32)> = vec![(u32::MAX, u32::MAX); self.nodes.len()];
        let mut open = BinaryHeap::new();
        for &(i, c) in from {
            if c < best[i as usize] {
                best[i as usize] = c;
                open.push(Open(c + left(i).max(0.0), i));
            }
        }
        let mut end: Option<(f32, u32)> = None;
        let mut done = vec![false; self.nodes.len()];
        while let Some(Open(f, i)) = open.pop() {
            if end.is_some_and(|(c, _)| f >= c) {
                break;
            }
            if std::mem::replace(&mut done[i as usize], true) {
                continue;
            }
            let here = best[i as usize];
            if let Some((_, c)) = to.iter().find(|t| t.0 == i) {
                if end.is_none_or(|(e, _)| here + c < e) {
                    end = Some((here + c, i));
                }
            }
            for k in self.first[i as usize]..self.first[i as usize + 1] {
                let [t, len, _] = self.links[k as usize];
                let c = here + len as f32;
                if c < best[t as usize] {
                    best[t as usize] = c;
                    came[t as usize] = (i, k);
                    open.push(Open(c + left(t).max(0.0), t));
                }
            }
        }
        let (_, mut at) = end?;
        let mut links = Vec::new();
        while came[at as usize].0 != u32::MAX {
            let (from, k) = came[at as usize];
            links.push(self.links[k as usize]);
            at = from;
        }
        links.reverse();
        Some((at, links))
    }
}

/// One world's places and links, kept while ways over it are asked for (1.2 MiB for the
/// Capital Wasteland's).
pub struct World {
    pub id: u32,
    tables: Tables,
}

impl World {
    pub fn read(f: &mut (impl Read + Seek), world: u32) -> std::io::Result<Option<World>> {
        Ok(tables(f, world)?.map(|tables| World { id: world, tables }))
    }
}

/// The way over the ground of `world` from `from` to `to`, point by point: the two places
/// themselves and the net's ways between. None when the net does not join them.
pub fn route(f: &mut (impl Read + Seek), world: &World, from: Vec3, to: Vec3) -> std::io::Result<Option<Vec<Vec3>>> {
    let t = &world.tables;
    let (a, b) = (t.about(from, 6), t.about(to, 6));
    let Some((start, links)) = t.path(&a, &b) else { return Ok(None) };
    let mut out = vec![from, t.nodes[start as usize]];
    let mut at = start;
    for [next, _, way] in links {
        let (n, back, place) = ((way & 0xFF) as usize, way & 0x100 != 0, u64::from(way >> 9));
        // (Its points are told from the node it was cooked from.)
        let origin = t.nodes[if back { next } else { at } as usize];
        let mut b = vec![0u8; n * 6];
        f.seek(SeekFrom::Start(t.ways + place * 6))?;
        f.read_exact(&mut b)?;
        let mut p: Vec<Vec3> = b.chunks_exact(6).map(|c| origin + Vec3::new(i16::from_le_bytes([c[0], c[1]]) as f32, i16::from_le_bytes([c[2], c[3]]) as f32, i16::from_le_bytes([c[4], c[5]]) as f32)).collect();
        if back {
            p.reverse();
        }
        out.extend(p);
        out.push(t.nodes[next as usize]);
        at = next;
    }
    out.push(to);
    Ok(Some(tidy(out)))
}

/// The ends of a way without the detours to the net's nodes: from its first place straight to
/// the farthest point that is no farther than the next one was, and the same at its end.
fn tidy(mut p: Vec<Vec3>) -> Vec<Vec3> {
    fn cut(p: &mut Vec<Vec3>) {
        let from = p[0];
        // The point of the next few that is nearest to where it starts.
        let near = (1..p.len().min(24)).min_by(|&a, &b| p[a].distance(from).total_cmp(&p[b].distance(from))).unwrap_or(1);
        p.drain(1..near);
    }
    if p.len() > 3 {
        cut(&mut p);
        p.reverse();
        cut(&mut p);
        p.reverse();
    }
    p.dedup_by(|a, b| a.distance(*b) < 8.0);
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A street grid of 20 by 20 corners 2000 apart, one street missing: a wall across the
    /// middle with a gap at its east end.
    fn grid() -> Net {
        let at = |x: usize, y: usize| y * 20 + x;
        let nodes: Vec<Vec3> = (0..20).flat_map(|y| (0..20).map(move |x| Vec3::new(x as f32 * 2000.0 - 150_000.0, y as f32 * 2000.0, 12_000.0))).collect();
        let mut ways = Vec::new();
        let mut join = |a: usize, b: usize| {
            let (p, q) = (nodes[a], nodes[b]);
            ways.push(Way { from: a, to: b, length: p.distance(q), points: (1..8).map(|k| p.lerp(q, k as f32 / 8.0)).collect() });
        };
        for y in 0..20 {
            for x in 0..20 {
                if x < 19 {
                    join(at(x, y), at(x + 1, y));
                }
                if y < 19 && (y != 9 || x == 19) {
                    join(at(x, y), at(x, y + 1));
                }
            }
        }
        Net { world: 0x3C, nodes, ways }
    }

    #[test]
    fn a_way_is_found_round_a_wall_and_read_from_the_card() {
        let other = Net { world: 7, nodes: vec![Vec3::ZERO, Vec3::X * 100.0, Vec3::X * 9.0e4], ways: vec![Way { from: 0, to: 1, length: 100.0, points: vec![] }] };
        let mut f = Cursor::new(Vec::new());
        write(&[other, grid()], &mut f).unwrap();
        let route = |f: &mut Cursor<Vec<u8>>, w: u32, a: Vec3, b: Vec3| World::read(f, w).map(|w| w.and_then(|w| super::route(f, &w, a, b).unwrap()));
        let (a, b) = (Vec3::new(-149_900.0, 100.0, 12_000.0), Vec3::new(-150_000.0, 38_000.0, 12_010.0));
        let p = route(&mut f, 0x3C, a, b).unwrap().expect("a way");
        assert_eq!((p[0], *p.last().unwrap()), (a, b));
        let long: f32 = p.windows(2).map(|w| w[0].distance(w[1])).sum();
        assert!((long - (2.0 * 38_000.0 + 38_000.0)).abs() < 600.0, "along the wall and back: {long}");
        assert!(p.windows(2).all(|w| w[0].distance(w[1]) < 300.0), "a point every little way");
        // And the other way about: the same streets backwards.
        let q = route(&mut f, 0x3C, b, a).unwrap().unwrap();
        let back: f32 = q.windows(2).map(|w| w[0].distance(w[1])).sum();
        assert!((long - back).abs() < 1.0);
        // No such world, nowhere near the net, not joined.
        assert!(route(&mut f, 9, a, b).unwrap().is_none());
        assert!(route(&mut f, 0x3C, a, Vec3::new(2.0e5, 0.0, 0.0)).unwrap().is_none());
        assert!(route(&mut f, 7, Vec3::ZERO, Vec3::X * 9.0e4).unwrap().is_none());
        // Something else in the file's place.
        assert!(route(&mut Cursor::new(vec![0u8; 64]), 0x3C, a, b).unwrap().is_none());
        assert!(route(&mut Cursor::new(vec![0u8; 4]), 0x3C, a, b).is_err());
    }
}
