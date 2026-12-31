//! Cooked cells on the GPU.
//!
//! - [`CookedScene`]: a fixed block loaded at once (PC preview, tests).
//! - [`CookedWorld`]: cells streamed around the camera. A worker reads and parses a cell file
//!   and the textures it names that are not loaded yet; the main thread (the only one allowed to
//!   call GL) uploads batches under a time budget per frame; cells beyond the unload ring are
//!   freed.
//!
//! Drawing culls per batch (frustum and distance by tier: small, medium, large).

use crate::occlusion::{CellShade, Hidden, Lump};
use crate::{GpuPart, Lighting, Renderer};
use glam::{Mat4, Vec3, Vec4};
use nvv_cooked::{AlphaKind, CookedCell, Tier};
use nvv_mesh::Alpha;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct Batch {
    pub part: GpuPart,
    pub tier: Tier,
    /// The cooked batch's cell byte (LOD squares: the cell of an object block segment).
    pub cell: u8,
    pub center: Vec3,
    pub radius: f32,
    /// A merged batch's pieces ([`merge_pieces`]), in index order; empty for any other.
    pub ranges: Vec<Run>,
    /// The lumps each of `ranges` (or the batch, without any) parts into, and the number of
    /// the first among its cell's boxes ([`CellShade`]); empty for what is never looked at.
    lumps: Lumps,
}

type Lumps = Vec<(u32, Vec<Lump>)>;

/// What a look found hidden, by cell ([`crate::occlusion`]): what is however the eye has
/// turned since, and what is while the view is still within the look's picture.
#[derive(Default)]
pub struct HiddenSet {
    cells: HashMap<(i32, i32), (Arc<CellShade>, [Hidden; 2])>,
    /// Which of the two the frame takes.
    pub steady: bool,
}

impl HiddenSet {
    pub fn new(cells: impl Iterator<Item = ((i32, i32), Arc<CellShade>, [Hidden; 2])>) -> HiddenSet {
        HiddenSet { cells: cells.map(|(g, s, h)| (g, (s, h))).collect(), steady: false }
    }

    /// Lumps hidden in all.
    pub fn count(&self) -> usize {
        self.cells.values().map(|(_, h)| h[self.steady as usize].count()).sum()
    }

    /// Of the cell loaded now (not of one freed and read again since).
    fn of(&self, cell: &Cell) -> Option<&Hidden> {
        self.cells.get(&cell.grid).filter(|(s, _)| cell.shade.as_ref().is_some_and(|c| Arc::ptr_eq(c, s))).map(|(_, h)| &h[self.steady as usize])
    }
}

/// One piece of a merged batch: the cooked batch it was (its cell byte: a LOD square's
/// cell, a loaded cell's 1,024-unit chunk), its indices and its bounds (world, once up).
#[derive(Clone, Copy, Debug)]
pub struct Run {
    pub cell: u8,
    /// How far it is drawn: a loaded cell's batch holds pieces of every reach.
    pub tier: Tier,
    pub first: u32,
    pub count: u32,
    pub center: Vec3,
    pub radius: f32,
}

pub struct Cell {
    pub grid: (i32, i32),
    pub matrix: Mat4,
    pub batches: Vec<Batch>,
    /// Unique texture slots retained by this cell (released when the cell is freed).
    tex_ids: Vec<usize>,
    /// Vertex + index bytes uploaded for this cell.
    pub gpu_bytes: usize,
    heights: Option<Vec<f32>>,
    /// What of it can stand before the rest, and its lumps' boxes.
    shade: Option<Arc<CellShade>>,
}

#[derive(Default, Clone, Debug)]
pub struct CookedStats {
    pub cells: usize,
    pub cells_missing: usize,
    pub batches: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub file_bytes: usize,
    pub textures: usize,
    pub textures_missing: usize,
    pub texture_bytes: usize,
    pub ms: f32,
}

/// Where cooked cells live: `<dir>/cells/*.nvc`, `<dir>/tex/*.dds`.
pub fn available(dir: &Path) -> bool {
    dir.join(nvv_cooked::EXTERIOR_DIR).is_dir() && dir.join(nvv_cooked::TEXTURE_DIR).is_dir()
}

fn to_alpha(b: &nvv_cooked::Batch) -> Alpha {
    match b.alpha {
        AlphaKind::Opaque => Alpha::Opaque,
        AlphaKind::Test => Alpha::Test(b.alpha_ref),
        AlphaKind::Blend => Alpha::Blend,
        AlphaKind::Add => Alpha::Add,
    }
}

/// Uploads a texture file already read (falling back to disk if evicted between read and
/// upload, or marks it missing); returns its index.
fn texture_from(r: &mut Renderer, dir: &Path, name: &str, data: Option<&[u8]>, streamed: bool, st: &mut CookedStats) -> Option<usize> {
    let known = if streamed { r.textures.lookup_shared(name) } else { r.textures.lookup(name) };
    if let Some(known) = known {
        return known;
    }
    let fallback = if data.is_none() { nvv_cooked::read_texture(dir, name) } else { None };
    let bytes = data.or(fallback.as_deref());
    match bytes {
        Some(bytes) => {
            let before = r.textures.bytes;
            let id = if streamed {
                r.textures.load_dds_streamed(&r.gl, name, bytes, 0)
            } else {
                r.textures.load_dds(&r.gl, name, bytes, 0)
            };
            match id {
                Some(_) => {
                    st.textures += 1;
                    st.texture_bytes += r.textures.bytes.saturating_sub(before);
                }
                None => st.textures_missing += 1,
            }
            id
        }
        None => {
            r.textures.mark_missing(name);
            st.textures_missing += 1;
            None
        }
    }
}

fn retain_cell_textures(r: &mut Renderer, ids: &[Option<usize>]) -> Vec<usize> {
    let mut retained: Vec<usize> = ids.iter().flatten().copied().collect();
    retained.sort_unstable();
    retained.dedup();
    for &id in &retained {
        r.textures.retain(id);
    }
    retained
}

fn free_cell(r: &mut Renderer, cell: Cell) {
    for b in cell.batches {
        r.delete_part(b.part);
    }
    for id in cell.tex_ids {
        r.textures.release(id);
    }
}

fn new_cell(cooked: &CookedCell) -> Cell {
    let origin = Vec3::from(cooked.origin);
    Cell {
        grid: cooked.grid,
        matrix: Mat4::from_translation(origin) * Mat4::from_scale(Vec3::splat(nvv_cooked::POS_SCALE)),
        batches: Vec::with_capacity(cooked.batches.len()),
        tex_ids: Vec::new(),
        gpu_bytes: 0,
        heights: cooked.heights.clone(),
        shade: None,
    }
}

/// LAND uses world-space repeats. Removing a whole number of tiles per batch preserves
/// GL_REPEAT and the mip derivatives while keeping fractional UVs precise on the Vita.
fn rebase_land_uvs(vertices: &mut [u8]) {
    const UV: usize = 12;
    const STRIDE: usize = nvv_cooked::VERTEX_BYTES;
    let Some(first) = vertices.get(..STRIDE) else { return };
    let uv = |vertex: &[u8], axis: usize| f32::from_le_bytes(vertex[axis..axis + 4].try_into().unwrap());
    let origin = [uv(first, UV).floor(), uv(first, UV + 4).floor()];
    for vertex in vertices.chunks_exact_mut(STRIDE) {
        for (axis, tile) in origin.iter().enumerate() {
            let offset = UV + axis * 4;
            let local = uv(vertex, offset) - tile;
            vertex[offset..offset + 4].copy_from_slice(&local.to_le_bytes());
        }
    }
}

fn upload_batch(r: &mut Renderer, dir: &Path, cell: &mut Cell, origin: Vec3, b: &nvv_cooked::Batch, ranges: Vec<Run>, lumps: Lumps, tex_ids: &[Option<usize>], names: &[String], st: &mut CookedStats) {
    let texture = tex_ids.get(b.texture as usize).copied().flatten();
    if let Ok(mut part) = r.upload_cooked(&b.vertices, &b.indices, texture, to_alpha(b)) {
        part.beam = names.get(b.texture as usize).and_then(|n| crate::effects::glow(dir, n, b.alpha));
        if matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small) {
            // A cut-out batch's solid triangles stay as near the eye as the rest of it.
            let was = if b.alpha == AlphaKind::Opaque && b.alpha_ref == crate::cutout::WAS_CUTOUT { Alpha::Test(128) } else { part.alpha };
            // A flat thing on another is told by its texture's name, or by how it lies.
            part.both = crate::both_sides(names.get(b.texture as usize).map(String::as_str));
            part.pull = crate::sheets::pull(b).unwrap_or_else(|| crate::sheet_pull(names.get(b.texture as usize).map_or("", String::as_str), was));
        }
        // The land has one side, up (`nvv_mesh::terrain`; the distant land's meshes too).
        if matches!(b.tier, Tier::TerrainBase | Tier::TerrainLayer) {
            part.both = !crate::fronts_only();
        }
        st.batches += 1;
        st.vertices += b.vertex_count();
        st.triangles += b.indices.len() / 3;
        cell.gpu_bytes += b.vertices.len() + b.indices.len() * 2;
        let ranges = ranges.into_iter().map(|r| Run { center: origin + r.center, ..r }).collect();
        cell.batches.push(Batch { part, tier: b.tier, cell: b.cell, center: origin + Vec3::from(b.center), radius: b.radius, ranges, lumps });
    }
}

