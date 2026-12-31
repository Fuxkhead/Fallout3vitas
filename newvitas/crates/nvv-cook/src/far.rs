//! What of an open-world square is drawn from afar (`cooked/mid`, `nvv-mid`): its large
//! shapes cut down to one small mesh, and a stand-in of a few triangles for each middling
//! thing that is worth seeing from there: a door, a mailbox, a length of fence, a car, a rock.
//!
//! The big shapes are drawn past the loaded squares. The stand-ins are drawn there too, and
//! in a loaded square from where the things themselves stop ([`nvv_cooked::pieces`]): a door
//! 190 units high went out of sight at 2,000 units, 40 pixels high, and left a hole in its
//! wall; now what goes there is a panel of its colours, two triangles a side, down to a few
//! pixels. Drawing the things themselves as far would have cost twice the objects' triangles.
//!
//! A thing is not known any more in a baked square, only its triangles: its connected pieces
//! are found again and those put together that fill one box between them (the slats and rails
//! of a fence's length make a panel). Colours are the texture's own, as laid on the triangles.

use nvv_cooked::objects::{flags, Kind, Objects};
use nvv_cooked::pieces::{self, Piece};
use nvv_cooked::{AlphaKind, Batch, CookedCell, Tier, NO_CELL, NO_TEXTURE, VERTEX_BYTES};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Triangles the large shapes of a square keep at most.
const MAX_TRIANGLES: usize = 2000;
/// The first cube's side (world units), grown by half each try.
const START_CUBE: f32 = 64.0;
/// The largest cube tried (a square is 4,096 units across).
const MAX_CUBE: f32 = 1024.0;
/// Its edges are cut down first, to as few triangles as this while its surface moves no more
/// than so far.
const LARGE_ENOUGH: usize = 500;
const LARGE_ERROR: f32 = 20.0;
/// The part of a surface with holes that must be there for it to stand solid from afar: a
/// house's planks are, a tree's picture, a bush or a chain link fence is not.
const THERE_LEAST: f32 = 0.6;
/// Large pieces smaller than this ([`Piece::size`]) are left out: 5 pixels at the nearest
/// they are drawn.
const LARGE_LEAST: f32 = 24.0;

/// A large piece is left to the game's own distant version of it when so much of its surface
/// lies within a cube or two of this side of that.
const STANDS: f32 = 0.7;
const STANDS_CUBE: f32 = 48.0;

/// The least size of a stand-in: at the nearest one is drawn (about 3,600 units) it is as
/// many pixels across as a quarter of this.
const THING_LEAST: f32 = 14.0;
/// The part of a stand-in's face the thing itself must fill, seen from the front: a chain
/// link fence or a bush would be a wall.
const FILL_LEAST: f32 = 0.35;
/// Pieces this near one another may be of one thing, up to this length.
const GAP: f32 = 24.0;
const THING_LONGEST: f32 = 420.0;
/// How much more room than the two pieces the box around both may take.
const ROOM: f32 = 1.5;
/// The least thickness taken for a slat when room is weighed.
const SLAT: f32 = 8.0;
/// Things thinner than this are a panel (front and back), not a box.
const PANEL: f32 = 18.0;
/// A piece this big and thick is a shape of its own, cut down, not a box.
const SHAPE_LEAST: f32 = 40.0;
/// Stand-in triangles a chunk keeps at most (the biggest things first).
const CHUNK_MOST: usize = 500;

/// The colour of what has no texture to read.
const GREY: [f32; 3] = [150.0, 145.0, 135.0];
/// A side of a [`Look`].
const LOOK: usize = 8;

/// What a texture looks like from afar: 8 x 8 colours, and how much of each is there where
/// the texture has holes.
pub struct Look {
    /// The colour of a whole surface, and of what is there of one with holes, with how much.
    solid: [[f32; 3]; LOOK * LOOK],
    holed: [[f32; 4]; LOOK * LOOK],
}

impl Look {
    fn plain() -> Look {
        Look { solid: [GREY; LOOK * LOOK], holed: [[GREY[0], GREY[1], GREY[2], 1.0]; LOOK * LOOK] }
    }

    /// Of `w` x `h` RGBA pixels.
    fn of(w: usize, h: usize, rgba: &[u8]) -> Look {
        let mut l = Look::plain();
        let mut sums = [[0f64; 8]; LOOK * LOOK];
        for y in 0..LOOK.max(h) {
            for x in 0..LOOK.max(w) {
                let (px, py) = (x * w / LOOK.max(w), y * h / LOOK.max(h));
                let Some(p) = rgba.get((py * w + px) * 4..(py * w + px) * 4 + 4) else { continue };
                let s = &mut sums[(y * LOOK / LOOK.max(h)) * LOOK + x * LOOK / LOOK.max(w)];
                let there = if p[3] >= 128 { 1.0 } else { 0.0 };
                for k in 0..3 {
                    s[k] += p[k] as f64;
                    s[4 + k] += p[k] as f64 * there;
                }
                s[3] += 1.0;
                s[7] += there;
            }
        }
        for (i, s) in sums.iter().enumerate().filter(|(_, s)| s[3] > 0.0) {
            l.solid[i] = [0, 1, 2].map(|k| (s[k] / s[3]) as f32);
            let c = if s[7] > 0.0 { [4, 5, 6].map(|k| (s[k] / s[7]) as f32) } else { l.solid[i] };
            l.holed[i] = [c[0], c[1], c[2], (s[7] / s[3]) as f32];
        }
        l
    }

    /// The colour at `uv` and how much of it is there.
    fn at(&self, uv: [f32; 2], holes: bool) -> ([f32; 3], f32) {
        let k = |v: f32| (((if v.is_finite() { v - v.floor() } else { 0.0 }) * LOOK as f32) as usize).min(LOOK - 1);
        let i = k(uv[1]) * LOOK + k(uv[0]);
        match holes {
            true => ([self.holed[i][0], self.holed[i][1], self.holed[i][2]], self.holed[i][3]),
            false => (self.solid[i], 1.0),
        }
    }
}

/// The looks of the cooked textures, each worked out once.
pub struct Looks<'a> {
    cooked: &'a Path,
    known: Mutex<HashMap<String, Arc<Look>>>,
}

