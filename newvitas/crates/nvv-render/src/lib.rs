//! Renderer on an OpenGL ES 2-style subset through `glow`: vitaGL on the Vita (functions from
//! `vglGetProcAddress`), desktop GL 3.3 compatibility for the PC preview. One shader, written in
//! GLSL 1.x with explicit precisions (highp for world positions, mediump for lighting, lowp for
//! colours), which vitaGL's GLSL translator accepts. It is built twice: without `discard` for
//! opaque and blended parts, with it for alpha-tested ones. On the Vita's PowerVR GPU a shader
//! that can discard turns off hidden-surface removal for its draws, so opaque terrain and
//! buildings must not go through it.

/// Called at the start of each thread made here: the app keeps them off the main thread's
/// core with it (none set, on the PC: they run where they may).
pub static BESIDE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// The textures only one-sided shapes have ([`nvv_cooked::sides`]), once the app has read them.
static ONE_SIDED: std::sync::OnceLock<nvv_cooked::sides::OneSided> = std::sync::OnceLock::new();

/// From here on, what is uploaded with one of these textures is drawn from its front alone,
/// as the original draws it. Without a list everything is drawn from both sides.
pub fn draw_fronts_of(list: nvv_cooked::sides::OneSided) {
    let _ = ONE_SIDED.set(list);
}

/// Whether what has cooked texture `name` is drawn from both sides.
pub(crate) fn both_sides(name: Option<&str>) -> bool {
    !name.zip(ONE_SIDED.get()).is_some_and(|(n, l)| l.has(n))
}

/// Whether anything is drawn from its front alone.
pub(crate) fn fronts_only() -> bool {
    ONE_SIDED.get().is_some()
}

/// Whether what is counter-clockwise from outside is so on the screen through `m` (a
/// projection of the kind used here, times a model's place): not when something in it
/// mirrors (the local map's picture, drawn upside down).
pub(crate) fn keeps_turn(m: &Mat4) -> bool {
    m.determinant() < 0.0
}

fn beside() {
    if let Some(f) = BESIDE.get() {
        f();
    }
}

pub mod cooked;
pub mod cutout;
pub mod occlusion;
pub mod sheets;
pub mod gxm_tex;
pub mod scene;
pub mod sky;
pub mod water;
pub mod lamps;
pub mod effects;
pub mod actors;
pub mod rigmoves;
pub mod pipboy;
pub mod firstperson;
pub mod heavy;
pub mod thirdperson;
pub mod ui;
pub mod blastfx;
pub mod texture;

use glam::{Mat4, Vec3};
use glow::HasContext;
use nvv_mesh::{Alpha, Part};

pub use glow;

pub(crate) const PRELUDE_DESKTOP: &str = "#version 120\n#define highp\n#define mediump\n#define lowp\n";
pub(crate) const PRELUDE_VITA: &str = "";

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
uniform highp vec3 u_camera;
uniform mediump vec3 u_sun_dir;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp vec4 u_sink_rect;
uniform highp float u_sink;
uniform highp vec4 u_point;
uniform highp float u_pull;
#ifdef GLOW
uniform mediump vec4 u_fall;
#endif
attribute highp vec3 a_pos;
attribute mediump vec3 a_nrm;
attribute highp vec2 a_uv;
attribute lowp vec4 a_col;
varying highp vec2 v_uv;
varying lowp vec4 v_col;
varying mediump float v_light;
varying mediump float v_point;
varying mediump float v_fog;
void main() {
    highp vec4 wp = u_model * vec4(a_pos, 1.0);
    // Distant terrain under the loaded cells sinks out of sight (u_sink is 0 for the rest).
    highp float inside = step(u_sink_rect.x, wp.x) * step(wp.x, u_sink_rect.z) * step(u_sink_rect.y, wp.y) * step(wp.y, u_sink_rect.w);
    wp.z -= u_sink * inside;
    // A decal is pulled a little toward the eye along its line of sight: the same place on
    // the screen, a little nearer in depth, so it wins against the wall or floor it lies on
    // (u_pull is 0 for the rest).
    // At least DECAL_PULL_MIN units up close (a crack in the pavement or a sheet of paper a
    // unit off its floor still flickered at a share of a few hundred units' distance): the
    // share of 666.7 units. More where the face is seen aslant, up to twice: along the
    // sight line the same pull lifts it less off its wall.
    highp vec3 rel = wp.xyz - u_camera;
    highp float dist = max(length(rel), 1.0);
    mediump vec3 n = normalize((u_model * vec4(a_nrm, 0.0)).xyz);
    highp float slant = max(abs(dot(n, rel)) / dist, 0.5);
    highp float pulled = min(u_pull * max(dist, 666.7) / slant, dist * 0.5);
    gl_Position = u_viewproj * vec4(u_camera + rel * (1.0 - pulled / dist), 1.0);
    v_light = max(dot(n, u_sun_dir), 0.0);
    // The point light: half-Lambert (so a face turned a little away still catches it) by
    // a fall-off to its radius; none at radius 0.
    highp vec3 pd = u_point.xyz - wp.xyz;
    highp float pl = length(pd);
    v_point = (0.5 + 0.5 * dot(n, pd / max(pl, 1.0))) * clamp(1.0 - pl / max(u_point.w, 1.0), 0.0, 1.0) * step(1.0, u_point.w);
    v_uv = a_uv;
    v_col = a_col;
#ifdef GLOW
    // A glow's plane fades as it is seen aslant (u_fall).
    mediump float facing = abs(dot(n, rel)) / dist;
    v_col.a *= mix(u_fall.w, u_fall.z, clamp((facing - u_fall.y) / (u_fall.x - u_fall.y), 0.0, 1.0));
#endif
    v_fog = clamp((length(wp.xyz - u_camera) - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
}
"#;

/// The same for the loaded world's own draws (24-byte cooked vertices, a matrix that only
/// moves and scales) while no lamp is on and nothing is sunk: the matrix as a place and a
/// scale (`u_place`), one length instead of three, and neither the point light nor the sink
/// worked out. Nearly every vertex of a town goes through this one. The varyings are those
/// of [`VS`], every one of them, for [`FS`]. PULL: with the decals' pull toward the eye.
const LEAN_VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp vec4 u_place;
uniform highp vec3 u_camera;
uniform mediump vec3 u_sun_dir;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp float u_pull;
attribute highp vec3 a_pos;
attribute mediump vec3 a_nrm;
attribute highp vec2 a_uv;
attribute lowp vec4 a_col;
varying highp vec2 v_uv;
varying lowp vec4 v_col;
varying mediump float v_light;
varying mediump float v_point;
varying mediump float v_fog;
void main() {
    highp vec3 wp = a_pos * u_place.w + u_place.xyz;
    highp vec3 rel = wp - u_camera;
    highp float dist = max(length(rel), 1.0);
#ifdef PULL
    highp float slant = max(abs(dot(a_nrm, rel)) / dist, 0.5);
    highp float pulled = min(u_pull * max(dist, 666.7) / slant, dist * 0.5);
    gl_Position = u_viewproj * vec4(u_camera + rel * (1.0 - pulled / dist), 1.0);
#else
    gl_Position = u_viewproj * vec4(wp, 1.0);
#endif
    v_light = max(dot(a_nrm, u_sun_dir), 0.0);
    v_point = 0.0;
    v_uv = a_uv;
    v_col = a_col;
    v_fog = clamp((dist - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
}
"#;

pub(crate) const FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump float u_alpha_ref;
uniform mediump float u_tex_alpha;
uniform mediump vec3 u_ambient;
uniform mediump vec3 u_sun_col;
uniform mediump vec3 u_point_col;
uniform lowp vec3 u_fog_col;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying highp vec2 v_uv;
varying lowp vec4 v_col;
varying mediump float v_light;
varying mediump float v_point;
varying mediump float v_fog;
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    mediump float a = mix(v_col.a, t.a * v_col.a, u_tex_alpha);
#ifdef CUTOUT
    if (a < u_alpha_ref) discard;
#endif
    // The point light is added after the vertex colour (baked interiors keep their light
    // there, dark where the Pip-Boy's is wanted).
    mediump vec3 c = t.rgb * (v_col.rgb * (u_ambient + u_sun_col * v_light) + u_point_col * v_point);
    mediump vec3 f = mix(c, u_fog_col, v_fog);
    mediump vec3 graded = vec3(dot(u_grade_r, f), dot(u_grade_g, f), dot(u_grade_b, f)) + u_grade_off;
    gl_FragColor = vec4(graded, a);
}
"#;

const SKY_VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
attribute lowp vec4 a_col;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_Position = u_viewproj * (u_model * vec4(a_pos, 1.0));
    // On the far plane: drawn after the opaque world, it shows only where nothing is.
    gl_Position.z = gl_Position.w * 0.99999;
    v_uv = a_uv;
    v_col = a_col;
}
"#;

/// Sky parts: the dome mixes the horizon, lower and upper sky colours by its vertex colour's
/// red, green and blue (u_textured 0); clouds and the sun are their texture times a colour
/// (u_textured 1). Graded like the world.
const SKY_FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump float u_textured;
uniform lowp vec3 u_horizon;
uniform lowp vec3 u_lower;
uniform lowp vec3 u_upper;
uniform mediump vec4 u_color;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    mediump vec3 dome = v_col.r * u_horizon + v_col.g * u_lower + v_col.b * u_upper;
    mediump vec3 c = mix(dome, t.rgb, u_textured) * u_color.rgb;
    mediump float a = mix(1.0, t.a, u_textured) * v_col.a * u_color.a;
    gl_FragColor = vec4(dot(u_grade_r, c) + u_grade_off.r, dot(u_grade_g, c) + u_grade_off.g, dot(u_grade_b, c) + u_grade_off.b, a);
}
"#;

/// Bytes per interleaved vertex: position 3f, normal 3f, uv 2f, colour 4ub.
pub const VERTEX_BYTES: i32 = 36;

/// Vertex layout of a GPU part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// 36 B: position 3f, normal 3f, uv 2f, colour 4ub (parts built at run time).
    Full,
    /// 24 B cooked: position 3 × i16 (× `nvv_cooked::POS_SCALE`, in the model matrix),
    /// normal 3 × i8 normalized, uv 2f, colour 4ub.
    Cooked,
    /// 36 B actor vertex (`nvv_cooked::actors`): position 3f, normal 3 × i8, uv 2f, colour 4ub,
    /// palette slots 4ub, weights 4ub normalized.
    Actor,
}