/// A distant LOD square's object pieces merged: those of one texture and alpha, one a
/// cell (the game's object block split by cell), become one batch whose cells are index
/// runs, drawn in one call while none of its cells is hidden (a loaded cell's, a destroyed
/// town's) [design: Fallout 3's squares came to about 39 draws each against New Vitas's 16,
/// and the world's drawing was 10.5 ms of the main thread's 29.5, 2026-12-15]. The merged
/// batches come first, then the rest as they were; with each, its runs.
///
/// A loaded cell's objects merge the same way (`lod` false): its pieces, one a 1,024-unit
/// chunk, of one texture and alpha become one batch, each piece's bounds and tier kept so
/// the pieces out of view or past their tier's distance are still left out; the pieces in
/// view that lie together go in one call. Those of every tier in one batch, the farthest
/// drawn first (a batch a tier was 562 where this is 339, 169 cells 2026-12-27); the batch
/// has the farthest's tier. Blended pieces keep their own (drawn in order).
fn merge_pieces(batches: Vec<nvv_cooked::Batch>, lod: bool) -> (Vec<nvv_cooked::Batch>, Vec<Vec<Run>>) {
    let object = |b: &nvv_cooked::Batch| matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small);
    let mergeable = |b: &nvv_cooked::Batch| object(b) && if lod { b.cell != nvv_cooked::NO_CELL } else { matches!(b.alpha, nvv_cooked::AlphaKind::Opaque | nvv_cooked::AlphaKind::Test) };
    let (mut pieces, rest): (Vec<_>, Vec<_>) = batches.into_iter().partition(|b| mergeable(b));
    // The cell byte is (dx << 2) | dy, so sorting by it puts the pieces in rows: a view
    // across the rows leaves every row part shown and part hidden, and each break costs
    // another draw call. Interleaving the bits (Morton order) keeps 2x2 neighbours together
    // instead, so the pieces a view keeps lie together more often and `draw_near_batch`
    // and `draw_lod_batch` join them into fewer calls. Same pieces either way: only the
    // order they sit in the buffer changes.
    let zorder = |c: u8| -> u8 {
        let (x, y) = (c >> 2, c & 3);
        (y & 1) | ((x & 1) << 1) | ((y & 2) << 1) | ((x & 2) << 2)
    };
    let reach = |t: Tier| match t {
        Tier::Medium => 1,
        Tier::Small => 2,
        _ => 0u8,
    };
    pieces.sort_by_key(|b| (b.texture, b.alpha as u8, b.alpha_ref, reach(b.tier), zorder(b.cell)));
    let mut out: Vec<nvv_cooked::Batch> = Vec::new();
    let mut runs: Vec<Vec<Run>> = Vec::new();
    let mut bounds: Vec<([f32; 3], [f32; 3])> = Vec::new();
    for b in pieces {
        let same = out.last().is_some_and(|m: &nvv_cooked::Batch| {
            m.texture == b.texture && m.alpha == b.alpha && m.alpha_ref == b.alpha_ref && (!lod || m.tier == b.tier) && m.vertex_count() + b.vertex_count() <= u16::MAX as usize
        });
        if !same {
            out.push(nvv_cooked::Batch { texture: b.texture, alpha: b.alpha, alpha_ref: b.alpha_ref, tier: b.tier, cell: nvv_cooked::NO_CELL, center: b.center, radius: b.radius, vertices: Vec::new(), indices: Vec::new() });
            runs.push(Vec::new());
            bounds.push(([f32::MAX; 3], [f32::MIN; 3]));
        }
        let m = out.last_mut().unwrap();
        let base = m.vertex_count() as u16;
        let first = m.indices.len() as u32;
        m.vertices.extend_from_slice(&b.vertices);
        m.indices.extend(b.indices.iter().map(|i| i + base));
        runs.last_mut().unwrap().push(Run { cell: b.cell, tier: b.tier, first, count: b.indices.len() as u32, center: Vec3::from(b.center), radius: b.radius });
        let bb = bounds.last_mut().unwrap();
        for k in 0..3 {
            bb.0[k] = bb.0[k].min(b.center[k] - b.radius);
            bb.1[k] = bb.1[k].max(b.center[k] + b.radius);
        }
    }
    for (m, (lo, hi)) in out.iter_mut().zip(&bounds) {
        m.center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        m.radius = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt() / 2.0;
    }
    let n = rest.len();
    out.extend(rest);
    runs.extend(std::iter::repeat_with(Vec::new).take(n));
    (out, runs)
}

/// Draws a loaded cell's batch: a merged one as runs of the pieces `shown` lets through
/// (by each piece's bounds), adjacent ones in one call; any other whole. Of what `hidden`
/// says stands behind walls, the stretches worth it are left out. The triangles left out.
fn draw_near_batch(r: &mut Renderer, cell: &Cell, b: &Batch, shown: &dyn Fn(&Run) -> bool, hidden: Option<&Hidden>) -> usize {
    let hidden = hidden.filter(|_| !b.lumps.is_empty());
    if b.ranges.is_empty() && hidden.is_none() {
        r.draw(&b.part, &cell.matrix, false);
        return 0;
    }
    let mut run: Option<(u32, u32)> = None;
    let mut left_out = 0;
    let mut add = |r: &mut Renderer, first: u32, count: u32| {
        run = match run {
            Some((f, n)) if f + n == first => Some((f, n + count)),
            Some((f, n)) => {
                r.draw_range(&b.part, &cell.matrix, false, f, n);
                Some((first, count))
            }
            None => Some((first, count)),
        };
    };
    let mut piece = |r: &mut Renderer, k: usize, first: u32, count: u32| match (hidden, b.lumps.get(k)) {
        (Some(h), Some((at, list))) => {
            let mut drawn = 0;
            crate::occlusion::stretches(list, *at, h, |f, n| {
                drawn += n;
                add(r, f, n);
            });
            left_out += count.saturating_sub(drawn) as usize / 3;
        }
        _ => add(r, first, count),
    };
    if b.ranges.is_empty() {
        piece(r, 0, 0, b.part.index_count as u32);
    }
    for (k, p) in b.ranges.iter().enumerate() {
        if shown(p) {
            piece(r, k, p.first, p.count);
        }
    }
    if let Some((f, n)) = run {
        r.draw_range(&b.part, &cell.matrix, false, f, n);
    }
    left_out
}

/// Draws the runs of a middle-distance cell's mesh that `shown` lets through, adjacent ones
/// in one call.
fn draw_mid_runs(r: &mut Renderer, cell: &Cell, b: &Batch, shown: &dyn Fn(&Run) -> bool) {
    let mut run: Option<(u32, u32)> = None;
    for p in b.ranges.iter().filter(|p| shown(p)) {
        run = match run {
            Some((f, n)) if f + n == p.first => Some((f, n + p.count)),
            Some((f, n)) => {
                r.draw_untextured_range(&b.part, &cell.matrix, f, n);
                Some((p.first, p.count))
            }
            None => Some((p.first, p.count)),
        };
    }
    if let Some((f, n)) = run {
        r.draw_untextured_range(&b.part, &cell.matrix, f, n);
    }
}

/// Which chunks of a loaded cell have their middling things drawn, of the 4 x 4 a cell has:
/// asked once a cell, for every texture's pieces.
struct ChunksIn {
    origin: [f32; 3],
    camera: [f32; 3],
    reach: f32,
    near: u16,
}

impl ChunksIn {
    fn new(cell: &Cell, camera: Vec3, reach: f32) -> ChunksIn {
        let mut c = ChunksIn { origin: cell.matrix.w_axis.truncate().to_array(), camera: camera.to_array(), reach, near: 0 };
        for k in 0..16u8 {
            if c.asked((6 + k / 4) * 16 + 6 + k % 4) {
                c.near |= 1 << k;
            }
        }
        c
    }
    fn asked(&self, chunk: u8) -> bool {
        nvv_cooked::pieces::chunk_away(self.origin, chunk, self.camera) < self.reach
    }
    fn has(&self, chunk: u8) -> bool {
        match (chunk / 16, chunk % 16) {
            (y @ 6..=9, x @ 6..=9) => self.near >> ((y - 6) * 4 + x - 6) & 1 == 1,
            _ => self.asked(chunk),
        }
    }
}

/// A chunk's middling things are drawn while its middle is nearer than their reach and this.
/// Its corners are 724 units from its middle, so nothing changes for its stand-in nearer than
/// it went out of sight before there were any.
pub(crate) const CHUNK_MORE: f32 = 800.0;

/// The grid cell of a LOD square's cell byte ((dx << 2) | dy).
/// The largest box of cells (x0, y0, x1, y1, inclusive) found by trimming the box around
/// every loaded cell, side by side, until each cell in it is loaded. None with none loaded.
/// The cells the distant world leaves out: the near cells loaded and the LOD's own hidden
/// list. `draw_world` asks thousands of times a frame (once a piece of every distant
/// batch), and hashing a grid position each time cost about a millisecond of every frame
/// on the Vita (2026-12-17), so the cells go in a grid of one byte a cell where they sit
/// close enough together to make one.
enum HiddenCells {
    Grid { x0: i32, y0: i32, w: usize, h: usize, bits: Vec<bool> },
    /// Too far apart for a grid: the player across the map from the cells Megaton's bomb
    /// hid, say. The plain set, as before: slower to ask, never wrong.
    Set(HashSet<(i32, i32)>),
}

/// The largest grid [`HiddenCells`] builds (cells), past which it keeps the set instead.
const MAX_HIDDEN_GRID: usize = 128 * 128;

impl HiddenCells {
    fn new(cells: impl Iterator<Item = (i32, i32)> + Clone) -> HiddenCells {
        let mut first = cells.clone();
        let Some(f) = first.next() else { return HiddenCells::Grid { x0: 0, y0: 0, w: 0, h: 0, bits: Vec::new() } };
        let (x0, y0, x1, y1) = first.fold((f.0, f.1, f.0, f.1), |b, g| (b.0.min(g.0), b.1.min(g.1), b.2.max(g.0), b.3.max(g.1)));
        let (w, h) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
        if w.saturating_mul(h) > MAX_HIDDEN_GRID {
            return HiddenCells::Set(cells.collect());
        }
        let mut bits = vec![false; w * h];
        for g in cells {
            bits[(g.1 - y0) as usize * w + (g.0 - x0) as usize] = true;
        }
        HiddenCells::Grid { x0, y0, w, h, bits }
    }

    fn has(&self, g: (i32, i32)) -> bool {
        match self {
            HiddenCells::Grid { x0, y0, w, h, bits } => {
                let (dx, dy) = (g.0 - x0, g.1 - y0);
                dx >= 0 && dy >= 0 && (dx as usize) < *w && (dy as usize) < *h && bits[dy as usize * w + dx as usize]
            }
            HiddenCells::Set(set) => set.contains(&g),
        }
    }
}

fn loaded_box(near: &CookedWorld) -> Option<(i32, i32, i32, i32)> {
    let mut it = near.cells.keys();
    let first = *it.next()?;
    let (mut x0, mut y0, mut x1, mut y1) = it.fold((first.0, first.1, first.0, first.1), |b, g| (b.0.min(g.0), b.1.min(g.1), b.2.max(g.0), b.3.max(g.1)));
    loop {
        if x0 > x1 || y0 > y1 {
            return None;
        }
        let missing = |cells: &mut dyn Iterator<Item = (i32, i32)>| cells.filter(|g| !near.is_loaded(*g)).count();
        let sides = [
            missing(&mut (y0..=y1).map(|y| (x0, y))),
            missing(&mut (y0..=y1).map(|y| (x1, y))),
            missing(&mut (x0..=x1).map(|x| (x, y0))),
            missing(&mut (x0..=x1).map(|x| (x, y1))),
        ];
        let (worst, most) = sides.iter().enumerate().max_by_key(|(_, n)| **n).map(|(i, n)| (i, *n))?;
        if most == 0 {
            return Some((x0, y0, x1, y1));
        }
        match worst {
            0 => x0 += 1,
            1 => x1 -= 1,
            2 => y0 += 1,
            _ => y1 -= 1,
        }
    }
}

fn lod_cell(sq: &Cell, c: u8) -> (i32, i32) {
    (sq.grid.0 + (c >> 2) as i32, sq.grid.1 + (c & 3) as i32)
}