impl<'a> Looks<'a> {
    pub fn new(cooked: &'a Path) -> Looks<'a> {
        Looks { cooked, known: Mutex::new(HashMap::new()) }
    }

    pub fn count(&self) -> usize {
        self.known.lock().unwrap().len()
    }

    fn of(&self, name: Option<&String>) -> Arc<Look> {
        let Some(name) = name else { return Arc::new(Look::plain()) };
        if let Some(l) = self.known.lock().unwrap().get(name) {
            return l.clone();
        }
        let l = Arc::new(nvv_cooked::read_texture(self.cooked, name).and_then(|b| look_of(&b)).unwrap_or_else(Look::plain));
        self.known.lock().unwrap().insert(name.clone(), l.clone());
        l
    }
}

/// A cooked texture's look, from the smallest of its pictures that still shows its holes.
fn look_of(bytes: &[u8]) -> Option<Look> {
    let dds = fnv_dds::Dds::parse(bytes).ok()?;
    let face = dds.levels.first()?;
    let big = |i: usize| {
        let (w, h) = dds.header.level_dims(i as u32);
        w.min(h) >= 32
    };
    let pick = (0..face.len()).rev().find(|i| big(*i)).unwrap_or(0);
    let (w, h) = dds.header.level_dims(pick as u32);
    let data = face.get(pick)?;
    let rgba = fnv_dds::decode_blocks(dds.format, w, h, data).or_else(|| fnv_dds::to_rgba8(dds.format, data))?;
    (rgba.len() >= (w * h * 4) as usize).then(|| Look::of(w as usize, h as usize, &rgba))
}

/// The doors that open in place, by the square they stand in: they are no part of a baked
/// square, and are drawn on their own only so far ([`with_doors`]).
pub struct Doors {
    at: HashMap<(u32, i32, i32), Vec<usize>>,
    objects: Objects,
    models: Vec<Option<Arc<Vec<Batch>>>>,
    textures: Vec<Vec<String>>,
}

impl Doors {
    /// Those of the cooked folder (`actors/objects.txt`), closed as the game starts them;
    /// none that scripts bring or take away.
    pub fn read(cooked: &Path) -> Doors {
        let objects = Objects::load(cooked);
        let mut at: HashMap<(u32, i32, i32), Vec<usize>> = HashMap::new();
        for (i, o) in objects.objs.iter().enumerate() {
            let Some(world) = o.place.strip_prefix('W').and_then(|w| u32::from_str_radix(w, 16).ok()) else { continue };
            if o.kind == Kind::Door && o.flags & (flags::HIDDEN | flags::TOGGLED | flags::OPEN) == 0 {
                at.entry((world, (o.pos[0] / 4096.0).floor() as i32, (o.pos[1] / 4096.0).floor() as i32)).or_default().push(i);
            }
        }
        let mut models: Vec<Option<Arc<Vec<Batch>>>> = vec![None; objects.models.len()];
        let mut textures = vec![Vec::new(); objects.models.len()];
        for &i in at.values().flatten() {
            let m = objects.objs[i].model;
            if models[m].is_none() {
                let (b, t) = door_model(cooked, &objects.models[m]).unwrap_or_default();
                models[m] = Some(Arc::new(b));
                textures[m] = t;
            }
        }
        Doors { at, objects, models, textures }
    }

    pub fn count(&self) -> usize {
        self.at.values().map(Vec::len).sum()
    }
}

/// A door's model at rest, in its own space: positions as the cooked squares keep them.
fn door_model(cooked: &Path, m: &nvv_cooked::objects::ObjModel) -> Option<(Vec<Batch>, Vec<String>)> {
    use nvv_cooked::actors::{ModelFile, SkeletonFile, VERTEX_BYTES as V};
    let f = ModelFile::from_bytes(&nvv_cooked::texpak::read_actor_file(cooked, "models", &m.model)?).ok()?;
    // The root node's own place is the reference's, not added to it (`ActorSet::object_pose`).
    let root = nvv_cooked::texpak::read_actor_file(cooked, "skeletons", &m.skeleton).and_then(|b| SkeletonFile::from_bytes(&b).ok()).and_then(|s| s.bones.iter().find(|b| b.parent.is_none()).map(|b| b.bind));
    let back = |p: [f32; 3]| match root {
        Some(r) if r != nvv_cooked::actors::Pose::IDENTITY && r.s.abs() > 1e-6 => {
            let q = [r.q[0], -r.q[1], -r.q[2], -r.q[3]];
            turned(q, [0, 1, 2].map(|k| p[k] - r.t[k])).map(|v| v / r.s)
        }
        _ => p,
    };
    let fl = |v: &[u8], o: usize| f32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
    let batches = f.batches.iter().filter(|b| b.alpha < 2).map(|b| {
        let mut out = head(b.texture, Tier::Medium, 0);
        (out.alpha, out.alpha_ref) = (if b.alpha == 1 { AlphaKind::Test } else { AlphaKind::Opaque }, b.alpha_ref);
        for v in b.vertices.chunks_exact(V) {
            nvv_cooked::pack_vertex(&mut out.vertices, back([fl(v, 0), fl(v, 4), fl(v, 8)]), [0.0, 0.0, 1.0], [fl(v, 16), fl(v, 20)], [v[24], v[25], v[26], v[27]]);
        }
        out.indices = b.indices.clone();
        out
    });
    Some((batches.collect(), f.textures))
}

/// `v` turned by the quaternion `q` (w, x, y, z).
fn turned(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[1], q[2], q[3]];
    let t = cross(u, v).map(|x| x * 2.0);
    let c = cross(u, t);
    [0, 1, 2].map(|k| v[k] + q[0] * t[k] + c[k])
}

fn cross(u: [f32; 3], v: [f32; 3]) -> [f32; 3] {
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

fn head(texture: u16, tier: Tier, cell: u8) -> Batch {
    Batch { texture, alpha: AlphaKind::Opaque, alpha_ref: 0, tier, cell, center: [0.0; 3], radius: 0.0, vertices: Vec::new(), indices: Vec::new() }
}

/// Puts the doors that stand in `cell` into it, closed.
fn with_doors(cell: &mut CookedCell, doors: &Doors) {
    for &i in doors.at.get(&(cell.world, cell.grid.0, cell.grid.1)).into_iter().flatten() {
        let o = &doors.objects.objs[i];
        let Some(model) = &doors.models[o.model] else { continue };
        let turn = crate::ref_rotation(o.rot);
        let at = [0, 1, 2].map(|k| o.pos[k] - cell.origin[k]);
        let first = cell.textures.len() as u16;
        cell.textures.extend(doors.textures[o.model].iter().cloned());
        for b in model.iter() {
            let mut out = Batch { texture: if b.texture == NO_TEXTURE { NO_TEXTURE } else { first + b.texture }, cell: pieces::chunk_at([at[0], at[1]]), vertices: Vec::new(), ..b.clone() };
            for (i, v) in b.vertices.chunks_exact(VERTEX_BYTES).enumerate() {
                let p = pieces::place(b, i).map(|x| x * o.scale);
                let p = [0, 1, 2].map(|r| turn[r][0] * p[0] + turn[r][1] * p[1] + turn[r][2] * p[2] + at[r]);
                nvv_cooked::pack_vertex(&mut out.vertices, p, [0.0, 0.0, 1.0], uv(v), [v[20], v[21], v[22], v[23]]);
            }
            cell.batches.push(out);
        }
    }
}

fn uv(v: &[u8]) -> [f32; 2] {
    [12, 16].map(|o| f32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]))
}

