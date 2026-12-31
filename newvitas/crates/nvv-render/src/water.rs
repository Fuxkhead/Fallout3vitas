//! Water surfaces of the cooked worldspace (`cooked/water/water.txt`): one flat quad per cell
//! at its water height, merged per 8 × 8 cells and water type, drawn blended after the opaque
//! and alpha-tested world. The look follows the water type (WATR): the deep and shallow
//! colours, the sky's horizon colour (reflective types) or the reflection colour by a Fresnel
//! term, two layers of the noise texture scrolling with the wind for ripples, a sun highlight,
//! the scene's fog and colour grade. A simplification of NVForever's model (world.md §6 "How
//! the engine draws water"): no depth behind the surface is known here, so the body colour
//! does not follow the depth and there are no mirrored reflections.

use crate::{GpuPart, Lighting, Renderer};
use glam::{Mat4, Vec3};
use nvv_cooked::water::{WaterCell, WaterData, WaterLook};
use nvv_mesh::Part;
use std::collections::BTreeMap;
use std::path::Path;

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp vec3 u_origin;
uniform highp vec3 u_camera;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp float u_uv_scale;
uniform highp vec4 u_scroll;
uniform highp vec2 u_uv_origin;
attribute highp vec3 a_pos;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
void main() {
    highp vec3 wp = a_pos + u_origin;
    gl_Position = u_viewproj * vec4(wp, 1.0);
    v_view = u_camera - wp;
    // Texture coordinates continue across blocks: the block origin enters as its fraction
    // of a repeat (u_uv_origin), so they stay small for mediump-friendly sampling.
    v_uv1 = a_pos.xy * u_uv_scale + u_uv_origin + u_scroll.xy;
    v_uv2 = (a_pos.xy * u_uv_scale + u_uv_origin) * 1.73 + u_scroll.zw;
    v_fog = clamp((length(v_view) - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
}
"#;

const FS: &str = r#"
uniform sampler2D u_noise;
uniform lowp vec3 u_deep;
uniform lowp vec3 u_shallow;
uniform lowp vec3 u_reflect;
uniform mediump vec3 u_sun_dir;
uniform lowp vec3 u_sun_col;
uniform lowp vec3 u_fog_col;
uniform mediump vec4 u_params;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
void main() {
    // Ripples fade out with distance, where the repeating noise would show as a grid.
    highp float dist = length(v_view);
    mediump float fade = clamp(1.0 - dist * (1.0 / 9000.0), 0.0, 1.0);
    mediump vec2 ripple = texture2D(u_noise, v_uv1).rg + texture2D(u_noise, v_uv2).gb - 1.0;
    mediump vec3 n = normalize(vec3(ripple * (0.3 * fade), 1.0));
    mediump vec3 v = normalize(v_view);
    mediump float c = max(dot(n, v), 0.0);
    mediump float k = 1.0 - c;
    mediump float fresnel = 0.02 + 0.98 * k * k * k * k * k;
    mediump float r = clamp(fresnel * u_params.y + u_params.x * 0.25, 0.0, 1.0);
    mediump vec3 body = mix(u_deep, u_shallow, 0.35 * c);
    mediump vec3 col = mix(body, u_reflect, r);
    mediump float s = max(dot(reflect(-u_sun_dir, n), v), 0.0);
    col += u_sun_col * pow(s, u_params.w) * 0.8;
    // The view ray crosses more water the farther the surface is: opaque within ~1,500
    // units (the game's lake goes opaque over its fog's near-to-far ramp, world.md §6).
    mediump float a = max(mix(u_params.z, 1.0, fresnel), clamp(u_params.z + dist * (1.0 / 1500.0), 0.0, 1.0));
    mediump vec3 f = mix(col, u_fog_col, v_fog);
    gl_FragColor = vec4(dot(u_grade_r, f) + u_grade_off.r, dot(u_grade_g, f) + u_grade_off.g, dot(u_grade_b, f) + u_grade_off.b, max(a, v_fog));
}
"#;

/// A pool's, a puddle's, a fountain's or a flooded room's: as deep as it was sounded
/// ([`Water::sound`]). It fades in from its edge, hides its bed by how much water the look
/// goes through, and over that mirrors the sky by its type's reflectivity [NVForever
/// world.md §6 "How the engine draws water", "Depth falloff"]. Drawn as the open water is, a
/// puddle was a flat sheet of one brown: its water is opaque 8 units down, and that was taken
/// for everywhere (the player, 2026-12-31). What stands round it is not mirrored: a dark rim
/// under the sky in its place [design].
const VS_PLACED: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp vec3 u_origin;
uniform highp vec3 u_camera;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp float u_uv_scale;
uniform highp vec4 u_scroll;
uniform highp vec2 u_uv_origin;
attribute highp vec3 a_pos;
attribute lowp vec4 a_col;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
varying mediump float v_depth;
void main() {
    highp vec3 wp = a_pos + u_origin;
    gl_Position = u_viewproj * vec4(wp, 1.0);
    v_view = u_camera - wp;
    v_uv1 = a_pos.xy * u_uv_scale + u_uv_origin + u_scroll.xy;
    v_uv2 = (a_pos.xy * u_uv_scale + u_uv_origin) * 1.73 + u_scroll.zw;
    v_fog = clamp((length(v_view) - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
    v_depth = a_col.r * 2.0 - 1.0;
}
"#;

const FS_PLACED: &str = r#"
uniform sampler2D u_noise;
uniform sampler2D u_clouds;
uniform lowp vec3 u_deep;
uniform lowp vec3 u_shallow;
uniform lowp vec3 u_reflect;
uniform lowp vec3 u_above;
uniform lowp vec3 u_rim;
uniform lowp vec4 u_cloud_col;
uniform mediump vec3 u_sun_dir;
uniform lowp vec3 u_sun_col;
uniform lowp vec3 u_fog_col;
uniform mediump vec4 u_params;
uniform mediump vec4 u_depth;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
varying mediump float v_depth;
void main() {
    mediump vec2 ripple = texture2D(u_noise, v_uv1).rg + texture2D(u_noise, v_uv2).gb - 1.0;
    mediump vec3 n = normalize(vec3(ripple * u_depth.w, 1.0));
    highp vec3 v = normalize(v_view);
    mediump float c = max(dot(n, v), 0.0);
    mediump float k = 1.0 - c;
    mediump float schlick = 0.02 + 0.98 * k * k * k * k * k;
    // The water the look goes through, in the depth it is opaque at.
    mediump float ray = v_depth / max(v.z, 0.2);
    mediump float hides = min(clamp((ray - u_depth.x) * u_depth.y, 0.0, 1.0), u_params.z);
    mediump vec3 body = mix(u_shallow, u_deep, clamp((v_depth - u_depth.x) * u_depth.y, 0.0, 1.0));
    // What it mirrors: the rim of the land, the horizon, the sky overhead with its clouds.
    highp vec3 m = reflect(-v, n);
    mediump float up = max(m.z, 0.0);
    mediump vec3 sky = mix(u_reflect, u_above, clamp(up * 1.6 - 0.2, 0.0, 1.0));
    lowp vec4 cloud = texture2D(u_clouds, m.xy / (up + 0.35) * 0.45);
    sky = mix(sky, cloud.rgb * u_cloud_col.rgb, cloud.a * u_cloud_col.a);
    sky = mix(u_rim, sky, clamp(up * 5.0 - 0.3, 0.0, 1.0));
    mediump float r = clamp(u_params.x * mix(1.0, schlick, u_params.y), 0.0, 0.95);
    mediump float a = r + (1.0 - r) * hides;
    mediump vec3 col = (sky * r + body * ((1.0 - r) * hides)) / max(a, 0.02);
    mediump float s = max(dot(m, u_sun_dir), 0.0);
    col += u_sun_col * pow(s, u_params.w) * 0.8;
    a *= clamp(ray * u_depth.z, 0.0, 1.0);
    mediump vec3 f = mix(col, u_fog_col, v_fog);
    gl_FragColor = vec4(dot(u_grade_r, f) + u_grade_off.r, dot(u_grade_g, f) + u_grade_off.g, dot(u_grade_b, f) + u_grade_off.b, a);
}
"#;

struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    origin: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    uv_scale: Option<glow::UniformLocation>,
    uv_origin: Option<glow::UniformLocation>,
    scroll: Option<glow::UniformLocation>,
    noise: Option<glow::UniformLocation>,
    deep: Option<glow::UniformLocation>,
    shallow: Option<glow::UniformLocation>,
    reflect: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    params: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
    /// [`FS_PLACED`]'s only.
    clouds: Option<glow::UniformLocation>,
    above: Option<glow::UniformLocation>,
    rim: Option<glow::UniformLocation>,
    cloud_col: Option<glow::UniformLocation>,
    depth: Option<glow::UniformLocation>,
}

/// Cells per side of a merged water block.
const BLOCK: i32 = 8;

struct Block {
    /// A placed surface's reference (0: a cell's water).
    reference: u32,
    look: usize,
    origin: Vec3,
    center: Vec3,
    radius: f32,
    part: GpuPart,
    /// A placed one's, until it is sounded.
    sounding: Option<Sounding>,
    /// The depth its vertices' red stands for at its most.
    scale: f32,
}

/// A surface cut small, and how deep it was found under each corner so far.
struct Sounding {
    part: Part,
    depths: Vec<f32>,
}

/// How far over a surface what lies under it is looked for from: a shore's slope, not what
/// hangs over the pool.
pub const OVER: f32 = 40.0;
/// How near a surface is sounded [design: the collision of the cells round the player is in].
const SOUND_NEAR: f32 = 3500.0;
/// The longest side its triangles may have to be: one longer is a whole room's sheet, whose
/// shores would fall between its corners.
const SOUND_STEP: f32 = 170.0;

/// The surface `part` with each triangle cut in four, `times` over, corners shared.
fn cut(part: &mut Part, times: u32) {
    for _ in 0..times {
        let mut mids: std::collections::HashMap<(u32, u32), u32> = Default::default();
        let mut out = Vec::with_capacity(part.indices.len() * 4);
        for t in 0..part.indices.len() / 3 {
            let c: [u32; 3] = std::array::from_fn(|k| part.indices[t * 3 + k]);
            let m: [u32; 3] = std::array::from_fn(|k| {
                let (a, b) = (c[k], c[(k + 1) % 3]);
                *mids.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    let (p, q) = (part.positions[a as usize], part.positions[b as usize]);
                    part.positions.push(std::array::from_fn(|i| (p[i] + q[i]) * 0.5));
                    part.normals.push([0.0, 0.0, 1.0]);
                    part.uvs.push([0.0, 0.0]);
                    part.colors.push([255; 4]);
                    part.positions.len() as u32 - 1
                })
            });
            out.extend_from_slice(&[c[0], m[0], m[2], m[0], c[1], m[1], m[2], m[1], c[2], m[0], m[1], m[2]]);
        }
        part.indices = out;
    }
}

/// The longest side of `part`'s triangles.
fn longest(part: &Part) -> f32 {
    let at = |i: u32| Vec3::from(part.positions[i as usize]);
    part.indices.chunks_exact(3).flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]).map(|(a, b)| at(a).distance(at(b))).fold(0.0, f32::max)
}