/// Draws a distant LOD object batch with the cells `hidden` says left out: a merged batch
/// as runs of the cells shown (one call when none is hidden), any other whole unless
/// `whole_hidden`.
fn draw_lod_batch(r: &mut Renderer, sq: &Cell, b: &Batch, hidden: &dyn Fn((i32, i32)) -> bool, whole_hidden: bool) {
    if b.ranges.is_empty() {
        if !whole_hidden {
            r.draw(&b.part, &sq.matrix, false);
        }
        return;
    }
    let mut run: Option<(u32, u32)> = None;
    for piece in &b.ranges {
        let (first, count) = (piece.first, piece.count);
        if hidden(lod_cell(sq, piece.cell)) {
            if let Some((f, n)) = run.take() {
                r.draw_range(&b.part, &sq.matrix, false, f, n);
            }
            continue;
        }
        run = match run {
            Some((f, n)) if f + n == first => Some((f, n + count)),
            Some((f, n)) => {
                r.draw_range(&b.part, &sq.matrix, false, f, n);
                Some((first, count))
            }
            None => Some((first, count)),
        };
    }
    if let Some((f, n)) = run {
        r.draw_range(&b.part, &sq.matrix, false, f, n);
    }
}

#[derive(Default)]
pub struct CookedScene {
    pub cells: Vec<Cell>,
    pub stats: CookedStats,
}

impl CookedScene {
    pub fn load(r: &mut Renderer, dir: &Path, world: u32, centre: (i32, i32), radius: i32) -> CookedScene {
        let t = Instant::now();
        let mut scene = CookedScene::default();
        let mut st = CookedStats::default();
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let grid = (centre.0 + dx, centre.1 + dy);
                let Some(load) = read_cell(dir, world, grid, None) else {
                    st.cells_missing += 1;
                    continue;
                };
                st.file_bytes += load.file_bytes;
                let tex_ids: Vec<Option<usize>> = load
                    .cooked
                    .textures
                    .iter()
                    .map(|n| {
                        let data = load.textures.iter().find(|(name, _)| name == n).and_then(|(_, d)| d.as_deref());
                        texture_from(r, dir, n, data, false, &mut st)
                    })
                    .collect();
                let mut cell = new_cell(&load.cooked);
                let origin = Vec3::from(load.cooked.origin);
                for b in &load.cooked.batches {
                    upload_batch(r, dir, &mut cell, origin, b, Vec::new(), Vec::new(), &tex_ids, &load.cooked.textures, &mut st);
                }
                st.cells += 1;
                scene.cells.push(cell);
            }
        }
        st.ms = t.elapsed().as_secs_f32() * 1000.0;
        scene.stats = st;
        scene
    }

    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        height_in(self.cells.iter(), x, y)
    }

    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4], small_distance: f32) {
        draw_cells(self.cells.iter(), r, viewproj, camera, light, clear, small_distance, None);
    }

    /// A cooked interior (`interiors/<FormID>.nvc`), read and uploaded whole on this thread;
    /// None when it has no file.
    pub fn load_interior(r: &mut Renderer, dir: &Path, cell: u32) -> Option<CookedScene> {
        let t = Instant::now();
        let (cooked, file_bytes) = CookedCell::from_file(&dir.join("interiors").join(nvv_cooked::interiors::file_name(cell))).ok()?;
        let mut st = CookedStats { file_bytes, ..Default::default() };
        let tex_ids: Vec<Option<usize>> = cooked
            .textures
            .iter()
            .map(|n| {
                if let Some(known) = r.textures.lookup_shared(n) {
                    return known;
                }
                let data = nvv_cooked::read_texture(dir, n);
                texture_from(r, dir, n, data.as_deref(), true, &mut st)
            })
            .collect();
        let mut c = new_cell(&cooked);
        c.tex_ids = retain_cell_textures(r, &tex_ids);
        let origin = Vec3::from(cooked.origin);
        for b in &cooked.batches {
            upload_batch(r, dir, &mut c, origin, b, Vec::new(), Vec::new(), &tex_ids, &cooked.textures, &mut st);
        }
        st.cells = 1;
        st.ms = t.elapsed().as_secs_f32() * 1000.0;
        Some(CookedScene { cells: vec![c], stats: st })
    }

    /// GPU bytes of the scene's vertex and index buffers.
    pub fn gpu_bytes(&self) -> usize {
        self.cells.iter().map(|c| c.gpu_bytes).sum()
    }

    /// Frees the scene's buffers and releases its streamed textures.
    pub fn free(self, r: &mut Renderer) {
        for c in self.cells {
            free_cell(r, c);
        }
        r.textures.prune(&r.gl, r.textures.budget_bytes);
    }
}

/// A cell file and the texture files it names, read off the main thread.
pub struct CellLoad {
    pub grid: (i32, i32),
    pub cooked: CookedCell,
    /// (name, bytes) for textures not known to be loaded when the read started.
    pub textures: Vec<(String, Option<Vec<u8>>)>,
    pub file_bytes: usize,
    pub read_ms: f32,
    /// A big interior's batches, still being read: they come one at a time as the
    /// reader goes on (`cooked.batches` starts empty) and the stream ends when the
    /// sender is gone. None: every batch is in `cooked.batches`.
    pub stream: Option<Receiver<Part>>,
    /// Each batch's runs, the batches being merged already ([`merge_pieces`], on the worker);
    /// empty for batches left as they were.
    runs: Vec<Vec<Run>>,
    /// Each batch's lumps, and what they are looked at by (a streamed read's come with it).
    lumps: Vec<Lumps>,
    shade: Option<CellShade>,
}

/// What a streamed read sends: a batch and its lumps, and at the end the whole's shade.
pub enum Part {
    Batch(nvv_cooked::Batch, Lumps),
    Shade(CellShade),
}

/// Reads and parses one cooked cell; None when there is no file for it (or it is damaged).
pub fn read_cell(dir: &Path, world: u32, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    read_in(dir, nvv_cooked::EXTERIOR_DIR, world, grid, known)
}

/// As [`read_cell`], from a sub-folder of the cooked folder (`cells` or `lod`).
pub fn read_in(dir: &Path, sub: &str, world: u32, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    read_path(dir, &nvv_cooked::cell_path(dir, sub, world, grid), grid, known)
}

/// Texture files are read by this many threads at once: opening many small files one after
/// the other on the memory card is what makes a cell slow to read.
const TEXTURE_READERS: usize = 3;
/// Texture bytes one cell's read holds ahead of its upload, at most; the rest is read
/// as it is uploaded [design: about the size of an exterior cell's whole set].
const TEXTURE_READ_AHEAD_BYTES: usize = 6 * 1024 * 1024;
/// A texture reader thread's stack: a file read and a Vec, far below the 2 MiB default.
const READER_STACK: usize = 128 * 1024;

/// Reads one cooked file of `dir/sub` and the textures it names that are not `known`.
fn read_path(dir: &Path, path: &Path, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    let t = Instant::now();
    let (mut cooked, file_bytes) = CookedCell::from_file(path).ok()?;
    cooked.batches.iter_mut().for_each(crate::sheets::tidy);
    if cooked.heights.is_some() {
        nvv_cooked::pieces::clear_ground(&mut cooked);
        for batch in &mut cooked.batches {
            if matches!(batch.tier, Tier::TerrainBase | Tier::TerrainLayer) {
                rebase_land_uvs(&mut batch.vertices);
            }
        }
    }
    let textures = read_textures(dir, &cooked, known);
    Some(CellLoad { grid, cooked, textures, file_bytes, read_ms: t.elapsed().as_secs_f32() * 1000.0, stream: None, runs: Vec::new(), lumps: Vec::new(), shade: None })
}

/// The fewest solid triangles worth parting from a cut-out piece: a loaded cell's pieces are
/// merged afterwards (a draw call a texture), an interior's are each a draw call of their own.
const PART_LEAST: usize = 24;
const PART_LEAST_INSIDE: usize = 128;

/// What is left to do to a cell once read, on the worker that read it: its cut-out pieces
/// parted from what of them has no hole ([`crate::cutout`]), its pieces merged. Merging was
/// the main thread's, the whole cell in one frame however small the frame's share.
fn prepare(dir: &Path, kind: Kind, load: &mut CellLoad) {
    let t = Instant::now();
    prepare_batches(dir, kind, load);
    load.read_ms += t.elapsed().as_secs_f32() * 1000.0;
}

fn prepare_batches(dir: &Path, kind: Kind, load: &mut CellLoad) {
    let mut batches = std::mem::take(&mut load.cooked.batches);
    if matches!(kind, Kind::Cells | Kind::Interior(_)) {
        batches.retain(|b| !crate::effects::left_out(dir, b, &load.cooked.textures));
        let place = if let Kind::Interior(cell) = kind { cell } else { load.cooked.world };
        for b in &mut batches {
            crate::effects::brighten(dir, place, Vec3::from(load.cooked.origin), b, &load.cooked.textures);
        }
    }
    let least = match kind {
        Kind::Cells => PART_LEAST,
        Kind::Interior(_) => PART_LEAST_INSIDE,
        Kind::Lod | Kind::Mid => {
            // (A middle-distance cell's stand-ins, a batch a chunk, go in one with its big shapes.)
            (load.cooked.batches, load.runs) = merge_pieces(batches, kind == Kind::Lod);
            return;
        }
    };
    let mut parted = Vec::with_capacity(batches.len() + batches.len() / 2);
    for b in batches {
        let (b, solid) = crate::cutout::part(b, &load.cooked.textures, &load.textures, Some(dir), least);
        parted.push(b);
        parted.extend(solid);
    }
    // The flat things that lie on others (a poster on its wall) parted from the rest: they
    // are drawn a little nearer, or their wall comes through them.
    let most = if kind == Kind::Cells { crate::sheets::MOST_OUTSIDE } else { crate::sheets::MOST_INSIDE };
    let parted = crate::sheets::part(parted, &load.cooked.textures, most);
    (load.cooked.batches, load.runs) = if kind == Kind::Cells { merge_pieces(parted, false) } else { (parted, Vec::new()) };
    if !crate::occlusion::WANTED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut shade = CellShade::new(Vec3::from(load.cooked.origin));
    load.lumps = load.cooked.batches.iter_mut().enumerate().map(|(k, b)| shaded(&mut shade, b, load.runs.get(k).map_or(&[][..], Vec::as_slice))).collect();
    shade.done();
    load.shade = Some(shade);
}

/// A batch's lumps (none for what is not looked at: the ground, blended parts), its walls
/// taken in.
fn shaded(shade: &mut CellShade, b: &mut nvv_cooked::Batch, runs: &[Run]) -> Lumps {
    if !crate::occlusion::WANTED.load(std::sync::atomic::Ordering::Relaxed) || !matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small) || !matches!(b.alpha, AlphaKind::Opaque | AlphaKind::Test) {
        return Vec::new();
    }
    shade.covers_of(b);
    if runs.is_empty() {
        let all = b.indices.len() as u32;
        return vec![shade.lumps_of(b, 0, all)];
    }
    runs.iter().map(|r| shade.lumps_of(b, r.first, r.count)).collect()
}