/// Where the game's own distant objects stand in a square (`cooked/distant`): both drawn, the
/// two surfaces would come through one another.
#[derive(Default)]
pub struct Standing(HashSet<[i32; 3]>);

impl Standing {
    /// In the square `cell` of `cooked`.
    pub fn read(cooked: &Path, cell: &CookedCell) -> Standing {
        let n = nvv_cooked::LOD_CELLS;
        let corner = (cell.grid.0.div_euclid(n) * n, cell.grid.1.div_euclid(n) * n);
        let path = nvv_cooked::cell_path(cooked, nvv_cooked::DISTANT_DIR, cell.world, corner);
        CookedCell::from_file(&path).map(|(far, _)| Standing::of(&far, cell)).unwrap_or_default()
    }

    fn of(far: &CookedCell, cell: &CookedCell) -> Standing {
        let mine = ((cell.grid.0 - far.grid.0) << 2 | (cell.grid.1 - far.grid.1)) as u8;
        let to = [0, 1, 2].map(|k| far.origin[k] - cell.origin[k]);
        let mut out = Standing::default();
        for b in far.batches.iter().filter(|b| b.tier == Tier::Large && b.texture != NO_TEXTURE && (b.cell == mine || b.cell == NO_CELL)) {
            for t in b.indices.chunks_exact(3) {
                let p = [0, 1, 2].map(|c| pieces::place(b, t[c] as usize)).map(|p| [0, 1, 2].map(|k| p[k] + to[k]));
                over(p, |q| {
                    out.0.insert(cube(q));
                });
            }
        }
        out
    }

    /// Whether piece `p` of `b` stands there already.
    fn has(&self, b: &Batch, p: &Piece) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let (mut all, mut is) = (0f32, 0f32);
        for &t in &p.triangles {
            let v = [0, 1, 2].map(|c| pieces::place(b, b.indices[t as usize * 3 + c] as usize));
            let area = length(facing(v));
            let (mut n, mut near) = (0, 0);
            over(v, |q| {
                let c = cube(q);
                n += 1;
                near += (0..27).any(|k| self.0.contains(&[c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])) as i32;
            });
            all += area;
            is += area * near as f32 / n.max(1) as f32;
        }
        is >= all.max(1e-3) * STANDS
    }
}

fn cube(p: [f32; 3]) -> [i32; 3] {
    p.map(|v| (v / STANDS_CUBE).floor() as i32)
}

/// Points all over a triangle, no farther apart than a cube's side.
fn over(p: [[f32; 3]; 3], mut f: impl FnMut([f32; 3])) {
    let side = |a: [f32; 3], b: [f32; 3]| length([0, 1, 2].map(|k| b[k] - a[k]));
    let n = ((side(p[0], p[1]).max(side(p[1], p[2])).max(side(p[2], p[0])) / STANDS_CUBE).ceil() as i32).clamp(1, 200);
    for i in 0..=n {
        for j in 0..=n - i {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            f([0, 1, 2].map(|k| p[0][k] + (p[1][k] - p[0][k]) * u + (p[2][k] - p[0][k]) * v));
        }
    }
}

/// One vertex kept: its place and its colour (0-255).
#[derive(Clone, Copy)]
struct Vert {
    pos: [f32; 3],
    col: [f32; 3],
}

/// The colour of triangle `t` of `b`, all over it, with its texture's `look`, and how much of
/// it is there: a door is one face to its corners, a tree's picture is there in its middle.
fn face(b: &Batch, t: usize, look: &Look) -> ([f32; 3], f32) {
    let v = [0, 1, 2].map(|c| &b.vertices[b.indices[t * 3 + c] as usize * VERTEX_BYTES..][..VERTEX_BYTES]);
    let at = v.map(uv);
    let wide = [(0, 1), (1, 2), (2, 0)].iter().map(|&(i, j)| (at[i][0] - at[j][0]).abs().max((at[i][1] - at[j][1]).abs())).fold(0.0, f32::max);
    let n = ((wide * LOOK as f32).ceil() as i32).clamp(1, 12);
    let (mut sum, mut there, mut of) = ([0f32; 3], 0f32, 0f32);
    for i in 0..n {
        for j in 0..n - i {
            // The middle of each of its smaller triangles that point its way.
            let (p, q) = ((i as f32 + 1.0 / 3.0) / n as f32, (j as f32 + 1.0 / 3.0) / n as f32);
            let w = [1.0 - p - q, p, q];
            let (c, is) = look.at([0, 1].map(|k| (0..3).map(|c| at[c][k] * w[c]).sum()), b.alpha == AlphaKind::Test);
            let own = |k: usize| (0..3).map(|c| v[c][20 + k] as f32 * w[c]).sum::<f32>() / 255.0;
            (0..3).for_each(|k| sum[k] += c[k] * own(k) * is);
            there += is;
            of += 1.0;
        }
    }
    (sum.map(|s| s / there.max(1e-3)), there / of)
}

/// The vertices of `b`, each in the colour of the faces around it.
fn verts_of(b: &Batch, look: &Look) -> Vec<Vert> {
    let mut sum = vec![[0f32; 4]; b.vertex_count()];
    for t in 0..b.indices.len() / 3 {
        let (c, there) = face(b, t, look);
        let w = there + 1e-3;
        for &i in &b.indices[t * 3..t * 3 + 3] {
            let s = &mut sum[i as usize];
            (0..3).for_each(|k| s[k] += c[k] * w);
            s[3] += w;
        }
    }
    sum.iter().enumerate().map(|(i, s)| Vert { pos: pieces::place(b, i), col: [0, 1, 2].map(|k| s[k] / s[3].max(1e-3)) }).collect()
}

/// How much of piece `p`'s surface is there.
fn whole(b: &Batch, p: &Piece, look: &Look) -> f32 {
    let (mut all, mut is) = (0f32, 0f32);
    for &t in &p.triangles {
        let area = length(facing([0, 1, 2].map(|c| pieces::place(b, b.indices[t as usize * 3 + c] as usize))));
        all += area;
        is += area * face(b, t as usize, look).1;
    }
    is / all.max(1e-3)
}

/// What a square looks like from afar, and what it was made of.
#[derive(Default, Clone, Copy, Debug)]
pub struct Made {
    pub large_from: usize,
    pub large: usize,
    /// Of those it was made of, what the game's own distant version shows already.
    pub standing: usize,
    pub things: usize,
    pub stand_ins: usize,
}