/// GL state the world draws left behind ([`Renderer::draw`]): None, not known.
#[derive(Clone, Copy, Default)]
struct DrawState {
    /// Blending on, and additive.
    blend: Option<(bool, bool)>,
    texture: Option<glow::Texture>,
    vertices: Option<(glow::Buffer, Layout)>,
    indices: Option<glow::Buffer>,
}

/// A world program's per-draw uniforms as last sent (None: not yet).
#[derive(Clone, Copy, Default)]
struct SentUniforms {
    model: Option<[f32; 16]>,
    place: Option<[f32; 4]>,
    alpha_ref: Option<f32>,
    tex_alpha: Option<f32>,
    pull: Option<f32>,
    /// The glow program: how it fades (None: lit as anything) and whether it is added.
    beam: Option<(Option<[f32; 4]>, bool)>,
}

pub struct GpuPart {
    pub layout: Layout,
    vbo: glow::Buffer,
    ibo: glow::Buffer,
    index_count: i32,
    index_type: u32,
    pub texture: Option<usize>,
    pub alpha: Alpha,
    /// How far it is drawn pulled toward the eye, in steps of [`DECAL_PULL`]: 0 a solid
    /// part, 1 a see-through one, 2 a poster or paper ([`sheet_pull`]).
    pub pull: u8,
    /// Drawn from both sides, not its front alone ([`both_sides`]).
    pub both: bool,
    /// A glow, no light on it, and how it fades ([`effects`]).
    pub beam: Option<[f32; 4]>,
    /// The cut-down copies behind the whole one in `ibo` (first index, count), the finer
    /// first; a count of 0 for none.
    coarse: [(i32, i32); 2],
}

impl GpuPart {
    /// The indices to draw from how far off: 0 the whole part.
    pub(crate) fn detail(&self, level: usize) -> (i32, i32) {
        match level.checked_sub(1).and_then(|k| self.coarse.get(..=k)).and_then(|c| c.iter().rev().find(|c| c.1 > 0)) {
            Some(c) => *c,
            None => (0, self.index_count),
        }
    }

    pub fn triangles(&self) -> usize {
        (self.index_count / 3) as usize
    }
}