/// The depths a type's water goes by: near, far, and where its edge is wholly there, units.
fn fog_of(t: &WaterLook) -> (f32, f32, f32) {
    if t.fog_far > 0.0 {
        let far = t.fog_far.max(t.fog_near + 1.0).max(2.0);
        (t.fog_near, far, (t.edge * far).clamp(1.0, 40.0))
    } else {
        // (Cooked before they were kept.)
        (0.0, 60.0, 5.0)
    }
}

pub struct Water {
    pub data: WaterData,
    by_cell: BTreeMap<(i32, i32), WaterCell>,
    blocks: Vec<Block>,
    noise: Vec<Option<usize>>,
    program: glow::Program,
    u: Uniforms,
    /// The look each type is drawn with: itself, or another a script's RemapWaterType
    /// turned it to ([`Water::remap_types`]).
    shown: Vec<usize>,
    /// Placed surfaces a script or the game has turned off, by reference.
    pub off: std::collections::HashSet<u32>,
}

/// Every surface that is no exterior cell's (`water/placed.txt`), and those of the place the
/// player is in, drawn as the open water is.
#[derive(Default)]
pub struct Placed {
    data: WaterData,
    now: Option<((bool, u32), Option<Water>)>,
}

impl Placed {
    pub fn read(dir: &Path) -> Result<Placed, String> {
        let text = std::fs::read_to_string(dir.join("water").join("placed.txt")).map_err(|e| e.to_string())?;
        Ok(Placed { data: WaterData::read(&text).map_err(|e| e.to_string())?, now: None })
    }