/// The middle-distance square of `cell`: the big shapes in one batch (`Tier::Large`), and
/// the things' stand-ins in one a chunk (`Tier::Medium`). None when there is nothing.
/// What `standing` has of the big shapes is left out.
pub fn mid(cell: &CookedCell, standing: &Standing, doors: &Doors, looks: &Looks) -> (Option<CookedCell>, Made) {
    let mut cell = cell.clone();
    pieces::sort(&mut cell);
    with_doors(&mut cell, doors);
    let mut made = Made::default();
    let mut batches = Vec::new();
    // (What has no texture is not drawn from near either: an effect.)
    let solid = |b: &&Batch, tier: Tier| b.tier == tier && b.texture != NO_TEXTURE && matches!(b.alpha, AlphaKind::Opaque | AlphaKind::Test) && !b.indices.is_empty();
    // The big shapes. (A house's walls are of a surface that may have holes, most of them:
    // left out for that, only its roof hung there.)
    let (mut verts, mut tris) = (Vec::new(), Vec::new());
    for b in cell.batches.iter().filter(|b| solid(b, Tier::Large)) {
        made.large_from += b.indices.len() / 3;
        let look = looks.of(cell.textures.get(b.texture as usize));
        let base = verts.len() as u32;
        verts.extend(verts_of(b, &look));
        for p in pieces::pieces(b).iter().filter(|p| p.size() >= LARGE_LEAST) {
            if b.alpha == AlphaKind::Test && whole(b, p, &look) < THERE_LEAST {
                continue;
            }
            if standing.has(b, p) {
                made.standing += p.triangles.len();
                continue;
            }
            tris.extend(p.triangles.iter().map(|k| [0, 1, 2].map(|c| base + b.indices[*k as usize * 3 + c] as u32)));
        }
    }
    if let Some((pos, col, idx)) = large(&verts, &tris) {
        made.large = idx.len() / 3;
        batches.push(mesh(&pos, &col, &idx, Tier::Large, NO_CELL));
    }
    // The things, chunk by chunk.
    let mut chunks: HashMap<u8, Vec<Thing>> = HashMap::new();
    for b in cell.batches.iter().filter(|b| solid(b, Tier::Medium)) {
        let look = looks.of(cell.textures.get(b.texture as usize));
        let to = chunks.entry(b.cell).or_default();
        let verts = OnceCell::new();
        to.extend(pieces::pieces(b).iter().filter_map(|p| Thing::of(b, p, &look, &verts)));
    }
    let mut order: Vec<u8> = chunks.keys().copied().collect();
    order.sort_unstable();
    for c in order {
        let mut things = together(chunks.remove(&c).unwrap_or_default());
        things.retain(|t| t.fill() >= FILL_LEAST && t.size() >= THING_LEAST);
        things.sort_by(|a, b| b.size().total_cmp(&a.size()));
        let (mut out, mut n) = (Solids::default(), 0);
        for t in &things {
            t.stand_in(&mut out);
            n += 1;
            if out.idx.len() / 3 >= CHUNK_MOST {
                break;
            }
        }
        if !out.idx.is_empty() {
            made.things += n;
            made.stand_ins += out.idx.len() / 3;
            batches.push(out.batch(c));
        }
    }
    if batches.is_empty() {
        return (None, made);
    }
    (Some(CookedCell { world: cell.world, grid: cell.grid, origin: cell.origin, textures: Vec::new(), heights: None, batches }), made)
}

/// The big shapes cut down to [`MAX_TRIANGLES`]: first by their edges, which keeps a wall
/// flat and its corners where they are, then, when that is not enough, by cubes.
type Shape = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>);
fn large(verts: &[Vert], tris: &[[u32; 3]]) -> Option<Shape> {
    if tris.is_empty() {
        return None;
    }
    let (pos, col, idx) = cluster(verts, tris, 4.0);
    if idx.is_empty() {
        return None;
    }
    let least = meshopt::simplify_decoder(&idx, &pos, (LARGE_ENOUGH * 3).min(idx.len()), LARGE_ERROR, meshopt::SimplifyOptions::ErrorAbsolute, None);
    let verts: Vec<Vert> = pos.iter().zip(&col).map(|(p, c)| Vert { pos: *p, col: *c }).collect();
    let tris: Vec<[u32; 3]> = least.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    if tris.len() <= MAX_TRIANGLES + MAX_TRIANGLES / 10 {
        return Some(cluster(&verts, &tris, 1.0)).filter(|m| !m.2.is_empty());
    }
    let mut cube = START_CUBE * 0.5;
    loop {
        let (pos, col, mut idx) = cluster(&verts, &tris, cube);
        if idx.len() / 3 <= MAX_TRIANGLES || cube >= MAX_CUBE {
            idx.truncate(MAX_TRIANGLES * 3);
            return (!idx.is_empty()).then_some((pos, col, idx));
        }
        cube *= 1.25;
    }
}

/// Vertex clustering with cubes of `side`: the clusters' average positions and colours,
/// and the triangles left (none folded, none twice).
fn cluster(verts: &[Vert], tris: &[[u32; 3]], side: f32) -> Shape {
    let mut of: HashMap<(i32, i32, i32), u32> = HashMap::new();
    let mut sum: Vec<([f64; 3], [f64; 3], u32)> = Vec::new();
    let mut map = vec![u32::MAX; verts.len()];
    for &i in tris.iter().flatten() {
        if map[i as usize] != u32::MAX {
            continue;
        }
        let v = &verts[i as usize];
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
        map[i as usize] = id;
    }
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for t in tris {
        let [a, b, c] = t.map(|i| map[i as usize]);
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
    for v in kept.into_iter().flatten() {
        if renum[v as usize] == u32::MAX {
            renum[v as usize] = pos.len() as u32;
            let s = &sum[v as usize];
            let n = s.2.max(1) as f64;
            pos.push([0, 1, 2].map(|k| (s.0[k] / n) as f32));
            col.push([0, 1, 2].map(|k| (s.1[k] / n) as f32));
        }
        idx.push(renum[v as usize]);
    }
    (pos, col, idx)
}

/// One untextured solid batch: normals from the faces around each vertex (by area).
fn mesh(pos: &[[f32; 3]], col: &[[f32; 3]], idx: &[u32], tier: Tier, chunk: u8) -> Batch {
    let mut nrm = vec![[0f32; 3]; pos.len()];
    for t in idx.chunks_exact(3) {
        let n = facing([pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]]);
        for &i in t {
            for k in 0..3 {
                nrm[i as usize][k] += n[k];
            }
        }
    }
    let mut s = Solids::default();
    for (i, p) in pos.iter().enumerate() {
        s.verts.push((*p, unit(nrm[i]), col[i]));
    }
    s.idx = idx.to_vec();
    Batch { tier, ..s.batch(chunk) }
}