#[derive(Default)]
pub struct GpuModel {
    pub parts: Vec<GpuPart>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Lighting {
    pub sun_dir: Vec3,
    pub sun_col: Vec3,
    pub ambient: Vec3,
    pub fog_col: Vec3,
    pub fog_near: f32,
    pub fog_far: f32,
    /// Colour grade as an affine map, row-major 3×3 then the offset
    /// (`nvv_cooked::sky::Grade::affine`); identity by default.
    pub grade: [f32; 12],
    /// A point light: position and radius (radius 0: none), its colour (the Pip-Boy's).
    pub point: [f32; 4],
    pub point_col: Vec3,
}

/// Sets a program's point light from `light`.
pub(crate) unsafe fn set_point(gl: &glow::Context, point: &Option<glow::UniformLocation>, col: &Option<glow::UniformLocation>, light: &Lighting) {
    let p = light.point;
    gl.uniform_4_f32(point.as_ref(), p[0], p[1], p[2], p[3]);
    gl.uniform_3_f32(col.as_ref(), light.point_col.x, light.point_col.y, light.point_col.z);
}

/// The identity grade.
pub const NO_GRADE: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

impl Default for Lighting {
    fn default() -> Self {
        Lighting {
            sun_dir: Vec3::new(-0.4, -0.5, 0.75).normalize(),
            sun_col: Vec3::new(0.85, 0.78, 0.66),
            ambient: Vec3::new(0.42, 0.42, 0.46),
            fog_col: Vec3::new(0.78, 0.71, 0.60),
            fog_near: 6000.0,
            fog_far: 30000.0,
            grade: NO_GRADE,
            point: [0.0; 4],
            point_col: Vec3::ZERO,
        }
    }
}

struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    place: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    sink_rect: Option<glow::UniformLocation>,
    sink: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha_ref: Option<glow::UniformLocation>,
    tex_alpha: Option<glow::UniformLocation>,
    ambient: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
    point: Option<glow::UniformLocation>,
    point_col: Option<glow::UniformLocation>,
    pull: Option<glow::UniformLocation>,
    fall: Option<glow::UniformLocation>,
}

struct SkyUniforms {
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    textured: Option<glow::UniformLocation>,
    horizon: Option<glow::UniformLocation>,
    lower: Option<glow::UniformLocation>,
    upper: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
}

/// How a sky part is coloured ([`Renderer::draw_sky`]).
#[derive(Clone, Copy, Debug)]
pub enum SkyPaint {
    /// The dome: horizon, lower and upper colours weighted by the vertex colour, times `color`.
    Dome { horizon: [f32; 3], lower: [f32; 3], upper: [f32; 3], color: [f32; 4] },
    /// A texture times a colour (alpha included).
    Textured { texture: usize, color: [f32; 4] },
}

#[derive(Default, Clone, Copy, Debug)]
pub struct FrameStats {
    pub draws: u32,
    pub triangles: u64,
    /// See-through parts left out for having no texture ([`see_through_untextured`]).
    pub skipped_untextured: u32,
}

pub struct Renderer {
    pub gl: glow::Context,
    /// Without and with `discard` ([plain, cutout]), then the same for the loaded world's
    /// draws ([`LEAN_VS`]): plain, plain with the decals' pull, cutout with it; then the one
    /// for added light ([`GLOW`]).
    programs: [(glow::Program, Uniforms); 6],
    /// This frame's light: ambient, sun, lamp ([`Self::begin`]).
    lit: [Vec3; 5],
    /// Nothing the lean programs leave out is wanted this frame: no lamp, nothing sunk.
    lamp_on: bool,
    sinking: bool,
    /// false draws everything through the full programs, to compare.
    pub lean: bool,
    /// Index into `programs` of the program in use this frame.
    current: usize,
    /// GL state the last world draws left, so a draw sends only what changed
    /// ([`DrawState`]); cleared whenever another program may have changed it.
    state: DrawState,
    /// Back faces are left out now (GL's own state, kept across programs: whoever draws with
    /// a program of its own has [`Self::draw_both`] called first).
    pub(crate) culling: bool,
    /// This frame's view does not mirror ([`keeps_turn`]).
    straight: bool,
    /// Triangles drawn from their front alone this frame, of `stats.triangles`.
    pub fronts: u64,
    /// The world programs' per-draw uniforms as last sent (uniforms stay with their program).
    sent: [SentUniforms; 6],
    /// false sends every part through the cutout program (the old single shader), to compare.
    pub split_alpha: bool,
    /// See-through parts drawn pulled toward the eye (the shader's u_pull), so a decal on a wall
    /// (a poster, blood, cracks, paper) wins over the wall it lies on; false where the GL has
    /// no glPolygonOffset.
    pub decal_offset: bool,
    sky: (glow::Program, SkyUniforms),
    /// Shared compiled skinning shader programs (plain, cutout) reused by actor rigs/models.
    pub(crate) actor_programs: Option<[(glow::Program, actors::Uniforms); 2]>,
    /// The same with a palette of one bone.
    pub(crate) rigid_programs: Option<[(glow::Program, actors::Uniforms); 2]>,
    /// The first pair without V.A.T.S.'s light on a picked part.
    pub(crate) skin_programs: Option<[(glow::Program, actors::Uniforms); 2]>,
    /// Built for vitaGL (shader prelude, texture path).
    pub(crate) vita: bool,
    pub textures: texture::TextureCache,
    pub stats: FrameStats,
}

/// The program of the parts whose light is added (`Alpha::Add`).
const GLOW: usize = 5;

const ATTR_POS: u32 = 0;
const ATTR_NRM: u32 = 1;
const ATTR_UV: u32 = 2;
const ATTR_COL: u32 = 3;
pub(crate) const ATTR_BONES: u32 = 4;
pub(crate) const ATTR_WEIGHTS: u32 = 5;

impl Renderer {
    /// `gl` must be current. `vita` picks the shader prelude.
    pub fn new(gl: glow::Context, vita: bool) -> Result<Renderer, String> {
        unsafe {
            let prelude = if vita { PRELUDE_VITA } else { PRELUDE_DESKTOP };
            let plain = build_program(&gl, prelude, vita, "", VS)?;
            let cutout = build_program(&gl, prelude, vita, "#define CUTOUT\n", VS)?;
            // A lean one that does not build leaves the full ones to draw everything.
            let mut lean_ok = true;
            let mut lean = |defines: &str| {
                build_program(&gl, prelude, vita, defines, LEAN_VS).or_else(|_| {
                    lean_ok = false;
                    build_program(&gl, prelude, vita, "", VS)
                })
            };
            let (lean, lean_pull, lean_cutout) = (lean("")?, lean("#define PULL\n")?, lean("#define PULL\n#define CUTOUT\n")?);
            let glow = build_program(&gl, prelude, vita, "#define GLOW\n", VS).or_else(|_| build_program(&gl, prelude, vita, "", VS))?;
            let sky = build_sky_program(&gl, prelude, vita)?;
            let mut textures = texture::TextureCache::new(&gl);
            if vita {
                textures.max_levels = 1; // see TextureCache::max_levels
                textures.gxm_direct = true; // full DXT mip chains through gxm_tex
                textures.budget_bytes = 38 * 1024 * 1024;
            }
            Ok(Renderer { gl, programs: [plain, cutout, lean, lean_pull, lean_cutout, glow], lit: [Vec3::ZERO; 5], current: 0, culling: false, straight: true, fronts: 0, state: DrawState::default(), lamp_on: false, sinking: false, lean: lean_ok, sent: [SentUniforms::default(); 6], split_alpha: true, decal_offset: true, sky, actor_programs: None, rigid_programs: None, skin_programs: None, vita, textures, stats: FrameStats::default() })
        }
    }