/// Batches a streamed read holds ahead of the upload, at most (a batch is at most a few
/// MiB: 65,536 vertices).
const STREAM_AHEAD: usize = 3;
/// The streamed reader's own thread's stack.
const STREAM_STACK: usize = 256 * 1024;
/// Rooms bigger than this, unpacked, are read streamed (`read_streamed`): what a file of
/// 4 MiB held, packed as rooms were when this was found (2.4 times itself).
pub const STREAM_BYTES: u64 = 9 * 1024 * 1024;
/// No room is worth it under this: a few batches and it is in.
const STREAM_LEAST: u64 = 2 * 1024 * 1024;
/// Heap left alone by a room read whole, whatever else is asked for meanwhile.
const WHOLE_SPARE: u64 = 16 * 1024 * 1024;
/// What rooms over so many bytes, unpacked, are read in pieces now ([`room_to_read`]).
static STREAM_OVER: AtomicU64 = AtomicU64::new(STREAM_BYTES);
/// The unpacked bytes of the place being read whole now (0: none), for the log should the
/// memory run out.
pub static WHOLE: AtomicU64 = AtomicU64::new(0);

/// Tells the reader how much heap is free before a room is asked for. A room read whole
/// takes up to 3.5 times its unpacked size at once (measured on six rooms: 2.8 to 3.5; read
/// in pieces, 3 to 4 MiB in all), so with less than that and some to spare it is read in
/// pieces though it is a small one.
pub fn room_to_read(free: u64) {
    STREAM_OVER.store((free.saturating_sub(WHOLE_SPARE) * 2 / 7).clamp(STREAM_LEAST, STREAM_BYTES), std::sync::atomic::Ordering::Relaxed);
}

/// The heap free now, as the frame last told ([`heap_free`]); without a word, all there is.
static FREE: AtomicU64 = AtomicU64::new(u64::MAX);
/// What the reads outside running now are taken to want, bytes.
static HELD: AtomicU64 = AtomicU64::new(0);

/// Tells the readers of the world outside how much heap is free. Zero: short of it, one
/// read at a time.
pub fn heap_free(bytes: u64) {
    FREE.store(bytes, std::sync::atomic::Ordering::Relaxed);
}

/// Whether another read wanting `cost` bytes may start with `free` of the heap free, `held`
/// wanted by those running and `waiting` of this world's own on their way: the first always
/// may. Three cells of the wasteland read at once took 32 MiB over what was in use, and the
/// run ended on the next 2.5 MiB (device log 2026-12-28).
fn may_read(free: u64, held: u64, cost: u64, waiting: usize) -> bool {
    waiting == 0 || held.saturating_add(cost).saturating_add(WHOLE_SPARE) <= free
}

/// A running read's share of [`HELD`], given back when it ends, or is dropped unread.
struct Hold(u64);

impl Hold {
    fn new(cost: u64) -> Hold {
        HELD.fetch_add(cost, std::sync::atomic::Ordering::Relaxed);
        Hold(cost)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        HELD.fetch_sub(self.0, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether a room of so many bytes, unpacked, is read in pieces.
pub fn in_pieces(unpacked: u64) -> bool {
    unpacked > STREAM_OVER.load(std::sync::atomic::Ordering::Relaxed)
}

/// A big file's read on a thread of its own: the head and textures first (sent through
/// `tx` as a [`CellLoad`] with an empty batch list), then its batches one at a time through
/// [`CellLoad::stream`], at most [`STREAM_AHEAD`] waiting, each freed once uploaded. A
/// whole read big interior held its unpacked batches until the upload was done: 25 to
/// 35 MiB on top of a heap already at 265 MiB (FriendshipMetro02, 13.4 MiB packed, out of
/// memory on entering, device log 2026-12-09; zcChevyToVernon, 8.6 MiB, 289 of 300 MiB).
/// Its own thread, not a worker's: it waits on the upload, and the two workers must not.
/// Err: the thread could not be made (read it whole instead).
fn read_streamed(dir: PathBuf, path: PathBuf, grid: (i32, i32), known: Arc<Mutex<HashSet<String>>>, tx: Sender<((i32, i32), Option<CellLoad>)>) -> Result<(), ()> {
    let run = move || {
        crate::beside();
        let t = Instant::now();
        let opened = nvv_cooked::CookedCell::open(&path).and_then(|(mut r, size)| {
            let (cooked, n) = nvv_cooked::CookedCell::read_head(&mut r)?;
            Ok((r, size, cooked, n))
        });
        let Ok((mut r, file_bytes, cooked, n)) = opened else {
            let _ = tx.send((grid, None));
            return;
        };
        let textures = read_textures(&dir, &cooked, Some(&known));
        // The holes of the textures read just now, while their files are here; of those
        // known already, from an earlier look. No file is read for it alone: these are big
        // places, slow enough to enter.
        let names = cooked.textures.clone();
        // (A room's file is named by its cell.)
        let world = path.file_stem().and_then(|s| u32::from_str_radix(&s.to_string_lossy(), 16).ok()).unwrap_or(cooked.world);
        let origin = Vec3::from(cooked.origin);
        crate::cutout::look(&textures);
        let (btx, brx) = std::sync::mpsc::sync_channel(STREAM_AHEAD);
        let load = CellLoad { grid, cooked, textures, file_bytes, read_ms: t.elapsed().as_secs_f32() * 1000.0, stream: Some(brx), runs: Vec::new(), lumps: Vec::new(), shade: None };
        if tx.send((grid, Some(load))).is_err() {
            return;
        }
        let mut shade = CellShade::new(origin);
        for _ in 0..n {
            let Ok(mut b) = nvv_cooked::CookedCell::read_batch(&mut r) else { break };
            crate::sheets::tidy(&mut b);
            if matches!(b.tier, Tier::TerrainBase | Tier::TerrainLayer) {
                rebase_land_uvs(&mut b.vertices);
            }
            crate::effects::brighten(&dir, world, origin, &mut b, &names);
            let (b, solid) = crate::cutout::part(b, &names, &[], None, PART_LEAST_INSIDE);
            for mut b in [Some(b), solid].into_iter().flatten() {
                let lumps = shaded(&mut shade, &mut b, &[]);
                // Gone: the room was left before it was in.
                if btx.send(Part::Batch(b, lumps)).is_err() {
                    return;
                }
            }
        }
        shade.done();
        let _ = btx.send(Part::Shade(shade));
    };
    std::thread::Builder::new().name("nv_bigread".into()).stack_size(STREAM_STACK).spawn(run).map(|_| ()).map_err(|_| ())
}

/// The textures `cooked` names that are not `known`, read (up to the read-ahead cap).
fn read_textures(dir: &Path, cooked: &CookedCell, known: Option<&Mutex<HashSet<String>>>) -> Vec<(String, Option<Vec<u8>>)> {
    let names: Vec<&String> = cooked.textures.iter().filter(|n| !known.is_some_and(|k| k.lock().unwrap().contains(*n))).collect();
    // Those of the cut-out pieces first: their holes are looked for in the bytes read here.
    let cut: HashSet<u16> = cooked.batches.iter().filter(|b| crate::cutout::cut_out(b)).map(|b| b.texture).collect();
    let (mut first, rest): (Vec<&String>, Vec<&String>) = names.into_iter().partition(|n| cooked.textures.iter().position(|t| t == *n).is_some_and(|i| cut.contains(&(i as u16))));
    first.extend(rest);
    let names = first;
    // Texture bytes held from the read until the upload are capped: a big cell's whole set
    // read ahead sat on top of everything else (FriendshipMetro02, 13.4 MiB, ran the heap
    // out while its textures were read: crash dump 2026-12-08). What is past the cap is
    // left unread here and read one at a time as it is uploaded (`texture_from`'s fallback).
    let held = std::sync::atomic::AtomicUsize::new(0);
    let read = |chunk: &[&String]| -> Vec<(String, Option<Vec<u8>>)> {
        chunk
            .iter()
            .map(|n| {
                use std::sync::atomic::Ordering::Relaxed;
                if held.load(Relaxed) >= TEXTURE_READ_AHEAD_BYTES {
                    return ((*n).clone(), None);
                }
                let bytes = nvv_cooked::read_texture(dir, n);
                held.fetch_add(bytes.as_ref().map_or(0, Vec::len), Relaxed);
                ((*n).clone(), bytes)
            })
            .collect()
    };
    if names.len() < 8 {
        read(&names)
    } else {
        // The readers on small stacks (a file read needs little), and a chunk read here
        // when its thread cannot be made: three cells read at once made nine threads with
        // the default 2 MiB stacks, more than the Vita had left at boot, and the failed
        // thread aborted the run (crash dump 2026-11-29 19:08).
        let per = names.len().div_ceil(TEXTURE_READERS);
        std::thread::scope(|s| {
            let mut here = Vec::new();
            let mut handles = Vec::new();
            for c in names.chunks(per) {
                match std::thread::Builder::new().name("nv_texread".into()).stack_size(READER_STACK).spawn_scoped(s, move || {
                    crate::beside();
                    read(c)
                }) {
                    Ok(h) => handles.push(h),
                    Err(_) => here.extend(read(c)),
                }
            }
            here.extend(handles.into_iter().flat_map(|h| h.join().unwrap_or_default()));
            here
        })
    }
}

#[cfg(test)]
#[test]
fn land_rebase_preserves_repeat_phase_and_uv_gradients() {
    let mut packed = Vec::new();
    for uv in [[-947.0, 1040.0], [-946.5, 1040.5], [-947.5, 1041.0]] {
        nvv_cooked::pack_vertex(&mut packed, [0.0; 3], [0.0, 0.0, 1.0], uv, [255; 4]);
    }
    rebase_land_uvs(&mut packed);
    for (vertex, expected) in packed.chunks_exact(nvv_cooked::VERTEX_BYTES)
        .zip([[0.0, 0.0], [0.5, 0.5], [-0.5, 1.0]])
    {
        let u = f32::from_le_bytes(vertex[12..16].try_into().unwrap());
        let v = f32::from_le_bytes(vertex[16..20].try_into().unwrap());
        assert_eq!([u, v], expected);
    }
}

#[derive(Default, Clone, Debug)]
pub struct StreamStats {
    pub resident: usize,
    pub resident_gpu_bytes: usize,
    pub loaded: usize,
    pub unloaded: usize,
    pub requested: usize,
    pub missing: usize,
    pub read_ms_max: f32,
    /// Longest time spent uploading in one frame since the last `take_frame_stats`.
    pub upload_ms_max: f32,
    pub queued: usize,
    pub totals: CookedStats,
}

struct Uploading {
    load: CellLoad,
    cell: Cell,
    tex_ids: Vec<Option<usize>>,
    /// The next of the cell's textures to put on the GPU. They go up one a pass of the
    /// upload loop, so the budget is checked between them.
    tex_next: usize,
    /// True once every texture is up and the batches have been merged: batches only go up
    /// after that, because each one needs the texture ids.
    ready: bool,
    next: usize,
    /// Each batch's runs (`merge_pieces`); none for unmerged batches.
    runs: Vec<Vec<Run>>,
    /// Each batch's lumps.
    lumps: Vec<Lumps>,
}

pub struct StreamConfig {
    /// Cells kept loaded around the camera's cell (1 = 3×3).
    pub radius: i32,
    /// Cells are freed beyond this ring (radius + 1 avoids loading back and forth on a border).
    pub unload_radius: i32,
    /// Time the main thread may spend uploading per frame.
    pub upload_budget_ms: f32,
    /// Cells read but not uploaded yet, at most (they wait in the heap: a dense cell is ~8 MiB).
    pub max_in_flight: usize,
}

/// What a streamed world holds: exterior cells, or the game's distant LOD squares (4 × 4 cells).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Cells,
    Lod,
    /// The middle-distance cells (`mid/`, `nvv-mid`): one small untextured mesh a cell.
    Mid,
    /// One interior cell (its file under `interiors/`), streamed like a cell at grid (0, 0).
    Interior(u32),
}

impl Kind {
    /// Cells per grid step.
    fn step(self) -> i32 {
        match self {
            Kind::Cells | Kind::Mid | Kind::Interior(_) => 1,
            Kind::Lod => nvv_cooked::LOD_CELLS,
        }
    }
    /// The heap one read of it takes at its most, about: a cell of the wasteland 7 to 11 MiB
    /// (three at once: 21 to 32, device log 2026-12-28).
    fn cost(self) -> u64 {
        match self {
            Kind::Cells => 11 << 20,
            Kind::Lod => 3 << 20,
            Kind::Mid => 1 << 20,
            // (Weighed on its own: `in_pieces`.)
            Kind::Interior(_) => 0,
        }
    }
    fn folder(self) -> &'static str {
        match self {
            Kind::Cells => nvv_cooked::EXTERIOR_DIR,
            Kind::Lod => nvv_cooked::DISTANT_DIR,
            Kind::Mid => nvv_cooked::MID_DIR,
            Kind::Interior(_) => "interiors",
        }
    }
}

pub struct CookedWorld {
    dir: PathBuf,
    world: u32,
    kind: Kind,
    cfg: StreamConfig,
    cells: HashMap<(i32, i32), Cell>,
    pending: HashSet<(i32, i32)>,
    missing: HashSet<(i32, i32)>,
    known_textures: Arc<Mutex<HashSet<String>>>,
    tx: Sender<((i32, i32), Option<CellLoad>)>,
    rx: Receiver<((i32, i32), Option<CellLoad>)>,
    queue: VecDeque<CellLoad>,
    uploading: Option<Uploading>,
    pub stats: StreamStats,
    /// Distant LOD only: cells whose objects (and trees) are no longer drawn far off, as a
    /// loaded cell's are not: what stood there is gone (Fallout 3's TriggerLODApocalypse,
    /// Megaton destroyed).
    pub lod_hidden: HashSet<(i32, i32)>,
    /// Distant LOD only: squares kept loaded besides those around the camera (a far view
    /// the game is staged for: Megaton seen from Tenpenny Tower's roof). Empty most of
    /// the time; squares leave with the camera's ring once it is cleared.
    pub vista: HashSet<(i32, i32)>,
    /// Rows of cells (or squares) kept loaded past the ring on the side the camera faces,
    /// and that side as a grid step ((1, 0) east, (0, -1) south...): the view reaches
    /// farther ahead than behind (New Vitas 0.6 streams 15 cells and 35 LOD squares where
    /// a square ring is 9 and 25, its device log 2026-12-15).
    ahead: i32,
    facing: (i32, i32),
}

impl CookedWorld {
    pub fn new(dir: &Path, world: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, world, cfg, Kind::Cells)
    }