    pub fn count(&self) -> usize {
        self.data.surfaces.len()
    }

    /// Makes ready the water of `place` (an interior: true). A line for the log when it is
    /// another place's than before and has any.
    pub fn enter(&mut self, r: &mut Renderer, dir: &Path, place: (bool, u32)) -> Option<String> {
        if self.now.as_ref().is_some_and(|n| n.0 == place) {
            return None;
        }
        if let Some((_, Some(old))) = self.now.take() {
            old.free(r);
        }
        let mine: Vec<_> = self.data.surfaces.iter().filter(|s| s.place == place).cloned().collect();
        if mine.is_empty() {
            self.now = Some((place, None));
            return None;
        }
        let n = mine.len();
        let data = WaterData { types: self.data.types.clone(), forms: self.data.forms.clone(), surfaces: mine, cells: Vec::new() };
        let (made, line) = match Water::build_from(r, dir, data) {
            Ok(w) => (Some(w), format!("Water: {n} surfaces here of their own")),
            Err(e) => (None, format!("Water: the surfaces here were not made ({e})")),
        };
        self.now = Some((place, made));
        Some(line)
    }

    pub fn here(&self) -> Option<&Water> {
        self.now.as_ref()?.1.as_ref()
    }

    pub fn here_mut(&mut self) -> Option<&mut Water> {
        self.now.as_mut()?.1.as_mut()
    }
}