    /// Uploads one part. Indices go as u16 when the part allows it.
    pub fn upload_part(&mut self, part: &Part, texture: Option<usize>) -> Result<GpuPart, String> {
        let n = part.positions.len();
        let mut bytes = Vec::with_capacity(n * VERTEX_BYTES as usize);
        for i in 0..n {
            for f in part.positions[i] {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in part.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]) {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in part.uvs.get(i).copied().unwrap_or([0.0, 0.0]) {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            bytes.extend_from_slice(&part.colors.get(i).copied().unwrap_or([255; 4]));
        }
        let gl = &self.gl;
        unsafe {
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
            let ibo = gl.create_buffer()?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
            let index_type = if n <= u16::MAX as usize {
                let idx: Vec<u8> = part.indices.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect();
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &idx, glow::STATIC_DRAW);
                glow::UNSIGNED_SHORT
            } else {
                let idx: Vec<u8> = part.indices.iter().flat_map(|&i| i.to_le_bytes()).collect();
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &idx, glow::STATIC_DRAW);
                glow::UNSIGNED_INT
            };
            Ok(GpuPart {
                layout: Layout::Full,
                vbo,
                ibo,
                index_count: part.indices.len() as i32,
                index_type,
                texture,
                alpha: part.alpha.unwrap_or(Alpha::Opaque),
                pull: u8::from(!matches!(part.alpha, None | Some(Alpha::Opaque))),
                both: true,
                beam: None,
                coarse: [(0, 0); 2],
            })
        }
    }

    /// Uploads a cooked batch as it is stored (24-byte vertices, u16 indices).
    pub fn upload_cooked(&mut self, vertices: &[u8], indices: &[u16], texture: Option<usize>, alpha: Alpha) -> Result<GpuPart, String> {
        let gl = &self.gl;
        unsafe {
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, vertices, glow::STATIC_DRAW);
            let ibo = gl.create_buffer()?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
            let idx: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &idx, glow::STATIC_DRAW);
            Ok(GpuPart { layout: Layout::Cooked, vbo, ibo, index_count: indices.len() as i32, index_type: glow::UNSIGNED_SHORT, texture, alpha, pull: u8::from(alpha != Alpha::Opaque), both: true, beam: None, coarse: [(0, 0); 2] })
        }
    }

    /// Uploads an actor batch (36-byte actor vertices, u16 indices).
    pub fn upload_actor(&mut self, vertices: &[u8], indices: &[u16], texture: Option<usize>, alpha: Alpha) -> Result<GpuPart, String> {
        let mut p = self.upload_cooked(vertices, indices, texture, alpha)?;
        p.layout = Layout::Actor;
        Ok(p)
    }

    /// [`Self::upload_actor`] with its cut-down copies (`ActorBatch::coarse`; empty for none).
    pub fn upload_actor_coarse(&mut self, vertices: &[u8], indices: &[u16], coarse: &[Vec<u16>; 2], texture: Option<usize>, alpha: Alpha) -> Result<GpuPart, String> {
        let mut all = Vec::with_capacity(indices.len() + coarse[0].len() + coarse[1].len());
        all.extend_from_slice(indices);
        let mut spans = [(0, 0); 2];
        for (c, span) in coarse.iter().zip(&mut spans) {
            *span = (all.len() as i32, c.len() as i32);
            all.extend_from_slice(c);
        }
        let mut p = self.upload_actor(vertices, &all, texture, alpha)?;
        (p.index_count, p.coarse) = (indices.len() as i32, spans);
        Ok(p)
    }

    /// Back to drawing both sides, for a program of another's.
    pub(crate) fn draw_both(&mut self) {
        // Told even when it should be so already: once a frame, and before what is not ours.
        unsafe { self.gl.disable(glow::CULL_FACE) };
        self.culling = false;
    }

    pub fn begin(&mut self, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4]) {
        self.stats = FrameStats::default();
        self.fronts = 0;
        self.straight = keeps_turn(viewproj);
        self.draw_both();
        self.lamp_on = light.point[3] >= 1.0;
        self.sinking = false;
        let gl = &self.gl;
        unsafe {
            gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            for (program, u) in &self.programs {
                gl.use_program(Some(*program));
                gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
                gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
                gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
                gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
                gl.uniform_3_f32(u.ambient.as_ref(), light.ambient.x, light.ambient.y, light.ambient.z);
                gl.uniform_3_f32(u.fog_col.as_ref(), light.fog_col.x, light.fog_col.y, light.fog_col.z);
                gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
                gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
                gl.uniform_4_f32(u.sink_rect.as_ref(), 0.0, 0.0, 0.0, 0.0);
                gl.uniform_1_f32(u.sink.as_ref(), 0.0);
                gl.uniform_1_i32(u.tex.as_ref(), 0);
                set_grade(gl, &u.grade, &light.grade);
                set_point(gl, &u.point, &u.point_col, light);
            }
            {
                // Added light fades out with distance, not into the fog's colour, which added
                // on top showed far beams as pale sheets; nor is the picture's own lift in it.
                // (Set with the first of them drawn.)
                let g = &light.grade;
                self.lit = [light.ambient, light.sun_col, light.point_col, light.fog_col, Vec3::new(g[9], g[10], g[11])];
                self.sent[GLOW].beam = None;
            }
            {
                let (program, u) = &self.sky;
                gl.use_program(Some(*program));
                gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
                gl.uniform_1_i32(u.tex.as_ref(), 0);
                set_grade(gl, &u.grade, &light.grade);
            }
            gl.use_program(Some(self.programs[0].0));
            self.current = 0;
            self.state = DrawState::default();
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.enable_vertex_attrib_array(ATTR_POS);
            gl.enable_vertex_attrib_array(ATTR_NRM);
            gl.enable_vertex_attrib_array(ATTR_UV);
            gl.enable_vertex_attrib_array(ATTR_COL);
        }
    }

    /// Goes on with the scene [`Self::end`] ended, its light and view as they were, for what
    /// is drawn over it with the world's own programs.
    pub(crate) fn resume(&mut self) {
        self.draw_both();
        self.current = usize::MAX;
        self.state = DrawState::default();
        unsafe { self.gl.enable(glow::DEPTH_TEST) };
    }

    /// Draws one part with a model matrix. `terrain_layer` uses only the vertex alpha.
    pub fn draw(&mut self, part: &GpuPart, model: &Mat4, terrain_layer: bool) {
        self.draw_sub(part, model, terrain_layer, 0, part.index_count.max(0) as u32, false);
    }

    /// Draws `count` indices of a part from index `first` (a merged batch's run of pieces).
    pub fn draw_range(&mut self, part: &GpuPart, model: &Mat4, terrain_layer: bool, first: u32, count: u32) {
        self.draw_sub(part, model, terrain_layer, first, count, false);
    }

    /// Draws a solid part that has no texture on purpose (the middle distance's cut-down
    /// meshes, coloured by their vertices), which [`Self::draw`] leaves out as an effect.
    pub fn draw_untextured(&mut self, part: &GpuPart, model: &Mat4) {
        self.draw_sub(part, model, false, 0, part.index_count.max(0) as u32, true);
    }

    /// [`Self::draw_untextured`] of `count` indices from index `first`.
    pub fn draw_untextured_range(&mut self, part: &GpuPart, model: &Mat4, first: u32, count: u32) {
        self.draw_sub(part, model, false, first, count, true);
    }

    fn draw_sub(&mut self, part: &GpuPart, model: &Mat4, terrain_layer: bool, first: u32, count: u32, untextured_ok: bool) {
        let total = part.index_count.max(0) as u32;
        let count = count.min(total.saturating_sub(first));
        if count == 0 {
            return;
        }
        if see_through_untextured(part.alpha, part.texture.is_some()) || (!terrain_layer && !untextured_ok && untextured_solid(part.alpha, part.texture.is_some())) {
            self.stats.skipped_untextured += 1;
            return;
        }
        let (alpha_ref, blend) = match part.alpha {
            Alpha::Opaque => (-1.0, false),
            Alpha::Test(t) => (t as f32 / 255.0, false),
            Alpha::Blend | Alpha::Add => (0.004, true),
        };
        let additive = part.alpha == Alpha::Add;
        let cutout = !self.split_alpha || matches!(part.alpha, Alpha::Test(_));
        let pull = if self.decal_offset && !terrain_layer { part.pull as f32 * DECAL_PULL } else { 0.0 };
        let glows = additive || part.beam.is_some();
        let place = if self.lean && !glows && !self.lamp_on && !self.sinking && part.layout == Layout::Cooked { place_of(model) } else { None };
        let wanted = match (place.is_some(), cutout) {
            _ if glows => GLOW,
            (false, false) => 0,
            (false, true) => 1,
            (true, false) if pull == 0.0 => 2,
            (true, false) => 3,
            (true, true) => 4,
        };
        let gl = &self.gl;
        // Only what changed since the last world draw is sent: a cell's batches share its
        // matrix, most share a blend state, many a texture (a frame sent ~500 draws' worth of
        // matrices, settings and vertex layouts each time; the main thread spent 13-15 ms in
        // the draw, 2026-12-12).
        unsafe {
            if wanted != self.current {
                if self.current >= self.programs.len() {
                    // Another program drew since: its blend, texture and buffers are unknown.
                    self.state = DrawState::default();
                }
                gl.use_program(Some(self.programs[wanted].0));
                self.current = wanted;
            }
            let u = &self.programs[wanted].1;
            let sent = &mut self.sent[wanted];
            if let Some(p) = place {
                if sent.place != Some(p) {
                    gl.uniform_4_f32(u.place.as_ref(), p[0], p[1], p[2], p[3]);
                    sent.place = Some(p);
                }
            } else {
                let m = model.to_cols_array();
                if sent.model != Some(m) {
                    gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &m);
                    sent.model = Some(m);
                }
            }
            if sent.alpha_ref != Some(alpha_ref) {
                gl.uniform_1_f32(u.alpha_ref.as_ref(), alpha_ref);
                sent.alpha_ref = Some(alpha_ref);
            }
            if glows && sent.beam != Some((part.beam, additive)) {
                let [a, s, p, f, o] = self.lit;
                let [a, s, p] = if part.beam.is_some() { [Vec3::ONE, Vec3::ZERO, Vec3::ZERO] } else { [a, s, p] };
                let [f, o] = if additive { [Vec3::ZERO; 2] } else { [f, o] };
                gl.uniform_3_f32(u.fog_col.as_ref(), f.x, f.y, f.z);
                gl.uniform_3_f32(u.grade[3].as_ref(), o.x, o.y, o.z);
                gl.uniform_3_f32(u.ambient.as_ref(), a.x, a.y, a.z);
                gl.uniform_3_f32(u.sun_col.as_ref(), s.x, s.y, s.z);
                gl.uniform_3_f32(u.point_col.as_ref(), p.x, p.y, p.z);
                let k = part.beam.unwrap_or(effects::NO_FALL);
                gl.uniform_4_f32(u.fall.as_ref(), k[0], k[1], k[2], k[3]);
                sent.beam = Some((part.beam, additive));
            }
            let tex_alpha = if terrain_layer { 0.0 } else { 1.0 };
            if sent.tex_alpha != Some(tex_alpha) {
                gl.uniform_1_f32(u.tex_alpha.as_ref(), tex_alpha);
                sent.tex_alpha = Some(tex_alpha);
            }
            let blend_state = (blend, blend && additive);
            if self.state.blend != Some(blend_state) {
                if blend {
                    gl.enable(glow::BLEND);
                    gl.blend_func(glow::SRC_ALPHA, if additive { glow::ONE } else { glow::ONE_MINUS_SRC_ALPHA });
                    gl.depth_mask(false);
                } else {
                    gl.disable(glow::BLEND);
                    gl.depth_mask(true);
                }
                self.state.blend = Some(blend_state);
            }
            // Decals lie in the plane of the wall or floor under them and flickered with it
            // as the camera moved (both at one depth, 2026-12-12). The original's decals are
            // see-through (cut out or blended, NiAlphaProperty) and its renderer biases them
            // [design: every see-through part is pulled toward the eye by DECAL_PULL of its
            // distance, in the vertex shader; the cooked parts keep no decal flag of their own,
            // so a poster is told by its texture's name (`sheet_pull`)].
            // glPolygonOffset was tried first and did not stop it on the Vita (road cracks in
            // the Capital Wasteland, video 2026-12-12): vitaGL hands it to GXM's depth bias,
            // whose units are not GL's.
            if sent.pull != Some(pull) {
                gl.uniform_1_f32(u.pull.as_ref(), pull);
                sent.pull = Some(pull);
            }
            let front = !part.both && self.straight && (place.is_some() || model.determinant() > 0.0);
            if self.culling != front {
                match front {
                    true => gl.enable(glow::CULL_FACE),
                    false => gl.disable(glow::CULL_FACE),
                }
                self.culling = front;
            }
            if front {
                self.fronts += (count / 3) as u64;
            }
            let tex = part.texture.map_or(self.textures.white(), |i| self.textures.get(i));
            if self.state.texture != Some(tex) {
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                self.state.texture = Some(tex);
            }
            if self.state.vertices != Some((part.vbo, part.layout)) {
                bind_part(gl, part);
                self.state.vertices = Some((part.vbo, part.layout));
                self.state.indices = Some(part.ibo);
            } else if self.state.indices != Some(part.ibo) {
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(part.ibo));
                self.state.indices = Some(part.ibo);
            }
            let width = if part.index_type == glow::UNSIGNED_SHORT { 2 } else { 4 };
            gl.draw_elements(glow::TRIANGLES, count as i32, part.index_type, (first * width) as i32);
        }
        self.stats.draws += 1;
        self.stats.triangles += (count / 3) as u64;
    }

    /// Draws one sky part on the far plane (depth tested, no depth writes, blended) with its
    /// model matrix, usually the camera's position and a scale. Call after the opaque world,
    /// so the GPU shades only the sky that shows.
    /// Makes the next `draw` switch back to the world programs (after a module used its own).
    pub(crate) fn release_program(&mut self) {
        self.draw_both();
        self.current = usize::MAX;
        self.state = DrawState::default();
    }

    pub fn draw_sky(&mut self, part: &GpuPart, model: &Mat4, paint: SkyPaint) {
        if self.culling {
            self.draw_both();
        }
        let gl = &self.gl;
        let (program, u) = &self.sky;
        unsafe {
            gl.use_program(Some(*program));
            self.current = usize::MAX;
            self.state = DrawState::default();
            gl.depth_mask(false);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &model.to_cols_array());
            let tex = match paint {
                SkyPaint::Dome { horizon, lower, upper, color } => {
                    gl.uniform_1_f32(u.textured.as_ref(), 0.0);
                    gl.uniform_3_f32(u.horizon.as_ref(), horizon[0], horizon[1], horizon[2]);
                    gl.uniform_3_f32(u.lower.as_ref(), lower[0], lower[1], lower[2]);
                    gl.uniform_3_f32(u.upper.as_ref(), upper[0], upper[1], upper[2]);
                    gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], color[3]);
                    self.textures.white()
                }
                SkyPaint::Textured { texture, color } => {
                    gl.uniform_1_f32(u.textured.as_ref(), 1.0);
                    gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], color[3]);
                    self.textures.get(texture)
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            bind_part(gl, part);
            gl.draw_elements(glow::TRIANGLES, part.index_count, part.index_type, 0);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        self.stats.draws += 1;
        self.stats.triangles += (part.index_count / 3) as u64;
    }

    /// Lowers every vertex inside `rect` (min x, min y, max x, max y, world units) by `amount`
    /// for the draws that follow; amount 0 turns it off.
    pub fn set_sink(&mut self, rect: [f32; 4], amount: f32) {
        self.sinking = amount != 0.0;
        let gl = &self.gl;
        unsafe {
            for (program, u) in &self.programs {
                gl.use_program(Some(*program));
                gl.uniform_4_f32(u.sink_rect.as_ref(), rect[0], rect[1], rect[2], rect[3]);
                gl.uniform_1_f32(u.sink.as_ref(), amount);
            }
            if let Some((program, _)) = self.programs.get(self.current) {
                gl.use_program(Some(*program));
            }
        }
    }

    /// Frees a part's buffers (vitaGL releases them once the GPU is done with them).
    /// Rewrites a part's vertices from the start (the same layout and count or fewer):
    /// a speaking face's moved vertices.
    pub fn update_vertices(&mut self, part: &GpuPart, bytes: &[u8]) {
        unsafe {
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(part.vbo));
            self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        }
    }

    pub fn delete_part(&mut self, part: GpuPart) {
        unsafe {
            self.gl.delete_buffer(part.vbo);
            self.gl.delete_buffer(part.ibo);
        }
    }

    /// Draws over the frame with its own depth (the Pip-Boy): the depth cleared, the 3D
    /// state set as [`Renderer::begin`] sets it, the colour kept.
    pub fn begin_overlay(&mut self) {
        self.draw_both();
        let gl = &self.gl;
        unsafe {
            gl.depth_mask(true);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::BLEND);
            gl.enable_vertex_attrib_array(ATTR_POS);
            gl.enable_vertex_attrib_array(ATTR_NRM);
            gl.enable_vertex_attrib_array(ATTR_UV);
            gl.enable_vertex_attrib_array(ATTR_COL);
        }
    }

    pub fn end(&mut self) {
        self.draw_both();
        unsafe {
            self.gl.depth_mask(true);
            self.gl.disable(glow::BLEND);
        }
    }
}