fn facing(p: [[f32; 3]; 3]) -> [f32; 3] {
    cross([0, 1, 2].map(|k| p[1][k] - p[0][k]), [0, 1, 2].map(|k| p[2][k] - p[0][k]))
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = length(v);
    if l > 1e-6 { v.map(|x| x / l) } else { [0.0, 0.0, 1.0] }
}

/// Untextured solids being gathered: place, normal and colour of each vertex.
#[derive(Default)]
struct Solids {
    verts: Vec<([f32; 3], [f32; 3], [f32; 3])>,
    idx: Vec<u32>,
}

impl Solids {
    fn face(&mut self, p: [[f32; 3]; 4], n: [f32; 3], col: [[f32; 3]; 4]) {
        let base = self.verts.len() as u32;
        self.verts.extend((0..4).map(|k| (p[k], n, col[k])));
        self.idx.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }

    fn batch(&self, chunk: u8) -> Batch {
        let mut b = head(NO_TEXTURE, Tier::Medium, chunk);
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for (p, n, c) in &self.verts {
            let c = c.map(|x| x.round().clamp(0.0, 255.0) as u8);
            nvv_cooked::pack_vertex(&mut b.vertices, *p, *n, [0.0, 0.0], [c[0], c[1], c[2], 255]);
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        b.center = [0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0);
        b.radius = length([0, 1, 2].map(|k| hi[k] - lo[k])) / 2.0;
        b.indices = self.idx.iter().map(|&i| i as u16).collect();
        b
    }
}

/// A box standing upright, turned about the vertical.
#[derive(Clone, Copy, Debug)]
struct Upright {
    /// Its long side's direction on the ground, the middle of its foot, half its length and
    /// its thickness, and how high it reaches.
    along: [f32; 2],
    mid: [f32; 2],
    half: [f32; 2],
    z: [f32; 2],
}

impl Upright {
    /// The tightest around the points whose outline on the ground is `hull`.
    fn around(hull: &[[f32; 2]], z: [f32; 2]) -> Upright {
        let mut best: Option<(f32, Upright)> = None;
        for k in 0..45 {
            let (s, c) = (k as f32 * 2.0).to_radians().sin_cos();
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for p in hull {
                for (i, v) in [p[0] * c + p[1] * s, p[1] * c - p[0] * s].into_iter().enumerate() {
                    lo[i] = lo[i].min(v);
                    hi[i] = hi[i].max(v);
                }
            }
            let d = [hi[0] - lo[0], hi[1] - lo[1]];
            let area = d[0].max(1.0) * d[1].max(1.0);
            if best.is_none_or(|b| area < b.0) {
                let m = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
                let mid = [m[0] * c - m[1] * s, m[0] * s + m[1] * c];
                let (along, half) = if d[0] >= d[1] { ([c, s], [d[0] / 2.0, d[1] / 2.0]) } else { ([-s, c], [d[1] / 2.0, d[0] / 2.0]) };
                best = Some((area, Upright { along, mid, half, z }));
            }
        }
        best.map_or(Upright { along: [1.0, 0.0], mid: [0.0; 2], half: [0.0; 2], z }, |b| b.1)
    }

    /// The room it takes, no side thinner than a slat.
    fn room(&self) -> f32 {
        (self.half[0] * 2.0).max(SLAT) * (self.half[1] * 2.0).max(SLAT) * (self.z[1] - self.z[0]).max(SLAT)
    }

    fn longest(&self) -> f32 {
        (self.half[0] * 2.0).max(self.z[1] - self.z[0])
    }
}

/// A piece, or several that make one thing.
#[derive(Clone)]
struct Thing {
    /// Its outline on the ground, its height, and the box around them.
    hull: Vec<[f32; 2]>,
    fits: Upright,
    /// Its colours over and under its middle: their sums and what they weigh.
    over: [f32; 4],
    under: [f32; 4],
    /// Its surface, square units, holes left out: along each axis of the world.
    seen: [f32; 3],
    /// Its own shape, cut down, when that is worth more than a box.
    shape: Option<Shape>,
}

impl Thing {
    /// (`verts`: the batch's own ([`verts_of`]), worked out when first asked for.)
    fn of(b: &Batch, p: &Piece, look: &Look, verts: &OnceCell<Vec<Vert>>) -> Option<Thing> {
        let mid = (p.min[2] + p.max[2]) / 2.0;
        let (mut over, mut under, mut seen) = ([0f32; 4], [0f32; 4], [0f32; 3]);
        let mut points = Vec::with_capacity(p.triangles.len() * 3);
        let mut whole = 0.0;
        for &t in &p.triangles {
            let v = [0, 1, 2].map(|c| pieces::place(b, b.indices[t as usize * 3 + c] as usize));
            let n = facing(v).map(|x| x.abs() * 0.5);
            let area = length(n);
            let (col, there) = face(b, t as usize, look);
            for v in v {
                let w = area * there / 3.0;
                let to = if v[2] >= mid { &mut over } else { &mut under };
                for k in 0..3 {
                    to[k] += col[k] * w;
                }
                to[3] += w;
                points.push([v[0], v[1]]);
            }
            whole += area;
            for k in 0..3 {
                seen[k] += n[k] * there;
            }
        }
        if whole < 1.0 || (b.alpha == AlphaKind::Test && over[3] + under[3] < whole * THERE_LEAST) {
            return None;
        }
        let hull = outline(points);
        let fits = Upright::around(&hull, [p.min[2], p.max[2]]);
        let mut out = Thing { hull, fits, over, under, seen, shape: None };
        if p.size() >= SHAPE_LEAST && (fits.half[1] * 2.0).min(fits.z[1] - fits.z[0]) >= PANEL && p.triangles.len() > 12 && out.fill() >= FILL_LEAST {
            let verts = verts.get_or_init(|| verts_of(b, look));
            let tris: Vec<[u32; 3]> = p.triangles.iter().map(|t| [0, 1, 2].map(|c| b.indices[*t as usize * 3 + c] as u32)).collect();
            let (pos, col, idx) = cluster(verts, &tris, 2.0);
            // About a triangle for every pixel and a half it is high at the nearest.
            let most = ((p.size() * 0.4).clamp(12.0, 48.0) as usize * 3).min(idx.len());
            let mut cut = meshopt::simplify_decoder(&idx, &pos, most, p.size() * 0.25, meshopt::SimplifyOptions::ErrorAbsolute, None);
            if cut.len() > most + most / 2 {
                cut = meshopt::simplify_sloppy_decoder(&idx, &pos, most, 0.5, None);
            }
            if cut.len() >= 12 {
                let v: Vec<Vert> = pos.iter().zip(&col).map(|(p, c)| Vert { pos: *p, col: *c }).collect();
                let t: Vec<[u32; 3]> = cut.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
                out.shape = Some(cluster(&v, &t, 1.0));
            }
        }
        Some(out)
    }