    /// One interior, read on a worker and uploaded within the frame budget like a cell
    /// (`cfg.radius` 0). Draw it with [`Self::draw`]; [`Self::settled`] says when it is in.
    pub fn new_interior(dir: &Path, cell: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, 0, cfg, Kind::Interior(cell))
    }

    /// Streams the distant LOD squares (`lod/`); `cfg.radius` counts squares.
    pub fn new_lod(dir: &Path, world: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, world, cfg, Kind::Lod)
    }

    /// Streams the middle-distance cells (`mid/`); draw them with [`draw_world`]'s
    /// [`Environment::mid`], past the loaded cells.
    pub fn new_mid(dir: &Path, world: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, world, cfg, Kind::Mid)
    }

    /// The worldspace streamed.
    pub fn world_id(&self) -> u32 {
        self.world
    }

    fn with_kind(dir: &Path, world: u32, cfg: StreamConfig, kind: Kind) -> CookedWorld {
        let (tx, rx) = channel();
        CookedWorld {
            dir: dir.to_path_buf(),
            world,
            kind,
            cfg,
            cells: HashMap::new(),
            pending: HashSet::new(),
            missing: HashSet::new(),
            known_textures: Arc::new(Mutex::new(HashSet::new())),
            tx,
            rx,
            queue: VecDeque::new(),
            uploading: None,
            lod_hidden: HashSet::new(),
            vista: HashSet::new(),
            ahead: 0,
            facing: (0, 0),
            stats: StreamStats::default(),
        }
    }

    /// Keeps `rows` more rows loaded on the side `dir` (the camera's view) faces most.
    pub fn set_ahead(&mut self, dir: Vec3, rows: i32) {
        self.ahead = rows.max(0);
        self.facing = if dir.x.abs() >= dir.y.abs() { (if dir.x >= 0.0 { 1 } else { -1 }, 0) } else { (0, if dir.y >= 0.0 { 1 } else { -1 }) };
    }

    /// Whether grid key `g` is in the window about `centre` reaching `reach` steps (plus the
    /// rows ahead on the facing side).
    fn in_window(&self, g: (i32, i32), centre: (i32, i32), reach: i32) -> bool {
        let st = self.kind.step();
        let (dx, dy) = ((g.0 - centre.0) / st, (g.1 - centre.1) / st);
        let (fx, fy) = self.facing;
        let (lo_x, hi_x) = (-reach + if fx < 0 { -self.ahead } else { 0 }, reach + if fx > 0 { self.ahead } else { 0 });
        let (lo_y, hi_y) = (-reach + if fy < 0 { -self.ahead } else { 0 }, reach + if fy > 0 { self.ahead } else { 0 });
        (lo_x..=hi_x).contains(&dx) && (lo_y..=hi_y).contains(&dy)
    }

    pub fn grid_of(p: Vec3) -> (i32, i32) {
        ((p.x / 4096.0).floor() as i32, (p.y / 4096.0).floor() as i32)
    }

    /// The grid key of the square (or cell) holding `p`: its south-west cell.
    fn key_of(&self, p: Vec3) -> (i32, i32) {
        if let Kind::Interior(_) = self.kind {
            return (0, 0);
        }
        let (x, y) = Self::grid_of(p);
        let st = self.kind.step();
        (x.div_euclid(st) * st, y.div_euclid(st) * st)
    }

    /// Cells loaded (for LOD: the main world's), as grid keys.
    pub fn loaded(&self) -> impl Iterator<Item = &(i32, i32)> {
        self.cells.keys()
    }

    /// Middle distance only: cells here, and those of them with stand-ins for their doors,
    /// mailboxes and fences (none: a `mid` folder cooked before there were any).
    pub fn with_stand_ins(&self) -> (usize, usize) {
        (self.cells.len(), self.cells.values().filter(|c| c.batches.iter().any(|b| b.tier == Tier::Medium || b.ranges.iter().any(|r| r.tier == Tier::Medium))).count())
    }

    pub fn is_loaded(&self, g: (i32, i32)) -> bool {
        self.cells.contains_key(&g)
    }

    /// Frees every loaded cell and drops queued reads (reads still running are dropped when
    /// they come back far from the camera). Streaming starts again on the next `update`.
    pub fn clear(&mut self, r: &mut Renderer) {
        for (_, cell) in self.cells.drain() {
            free_cell(r, cell);
            self.stats.unloaded += 1;
        }
        if let Some(u) = self.uploading.take() {
            free_cell(r, u.cell);
        }
        self.queue.clear();
        self.stats.resident = 0;
        self.stats.resident_gpu_bytes = 0;
        r.textures.prune(&r.gl, r.textures.budget_bytes);
    }

    /// Lets go of the cells read and not yet on their way to the GPU (they are asked for
    /// again): how many.
    pub fn drop_waiting(&mut self) -> usize {
        let n = self.queue.len();
        self.queue.clear();
        n
    }

    /// Requests, uploads (within the budget) and frees cells for a camera position.
    /// `spawn` runs a job on a worker thread.
    pub fn update(&mut self, r: &mut Renderer, camera: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        // Share the live resident set with TextureCache so workers skip only textures that are
        // currently resident and re-read any that were evicted.
        if !Arc::ptr_eq(&self.known_textures, &r.textures.resident_set()) {
            self.known_textures = r.textures.resident_set();
        }
        let centre = self.key_of(camera);
        let st = self.kind.step();
        let mut tex_changed = false;

        // Free what is beyond the unload ring.
        let far: Vec<(i32, i32)> = self
            .cells
            .keys()
            .copied()
            .filter(|g| !self.in_window(*g, centre, self.cfg.unload_radius) && !self.vista.contains(g))
            .collect();
        for g in far {
            if let Some(cell) = self.cells.remove(&g) {
                free_cell(r, cell);
                self.stats.unloaded += 1;
                tex_changed = true;
            }
        }

        // Request what is missing, nearest first.
        let mut wanted = Vec::new();
        let reach = self.cfg.radius + self.ahead;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let g = (centre.0 + dx * st, centre.1 + dy * st);
                if !self.in_window(g, centre, self.cfg.radius) {
                    continue;
                }
                let busy = self.uploading.as_ref().is_some_and(|u| u.load.grid == g) || self.queue.iter().any(|l| l.grid == g);
                if !self.cells.contains_key(&g) && !self.pending.contains(&g) && !self.missing.contains(&g) && !busy {
                    wanted.push((dx * dx + dy * dy, g));
                }
            }
        }
        // The far view's squares, after the ring around the camera.
        for &g in &self.vista {
            let busy = self.uploading.as_ref().is_some_and(|u| u.load.grid == g) || self.queue.iter().any(|l| l.grid == g);
            if !self.cells.contains_key(&g) && !self.pending.contains(&g) && !self.missing.contains(&g) && !busy {
                let (dx, dy) = ((g.0 - centre.0) / st.max(1), (g.1 - centre.1) / st.max(1));
                wanted.push((1_000_000 + dx * dx + dy * dy, g));
            }
        }
        wanted.sort();
        let mut in_flight = self.pending.len() + self.queue.len() + usize::from(self.uploading.is_some());
        let cost = self.kind.cost();
        for (_, g) in wanted.into_iter().take(self.cfg.max_in_flight.saturating_sub(in_flight)) {
            let now = std::sync::atomic::Ordering::Relaxed;
            if cost > 0 && !may_read(FREE.load(now), HELD.load(now), cost, in_flight) {
                break;
            }
            in_flight += 1;
            self.pending.insert(g);
            self.stats.requested += 1;
            let (dir, world, tx, known) = (self.dir.clone(), self.world, self.tx.clone(), self.known_textures.clone());
            let folder = self.kind.folder();
            let path = match self.kind {
                Kind::Interior(cell) => dir.join(folder).join(nvv_cooked::interiors::file_name(cell)),
                _ => nvv_cooked::cell_path(&dir, folder, world, g),
            };
            let big = matches!(self.kind, Kind::Interior(_)) && in_pieces(nvv_cooked::unpacked_len(&path));
            if big && read_streamed(dir.clone(), path.clone(), g, known.clone(), tx.clone()).is_ok() {
                continue;
            }
            let kind = self.kind;
            let hold = Hold::new(cost);
            spawn(Box::new(move || {
                let _hold = hold;
                let inside = matches!(kind, Kind::Interior(_));
                if inside {
                    WHOLE.store(nvv_cooked::unpacked_len(&path), std::sync::atomic::Ordering::Relaxed);
                }
                let mut load = read_path(&dir, &path, g, Some(&known));
                if let Some(l) = &mut load {
                    prepare(&dir, kind, l);
                }
                if inside {
                    WHOLE.store(0, std::sync::atomic::Ordering::Relaxed);
                }
                let _ = tx.send((g, load));
            }));
        }

        // Collect finished reads.
        while let Ok((g, load)) = self.rx.try_recv() {
            self.pending.remove(&g);
            match load {
                Some(l) => {
                    self.stats.read_ms_max = self.stats.read_ms_max.max(l.read_ms);
                    self.stats.totals.file_bytes += l.file_bytes;
                    self.queue.push_back(l);
                }
                None => {
                    self.missing.insert(g);
                    self.stats.missing += 1;
                }
            }
        }

        // Upload within the budget: textures of a cell first, then its batches.
        let t = Instant::now();
        let budget = self.cfg.upload_budget_ms;
        while t.elapsed().as_secs_f32() * 1000.0 < budget {
            if self.uploading.is_none() {
                // Nearest queued cell still wanted; drop the ones the camera left behind.
                let reach = (self.cfg.unload_radius + self.ahead) * st;
                let vista = &self.vista;
                self.queue.retain(|l| ((l.grid.0 - centre.0).abs() <= reach && (l.grid.1 - centre.1).abs() <= reach) || vista.contains(&l.grid));
                let Some(i) = (0..self.queue.len()).min_by_key(|&i| {
                    let g = self.queue[i].grid;
                    (g.0 - centre.0).pow(2) + (g.1 - centre.1).pow(2)
                }) else {
                    break;
                };
                let load = self.queue.remove(i).unwrap();
                let cell = new_cell(&load.cooked);
                self.uploading = Some(Uploading { load, cell, tex_ids: Vec::new(), tex_next: 0, ready: false, next: 0, runs: Vec::new(), lumps: Vec::new() });
                continue;
            }
            let u = self.uploading.as_mut().unwrap();
            // The cell's textures, one a pass. They all used to go up inside a single pass,
            // so the budget was only ever checked between whole cells: a Capital Wasteland
            // cell's textures took 40-125 ms in one frame, which is the stutter felt walking
            // toward Megaton with new cells streaming in (device log 2026-12-19).
            if u.tex_next < u.load.cooked.textures.len() {
                let name = u.load.cooked.textures[u.tex_next].clone();
                let mut st = std::mem::take(&mut self.stats.totals);
                let data = u.load.textures.iter().find(|(n, _)| *n == name).and_then(|(_, d)| d.as_deref());
                let id = texture_from(r, &self.dir, &name, data, true, &mut st);
                self.stats.totals = st;
                u.tex_ids.push(id);
                // On the GPU now: its bytes are not held while the rest of the cell goes up.
                if let Some(e) = u.load.textures.iter_mut().find(|(n, _)| *n == name) {
                    e.1 = None;
                }
                u.tex_next += 1;
                tex_changed = true;
                continue;
            }
            if !u.ready {
                u.load.textures = Vec::new();
                u.cell.tex_ids = retain_cell_textures(r, &u.tex_ids);
                u.runs = std::mem::take(&mut u.load.runs);
                u.lumps = std::mem::take(&mut u.load.lumps);
                u.ready = true;
                tex_changed = true;
                continue;
            }
            if u.next >= u.load.cooked.batches.len() {
                // A streamed read's next batch, if it has come; wait for it otherwise.
                if let Some(rx) = &u.load.stream {
                    match rx.try_recv() {
                        Ok(Part::Batch(b, lumps)) => {
                            u.load.cooked.batches.push(b);
                            u.lumps.push(lumps);
                        }
                        Ok(Part::Shade(s)) => u.load.shade = Some(s),
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => u.load.stream = None,
                    }
                    continue;
                }
            }
            if u.next < u.load.cooked.batches.len() {
                let origin = Vec3::from(u.load.cooked.origin);
                let mut st = std::mem::take(&mut self.stats.totals);
                let runs = u.runs.get_mut(u.next).map(std::mem::take).unwrap_or_default();
                let lumps = u.lumps.get_mut(u.next).map(std::mem::take).unwrap_or_default();
                upload_batch(r, &self.dir, &mut u.cell, origin, &u.load.cooked.batches[u.next], runs, lumps, &u.tex_ids, &u.load.cooked.textures, &mut st);
                self.stats.totals = st;
                // On the GPU now: its bytes are not held until the whole cell is up.
                let b = &mut u.load.cooked.batches[u.next];
                b.vertices = Vec::new();
                b.indices = Vec::new();
                u.next += 1;
            } else {
                let mut done = self.uploading.take().unwrap();
                if let Some(mut shade) = done.load.shade.take() {
                    shade.drawn_only(|t| done.tex_ids.get(t as usize).is_some_and(Option::is_some));
                    done.cell.shade = Some(Arc::new(shade));
                }
                self.stats.totals.cells += 1;
                self.stats.loaded += 1;
                self.cells.insert(done.cell.grid, done.cell);
            }
        }
        if tex_changed {
            r.textures.prune(&r.gl, r.textures.budget_bytes);
        }
        self.stats.upload_ms_max = self.stats.upload_ms_max.max(t.elapsed().as_secs_f32() * 1000.0);
        self.stats.resident = self.cells.len();
        self.stats.resident_gpu_bytes = self.cells.values().map(|c| c.gpu_bytes).sum();
        self.stats.queued = self.queue.len() + self.pending.len() + usize::from(self.uploading.is_some());
    }

    /// True when every wanted cell around `camera` is loaded (or has no file).
    pub fn settled(&self, camera: Vec3) -> bool {
        let c = self.key_of(camera);
        let st = self.kind.step();
        (-self.cfg.radius..=self.cfg.radius).all(|dy| {
            (-self.cfg.radius..=self.cfg.radius).all(|dx| {
                let g = (c.0 + dx * st, c.1 + dy * st);
                self.cells.contains_key(&g) || self.missing.contains(&g)
            })
        })
    }

    /// Returns and resets the per-frame maxima (for a periodic report).
    pub fn take_frame_stats(&mut self) -> (f32, f32) {
        let r = (self.stats.upload_ms_max, self.stats.read_ms_max);
        self.stats.upload_ms_max = 0.0;
        self.stats.read_ms_max = 0.0;
        r
    }

    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        height_in(self.cells.values(), x, y)
    }

    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4], small_distance: f32, hidden: Option<&HiddenSet>) -> NearTris {
        draw_cells(self.cells.values(), r, viewproj, camera, light, clear, small_distance, hidden)
    }

    /// The loaded cells' walls and boxes, to look for what stands behind them.
    pub fn shades(&self) -> Vec<((i32, i32), Arc<CellShade>)> {
        self.cells.iter().filter_map(|(g, c)| Some((*g, c.shade.clone()?))).collect()
    }
}