/// A texture drawn into (the Pip-Boy's screen): a framebuffer with one colour texture.
pub struct RenderTarget {
    fbo: glow::Framebuffer,
    pub texture: glow::Texture,
    pub width: i32,
    pub height: i32,
    prev: (Option<glow::Framebuffer>, [i32; 4]),
    /// A depth buffer, for drawing the world into it (the Pip-Boy's local map).
    depth: Option<glow::Renderbuffer>,
}

impl RenderTarget {
    pub fn new(gl: &glow::Context, width: i32, height: i32) -> Result<RenderTarget, String> {
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA as i32, width, height, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            let prev = Self::current(gl);
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev.0);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("render target {width}x{height} incomplete ({status:#x})"));
            }
            Ok(RenderTarget { fbo, texture, width, height, prev, depth: None })
        }
    }

    /// Draws into `texture` (`width` × `height`, already made: a pinned slot of the texture
    /// cache), with a 16-bit depth buffer of its own, for drawing the world (the Pip-Boy's
    /// local map, seen from above).
    pub fn on_texture_with_depth(gl: &glow::Context, texture: glow::Texture, width: i32, height: i32) -> Result<RenderTarget, String> {
        unsafe {
            let prev = Self::current(gl);
            let depth = gl.create_renderbuffer()?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::DEPTH_COMPONENT16, width, height);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev.0);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_renderbuffer(depth);
                return Err(format!("render target {width}x{height} with depth incomplete ({status:#x})"));
            }
            Ok(RenderTarget { fbo, texture, width, height, prev, depth: Some(depth) })
        }
    }

    /// Whether it has a depth buffer.
    pub fn has_depth(&self) -> bool {
        self.depth.is_some()
    }

    unsafe fn current(gl: &glow::Context) -> (Option<glow::Framebuffer>, [i32; 4]) {
        let id = gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32;
        let mut vp = [0i32; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut vp);
        (std::num::NonZeroU32::new(id).map(glow::NativeFramebuffer), vp)
    }

    /// Draws go into the texture from here (cleared to `clear`), the viewport set to its
    /// `region` (x, y, width, height in texels).
    pub fn begin(&mut self, gl: &glow::Context, clear: [f32; 4], region: [i32; 4]) {
        unsafe {
            self.prev = Self::current(gl);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.width, self.height);
            gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.viewport(region[0], region[1], region[2], region[3]);
        }
    }

    /// Back to the framebuffer and viewport drawn to before `begin`.
    pub fn end(&mut self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.prev.0);
            let v = self.prev.1;
            gl.viewport(v[0], v[1], v[2], v[3]);
        }
    }
}

