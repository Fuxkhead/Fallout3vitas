//! nvv-mid: the middle distance. For every cooked exterior cell (`cooked/exterior`), its
//! large opaque objects (buildings, rocks, wrecks, walls) cut down to one small untextured
//! mesh, each part coloured by its texture's average colour, written to `cooked/mid` in
//! the cooked cell format (one batch, no texture). The Vita draws these in a ring past the
//! loaded cells, where only the game's few distant LOD objects stood before (New Vitas
//! 0.6's `mid` step does the same: 81.7M triangles to 2.57M, 35.7 MiB).
//!
//! The cut is vertex clustering [design]: the cell is split into cubes, every vertex in a
//! cube becomes the cube's average, and the triangles that fold away are dropped; the cube
//! grows until the cell has at most [`MAX_TRIANGLES`]. Small things (signs, pipes, fences)
//! fold away whole; a building keeps its outline.
//!
//! Usage: nvv-mid <cooked dir>
//! Run after the cells are cooked, before `nvv-texpak` or after it (textures are read from
//! the pack when there is one).

use nvv_cooked::{AlphaKind, Batch, CookedCell, Tier, NO_CELL, NO_TEXTURE, POS_SCALE, VERTEX_BYTES};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Triangles a middle-distance cell keeps at most.
const MAX_TRIANGLES: usize = 2000;
/// The first cube's side (world units), grown by half each try.
const START_CUBE: f32 = 64.0;
/// The largest cube tried (a cell is 4,096 units across).
const MAX_CUBE: f32 = 1024.0;
/// The colour of a part whose texture cannot be read.
const GREY: [f32; 3] = [150.0, 145.0, 135.0];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: nvv-mid <cooked dir>");
        std::process::exit(2);
    };
    let cooked = PathBuf::from(dir);
    let t = std::time::Instant::now();
    let mut files = Vec::new();
    let ext = cooked.join(nvv_cooked::EXTERIOR_DIR);
    let Ok(shards) = std::fs::read_dir(&ext) else {
        eprintln!("nvv-mid: no cooked exterior cells in {}", ext.display());
        std::process::exit(1);
    };
    for shard in shards.flatten() {
        if let Ok(rd) = std::fs::read_dir(shard.path()) {
            files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nvc"))));
        }
    }
    files.sort();
    // Old middle-distance files go first (a cell cooked again may now have nothing large).
    let _ = std::fs::remove_dir_all(cooked.join(nvv_cooked::MID_DIR));
    let colours: Mutex<HashMap<String, [f32; 3]>> = Mutex::new(HashMap::new());
    let next = AtomicUsize::new(0);
    let (written, tris_in, tris_out, bytes) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = files.get(i) else { break };
                let Ok((cell, _)) = CookedCell::from_file(path) else {
                    eprintln!("  {}: not read", path.display());
                    continue;
                };
                let (mid, before) = cut(&cooked, &cell, &colours);
                tris_in.fetch_add(before, Ordering::Relaxed);
                let Some(mid) = mid else { continue };
                tris_out.fetch_add(mid.batches[0].indices.len() / 3, Ordering::Relaxed);
                let out = nvv_cooked::cell_path(&cooked, nvv_cooked::MID_DIR, cell.world, cell.grid);
                let packed = match mid.to_packed() {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("  {}: {e}", out.display());
                        continue;
                    }
                };
                if let Some(parent) = out.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match std::fs::write(&out, &packed) {
                    Ok(()) => {
                        written.fetch_add(1, Ordering::Relaxed);
                        bytes.fetch_add(packed.len(), Ordering::Relaxed);
                    }
                    Err(e) => eprintln!("  {}: {e}", out.display()),
                }
                let done = i + 1;
                if done % 500 == 0 {
                    println!("  {done} of {} cells", files.len());
                }
            });
        }
    });
    println!(
        "mid: {} of {} cells, {:.2}M triangles cut to {:.2}M, {:.1} MiB, {} textures averaged, in {:.1} s",
        written.load(Ordering::Relaxed),
        files.len(),
        tris_in.load(Ordering::Relaxed) as f64 / 1e6,
        tris_out.load(Ordering::Relaxed) as f64 / 1e6,
        bytes.load(Ordering::Relaxed) as f64 / 1048576.0,
        colours.lock().unwrap().len(),
        t.elapsed().as_secs_f32()
    );
}

