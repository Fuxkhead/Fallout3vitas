//! Which triangles of a cut-out part have no hole in them.
//!
//! The game marks whole shapes as cut out for a torn edge or two: half of Megaton's
//! triangles (its scrap shingles and plane hulls). On the Vita's GPU a shader that can
//! discard turns off hidden-surface removal for its draws, so every sheet behind another is
//! shaded too. A triangle whose piece of the texture is opaque all over looks the same drawn
//! solid, and goes with the solid parts instead.

use nvv_cooked::{AlphaKind, Batch, Tier, VERTEX_BYTES};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// Squares a side the least alpha is kept for.
const GRID: usize = 64;
/// [`Batch::alpha_ref`] of a solid batch made of a cut-out one's triangles: they keep the
/// pull toward the eye they had as such, or they would part from the rest of their wall.
pub const WAS_CUTOUT: u8 = 1;
/// Squares looked at for one triangle, at most; a bigger one stays cut out.
const MOST_SQUARES: i32 = 64 * 64;

/// The least alpha in each square of a texture.
pub struct Holes {
    /// By square, row by row; empty for a texture opaque all over.
    least: Vec<u8>,
    overall: u8,
}

impl Holes {
    /// From a DXT texture file; None for any other kind.
    pub fn read(dds: &[u8]) -> Option<Holes> {
        let h = fnv_dds::DdsHeader::parse(dds).ok()?;
        let format = h.format().ok()?;
        if !matches!(format, fnv_dds::Format::Dxt1 | fnv_dds::Format::Dxt3 | fnv_dds::Format::Dxt5) || h.is_cubemap() {
            return None;
        }
        let size = format.block_bytes()?;
        let (bw, bh) = ((h.width as usize).div_ceil(4), (h.height as usize).div_ceil(4));
        let data = dds.get(h.data_offset()..)?;
        if bw == 0 || bh == 0 || data.len() < bw * bh * size {
            return None;
        }
        let mut least = vec![255u8; GRID * GRID];
        for (i, b) in data.chunks_exact(size).take(bw * bh).enumerate() {
            // Most blocks say so at a glance: DXT1's first colour above its second, DXT5's
            // (and DXT3's) every texel the first alpha, or full.
            let opaque = match format {
                fnv_dds::Format::Dxt1 => u16::from_le_bytes([b[0], b[1]]) > u16::from_le_bytes([b[2], b[3]]),
                fnv_dds::Format::Dxt3 => b[..8] == [255; 8],
                _ => b[0] == 255 && b[2..8] == [0; 6],
            };
            if opaque {
                continue;
            }
            let low = fnv_dds::block_alpha(format, b).into_iter().min().unwrap_or(0);
            if low == 255 {
                continue;
            }
            // The squares this block lies on: some of one, or several of a small texture.
            let (x, y) = (i % bw, i / bw);
            for sy in y * GRID / bh..((y + 1) * GRID).div_ceil(bh) {
                for sx in x * GRID / bw..((x + 1) * GRID).div_ceil(bw) {
                    let s = &mut least[sy * GRID + sx];
                    *s = low.min(*s);
                }
            }
        }
        let overall = least.iter().copied().min().unwrap_or(0);
        if overall == 255 {
            least = Vec::new();
        }
        Some(Holes { least, overall })
    }

    /// Whether nothing the triangle shows of the texture (repeating) is below `alpha_ref`.
    pub fn solid(&self, uv: [[f32; 2]; 3], alpha_ref: u8) -> bool {
        if self.overall >= alpha_ref {
            return true;
        }
        let p = uv.map(|c| [c[0] * GRID as f32, c[1] * GRID as f32]);
        if p.iter().flatten().any(|v| !v.is_finite() || v.abs() > 1.0e6) {
            return false;
        }
        let span = |k: usize| {
            let (lo, hi) = (p[0][k].min(p[1][k]).min(p[2][k]), p[0][k].max(p[1][k]).max(p[2][k]));
            (lo.floor() as i32, hi.floor() as i32)
        };
        let ((x0, x1), (y0, y1)) = (span(0), span(1));
        if (x1 - x0 + 1).saturating_mul(y1 - y0 + 1) > MOST_SQUARES {
            return false;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                let s = y.rem_euclid(GRID as i32) as usize * GRID + x.rem_euclid(GRID as i32) as usize;
                if self.least[s] < alpha_ref && touches(&p, x as f32, y as f32) {
                    return false;
                }
            }
        }
        true
    }
}

/// Whether triangle `p` may touch the unit square at (`x`, `y`): no edge of it has the
/// whole square on its far side (the box around the triangle is already looked at).
fn touches(p: &[[f32; 2]; 3], x: f32, y: f32) -> bool {
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    if area.abs() < 1.0e-6 {
        return true;
    }
    let turn = area.signum();
    (0..3).all(|k| {
        let (a, b) = (p[k], p[(k + 1) % 3]);
        // The inward normal, and the square's corner farthest along it.
        let n = [-(b[1] - a[1]) * turn, (b[0] - a[0]) * turn];
        let c = [if n[0] > 0.0 { x + 1.0 } else { x }, if n[1] > 0.0 { y + 1.0 } else { y }];
        (c[0] - a[0]) * n[0] + (c[1] - a[1]) * n[1] >= 0.0
    })
}