/// The near world and the distant LOD in one frame: near objects; LOD objects except the
/// segments of loaded cells; near terrain; LOD terrain sunk 2,000 units under the loaded cells
/// (NVForever's rule, layer3.md, done in the vertex shader); near terrain layers; near blends.
/// `object_far` limits the near world's large objects; the fog (and the LOD) reach `light.fog_far`.
#[allow(clippy::too_many_arguments)]
/// What is drawn around the cooked world besides its cells and LOD.
#[derive(Default)]
pub struct Environment<'a> {
    pub sky: Option<(&'a crate::sky::Sky, &'a crate::sky::SkyFrame)>,
    pub water: Option<&'a crate::water::Water>,
    /// Placed actors, and the place drawn (their exterior or interior).
    pub actors: Option<(&'a std::cell::RefCell<crate::actors::ActorSet>, nvv_cooked::interiors::Place)>,
    /// Runs a job on a worker (actor models are read there).
    pub spawn: Option<&'a dyn Fn(Box<dyn FnOnce() + Send>)>,
    /// Real seconds since start (water ripples).
    pub seconds: f32,
    /// The middle-distance cells, drawn where no cell is loaded; the distant LOD's
    /// objects are not drawn over them.
    pub mid: Option<&'a CookedWorld>,
    /// What stands behind walls this frame.
    pub hidden: Option<&'a HiddenSet>,
}

/// What a frame's loaded cells cost, for the frame report.
#[derive(Default, Clone, Copy, Debug)]
pub struct NearTris {
    /// Triangles of the loaded cells' objects that passed the frustum and their tier's reach.
    pub drawn: usize,
    /// Triangles of the stand-ins drawn for loaded cells' things past their reach.
    pub stand_ins: usize,
    /// Of `drawn`, those left out as standing behind walls.
    pub hidden: usize,
    /// Of those, large objects past `object_far`: what capping their reach would save.
    pub large_past_object_far: usize,
    /// Which part of the world each draw call went to. `draw` is 10 ms of a 30 ms frame
    /// with about 390 calls in the views toward Megaton, and the count alone does not say
    /// which of them to go after (device log 2026-12-19).
    pub draws: DrawSplit,
}

/// Draw calls a frame's world drawing spent, by what they drew.
#[derive(Default, Clone, Copy, Debug)]
pub struct DrawSplit {
    pub near: u32,
    pub mid: u32,
    pub lod: u32,
    pub sky: u32,
    pub actors: u32,
    pub water: u32,
}