    /// As [`Piece::size`], of the box around it.
    fn size(&self) -> f32 {
        let mut d = [self.fits.half[0] * 2.0, self.fits.half[1] * 2.0, self.fits.z[1] - self.fits.z[0]];
        d.sort_by(|a, b| b.total_cmp(a));
        (d[0] * d[1].max(1.0)).sqrt() * 0.5
    }

    /// The part of its box's largest face its own surface fills. (What is seen from one side
    /// is half a closed piece's surface; a sheet of cards is all seen.)
    fn fill(&self) -> f32 {
        let f = &self.fits;
        let up = f.z[1] - f.z[0];
        // Seen along its thickness, or from above.
        let side = (self.seen[0] * f.along[1].abs() + self.seen[1] * f.along[0].abs()) * 0.5;
        if up >= f.half[1] * 2.0 { side / (f.half[0] * 2.0 * up).max(1.0) } else { self.seen[2] * 0.5 / (f.half[0] * f.half[1] * 4.0).max(1.0) }
    }

    /// Whether another piece is within [`GAP`] of it.
    fn near(&self, o: &Thing) -> bool {
        let apart = |a: [f32; 2], b: [f32; 2]| a[0] - b[1] > GAP || b[0] - a[1] > GAP;
        let span = |h: &[[f32; 2]], k: usize| h.iter().fold([f32::MAX, f32::MIN], |s, p| [s[0].min(p[k]), s[1].max(p[k])]);
        !apart(self.fits.z, o.fits.z) && !apart(span(&self.hull, 0), span(&o.hull, 0)) && !apart(span(&self.hull, 1), span(&o.hull, 1))
    }

    /// Both as one, and how much more room it takes than they do. None past the length.
    fn joined(&self, o: &Thing) -> Option<(f32, Upright)> {
        let mut hull = self.hull.clone();
        hull.extend(&o.hull);
        let z = [self.fits.z[0].min(o.fits.z[0]), self.fits.z[1].max(o.fits.z[1])];
        let fits = Upright::around(&hull, z);
        (fits.longest() <= THING_LONGEST).then(|| (fits.room() / (self.fits.room() + o.fits.room()), fits))
    }

    fn take(&mut self, o: Thing, fits: Upright) {
        // (Which half of the whole each of its own halves is in.)
        let mid = (fits.z[0] + fits.z[1]) / 2.0;
        let (mut over, mut under) = ([0f32; 4], [0f32; 4]);
        for t in [&*self, &o] {
            let own = (t.fits.z[0] + t.fits.z[1]) / 2.0;
            let quarter = (t.fits.z[1] - t.fits.z[0]) / 4.0;
            for (c, z) in [(t.over, own + quarter), (t.under, own - quarter)] {
                let to = if z >= mid { &mut over } else { &mut under };
                (0..4).for_each(|k| to[k] += c[k]);
            }
        }
        (self.over, self.under) = (over, under);
        self.hull.extend(o.hull);
        self.hull = outline(std::mem::take(&mut self.hull));
        (0..3).for_each(|k| self.seen[k] += o.seen[k]);
        self.fits = fits;
        self.shape = None;
    }