/// Binds a part's buffers and its vertex layout to the four attributes.
pub(crate) unsafe fn bind_part(gl: &glow::Context, part: &GpuPart) {
    gl.enable_vertex_attrib_array(ATTR_POS);
    gl.enable_vertex_attrib_array(ATTR_NRM);
    gl.enable_vertex_attrib_array(ATTR_UV);
    gl.enable_vertex_attrib_array(ATTR_COL);
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(part.vbo));
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(part.ibo));
    match part.layout {
        Layout::Full => {
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::FLOAT, false, VERTEX_BYTES, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::FLOAT, false, VERTEX_BYTES, 12);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, VERTEX_BYTES, 24);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, VERTEX_BYTES, 32);
        }
        Layout::Cooked => {
            let stride = nvv_cooked::VERTEX_BYTES as i32;
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::SHORT, false, stride, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::BYTE, true, stride, 8);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, stride, 12);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, stride, 20);
        }
        Layout::Actor => {
            let stride = nvv_cooked::actors::VERTEX_BYTES as i32;
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::FLOAT, false, stride, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::BYTE, true, stride, 12);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, stride, 16);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, stride, 24);
            gl.vertex_attrib_pointer_f32(ATTR_BONES, 4, glow::UNSIGNED_BYTE, false, stride, 28);
            gl.vertex_attrib_pointer_f32(ATTR_WEIGHTS, 4, glow::UNSIGNED_BYTE, true, stride, 32);
        }
    }
}