pub fn draw_world(
    r: &mut Renderer,
    near: &CookedWorld,
    lod: Option<&CookedWorld>,
    viewproj: &Mat4,
    camera: Vec3,
    light: &Lighting,
    clear: [f32; 4],
    small_distance: f32,
    object_far: f32,
    // How far a loaded cell's large objects reach; 0 for the fog's own reach.
    large_far: f32,
    env: &Environment,
) -> NearTris {
    let planes = frustum_planes(viewproj);
    let medium_distance = (small_distance * 1.8).min(object_far);
    let mut tris = NearTris::default();
    // The sections below interleave (near opaque, the mid ring and LOD, the sky, near
    // alpha, the actors, the water, near blended), so each one's calls are counted off at
    // its edge rather than summed at the end. Set after `r.begin`, which clears the stats:
    // taken before it, this held the last frame's count and the first subtraction wrapped
    // (device log 2026-12-19 read "near cells 4294967213").
    let mut mark;
    let large_limit = match large_far > 0.0 {
        true => large_far.min(light.fog_far),
        false => light.fog_far,
    };
    let near_limit = |tier: Tier| -> f32 {
        match tier {
            Tier::Small => small_distance,
            Tier::Medium => medium_distance,
            // A loaded cell's large objects and land are drawn as far as the fog: the
            // distant LOD is left out under every loaded cell, so a wall culled at
            // OBJECT_FAR in a loaded cell left a hole the LOD did not fill (Megaton's walls
            // came and went as the player moved, its door, a loose object, stayed;
            // 2026-12-15). The loaded cells end two cells out, so this costs little.
            // It does not: in Megaton it is most of the frame's 315k triangles, because the
            // distant LOD it stands in for is all but uncooked (2 squares of 25 with a file,
            // 2026-12-19). `large_far` in gfxtest.txt caps it again for a measurement.
            _ => large_limit,
        }
    };
    // (A merged batch holds things of every reach: whether each is near enough is asked of
    // its pieces.)
    let near_visible = |b: &Batch| -> bool {
        let limit = if b.ranges.is_empty() { near_limit(b.tier) } else { large_limit };
        b.center.distance(camera) - b.radius < limit && sphere_visible(&planes, b.center, b.radius)
    };
    let hand_over = medium_distance + CHUNK_MORE;
    let piece_visible = |p: &Run, chunks: &ChunksIn| -> bool {
        let near = match p.tier {
            Tier::Medium => chunks.has(p.cell),
            t => p.center.distance(camera) - p.radius < near_limit(t),
        };
        near && sphere_visible(&planes, p.center, p.radius)
    };
    let far_visible = |b: &Batch| b.center.distance(camera) - b.radius < light.fog_far && sphere_visible(&planes, b.center, b.radius);
    let is_object = |b: &Batch| matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small);
    let is_test = |b: &Batch| matches!(b.part.alpha, Alpha::Test(_));
    // The nearest cell first: a cut-out part behind something already drawn is not shaded.
    let mut close: Vec<&Cell> = near.cells.values().collect();
    let away = |c: &Cell| {
        let (x, y) = ((c.grid.0 as f32 + 0.5) * 4096.0 - camera.x, (c.grid.1 as f32 + 0.5) * 4096.0 - camera.y);
        x * x + y * y
    };
    close.sort_by(|a, b| away(a).total_cmp(&away(b)));
    let chunks: Vec<ChunksIn> = close.iter().map(|c| ChunksIn::new(c, camera, hand_over)).collect();
    r.begin(viewproj, camera, light, clear);
    mark = r.stats.draws;

    // Opaque first (the plain shader keeps the GPU's hidden-surface removal), then alpha-tested
    // parts (the cutout shader) over the depth already laid down, then terrain layers and blends.
    // Those pulled toward the eye after the rest: they have a program of their own.
    for pulled in [false, true] {
        for (&cell, chunks) in close.iter().zip(&chunks) {
            for b in cell.batches.iter().filter(|b| is_object(b) && b.part.alpha == Alpha::Opaque && (b.part.pull > 0) == pulled && near_visible(b)) {
                if b.tier == Tier::Large && b.center.distance(camera) - b.radius >= object_far {
                    tris.large_past_object_far += b.part.triangles();
                }
                let was = r.stats.triangles;
                let hidden = draw_near_batch(r, cell, b, &|p| piece_visible(p, chunks), env.hidden.and_then(|h| h.of(cell)));
                tris.hidden += hidden;
                tris.drawn += (r.stats.triangles - was) as usize + hidden;
            }
        }
    }
    for &cell in &close {
        for b in cell.batches.iter().filter(|b| b.tier == Tier::TerrainBase && near_visible(b)) {
            r.draw(&b.part, &cell.matrix, false);
        }
    }
    let hidden_cells = HiddenCells::new(near.cells.keys().copied().chain(lod.iter().flat_map(|l| l.lod_hidden.iter().copied())));
    let gone = |g: (i32, i32)| hidden_cells.has(g);
    tris.draws.near += r.stats.draws - mark;
    mark = r.stats.draws;
    let mid_drawn = |g: (i32, i32)| env.mid.is_some_and(|m| m.is_loaded(g)) && !gone(g);
    if let Some(mid) = env.mid {
        for cell in mid.cells.values().filter(|c| mid_drawn(c.grid)) {
            for b in cell.batches.iter().filter(|b| is_object(b) && b.part.alpha == Alpha::Opaque && far_visible(b)) {
                r.draw_untextured(&b.part, &cell.matrix);
            }
        }
        // A loaded cell's own middling things past their reach: their few-sided stand-ins
        // (doors, mailboxes, fences: `nvv-mid`), chunk by chunk as the things themselves go.
        let destroyed = |g: &(i32, i32)| lod.is_some_and(|l| l.lod_hidden.contains(g));
        let was = r.stats.triangles;
        for (&cell, chunks) in close.iter().zip(&chunks).filter(|(c, _)| !destroyed(&c.grid)) {
            let Some(far) = mid.cells.get(&cell.grid) else { continue };
            for b in far.batches.iter().filter(|b| is_object(b) && b.part.alpha == Alpha::Opaque && far_visible(b)) {
                draw_mid_runs(r, far, b, &|p| p.tier == Tier::Medium && !chunks.has(p.cell) && sphere_visible(&planes, p.center, p.radius));
            }
        }
        tris.stand_ins = (r.stats.triangles - was) as usize;
    }
    tris.draws.mid += r.stats.draws - mark;
    mark = r.stats.draws;
    let lod_whole_hidden = |sq: &Cell, b: &Batch| -> bool {
        if b.cell == nvv_cooked::NO_CELL {
            (0..4).any(|dx| (0..4).any(|dy| gone((sq.grid.0 + dx, sq.grid.1 + dy))))
        } else {
            gone(lod_cell(sq, b.cell))
        }
    };
    if let Some(lod) = lod {
        for sq in lod.cells.values() {
            for b in sq.batches.iter().filter(|b| is_object(b) && !is_test(b) && far_visible(b)) {
                draw_lod_batch(r, sq, b, &gone, lod_whole_hidden(sq, b));
            }
        }
        // The distant ground is sunk under the loaded cells' own. Only under a box of cells
        // that are all loaded: the box around every loaded cell held cells not loaded (those
        // kept behind after a diagonal walk), and the ground there sank out of sight, holes
        // in the middle distance (2026-12-16).
        let rect = match loaded_box(near) {
            Some((x0, y0, x1, y1)) => [x0 as f32 * 4096.0, y0 as f32 * 4096.0, (x1 + 1) as f32 * 4096.0, (y1 + 1) as f32 * 4096.0],
            None => [0.0; 4],
        };
        r.set_sink(rect, 2000.0);
        // A small place (Megaton: 8 cells, not a full box) has loaded cells outside that box
        // and, beside them, cells that are nothing but distant ground. There the rough ground
        // came up through the real floor: a square holding both is left out.
        let pokes_through = |sq: &Cell| {
            let mut cells = (0..16).map(|c| lod_cell(sq, c));
            let boxed = |g: (i32, i32)| {
                let (x, y) = (g.0 as f32 * 4096.0, g.1 as f32 * 4096.0);
                x >= rect[0] && x < rect[2] && y >= rect[1] && y < rect[3]
            };
            cells.clone().any(|g| near.is_loaded(g) && !boxed(g)) && cells.any(|g| near.missing.contains(&g))
        };
        for sq in lod.cells.values().filter(|sq| !pokes_through(sq)) {
            for b in sq.batches.iter().filter(|b| b.tier == Tier::TerrainBase && far_visible(b)) {
                r.draw(&b.part, &sq.matrix, false);
            }
        }
        r.set_sink([0.0; 4], 0.0);
    }
    tris.draws.lod += r.stats.draws - mark;
    mark = r.stats.draws;
    if let Some((sky, frame)) = env.sky {
        sky.draw(r, frame, camera, light.fog_far);
        tris.draws.sky += r.stats.draws - mark;
        mark = r.stats.draws;
    }
    for (&cell, chunks) in close.iter().zip(&chunks) {
        for b in cell.batches.iter().filter(|b| is_object(b) && is_test(b) && near_visible(b)) {
            if b.tier == Tier::Large && b.center.distance(camera) - b.radius >= object_far {
                tris.large_past_object_far += b.part.triangles();
            }
            let was = r.stats.triangles;
            let hidden = draw_near_batch(r, cell, b, &|p| piece_visible(p, chunks), env.hidden.and_then(|h| h.of(cell)));
            tris.hidden += hidden;
            tris.drawn += (r.stats.triangles - was) as usize + hidden;
        }
    }
    if let Some(lod) = lod {
        for sq in lod.cells.values() {
            for b in sq.batches.iter().filter(|b| is_object(b) && is_test(b) && far_visible(b)) {
                draw_lod_batch(r, sq, b, &gone, lod_whole_hidden(sq, b));
            }
        }
    }
    for &cell in &close {
        for b in cell.batches.iter().filter(|b| b.tier == Tier::TerrainLayer && near_visible(b)) {
            r.draw(&b.part, &cell.matrix, true);
        }
    }
    tris.draws.near += r.stats.draws - mark;
    mark = r.stats.draws;
    if let Some((actors, place)) = env.actors {
        let inline = |job: Box<dyn FnOnce() + Send>| job();
        let mut actors = actors.borrow_mut();
        actors.near_cells.clear();
        actors.near_cells.extend(near.cells.keys().copied());
        actors.medium_reach = medium_distance;
        actors.draw(r, place, viewproj, &planes, camera, light, env.seconds, env.spawn.unwrap_or(&inline));
    }
    tris.draws.actors += r.stats.draws - mark;
    mark = r.stats.draws;
    if let Some(water) = env.water {
        let sky = env.sky.map_or([light.fog_col.x, light.fog_col.y, light.fog_col.z], |(_, f)| crate::sky::Sky::horizon(f));
        water.draw(r, viewproj, &planes, camera, light, &crate::water::WaterLight { sky, seconds: env.seconds, above: sky, body: [1.0; 3], clouds: None });
    }
    tris.draws.water += r.stats.draws - mark;
    mark = r.stats.draws;
    for &cell in &close {
        for b in cell.batches.iter().filter(|b| is_object(b) && b.part.alpha.blended() && near_visible(b)) {
            tris.drawn += b.part.triangles();
            if b.tier == Tier::Large && b.center.distance(camera) - b.radius >= object_far {
                tris.large_past_object_far += b.part.triangles();
            }
            r.draw(&b.part, &cell.matrix, false);
        }
    }
    tris.draws.near += r.stats.draws - mark;
    r.end();
    tris
}