/// The textures looked at so far, by name (4 KiB each with any hole; None: not a kind that can be read).
fn seen() -> &'static Mutex<HashMap<String, Option<Arc<Holes>>>> {
    static SEEN: OnceLock<Mutex<HashMap<String, Option<Arc<Holes>>>>> = OnceLock::new();
    SEEN.get_or_init(Default::default)
}

/// The holes of texture `name`: from an earlier look, from its file in `read` (what the cell
/// read), or, with `dir`, from the file read for this alone.
fn holes_of(name: &str, read: &[(String, Option<Vec<u8>>)], dir: Option<&Path>) -> Option<Arc<Holes>> {
    if let Some(h) = seen().lock().unwrap().get(name) {
        return h.clone();
    }
    let own;
    let bytes = match read.iter().find(|(n, _)| n == name).and_then(|(_, b)| b.as_deref()) {
        Some(b) => b,
        None => {
            own = nvv_cooked::read_texture(dir?, name)?;
            &own
        }
    };
    let h = Holes::read(bytes).map(Arc::new);
    seen().lock().unwrap().insert(name.to_string(), h.clone());
    h
}

/// Looks for the holes of the textures read here, for a [`part`] that comes after their
/// files are gone.
pub fn look(read: &[(String, Option<Vec<u8>>)]) {
    for (name, _) in read.iter().filter(|(_, b)| b.is_some()) {
        holes_of(name, read, None);
    }
}

/// Whether `b` is an object's cut-out batch.
pub fn cut_out(b: &Batch) -> bool {
    b.alpha == AlphaKind::Test && matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small)
}

/// Triangles looked at, and of them made solid, since the last [`take_count`].
static COUNT: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];

/// Cut-out triangles looked at and made solid since the last call.
pub fn take_count() -> (usize, usize) {
    use std::sync::atomic::Ordering::Relaxed;
    (COUNT[0].swap(0, Relaxed), COUNT[1].swap(0, Relaxed))
}