/// How far under a placed surface is still its water: its bed is not known [design: deeper
/// than any pool, less than a floor of a building].
const DEPTH: f32 = 700.0;

/// Per-frame inputs from the sky.
#[derive(Clone, Copy, Debug)]
pub struct WaterLight {
    /// The sky colour reflective water mirrors (the horizon's).
    pub sky: [f32; 3],
    /// Real seconds, for the ripples.
    pub seconds: f32,
    /// For the placed ones: the sky overhead, the light their own colour is in, and the
    /// clouds' picture and colour.
    pub above: [f32; 3],
    pub body: [f32; 3],
    pub clouds: Option<(usize, [f32; 3])>,
}

impl Water {
    /// Loads `dir/water/water.txt`, builds and uploads the blocks; None when there is none.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<Water, String>> {
        let text = std::fs::read_to_string(dir.join("water").join("water.txt")).ok()?;
        Some(Self::load_from(r, dir, &text))
    }

    /// The water of worldspace `world` other than the Mojave (`water/water_<world>.txt`,
    /// `nvv-cook --world-water`: the Capital Wasteland's Potomac); None when not cooked.
    pub fn load_world(r: &mut Renderer, dir: &Path, world: u32) -> Option<Result<Water, String>> {
        let text = std::fs::read_to_string(dir.join("water").join(format!("water_{world:08X}.txt"))).ok()?;
        Some(Self::load_from(r, dir, &text))
    }

    /// Gives the blocks' buffers back (the noise textures stay with the texture cache).
    pub fn free(self, r: &mut Renderer) {
        for b in self.blocks {
            r.delete_part(b.part);
        }
        unsafe {
            use glow::HasContext;
            r.gl.delete_program(self.program);
        }
    }

    fn load_from(r: &mut Renderer, dir: &Path, text: &str) -> Result<Water, String> {
        Self::build_from(r, dir, WaterData::read(text).map_err(|e| e.to_string())?)
    }

    fn build_from(r: &mut Renderer, dir: &Path, data: WaterData) -> Result<Water, String> {
        let mut groups: BTreeMap<(i32, i32, u16), Vec<(i32, i32, f32)>> = BTreeMap::new();
        for c in &data.cells {
            let key = (c.grid.0.div_euclid(BLOCK), c.grid.1.div_euclid(BLOCK), c.look);
            groups.entry(key).or_default().push((c.grid.0, c.grid.1, c.height));
        }
        let mut blocks = Vec::new();
        for ((bx, by, look), cells) in groups {
            let origin = Vec3::new((bx * BLOCK) as f32 * 4096.0, (by * BLOCK) as f32 * 4096.0, 0.0);
            let mut part = Part::default();
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for (x, y, h) in cells {
                let x0 = x as f32 * 4096.0 - origin.x;
                let y0 = y as f32 * 4096.0 - origin.y;
                let base = part.positions.len() as u32;
                for (dx, dy) in [(0.0, 0.0), (4096.0, 0.0), (4096.0, 4096.0), (0.0, 4096.0)] {
                    let p = [x0 + dx, y0 + dy, h];
                    lo = lo.min(Vec3::from(p));
                    hi = hi.max(Vec3::from(p));
                    part.positions.push(p);
                    part.normals.push([0.0, 0.0, 1.0]);
                    part.uvs.push([0.0, 0.0]);
                    part.colors.push([255; 4]);
                }
                part.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
            let gpu = r.upload_part(&part, None)?;
            blocks.push(Block { reference: 0, look: look as usize, origin, center: origin + (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5, part: gpu, sounding: None, scale: 1.0 });
        }
        for s in &data.surfaces {
            let mut part = Part::default();
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for &p in &s.verts {
                lo = lo.min(Vec3::from(p));
                hi = hi.max(Vec3::from(p));
                part.positions.push(p);
                part.normals.push([0.0, 0.0, 1.0]);
                part.uvs.push([0.0, 0.0]);
                part.colors.push([255; 4]);
            }
            part.indices = s.tris.iter().map(|&i| i as u32).collect();
            let gpu = r.upload_part(&part, None)?;
            let origin = Vec3::from(s.origin);
            // (Cut to some 32 units, but to no more than 2,048 triangles.)
            let mut times = 0;
            let (mut side, mut n) = (longest(&part), part.indices.len() / 3);
            while side > 48.0 && n * 4 <= 2048 {
                (side, n, times) = (side * 0.5, n * 4, times + 1);
            }
            let sounding = (side <= SOUND_STEP).then(|| {
                cut(&mut part, times);
                Sounding { part, depths: Vec::new() }
            });
            blocks.push(Block { reference: s.reference, look: s.look as usize, origin, center: origin + (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5, part: gpu, sounding, scale: 400.0 });
        }
        let used: std::collections::HashSet<usize> = blocks.iter().map(|b| b.look).collect();
        let mut noise = Vec::new();
        for (k, t) in data.types.iter().enumerate() {
            // (A place's surfaces: the pictures of the kinds there only.)
            if !data.surfaces.is_empty() && !used.contains(&k) {
                noise.push(None);
                continue;
            }
            noise.push(t.noise_texture.as_ref().and_then(|name| {
                if let Some(known) = r.textures.lookup(name) {
                    return known;
                }
                let bytes = nvv_cooked::read_texture(dir, name)?;
                let gl = &r.gl;
                r.textures.load_dds(gl, name, &bytes, 0)
            }));
        }
        // A picture that is not there: another type's ripples, not none (a flat sheet).
        let any = noise.iter().flatten().next().copied();
        for (k, n) in noise.iter_mut().enumerate() {
            if n.is_none() && used.contains(&k) {
                *n = any;
            }
        }
        let (program, u) = unsafe { build(r, !data.surfaces.is_empty())? };
        let by_cell = data.cells.iter().map(|c| (c.grid, *c)).collect();
        let shown = (0..data.types.len()).collect();
        Ok(Water { data, by_cell, blocks, noise, program, u, shown, off: Default::default() })
    }

    /// Finds how deep the nearest surface not sounded yet is, some places a call: `depth` gives
    /// it under a place of the surface down to so far at most, or None when it cannot say now.
    /// Its reference, least and greatest depth, once one is done.
    pub fn sound(&mut self, r: &mut Renderer, eye: Vec3, depth: &mut dyn FnMut(Vec3, f32) -> Option<f32>) -> Option<(u32, f32, f32)> {
        let off = &self.off;
        let k = self.blocks.iter().enumerate().filter(|(_, b)| b.sounding.is_some() && !off.contains(&b.reference)).map(|(k, b)| (k, b.center.distance(eye) - b.radius)).filter(|x| x.1 < SOUND_NEAR).min_by(|a, b| a.1.total_cmp(&b.1))?.0;
        let far = fog_of(&self.data.types[self.look_of(self.blocks[k].look as u16)]).1;
        let b = &mut self.blocks[k];
        let scale = far.clamp(16.0, 400.0);
        let s = b.sounding.as_mut()?;
        while s.depths.len() < s.part.positions.len() {
            let p = b.origin + Vec3::from(s.part.positions[s.depths.len()]);
            s.depths.push(depth(p, scale + 8.0)?);
        }
        let mut s = b.sounding.take()?;
        let (lo, hi) = s.depths.iter().fold((f32::MAX, f32::MIN), |a, &d| (a.0.min(d), a.1.max(d)));
        for (c, d) in s.part.colors.iter_mut().zip(&s.depths) {
            c[0] = ((d / scale).clamp(-1.0, 1.0) * 127.5 + 127.5).round() as u8;
        }
        // (Nothing of it over its bed: its bed is not in the collision, so it is as it was.)
        if hi > 0.5 {
            if let Ok(gpu) = r.upload_part(&s.part, None) {
                r.delete_part(std::mem::replace(&mut b.part, gpu));
                b.scale = scale;
            }
        }
        Some((b.reference, lo, hi))
    }

    /// The game's water type remaps (RemapWaterType: from, to, WATR FormIDs): each type
    /// is drawn, and counts (its rads), as the one it was turned to when that was cooked.
    /// Returns how many types changed.
    pub fn remap_types(&mut self, remaps: &[(u32, u32)]) -> usize {
        let index_of = |f: u32| self.data.forms.iter().find(|(_, x)| *x == f).map(|(i, _)| *i as usize);
        let mut shown: Vec<usize> = (0..self.data.types.len()).collect();
        for &(from, to) in remaps {
            if let (Some(a), Some(b)) = (index_of(from), index_of(to)) {
                if a < shown.len() && b < self.data.types.len() {
                    shown[a] = b;
                }
            }
        }
        let changed = shown.iter().zip(&self.shown).filter(|(x, y)| x != y).count();
        self.shown = shown;
        changed
    }

    fn look_of(&self, look: u16) -> usize {
        self.shown.get(look as usize).copied().unwrap_or(look as usize)
    }

    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    pub fn surface_at(&self, x: f32, y: f32) -> Option<f32> {
        self.cell_at(x, y).map(|c| c.height)
    }

    /// The editor ID of the water type at `x, y` (its WATR record), for its rads.
    pub fn type_name_at(&self, x: f32, y: f32) -> Option<&str> {
        let cell = self.cell_at(x, y)?;
        self.data.types.get(self.look_of(cell.look)).map(|t| t.name.as_str())
    }

    pub fn look_under(&self, p: Vec3) -> Option<&WaterLook> {
        let cell = self.cell_at(p.x, p.y)?;
        (p.z < cell.height).then(|| self.data.types.get(self.look_of(cell.look))).flatten()
    }

    /// The placed surface over `p` (or that `p` is in): its height and its type.
    pub fn placed_over(&self, p: Vec3) -> Option<(f32, &WaterLook)> {
        let mut best: Option<(f32, u16)> = None;
        for s in self.data.surfaces.iter().filter(|s| !self.off.contains(&s.reference)) {
            // (A room's own water has no bed but its floor.)
            let depth = if s.reference == 0 { f32::MAX } else { DEPTH };
            if let Some(h) = s.height_at(p.x, p.y).filter(|h| p.z < h + 40.0 && h - p.z < depth) {
                if best.is_none_or(|b| h < b.0) {
                    best = Some((h, s.look));
                }
            }
        }
        best.and_then(|(h, l)| Some((h, self.data.types.get(self.look_of(l))?)))
    }

    fn cell_at(&self, x: f32, y: f32) -> Option<&WaterCell> {
        let cell = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
        self.by_cell.get(&cell)
    }

    /// Draws the blocks within `light.fog_far` and the frustum `planes`. Blended, depth
    /// tested, no depth writes.
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, planes: &[glam::Vec4; 6], camera: Vec3, light: &Lighting, wl: &WaterLight) {
        let visible = |b: &Block| {
            !self.off.contains(&b.reference) && b.center.distance(camera) - b.radius < light.fog_far && planes.iter().all(|p| p.truncate().dot(b.center) + p.w >= -b.radius * p.truncate().length())
        };
        if !self.blocks.iter().any(visible) {
            return;
        }
        r.draw_both();
        let gl = &r.gl;
        let u = &self.u;
        unsafe {
            use glow::HasContext;
            gl.use_program(Some(self.program));
            gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
            gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
            gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
            gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
            gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
            gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
            gl.uniform_3_f32(u.fog_col.as_ref(), light.fog_col.x, light.fog_col.y, light.fog_col.z);
            gl.uniform_1_i32(u.noise.as_ref(), 0);
            let placed = u.depth.is_some();
            if placed {
                gl.uniform_1_i32(u.clouds.as_ref(), 1);
                gl.active_texture(glow::TEXTURE1);
                gl.bind_texture(glow::TEXTURE_2D, Some(wl.clouds.map_or(r.textures.white(), |c| r.textures.get(c.0))));
                gl.active_texture(glow::TEXTURE0);
                let c = wl.clouds.map_or([0.0; 4], |(_, c)| [c[0], c[1], c[2], 1.0]);
                gl.uniform_4_f32(u.cloud_col.as_ref(), c[0], c[1], c[2], c[3]);
            }
            crate::set_grade(gl, &u.grade, &light.grade);
            // (A place's own surfaces are drawn after the scene was ended.)
            gl.enable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            let mut current_look = usize::MAX;
            for b in self.blocks.iter().filter(|b| visible(b)) {
                let look = self.shown.get(b.look).copied().unwrap_or(b.look);
                if look != current_look {
                    current_look = look;
                    set_look(gl, u, &self.data.types[look], wl);
                    let tex = self.noise[look].map_or(r.textures.white(), |i| r.textures.get(i));
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                }
                if placed {
                    let t = &self.data.types[look];
                    let (near, far, edge) = fog_of(t);
                    // Waves a type is without (cooked before): the open water's.
                    let waves = if t.waves > 0.0 { (t.waves * 33.0 / t.noise_uv_scale.max(50.0)).clamp(0.07, 0.3) } else { 0.15 };
                    gl.uniform_4_f32(u.depth.as_ref(), near / b.scale, b.scale / (far - near), b.scale / edge, waves);
                }
                gl.uniform_3_f32(u.origin.as_ref(), b.origin.x, b.origin.y, b.origin.z);
                let scale = uv_scale(&self.data.types[look]);
                let frac = |v: f32| ((v as f64 * scale as f64).rem_euclid(1.0)) as f32;
                gl.uniform_2_f32(u.uv_origin.as_ref(), frac(b.origin.x), frac(b.origin.y));
                crate::bind_part(gl, &b.part);
                gl.draw_elements(glow::TRIANGLES, b.part.index_count, b.part.index_type, 0);
                r.stats.draws += 1;
                r.stats.triangles += b.part.triangles() as u64;
            }
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        r.release_program();
    }
}

unsafe fn set_look(gl: &glow::Context, u: &Uniforms, t: &WaterLook, wl: &WaterLight) {
    use glow::HasContext;
    let c = |v: [u8; 3]| [v[0] as f32 / 255.0, v[1] as f32 / 255.0, v[2] as f32 / 255.0];
    let (mut deep, mut shallow) = (c(t.deep), c(t.shallow));
    let refl = if t.reflective { wl.sky } else { c(t.reflection) };
    if u.depth.is_some() {
        let lit = |v: [f32; 3]| std::array::from_fn(|k| v[k] * wl.body[k]);
        (deep, shallow) = (lit(deep), lit(shallow));
        let above = if t.reflective { wl.above } else { refl };
        let rim = refl.map(|v| v * 0.4);
        gl.uniform_3_f32(u.above.as_ref(), above[0], above[1], above[2]);
        gl.uniform_3_f32(u.rim.as_ref(), rim[0], rim[1], rim[2]);
    }
    gl.uniform_3_f32(u.deep.as_ref(), deep[0], deep[1], deep[2]);
    gl.uniform_3_f32(u.shallow.as_ref(), shallow[0], shallow[1], shallow[2]);
    gl.uniform_3_f32(u.reflect.as_ref(), refl[0], refl[1], refl[2]);
    // x reflectivity, y Fresnel amount, z opacity of the body, w highlight exponent.
    let opacity = if t.fog_amount > 0.0 { t.fog_amount } else { 0.75 };
    if u.depth.is_some() {
        // One that mirrors a colour of its own and not the sky: a third of it, for as a sheet
        // of one colour it hid the water [design].
        let r = if t.reflective { t.reflectivity } else { t.reflectivity * 0.35 };
        gl.uniform_4_f32(u.params.as_ref(), r, t.fresnel.clamp(0.0, 1.0), opacity.clamp(0.3, 1.0), t.shininess.clamp(8.0, 512.0));
    } else {
        gl.uniform_4_f32(u.params.as_ref(), t.reflectivity, t.fresnel.max(0.3), opacity.clamp(0.3, 1.0), t.shininess.clamp(8.0, 512.0));
    }
    gl.uniform_1_f32(u.uv_scale.as_ref(), uv_scale(t));
    // Ripples drift with the first two noise layers' wind: speed read as texture repeats per
    // second × 0.5 [hypothesis: the unit is not documented].
    let drift = |i: usize| {
        let a = t.wind_direction[i].to_radians();
        let d = t.wind_speed[i] * 0.5 * wl.seconds;
        ((a.sin() * d).rem_euclid(1.0), (a.cos() * d).rem_euclid(1.0))
    };
    let (a, b) = (drift(0), drift(1));
    gl.uniform_4_f32(u.scroll.as_ref(), a.0, a.1, b.0, b.1);
}

/// Noise texture repeats per unit.
fn uv_scale(t: &WaterLook) -> f32 {
    if t.noise_uv_scale > 1.0 {
        1.0 / t.noise_uv_scale
    } else {
        1.0 / 1000.0
    }
}

unsafe fn build(r: &Renderer, placed: bool) -> Result<(glow::Program, Uniforms), String> {
    use glow::HasContext;
    let gl = &r.gl;
    let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
    let program = gl.create_program()?;
    if let Err(e) = crate::compile(gl, program, prelude, r.vita, "", if placed { VS_PLACED } else { VS }, if placed { FS_PLACED } else { FS }) {
        gl.delete_program(program);
        return Err(format!("water {e}"));
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    Ok((
        program,
        Uniforms {
            viewproj: loc("u_viewproj"),
            origin: loc("u_origin"),
            camera: loc("u_camera"),
            fog_near: loc("u_fog_near"),
            fog_far: loc("u_fog_far"),
            uv_scale: loc("u_uv_scale"),
            uv_origin: loc("u_uv_origin"),
            scroll: loc("u_scroll"),
            noise: loc("u_noise"),
            deep: loc("u_deep"),
            shallow: loc("u_shallow"),
            reflect: loc("u_reflect"),
            sun_dir: loc("u_sun_dir"),
            sun_col: loc("u_sun_col"),
            fog_col: loc("u_fog_col"),
            params: loc("u_params"),
            grade: ["u_grade_r", "u_grade_g", "u_grade_b", "u_grade_off"].map(|n| gl.get_uniform_location(program, n)),
            clouds: loc("u_clouds"),
            above: loc("u_above"),
            rim: loc("u_rim"),
            cloud_col: loc("u_cloud_col"),
            depth: loc("u_depth"),
        },
    ))
}