    fn stand_in(&self, out: &mut Solids) {
        if let Some((pos, col, idx)) = &self.shape {
            // Each face its own corners where it turns from the rest: a car's roof is lit as
            // a roof and its side as a side.
            for t in idx.chunks_exact(3) {
                let p = [0, 1, 2].map(|k| pos[t[k] as usize]);
                let n = unit(facing(p));
                let base = out.verts.len() as u32;
                out.verts.extend((0..3).map(|k| (p[k], n, col[t[k] as usize])));
                out.idx.extend([base, base + 1, base + 2]);
            }
            return;
        }
        let whole = [0, 1, 2, 3].map(|k| self.over[k] + self.under[k]);
        let colour = |c: [f32; 4]| {
            let c = if c[3] > whole[3] * 0.05 { c } else { whole };
            [0, 1, 2].map(|k| c[k] / c[3].max(1e-3))
        };
        let (top, foot) = (colour(self.over), colour(self.under));
        let f = &self.fits;
        let across = [-f.along[1], f.along[0]];
        // A little inside the thing: where both are drawn, the thing itself is what shows.
        let half = [f.half[0], (f.half[1] * 0.8).max(1.0)];
        let at = |l: f32, w: f32, z: f32| [f.mid[0] + f.along[0] * half[0] * l + across[0] * half[1] * w, f.mid[1] + f.along[1] * half[0] * l + across[1] * half[1] * w, z];
        let side = |a: [f32; 2], b: [f32; 2]| [at(a[0], a[1], f.z[0]), at(b[0], b[1], f.z[0]), at(b[0], b[1], f.z[1]), at(a[0], a[1], f.z[1])];
        let cols = [foot, foot, top, top];
        let (l, w) = ([f.along[0], f.along[1], 0.0], [across[0], across[1], 0.0]);
        let back = |v: [f32; 3]| v.map(|x| -x);
        // Lying flat: its top is all there is to see.
        let flat = f.z[1] - f.z[0] < PANEL * 0.5 && f.half[1] * 2.0 >= PANEL;
        if !flat {
            out.face(side([-1.0, -1.0], [1.0, -1.0]), back(w), cols);
            out.face(side([1.0, 1.0], [-1.0, 1.0]), w, cols);
        }
        if f.half[1] * 2.0 >= PANEL {
            if !flat {
                out.face(side([1.0, -1.0], [1.0, 1.0]), l, cols);
                out.face(side([-1.0, 1.0], [-1.0, -1.0]), back(l), cols);
            }
            let z = f.z[1];
            out.face([at(-1.0, -1.0, z), at(1.0, -1.0, z), at(1.0, 1.0, z), at(-1.0, 1.0, z)], [0.0, 0.0, 1.0], [top; 4]);
        }
    }
}

/// The pieces that fill one box between them put together, the tightest first.
fn together(mut things: Vec<Thing>) -> Vec<Thing> {
    // Shapes of their own stay so.
    let (mut out, mut loose): (Vec<Thing>, Vec<Thing>) = things.drain(..).partition(|t| t.shape.is_some());
    let mut pairs: Vec<(f32, usize, usize, Upright)> = Vec::new();
    let mut live = vec![true; loose.len()];
    let ask = |loose: &[Thing], a: usize, b: usize| -> Option<(f32, usize, usize, Upright)> {
        if !loose[a].near(&loose[b]) {
            return None;
        }
        let (more, fits) = loose[a].joined(&loose[b])?;
        (more <= ROOM).then_some((more, a, b, fits))
    };
    for a in 0..loose.len() {
        pairs.extend((a + 1..loose.len()).filter_map(|b| ask(&loose, a, b)));
    }
    while let Some(k) = (0..pairs.len()).min_by(|a, b| pairs[*a].0.total_cmp(&pairs[*b].0)) {
        let (_, a, b, fits) = pairs[k];
        let other = loose[b].clone();
        loose[a].take(other, fits);
        live[b] = false;
        pairs.retain(|p| p.1 != a && p.1 != b && p.2 != a && p.2 != b);
        pairs.extend((0..loose.len()).filter(|&c| c != a && live[c]).filter_map(|c| ask(&loose, a, c)));
    }
    out.extend(loose.into_iter().zip(live).filter(|(_, l)| *l).map(|(t, _)| t));
    out
}

/// The outline of points on the ground (their convex hull).
fn outline(mut p: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let turn = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let half = |it: &mut dyn Iterator<Item = [f32; 2]>| {
        let mut h: Vec<[f32; 2]> = Vec::new();
        for q in it {
            while h.len() >= 2 && turn(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        h
    };
    let mut h = half(&mut p.iter().copied());
    h.extend(half(&mut p.iter().rev().copied()));
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_cooked::objects::{Obj, ObjModel};

    /// A closed box `d` long, thick and high whose foot's middle is at `at`, turned `yaw` degrees.
    fn put(b: &mut Batch, at: [f32; 3], d: [f32; 3], yaw: f32) {
        let (s, c) = yaw.to_radians().sin_cos();
        let base = b.vertex_count() as u16;
        for k in 0..8 {
            let q = [0, 1].map(|i| if k >> i & 1 == 1 { d[i] / 2.0 } else { -d[i] / 2.0 });
            let z = if k >> 2 & 1 == 1 { d[2] } else { 0.0 };
            nvv_cooked::pack_vertex(&mut b.vertices, [at[0] + q[0] * c - q[1] * s, at[1] + q[0] * s + q[1] * c, at[2] + z], [0.0, 0.0, 1.0], [0.1, 0.1], [200, 100, 50, 255]);
        }
        for f in [[0, 1, 5, 4], [3, 2, 6, 7], [1, 3, 7, 5], [2, 0, 4, 6], [4, 5, 7, 6], [2, 3, 1, 0]] {
            b.indices.extend([f[0], f[1], f[2], f[0], f[2], f[3]].map(|i| base + i));
        }
    }

    fn square(batches: Vec<Batch>) -> CookedCell {
        CookedCell { world: 1, textures: vec!["a".into()], batches, ..Default::default() }
    }

    fn none() -> Doors {
        Doors { at: HashMap::new(), objects: Objects::default(), models: Vec::new(), textures: Vec::new() }
    }

    fn looks() -> Looks<'static> {
        Looks::new(Path::new("/nowhere"))
    }

    fn bounds(b: &Batch) -> ([f32; 3], [f32; 3]) {
        let p = &pieces::pieces(&Batch { indices: (0..b.vertex_count() as u16).flat_map(|i| [0, i, 0]).collect(), ..b.clone() })[0];
        (p.min, p.max)
    }

    /// A length of picket fence, `n` slats from `at` on along `yaw`.
    fn pickets(b: &mut Batch, at: [f32; 2], yaw: f32, n: usize) {
        let (s, c) = yaw.to_radians().sin_cos();
        let to = |l: f32, w: f32, z: f32| [at[0] + l * c - w * s, at[1] + l * s + w * c, z];
        (0..n).for_each(|k| put(b, to(6.0 + 13.0 * k as f32, 0.0, 0.0), [8.0, 2.0, 100.0], yaw));
        let long = 13.0 * n as f32;
        [20.0, 75.0].into_iter().for_each(|z| put(b, to(long / 2.0, 3.0, z), [long, 4.0, 8.0], yaw));
    }

    #[test]
    fn a_fence_becomes_a_panel_a_length_and_goes_round_its_corner() {
        let mut b = head(0, Tier::Small, 0x77);
        pickets(&mut b, [100.0, 100.0], 0.0, 10);
        pickets(&mut b, [236.0, 104.0], 90.0, 10);
        let (m, made) = mid(&square(vec![b]), &Standing::default(), &none(), &looks());
        let m = m.unwrap();
        assert_eq!((made.things, made.stand_ins, m.batches.len()), (2, 8, 1), "{made:?}");
        assert_eq!((m.batches[0].tier, m.batches[0].cell), (Tier::Medium, 0x77));
        let (lo, hi) = bounds(&m.batches[0]);
        assert!((lo[0] - 102.0).abs() < 3.0 && (hi[1] - 234.0).abs() < 4.0 && lo[2] == 0.0 && hi[2] == 100.0, "{lo:?} {hi:?}");
        // Its slats' colour, the texture's (grey here) times their own.
        assert_eq!(m.batches[0].vertices[20..23], [118, 57, 26]);
    }

    #[test]
    fn a_door_a_mailbox_and_a_car_stand_and_bottles_do_not() {
        let mut b = head(0, Tier::Small, 0x66);
        put(&mut b, [-1500.0, -1500.0, 0.0], [90.0, 6.0, 190.0], 30.0);
        put(&mut b, [-1200.0, -1500.0, 0.0], [50.0, 45.0, 130.0], 0.0);
        (0..20).for_each(|k| put(&mut b, [-1700.0 + 30.0 * k as f32, -1800.0, 0.0], [8.0, 8.0, 24.0], 0.0));
        let (m, made) = mid(&square(vec![b]), &Standing::default(), &none(), &looks());
        // The door's two sides, the mailbox's four and its top.
        assert_eq!((made.things, made.stand_ins, m.unwrap().batches.len()), (2, 4 + 10, 1));
    }

    #[test]
    fn a_tree_is_no_board_but_a_house_of_planks_with_holes_stands_whole() {
        let l = looks();
        let holes = |share: f32| Arc::new(Look { solid: [GREY; LOOK * LOOK], holed: [[90.0, 80.0, 70.0, share]; LOOK * LOOK] });
        l.known.lock().unwrap().insert("tree".into(), holes(0.4));
        l.known.lock().unwrap().insert("planks".into(), holes(0.9));
        let kind = |texture, tier| Batch { alpha: AlphaKind::Test, alpha_ref: 128, ..head(texture, tier, 0x77) };
        let (mut trees, mut bush, mut house) = (kind(0, Tier::Large), kind(0, Tier::Medium), kind(1, Tier::Large));
        put(&mut trees, [0.0, 0.0, 0.0], [600.0, 2.0, 900.0], 0.0);
        put(&mut bush, [300.0, 0.0, 0.0], [200.0, 2.0, 200.0], 0.0);
        put(&mut house, [500.0, 500.0, 0.0], [800.0, 600.0, 400.0], 10.0);
        let cell = CookedCell { textures: vec!["tree".into(), "planks".into()], ..square(vec![trees, bush, house]) };
        let (m, made) = mid(&cell, &Standing::default(), &none(), &l);
        let m = m.unwrap();
        assert_eq!((m.batches.len(), m.batches[0].tier, made.large, made.things), (1, Tier::Large, 12, 0));
        // Standing already as the game's own distant house: not twice.
        let mut far = cell.clone();
        far.batches.retain(|b| b.texture == 1);
        far.batches[0].cell = 0;
        far.origin = [-20.0, 10.0, 0.0];
        let (m, made) = mid(&cell, &Standing::of(&far, &cell), &none(), &l);
        assert_eq!((m.is_none(), made.standing), (true, 12));
        // Nor is another square's taken for this one's.
        far.batches[0].cell = 1;
        assert_eq!(mid(&cell, &Standing::of(&far, &cell), &none(), &l).1.standing, 0);
    }

    #[test]
    fn a_door_that_opens_stands_closed_where_it_hangs() {
        let mut leaf = head(0, Tier::Medium, 0);
        put(&mut leaf, [45.0, 0.0, 0.0], [90.0, 6.0, 190.0], 0.0);
        let o = Obj { pos: [4096.0 + 1000.0, 300.0, 50.0], rot: [0.0, 0.0, std::f32::consts::FRAC_PI_2], scale: 1.0, model: 0, kind: Kind::Door, place: "W00000001".into(), form_id: 1, base: 2, flags: 0, open_sound: 0, close_sound: 0, name: String::new() };
        let doors = Doors { at: HashMap::from([((1, 1, 0), vec![0])]), objects: Objects { models: vec![ObjModel::default()], objs: vec![o] }, models: vec![Some(Arc::new(vec![leaf]))], textures: vec![vec!["b".into()]] };
        let cell = CookedCell { grid: (1, 0), origin: [4096.0 + 2048.0, 2048.0, 0.0], ..square(Vec::new()) };
        let (m, made) = mid(&cell, &Standing::default(), &doors, &looks());
        let m = m.unwrap();
        assert_eq!((made.things, made.stand_ins, m.batches[0].cell), (1, 4, pieces::chunk_at([-1048.0, -1748.0])));
        // The game's angles turn clockwise seen from above: its leaf reaches south.
        let (lo, hi) = bounds(&m.batches[0]);
        assert!((lo[0] + 1050.4).abs() < 1.0 && (hi[1] + 1748.0).abs() < 1.0 && (lo[1] + 1838.0).abs() < 1.0 && lo[2] == 50.0 && hi[2] == 240.0, "{lo:?} {hi:?}");
    }

    #[test]
    fn a_face_is_looked_at_all_over() {
        // There in its middle only, and red there.
        let mut look = Look { solid: [[0.0; 3]; LOOK * LOOK], holed: [[0.0; 4]; LOOK * LOOK] };
        for i in (0..LOOK * LOOK).filter(|i| (2..6).contains(&(i % LOOK)) && (2..6).contains(&(i / LOOK))) {
            look.holed[i] = [200.0, 0.0, 0.0, 1.0];
        }
        let mut b = Batch { alpha: AlphaKind::Test, ..head(0, Tier::Large, 0) };
        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            nvv_cooked::pack_vertex(&mut b.vertices, [x * 100.0, 0.0, y * 100.0], [0.0, 0.0, 1.0], [x * 0.999, y * 0.999], [255; 4]);
        }
        b.indices = vec![0, 1, 2, 0, 2, 3];
        let (c, there) = face(&b, 0, &look);
        assert!((c[0] - 200.0).abs() < 1.0 && c[1] == 0.0 && (0.2..0.3).contains(&there), "{c:?} {there}");
        assert!((verts_of(&b, &look)[1].col[0] - 200.0).abs() < 1.0);
    }

    #[test]
    fn a_cars_shape_is_its_own() {
        // A long low body with a narrower cabin on it, in one piece of many small faces.
        let mut b = head(0, Tier::Medium, 0x77);
        let n = 24;
        let at = |i: usize, j: usize| {
            let (u, v) = (i as f32 / n as f32 * std::f32::consts::TAU, j as f32 / n as f32 * std::f32::consts::PI);
            [240.0 * u.cos() * v.sin(), 100.0 * u.sin() * v.sin(), 60.0 + 60.0 * v.cos()]
        };
        for i in 0..=n {
            for j in 0..=n {
                nvv_cooked::pack_vertex(&mut b.vertices, at(i, j), [0.0, 0.0, 1.0], [0.0; 2], [255; 4]);
            }
        }
        for i in 0..n {
            for j in 0..n {
                let k = |a: usize, b: usize| (a * (n + 1) + b) as u16;
                b.indices.extend([k(i, j), k(i + 1, j), k(i + 1, j + 1), k(i, j), k(i + 1, j + 1), k(i, j + 1)]);
            }
        }
        let (m, made) = mid(&square(vec![b]), &Standing::default(), &none(), &looks());
        assert!(made.things == 1 && made.stand_ins > 10 && made.stand_ins <= 72, "{made:?}");
        let (lo, hi) = bounds(&m.unwrap().batches[0]);
        assert!(lo[0] < -200.0 && hi[0] > 200.0 && hi[2] > 105.0, "{lo:?} {hi:?}");
    }

    #[test]
    fn a_flat_wall_keeps_its_place_when_cut_down() {
        // 60 x 60 small faces, all in one plane: a few big ones, none moved.
        let v: Vec<Vert> = (0..61 * 61).map(|i| Vert { pos: [(i % 61) as f32 * 20.0, 7.0, (i / 61) as f32 * 20.0], col: [9.0; 3] }).collect();
        let t: Vec<[u32; 3]> = (0..60u32).flat_map(|y| (0..60u32).flat_map(move |x| { let a = y * 61 + x; [[a, a + 1, a + 62], [a, a + 62, a + 61]] })).collect();
        let (pos, _, idx) = large(&v, &t).unwrap();
        assert!(idx.len() / 3 <= LARGE_ENOUGH, "{}", idx.len() / 3);
        assert!(pos.iter().all(|p| p[1] == 7.0));
        let area: f32 = idx.chunks_exact(3).map(|t| length(facing([0, 1, 2].map(|k| pos[t[k] as usize]))) * 0.5).sum();
        assert!((area / (1200.0 * 1200.0) - 1.0).abs() < 0.02, "{area}");
    }
}