fn height_in<'a>(cells: impl Iterator<Item = &'a Cell>, x: f32, y: f32) -> Option<f32> {
    let grid = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
    let mut cells = cells;
    let cell = cells.find(|c| c.grid == grid)?;
    let h = cell.heights.as_ref()?;
    // On the triangle of the four LAND vertices around the point (128 units apart) it is
    // drawn with: their square is cut from its south-west corner to its north-east one.
    let fx = ((x - grid.0 as f32 * 4096.0) / 128.0).clamp(0.0, 32.0);
    let fy = ((y - grid.1 as f32 * 4096.0) / 128.0).clamp(0.0, 32.0);
    let (c0, r0) = ((fx.floor() as usize).min(31), (fy.floor() as usize).min(31));
    let (u, v) = (fx - c0 as f32, fy - r0 as f32);
    let at = |r: usize, c: usize| h.get(r * 33 + c).copied();
    let (a, b, c, d) = (at(r0, c0)?, at(r0, c0 + 1)?, at(r0 + 1, c0)?, at(r0 + 1, c0 + 1)?);
    Some(if u >= v { a + (b - a) * u + (d - b) * v } else { a + (d - c) * u + (c - a) * v })
}

/// Opaque and alpha-tested objects, terrain bases, terrain layers, then blended objects.
fn draw_cells<'a>(
    cells: impl Iterator<Item = &'a Cell> + Clone,
    r: &mut Renderer,
    viewproj: &Mat4,
    camera: Vec3,
    light: &Lighting,
    clear: [f32; 4],
    small_distance: f32,
    hidden: Option<&HiddenSet>,
) -> NearTris {
    let mut tris = NearTris::default();
    let planes = frustum_planes(viewproj);
    let medium_distance = (small_distance * 1.8).min(light.fog_far);
    let visible = |b: &Batch| -> bool {
        let limit = match b.tier {
            Tier::Small => small_distance,
            Tier::Medium => medium_distance,
            _ => light.fog_far,
        };
        b.center.distance(camera) - b.radius < limit && sphere_visible(&planes, b.center, b.radius)
    };
    r.begin(viewproj, camera, light, clear);
    // Opaque first (the plain shader keeps the GPU's hidden-surface removal), then alpha-tested
    // objects, terrain layers and blends (as in draw_world).
    let object = |b: &Batch| matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small);
    let passes: [&dyn Fn(&Batch) -> bool; 6] = [
        &|b| object(b) && b.part.alpha == Alpha::Opaque && b.part.pull == 0,
        &|b| object(b) && b.part.alpha == Alpha::Opaque && b.part.pull > 0,
        &|b| b.tier == Tier::TerrainBase,
        &|b| object(b) && matches!(b.part.alpha, Alpha::Test(_)),
        &|b| b.tier == Tier::TerrainLayer,
        &|b| object(b) && b.part.alpha.blended(),
    ];
    for (pass, wanted) in passes.iter().enumerate() {
        for cell in cells.clone() {
            let behind = hidden.and_then(|h| h.of(cell));
            for b in cell.batches.iter().filter(|b| wanted(b) && visible(b)) {
                if pass != 2 && pass != 4 {
                    tris.drawn += b.part.triangles();
                }
                if behind.is_some() && !b.lumps.is_empty() {
                    tris.hidden += draw_near_batch(r, cell, b, &|_| true, behind);
                } else {
                    r.draw(&b.part, &cell.matrix, pass == 4);
                }
            }
        }
    }
    r.end();
    tris
}

/// The six planes of the view, each scaled so its normal is one unit long. Normalizing
/// here costs six square roots a frame; leaving it to the tests cost one for every plane
/// of every sphere tested -- tens of thousands a frame, about a millisecond of the Vita's
/// draw (2026-12-17). Callers may still divide by the normal's length: it is now 1.
pub fn frustum_planes(m: &Mat4) -> [Vec4; 6] {
    let row = |i: usize| Vec4::new(m.x_axis[i], m.y_axis[i], m.z_axis[i], m.w_axis[i]);
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let unit = |p: Vec4| {
        let len = p.truncate().length();
        if len > 1e-9 {
            p / len
        } else {
            p
        }
    };
    [unit(r3 + r0), unit(r3 - r0), unit(r3 + r1), unit(r3 - r1), unit(r3 + r2), unit(r3 - r2)]
}

fn sphere_visible(planes: &[Vec4; 6], c: Vec3, r: f32) -> bool {
    // The planes come normalized from [`frustum_planes`], so the distance is the dot alone.
    planes.iter().all(|p| p.truncate().dot(c) + p.w >= -r)
}

#[cfg(test)]
#[test]
fn a_loaded_cells_reaches_go_in_one_batch_the_farthest_first() {
    let piece = |tier, cell, texture| {
        let mut vertices = Vec::new();
        for x in 0..3 {
            nvv_cooked::pack_vertex(&mut vertices, [x as f32, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0; 2], [255; 4]);
        }
        nvv_cooked::Batch { texture, alpha: AlphaKind::Opaque, alpha_ref: 0, tier, cell, center: [0.0; 3], radius: 4.0, vertices, indices: vec![0, 1, 2] }
    };
    let pieces = || vec![piece(Tier::Small, 0x66, 1), piece(Tier::Medium, 0x99, 1), piece(Tier::Large, 0x67, 1), piece(Tier::Small, 0x77, 2), piece(Tier::Medium, 0x66, 1)];
    let (merged, runs) = merge_pieces(pieces(), false);
    let told: Vec<_> = merged.iter().zip(&runs).map(|(b, r)| (b.texture, b.tier, r.iter().map(|r| (r.tier, r.cell, r.first)).collect::<Vec<_>>())).collect();
    assert_eq!(
        told,
        [
            (1, Tier::Large, vec![(Tier::Large, 0x67, 0), (Tier::Medium, 0x66, 3), (Tier::Medium, 0x99, 6), (Tier::Small, 0x66, 9)]),
            (2, Tier::Small, vec![(Tier::Small, 0x77, 0)])
        ]
    );
    // The distant squares' pieces are told apart by tier as before.
    assert_eq!(merge_pieces(pieces(), true).0.len(), 4);
}

#[cfg(test)]
#[test]
fn a_chunks_things_or_their_stand_ins_are_drawn_never_both_nor_neither() {
    let cell = Cell { grid: (0, 0), matrix: Mat4::from_translation(Vec3::new(2048.0, 2048.0, 0.0)) * Mat4::from_scale(Vec3::splat(nvv_cooked::POS_SCALE)), batches: Vec::new(), tex_ids: Vec::new(), gpu_bytes: 0, heights: None, shade: None };
    let c = ChunksIn::new(&cell, Vec3::new(-3000.0, 512.0, 100.0), 4400.0);
    // In a row away from the camera: 3,512 units and 1,024 more each.
    assert_eq!([6, 7, 8, 9].map(|x| c.has(6 * 16 + x)), [true, false, false, false]);
    assert!((0..=255u8).all(|k| c.has(k) == c.asked(k)));
}

#[cfg(test)]
#[test]
fn merged_pieces_keep_what_was_cut_out_apart_from_the_solid() {
    let piece = |alpha, alpha_ref, cell| {
        let mut vertices = Vec::new();
        for x in 0..3 {
            nvv_cooked::pack_vertex(&mut vertices, [x as f32, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0; 2], [255; 4]);
        }
        nvv_cooked::Batch { texture: 1, alpha, alpha_ref, tier: Tier::Large, cell, center: [0.0; 3], radius: 4.0, vertices, indices: vec![0, 1, 2] }
    };
    let was = crate::cutout::WAS_CUTOUT;
    let (merged, runs) = merge_pieces(
        vec![piece(AlphaKind::Opaque, 0, 0), piece(AlphaKind::Opaque, was, 0), piece(AlphaKind::Test, 128, 0), piece(AlphaKind::Opaque, was, 1), piece(AlphaKind::Opaque, 0, 1)],
        false,
    );
    let kinds: Vec<_> = merged.iter().zip(&runs).map(|(b, r)| (b.alpha, b.alpha_ref, b.indices.clone(), r.len())).collect();
    assert_eq!(
        kinds,
        [(AlphaKind::Opaque, 0, vec![0, 1, 2, 3, 4, 5], 2), (AlphaKind::Opaque, was, vec![0, 1, 2, 3, 4, 5], 2), (AlphaKind::Test, 128, vec![0, 1, 2], 1)]
    );
}

#[cfg(test)]
mod room_tests {
    use super::*;

    /// A big room is always read in pieces, a small one only when memory is short: read
    /// whole it takes up to three and a half times its size.
    #[test]
    fn cells_are_read_as_many_at_once_as_the_heap_has_room_for() {
        let mib = |n: u64| n << 20;
        let cost = Kind::Cells.cost();
        let at_once = |free: u64| (0..3).take_while(|&k| may_read(free, k * cost, cost, k as usize)).count();
        // The heap as it is outdoors: all three. As it was when the run ended (257 of 300 in
        // use): two. Short of it: one, never none.
        assert_eq!((at_once(mib(52)), at_once(mib(43)), at_once(mib(30)), at_once(0)), (3, 2, 1, 1));
        // Before the frame has said anything: as before.
        assert_eq!(at_once(u64::MAX), 3);
    }

    #[test]
    fn a_reads_share_is_given_back_when_it_ends_or_is_dropped() {
        let now = std::sync::atomic::Ordering::Relaxed;
        let before = HELD.load(now);
        let a = Hold::new(7);
        let job: Box<dyn FnOnce() + Send> = Box::new(move || drop(a));
        assert!(HELD.load(now) >= before + 7);
        drop(job);
        let b = Hold::new(5);
        (move || drop(b))();
        assert_eq!(HELD.load(now), before);
    }

    #[test]
    fn a_room_is_read_whole_only_with_the_memory_for_it() {
        const M: u64 = 1024 * 1024;
        room_to_read(60 * M);
        assert!(in_pieces(16 * M), "the Citadel's lab, whatever its file's size");
        assert!(!in_pieces(7 * M));
        for free in (0..120).map(|m| m * M) {
            room_to_read(free);
            for room in (1..20).map(|m| m * M).filter(|&r| !in_pieces(r)) {
                assert!(room <= STREAM_LEAST || room * 7 / 2 + WHOLE_SPARE <= free, "{room} read whole with {free} free");
            }
        }
        room_to_read(120 * M);
    }
}