/// One vertex of the parts kept: cell-local position and its colour (0-255).
struct Vert {
    pos: [f32; 3],
    col: [f32; 3],
}

/// The cell's middle-distance mesh (None when nothing large and opaque is in it), and the
/// triangles it was cut from.
fn cut(cooked: &Path, cell: &CookedCell, colours: &Mutex<HashMap<String, [f32; 3]>>) -> (Option<CookedCell>, usize) {
    let mut verts: Vec<Vert> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::new();
    for b in cell.batches.iter().filter(|b| b.tier == Tier::Large && b.alpha == AlphaKind::Opaque) {
        let tint = match cell.textures.get(b.texture as usize).filter(|_| b.texture != NO_TEXTURE) {
            Some(name) => texture_colour(cooked, name, colours),
            None => [255.0; 3],
        };
        let base = verts.len() as u32;
        for v in b.vertices.chunks_exact(VERTEX_BYTES) {
            let q = |k: usize| i16::from_le_bytes([v[k], v[k + 1]]) as f32 * POS_SCALE;
            let c = [v[20] as f32, v[21] as f32, v[22] as f32];
            verts.push(Vert { pos: [q(0), q(2), q(4)], col: [c[0] * tint[0] / 255.0, c[1] * tint[1] / 255.0, c[2] * tint[2] / 255.0] });
        }
        for t in b.indices.chunks_exact(3) {
            tris.push([base + t[0] as u32, base + t[1] as u32, base + t[2] as u32]);
        }
    }
    let before = tris.len();
    if tris.is_empty() {
        return (None, before);
    }
    let mut cube = START_CUBE;
    loop {
        let (pos, col, idx) = cluster(&verts, &tris, cube);
        if idx.len() / 3 <= MAX_TRIANGLES || cube >= MAX_CUBE {
            if idx.is_empty() {
                return (None, before);
            }
            let mut idx = idx;
            idx.truncate(MAX_TRIANGLES * 3);
            return (Some(mesh(cell, &pos, &col, &idx)), before);
        }
        cube *= 1.5;
    }
}

/// Vertex clustering with cubes of `side`: the clusters' average positions and colours,
/// and the triangles left (none folded, none twice).
fn cluster(verts: &[Vert], tris: &[[u32; 3]], side: f32) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>) {
    let mut of: HashMap<(i32, i32, i32), u32> = HashMap::new();
    let mut sum: Vec<([f64; 3], [f64; 3], u32)> = Vec::new();
    let mut map = Vec::with_capacity(verts.len());
    for v in verts {
        let key = ((v.pos[0] / side).floor() as i32, (v.pos[1] / side).floor() as i32, (v.pos[2] / side).floor() as i32);
        let id = *of.entry(key).or_insert_with(|| {
            sum.push(([0.0; 3], [0.0; 3], 0));
            (sum.len() - 1) as u32
        });
        let s = &mut sum[id as usize];
        for k in 0..3 {
            s.0[k] += v.pos[k] as f64;
            s.1[k] += v.col[k] as f64;
        }
        s.2 += 1;
        map.push(id);
    }
    let mut seen = std::collections::HashSet::new();
    let mut kept = Vec::new();
    for t in tris {
        let [a, b, c] = [map[t[0] as usize], map[t[1] as usize], map[t[2] as usize]];
        if a == b || b == c || a == c {
            continue;
        }
        let mut key = [a, b, c];
        key.sort_unstable();
        if seen.insert(key) {
            kept.push([a, b, c]);
        }
    }
    // Only the clusters still used, numbered again.
    let mut renum = vec![u32::MAX; sum.len()];
    let (mut pos, mut col, mut idx) = (Vec::new(), Vec::new(), Vec::with_capacity(kept.len() * 3));
    for t in kept {
        for v in t {
            if renum[v as usize] == u32::MAX {
                renum[v as usize] = pos.len() as u32;
                let s = &sum[v as usize];
                let n = s.2.max(1) as f64;
                pos.push([(s.0[0] / n) as f32, (s.0[1] / n) as f32, (s.0[2] / n) as f32]);
                col.push([(s.1[0] / n) as f32, (s.1[1] / n) as f32, (s.1[2] / n) as f32]);
            }
            idx.push(renum[v as usize]);
        }
    }
    (pos, col, idx)
}