/// Sets the four grade uniforms (rows of the 3×3, then the offset).
pub(crate) unsafe fn set_grade(gl: &glow::Context, u: &[Option<glow::UniformLocation>; 4], g: &[f32; 12]) {
    for (i, loc) in u.iter().enumerate() {
        gl.uniform_3_f32(loc.as_ref(), g[i * 3], g[i * 3 + 1], g[i * 3 + 2]);
    }
}

/// Compiles both stages with `defines` after the prelude and links them.
pub(crate) unsafe fn compile(gl: &glow::Context, program: glow::Program, prelude: &str, vita: bool, defines: &str, vs: &str, fs: &str) -> Result<(), String> {
    let compile_stage = |kind: u32, src: &str| -> Result<glow::Shader, String> {
        let s = gl.create_shader(kind)?;
        let fs_precision = if vita && kind == glow::FRAGMENT_SHADER { "precision mediump float;\n" } else { "" };
        gl.shader_source(s, &format!("{prelude}{defines}{fs_precision}{src}"));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            let log = gl.get_shader_info_log(s);
            gl.delete_shader(s);
            return Err(format!("shader: {log}"));
        }
        Ok(s)
    };
    let vs_s = compile_stage(glow::VERTEX_SHADER, vs)?;
    let fs_s = match compile_stage(glow::FRAGMENT_SHADER, fs) {
        Ok(s) => s,
        Err(e) => {
            gl.delete_shader(vs_s);
            return Err(e);
        }
    };
    gl.attach_shader(program, vs_s);
    gl.attach_shader(program, fs_s);
    gl.bind_attrib_location(program, ATTR_POS, "a_pos");
    gl.bind_attrib_location(program, ATTR_NRM, "a_nrm");
    gl.bind_attrib_location(program, ATTR_UV, "a_uv");
    gl.bind_attrib_location(program, ATTR_COL, "a_col");
    gl.bind_attrib_location(program, ATTR_BONES, "a_bones");
    gl.bind_attrib_location(program, ATTR_WEIGHTS, "a_weights");
    gl.link_program(program);
    // Mark shaders for deletion WITHOUT calling `glDetachShader`: in vitaGL the compiled
    // `SceGxmProgram` lives inside the shader struct and is freed immediately if
    // `attached_prog_cnt` drops to 0. Leaving them attached keeps them alive for `program`
    // and frees both shaders automatically when `glDeleteProgram(program)` is called.
    gl.delete_shader(vs_s);
    gl.delete_shader(fs_s);
    if !gl.get_program_link_status(program) {
        return Err(format!("link: {}", gl.get_program_info_log(program)));
    }
    Ok(())
}

unsafe fn grade_locations(gl: &glow::Context, program: glow::Program) -> [Option<glow::UniformLocation>; 4] {
    ["u_grade_r", "u_grade_g", "u_grade_b", "u_grade_off"].map(|n| gl.get_uniform_location(program, n))
}