/// Parts a cut-out batch: its triangles without a hole as a solid batch, the rest as it was.
/// Fewer than `least` of them are left where they are (a draw call of their own costs more),
/// unless they are all of it. Any other batch, or one whose texture is not known, whole.
pub fn part(b: Batch, names: &[String], read: &[(String, Option<Vec<u8>>)], dir: Option<&Path>, least: usize) -> (Batch, Option<Batch>) {
    use std::sync::atomic::Ordering::Relaxed;
    if !cut_out(&b) {
        return (b, None);
    }
    let Some(holes) = names.get(b.texture as usize).and_then(|n| holes_of(n, read, dir)) else { return (b, None) };
    let f = |o: usize| b.vertices.get(o..o + 4).map_or(f32::NAN, |v| f32::from_le_bytes([v[0], v[1], v[2], v[3]]));
    let uv = |i: u16| [f(i as usize * VERTEX_BYTES + 12), f(i as usize * VERTEX_BYTES + 16)];
    // The vertex's own alpha multiplies the texture's.
    let full = |i: u16| b.vertices.get(i as usize * VERTEX_BYTES + 23) == Some(&255);
    let solid: Vec<bool> = b.indices.chunks_exact(3).map(|t| t.iter().all(|&i| full(i)) && holes.solid([uv(t[0]), uv(t[1]), uv(t[2])], b.alpha_ref)).collect();
    let n = solid.iter().filter(|s| **s).count();
    COUNT[0].fetch_add(solid.len(), Relaxed);
    if n == 0 || (n < least && n < solid.len()) {
        return (b, None);
    }
    COUNT[1].fetch_add(n, Relaxed);
    if n == solid.len() {
        return (Batch { alpha: AlphaKind::Opaque, alpha_ref: WAS_CUTOUT, ..b }, None);
    }
    let take = |want: bool| {
        let mut to = vec![u16::MAX; b.vertices.len() / VERTEX_BYTES];
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for (t, _) in b.indices.chunks_exact(3).zip(&solid).filter(|(_, s)| **s == want) {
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
    let ((sv, si), (hv, hi)) = (take(true), take(false));
    let whole = Batch { alpha: AlphaKind::Opaque, alpha_ref: WAS_CUTOUT, vertices: sv, indices: si, ..b.clone_head() };
    (Batch { vertices: hv, indices: hi, ..b }, Some(whole))
}

trait Head {
    fn clone_head(&self) -> Batch;
}

impl Head for Batch {
    /// All but the vertices and indices.
    fn clone_head(&self) -> Batch {
        Batch { texture: self.texture, alpha: self.alpha, alpha_ref: self.alpha_ref, tier: self.tier, cell: self.cell, center: self.center, radius: self.radius, vertices: Vec::new(), indices: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 64 × 64 DXT1 texture: opaque but for the blocks `hole` names.
    fn dxt1(hole: impl Fn(usize, usize) -> bool) -> Vec<u8> {
        let mut d = vec![0u8; 128];
        d[..4].copy_from_slice(b"DDS ");
        let mut put = |o: usize, v: u32| d[o..o + 4].copy_from_slice(&v.to_le_bytes());
        put(4, 124);
        put(8, 0x1007);
        put(12, 64);
        put(16, 64);
        put(20, 16 * 16 * 8);
        put(76, 32);
        put(80, 4);
        put(84, u32::from_le_bytes(*b"DXT1"));
        put(108, 0x1000);
        for y in 0..16 {
            for x in 0..16 {
                // Colour 0 not above colour 1, and one texel of index 3: clear.
                d.extend_from_slice(&if hole(x, y) { [0, 0, 1, 0, 0xC0, 0, 0, 0] } else { [1, 0, 0, 0, 0, 0, 0, 0] });
            }
        }
        d
    }

    #[test]
    fn a_triangle_is_solid_only_clear_of_every_hole() {
        // Holes along the bottom quarter.
        let h = Holes::read(&dxt1(|_, y| y >= 12)).unwrap();
        assert!(h.solid([[0.1, 0.1], [0.9, 0.1], [0.1, 0.7]], 128));
        assert!(!h.solid([[0.1, 0.1], [0.9, 0.1], [0.1, 0.8]], 128));
        // The same a few repeats on, and the other way round.
        assert!(h.solid([[5.1, -1.3], [5.1, -1.9], [5.9, -1.9]], 128));
        assert!(!h.solid([[5.1, -1.2], [5.1, -1.9], [5.9, -1.9]], 128));
        // Its box holds holes, itself none: under the diagonal of a hole in one corner.
        let h = Holes::read(&dxt1(|x, y| x >= 12 && y >= 12)).unwrap();
        assert!(h.solid([[0.0, 0.0], [0.99, 0.0], [0.0, 0.99]], 128));
        assert!(!h.solid([[0.99, 0.99], [0.99, 0.0], [0.0, 0.99]], 128));
        // Nothing below the threshold at all.
        assert!(Holes::read(&dxt1(|_, _| false)).unwrap().solid([[0.0, 0.0], [90.0, 0.0], [0.0, 90.0]], 128));
        // A line and a point still see the square they lie in.
        assert!(!h.solid([[0.9, 0.9]; 3], 128));
    }

    #[test]
    fn a_batch_parts_into_its_solid_and_its_holed_triangles() {
        let name = "test\\parted.dds".to_string();
        let read = vec![(name.clone(), Some(dxt1(|_, y| y >= 12)))];
        let mut v = Vec::new();
        for uv in [[0.1, 0.1], [0.9, 0.1], [0.1, 0.7], [0.9, 0.9]] {
            nvv_cooked::pack_vertex(&mut v, [uv[0] * 100.0, uv[1] * 100.0, 0.0], [0.0, 0.0, 1.0], uv, [255; 4]);
        }
        let b = Batch { texture: 0, alpha: AlphaKind::Test, alpha_ref: 128, tier: Tier::Large, cell: 3, center: [0.0; 3], radius: 9.0, vertices: v.clone(), indices: vec![0, 1, 2, 2, 1, 3] };
        let (rest, solid) = part(b.clone(), &[name.clone()], &read, None, 1);
        let solid = solid.unwrap();
        assert_eq!((rest.alpha, rest.indices.len(), rest.vertices.len() / VERTEX_BYTES), (AlphaKind::Test, 3, 3));
        assert_eq!((solid.alpha, solid.alpha_ref, solid.cell, solid.indices.clone()), (AlphaKind::Opaque, WAS_CUTOUT, 3, vec![0, 1, 2]));
        assert_eq!(solid.vertices, v[..3 * VERTEX_BYTES]);
        // Too few to part for: whole. All of them: solid whole.
        assert!(part(b.clone(), &[name.clone()], &read, None, 2).1.is_none());
        let (all, none) = part(Batch { indices: vec![0, 1, 2], ..b.clone() }, &[name.clone()], &read, None, 50);
        assert_eq!((all.alpha, none.is_none()), (AlphaKind::Opaque, true));
        // A see-through vertex keeps its triangle cut out; an unknown texture, the batch.
        let mut faint = b.clone();
        faint.vertices[23] = 90;
        assert!(part(faint, &[name], &read, None, 1).1.is_none());
        let same = part(b.clone(), &["test\\unknown.dds".into()], &[], None, 1).0;
        assert_eq!((same.alpha, same.indices), (AlphaKind::Test, b.indices));
    }
}