/// The cooked cell holding one untextured opaque batch: normals from the faces around each
/// vertex (by area).
fn mesh(cell: &CookedCell, pos: &[[f32; 3]], col: &[[f32; 3]], idx: &[u32]) -> CookedCell {
    let mut nrm = vec![[0f32; 3]; pos.len()];
    for t in idx.chunks_exact(3) {
        let [a, b, c] = [pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]];
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for &i in t {
            for k in 0..3 {
                nrm[i as usize][k] += n[k];
            }
        }
    }
    let mut vertices = Vec::with_capacity(pos.len() * VERTEX_BYTES);
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (i, p) in pos.iter().enumerate() {
        let n = nrm[i];
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        let n = if l > 1e-6 { [n[0] / l, n[1] / l, n[2] / l] } else { [0.0, 0.0, 1.0] };
        let c = col[i].map(|x| x.round().clamp(0.0, 255.0) as u8);
        nvv_cooked::pack_vertex(&mut vertices, *p, n, [0.0, 0.0], [c[0], c[1], c[2], 255]);
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let radius = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt() / 2.0;
    let batch = Batch {
        texture: NO_TEXTURE,
        alpha: AlphaKind::Opaque,
        alpha_ref: 0,
        tier: Tier::Large,
        cell: NO_CELL,
        center,
        radius,
        vertices,
        indices: idx.iter().map(|&i| i as u16).collect(),
    };
    CookedCell { world: cell.world, grid: cell.grid, origin: cell.origin, textures: Vec::new(), heights: None, batches: vec![batch] }
}

/// A cooked texture's average colour (its smallest mip of at least 4 × 4), remembered.
fn texture_colour(cooked: &Path, name: &str, colours: &Mutex<HashMap<String, [f32; 3]>>) -> [f32; 3] {
    if let Some(c) = colours.lock().unwrap().get(name) {
        return *c;
    }
    let c = nvv_cooked::read_texture(cooked, name).and_then(|b| average(&b)).unwrap_or(GREY);
    colours.lock().unwrap().insert(name.to_string(), c);
    c
}

fn average(bytes: &[u8]) -> Option<[f32; 3]> {
    let dds = fnv_dds::Dds::parse(bytes).ok()?;
    let face = dds.levels.first()?;
    // The smallest level still a whole block (the GPU's own average of the picture).
    let mut pick = 0;
    for i in 0..face.len() {
        let (w, h) = dds.header.level_dims(i as u32);
        if w >= 4 && h >= 4 {
            pick = i;
        }
    }
    let (w, h) = dds.header.level_dims(pick as u32);
    let data = face.get(pick)?;
    let rgba = fnv_dds::decode_blocks(dds.format, w, h, data).or_else(|| fnv_dds::to_rgba8(dds.format, data))?;
    let n = rgba.len() / 4;
    if n == 0 {
        return None;
    }
    let mut s = [0f64; 3];
    for p in rgba.chunks_exact(4) {
        for k in 0..3 {
            s[k] += p[k] as f64;
        }
    }
    Some([(s[0] / n as f64) as f32, (s[1] / n as f64) as f32, (s[2] / n as f64) as f32])
}