/// The world shader with `defines` after the prelude, and its uniforms.
unsafe fn build_program(gl: &glow::Context, prelude: &str, vita: bool, defines: &str, vs: &str) -> Result<(glow::Program, Uniforms), String> {
    let program = gl.create_program()?;
    if let Err(e) = compile(gl, program, prelude, vita, defines, vs, FS) {
        gl.delete_program(program);
        return Err(e);
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    let u = Uniforms {
        viewproj: loc("u_viewproj"),
        model: loc("u_model"),
        place: loc("u_place"),
        camera: loc("u_camera"),
        sun_dir: loc("u_sun_dir"),
        fog_near: loc("u_fog_near"),
        fog_far: loc("u_fog_far"),
        sink_rect: loc("u_sink_rect"),
        sink: loc("u_sink"),
        tex: loc("u_tex"),
        alpha_ref: loc("u_alpha_ref"),
        tex_alpha: loc("u_tex_alpha"),
        ambient: loc("u_ambient"),
        sun_col: loc("u_sun_col"),
        fog_col: loc("u_fog_col"),
        grade: grade_locations(gl, program),
        point: loc("u_point"),
        point_col: loc("u_point_col"),
        pull: loc("u_pull"),
        fall: loc("u_fall"),
    };
    Ok((program, u))
}

/// The sky shader and its uniforms.
unsafe fn build_sky_program(gl: &glow::Context, prelude: &str, vita: bool) -> Result<(glow::Program, SkyUniforms), String> {
    let program = gl.create_program()?;
    if let Err(e) = compile(gl, program, prelude, vita, "", SKY_VS, SKY_FS) {
        gl.delete_program(program);
        return Err(e);
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    let u = SkyUniforms {
        viewproj: loc("u_viewproj"),
        model: loc("u_model"),
        tex: loc("u_tex"),
        textured: loc("u_textured"),
        horizon: loc("u_horizon"),
        lower: loc("u_lower"),
        upper: loc("u_upper"),
        color: loc("u_color"),
        grade: grade_locations(gl, program),
    };
    Ok((program, u))
}

/// World matrix of a placed reference: translation, rotation `Rx(−x)·Ry(−y)·Rz(−z)`, uniform scale.
pub fn placement_matrix(p: &nvv_esm::typed::Placement) -> Mat4 {
    let r = p.rotation();
    let s = p.scale;
    Mat4::from_cols_array(&[
        r[0][0] * s, r[1][0] * s, r[2][0] * s, 0.0,
        r[0][1] * s, r[1][1] * s, r[2][1] * s, 0.0,
        r[0][2] * s, r[1][2] * s, r[2][2] * s, 0.0,
        p.pos[0], p.pos[1], p.pos[2], 1.0,
    ])
}

/// A see-through part (blended, additive or cut out) with no texture to draw: an effect the
/// original makes with a shader of its own (WaterShaderProperty puddles, a
/// BSShaderNoLightingProperty fog with no file and its falloff, a refraction blob, a
/// texture missing from the pack), drawn white here (`TextureCache::white`) it showed as a
/// white sheet: gas, puddles, Tranquility Lane's glows, Mister Gutsy's thrusters
/// (2026-12-12). Not drawn; an opaque part without a texture still is (white).
pub fn see_through_untextured(alpha: Alpha, textured: bool) -> bool {
    !textured && !matches!(alpha, Alpha::Opaque)
}

/// A solid part with no texture: an effect whose look the original gives it with a shader
/// of its own and no NiAlphaProperty, a white sheet here: a flat white shape on the ground
/// by a cart, a Mister Gutsy's jet (photos 2026-12-12). Not drawn, in the world or on an
/// actor [design: the cooked part keeps no shader kind, so a puddle (WaterShaderProperty)
/// goes too, until the cooker records it]. Terrain layers are left alone (their colour is
/// their vertex alpha's).
pub fn untextured_solid(alpha: Alpha, textured: bool) -> bool {
    !textured && matches!(alpha, Alpha::Opaque)
}

/// How far a see-through part (a decal) is pulled toward the eye, as a share of its distance:
/// at least 2 units ([`DECAL_PULL_MIN`]), 3 at 1,000, 18 at 6,000 (0.2% and no least still
/// left cracks and paper flickering, 2026-12-13). The depth buffer tells apart about 0.2 units at
/// 6,000 (24 bits, near plane 10), so this is many steps at every distance, and small enough
/// that a decal does not show through a thing standing in front of its wall.
pub const DECAL_PULL: f32 = 0.003;
/// The least a decal is pulled, in units (in the vertex shaders as the distance it is
/// [`DECAL_PULL`]'s share of, 666.7).
pub const DECAL_PULL_MIN: f32 = 2.0;

/// The pull of a part whose texture is `name` ([`GpuPart::pull`]). A poster, a sheet of
/// paper or a painted slogan lies flat on its wall, and the game's files mark many of them
/// solid (the Enclave's posters, the metro map: 22 of the 31 posters looked at), which left
/// them at their wall's very depth, flickering; others lie on a wall that is itself cut out
/// (Megaton's shacks) and was pulled just as far. So they are pulled by name, and twice as
/// far as a see-through wall. Not those inside a light box, behind its frame ("...lb").
pub fn sheet_pull(name: &str, alpha: Alpha) -> u8 {
    const SHEETS: [&str; 11] = ["poster", "paper", "metromap", "citadelmap", "navsign", "ringme", "vpictures", "raidergraf", "graffiti", "grafetti", "decal"];
    let own = u8::from(alpha != Alpha::Opaque);
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name).to_ascii_lowercase();
    let stem = file.strip_suffix(".dds").unwrap_or(&file);
    if stem.contains("wallpaper") || stem.ends_with("lb") {
        own
    } else if SHEETS.iter().any(|w| stem.contains(w)) {
        2
    } else if stem.contains("litter") {
        1
    } else {
        own
    }
}

/// `m` as a place and one scale (x, y, z, scale); None when it does more than move and
/// scale evenly.
fn place_of(m: &Mat4) -> Option<[f32; 4]> {
    let s = m.x_axis.x;
    let plain = m.x_axis == glam::Vec4::new(s, 0.0, 0.0, 0.0) && m.y_axis == glam::Vec4::new(0.0, s, 0.0, 0.0) && m.z_axis == glam::Vec4::new(0.0, 0.0, s, 0.0) && m.w_axis.w == 1.0;
    (plain && s > 0.0).then_some([m.w_axis.x, m.w_axis.y, m.w_axis.z, s])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posters_and_papers_are_pulled_whatever_their_files_say() {
        let t = Alpha::Test(128);
        for (name, alpha, pull) in [
            ("textures\\clutter\\signs\\enclavepostervert01.dds", Alpha::Opaque, 2),
            ("textures\\architecture\\urban\\metromap.dds", Alpha::Opaque, 2),
            ("textures\\architecture\\urban\\urbanposters03.dds", t, 2),
            // In a light box, behind its frame.
            ("textures\\architecture\\urban\\urbanposters03lb.dds", Alpha::Opaque, 0),
            // Walls: solid, and cut out.
            ("textures\\interior\\wallpaper_peeling04.dds", Alpha::Opaque, 0),
            ("textures\\architecture\\megaton\\metalscrapshingles04.dds", t, 1),
            ("textures\\architecture\\megaton\\metalscrapshingles06.dds", Alpha::Opaque, 0),
            ("textures\\landscape\\groundlitterheavy01.dds", Alpha::Opaque, 1),
        ] {
            assert_eq!(sheet_pull(name, alpha), pull, "{name}");
        }
    }

    #[test]
    fn only_a_matrix_that_moves_and_scales_is_a_place() {
        let m = Mat4::from_translation(Vec3::new(4096.0, -8192.0, 12.0)) * Mat4::from_scale(Vec3::splat(0.5));
        assert_eq!(place_of(&m), Some([4096.0, -8192.0, 12.0, 0.5]));
        assert_eq!(place_of(&(m * Mat4::from_rotation_z(0.3))), None);
        assert_eq!(place_of(&Mat4::from_scale(Vec3::new(1.0, 1.0, 2.0))), None);
    }
}
