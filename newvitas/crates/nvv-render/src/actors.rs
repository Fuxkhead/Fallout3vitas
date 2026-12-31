//! Placed actors (`cooked/actors`): their models skinned on the GPU with up to 64 palette bones
//! and four influences per vertex, posed by their idle clip sampled on the CPU (rotations
//! slerped and translations blended between the cooked frames, then composed down the
//! skeleton). Lit, fogged and graded like the world (the world's fragment shader).

use crate::{GpuPart, Lighting, Renderer, ATTR_BONES, ATTR_WEIGHTS};
use glam::{Affine3A, Mat4, Quat, Vec3, Vec4};
use crate::rigmoves::{RigMoves, Turning};
use nvv_cooked::actors::{self as fmt, AnimFile, ModelFile, Placed, Pose, SkeletonFile};
use nvv_cooked::interiors::Place;
use nvv_mesh::Alpha;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

/// Model files read at once on the workers, at most.
const MAX_MODEL_READS: usize = 2;
/// Main-thread time per frame for uploading read models.
const UPLOAD_BUDGET_MS: f32 = 4.0;

/// A model read and parsed on a worker, with the texture files it names that were not
/// uploaded yet.
type ModelLoad = (String, Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>);

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
uniform highp vec3 u_camera;
uniform mediump vec3 u_sun_dir;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
#ifdef ONE_BONE
uniform highp vec4 u_pal[3];
#else
uniform highp vec4 u_pal[192];
#endif
uniform highp vec4 u_hl;
uniform lowp vec4 u_skin_tint;
uniform lowp vec4 u_hlcol;
uniform lowp float u_opacity;
uniform highp vec4 u_point;
attribute highp vec3 a_pos;
attribute mediump vec3 a_nrm;
attribute highp vec2 a_uv;
attribute lowp vec4 a_col;
#ifdef ONE_BONE
uniform highp float u_pull;
#else
attribute mediump vec4 a_bones;
attribute mediump vec4 a_weights;
#endif
varying highp vec2 v_uv;
varying lowp vec4 v_col;
varying mediump float v_light;
varying mediump float v_point;
varying mediump float v_fog;
#ifdef PICKED
mediump float hl_at(highp float b) {
    highp float g = floor(b * 0.0625);
    highp float m = g < 1.5 ? (g < 0.5 ? u_hl.x : u_hl.y) : (g < 2.5 ? u_hl.z : u_hl.w);
    highp float bit = b - g * 16.0;
    m *= (bit >= 8.0) ? 0.00390625 : 1.0;
    bit -= (bit >= 8.0) ? 8.0 : 0.0;
    m *= (bit >= 4.0) ? 0.0625 : 1.0;
    bit -= (bit >= 4.0) ? 4.0 : 0.0;
    m *= (bit >= 2.0) ? 0.25 : 1.0;
    bit -= (bit >= 2.0) ? 2.0 : 0.0;
    m *= (bit >= 1.0) ? 0.5 : 1.0;
    highp float q = floor(m);
    return q - 2.0 * floor(q * 0.5);
}
#endif
void main() {
    highp vec4 p = vec4(a_pos, 1.0);
#ifdef ONE_BONE
    highp vec3 sp = vec3(dot(u_pal[0], p), dot(u_pal[1], p), dot(u_pal[2], p));
    mediump vec3 sn = vec3(dot(u_pal[0].xyz, a_nrm), dot(u_pal[1].xyz, a_nrm), dot(u_pal[2].xyz, a_nrm));
#else
    int i0 = int(a_bones.x) * 3;
    int i1 = int(a_bones.y) * 3;
    int i2 = int(a_bones.z) * 3;
    int i3 = int(a_bones.w) * 3;
    highp vec3 sp = a_weights.x * vec3(dot(u_pal[i0], p), dot(u_pal[i0 + 1], p), dot(u_pal[i0 + 2], p))
                  + a_weights.y * vec3(dot(u_pal[i1], p), dot(u_pal[i1 + 1], p), dot(u_pal[i1 + 2], p))
                  + a_weights.z * vec3(dot(u_pal[i2], p), dot(u_pal[i2 + 1], p), dot(u_pal[i2 + 2], p))
                  + a_weights.w * vec3(dot(u_pal[i3], p), dot(u_pal[i3 + 1], p), dot(u_pal[i3 + 2], p));
    mediump vec3 sn = a_weights.x * vec3(dot(u_pal[i0].xyz, a_nrm), dot(u_pal[i0 + 1].xyz, a_nrm), dot(u_pal[i0 + 2].xyz, a_nrm))
                    + a_weights.y * vec3(dot(u_pal[i1].xyz, a_nrm), dot(u_pal[i1 + 1].xyz, a_nrm), dot(u_pal[i1 + 2].xyz, a_nrm))
                    + a_weights.z * vec3(dot(u_pal[i2].xyz, a_nrm), dot(u_pal[i2 + 1].xyz, a_nrm), dot(u_pal[i2 + 2].xyz, a_nrm))
                    + a_weights.w * vec3(dot(u_pal[i3].xyz, a_nrm), dot(u_pal[i3 + 1].xyz, a_nrm), dot(u_pal[i3 + 2].xyz, a_nrm));
#endif
    highp vec4 wp = u_model * vec4(sp, 1.0);
    mediump vec3 n = normalize((u_model * vec4(sn, 0.0)).xyz);
#ifdef ONE_BONE
    // A sheet of paper lying about, pulled toward the eye as the world's decals are.
    highp vec3 rel = wp.xyz - u_camera;
    highp float dist = max(length(rel), 1.0);
    highp float slant = max(abs(dot(n, rel)) / dist, 0.5);
    highp float pulled = min(u_pull * max(dist, 666.7) / slant, dist * 0.5);
    gl_Position = u_viewproj * vec4(u_camera + rel * (1.0 - pulled / dist), 1.0);
#else
    gl_Position = u_viewproj * wp;
#endif
    v_light = max(dot(n, u_sun_dir), 0.0);
    highp vec3 pd = u_point.xyz - wp.xyz;
    highp float pl = length(pd);
    v_point = (0.5 + 0.5 * dot(n, pd / max(pl, 1.0))) * clamp(1.0 - pl / max(u_point.w, 1.0), 0.0, 1.0) * step(1.0, u_point.w);
    v_uv = a_uv;
    // V.A.T.S.: the picked part (the vertices carried mostly by its bones, u_hl per palette
    // slot) filled in the HUD's colour u_hlcol; the rest of the body as it is (the original
    // neither tints nor darkens the target). All in this shader, folded into the vertex
    // colour: a varying of its own for it, read by the shared fragment shader, stretched
    // the lit part's models on the Vita (vitaGL, device 2026-12-01).
    lowp vec3 skin = mix(a_col.rgb, u_skin_tint.rgb, u_skin_tint.a);
#ifdef PICKED
    mediump float h = u_hlcol.a > 0.0
        ? dot(a_weights, vec4(hl_at(a_bones.x), hl_at(a_bones.y), hl_at(a_bones.z), hl_at(a_bones.w)))
        : 0.0;
    // A Fresnel rim (the edges turned from the eye glow): the picked part filled and its
    // rim brighter, the rest of the target only a faint rim so its outline reads in the
    // dark (u_hlcol.a: the pulse; 0 for every other actor).
    mediump float rim = pow(1.0 - max(dot(n, normalize(u_camera - wp.xyz)), 0.0), 2.2);
    mediump float sel = step(0.5, h) * u_hlcol.a;
    mediump float edge = step(0.001, u_hlcol.a) * (1.0 - step(0.5, h)) * 0.4 * rim;
    lowp vec3 lit = u_hlcol.rgb * (1.5 + 0.9 * rim);
    v_col = vec4(mix(skin, lit, clamp(sel * (0.65 + 0.35 * rim) + edge, 0.0, 1.0)), a_col.a * u_opacity);
#else
    v_col = vec4(skin, a_col.a * u_opacity);
#endif
    v_fog = clamp((length(wp.xyz - u_camera) - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
}
"#;

/// A thing thinner than this lies on another like a sheet of paper (units; the game's
/// loose posters and signs are up to 2.4 thick).
const SHEET: f32 = 3.0;
/// How such a thing is drawn.
fn sheet_look(m: &ModelRt) -> SkinLook {
    // Two steps: many lie on tables and shelves that are cut out, drawn a step nearer.
    SkinLook { pull: if m.thin { 2 } else { 0 }, ..SkinLook::default() }
}

/// Actors are drawn within this distance of the camera.
pub const ACTOR_DISTANCE: f32 = 6000.0;

#[derive(Clone, Copy)]
pub(crate) struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    pal: Option<glow::UniformLocation>,
    hl: Option<glow::UniformLocation>,
    hlcol: Option<glow::UniformLocation>,
    skin_tint: Option<glow::UniformLocation>,
    pull: Option<glow::UniformLocation>,
    opacity: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha_ref: Option<glow::UniformLocation>,
    tex_alpha: Option<glow::UniformLocation>,
    ambient: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
    point: Option<glow::UniformLocation>,
    point_col: Option<glow::UniformLocation>,
}

#[derive(Clone)]
struct SkelRt {
    parents: Vec<Option<usize>>,
    bind_local: Vec<Affine3A>,
    orig_bind_local: Vec<Affine3A>,
    inv_bind_world: Vec<Affine3A>,
    /// The node a held weapon hangs from (`Weapon`, else the right hand).
    weapon_bone: Option<usize>,
    names: Vec<String>,
    /// The upper body: `Bip01 Spine` and the bones under it (a clip laid over another
    /// moves only these: aiming over walking).
    upper: Vec<bool>,
    /// The accumulation root (`Bip01`): the bone a walk or run clip moves forward. The game
    /// takes that travel out of the clip and moves the actor itself; drawn with it, actors
    /// slid forward through each cycle and snapped back at its end (2026-11-28).
    accum: Option<usize>,
}

struct ModelRt {
    palette: Vec<usize>,
    batches: Vec<GpuPart>,
    /// Unique texture slots retained by this model (non-empty for streamed world models).
    tex_ids: Vec<usize>,
    /// True for runtime-synthesized models (`add_model`: decals, custom faces, gore pieces),
    /// which are never dropped by `trim_away`.
    custom: bool,
    /// Per batch: the cooked model's batch it came from (they are drawn in another order).
    file_index: Vec<usize>,
    /// Per batch: drawn with no light on it (cooked alpha bit 0x10, a Securitron's face).
    unlit: Vec<bool>,
    /// Per batch: a worn model's skin (cooked bits 0x20 body, 0x40 hands): 0 none, 1 body,
    /// 2 hands.
    skin: Vec<u8>,
    /// The colour its skin of each kind (body, hands) was cooked in: a person's bare body and
    /// hands have their skin tone in their vertices.
    tones: [Option<[f32; 3]>; 2],
    center: Vec3,
    radius: f32,
    /// As flat as a sheet of paper or a poster ([`SHEET`]).
    thin: bool,
    body_size: (f32, f32),
    /// Its blended batches add their light (a muzzle flash; cooked alpha 3).
    additive: bool,
    /// Every cooked batch's texture and alpha (the dismemberment caps, not uploaded, too).
    file_batches: Vec<(Option<usize>, Alpha)>,
}

/// An actor's own copies of some batches of a model, drawn instead of the shared ones: its
/// body without the parts that are gone, the caps of the parts that are (`cut_begin`).
#[derive(Default)]
pub struct CutSet {
    /// Cooked batches replaced (or, past the model's uploaded ones, a cap added).
    parts: Vec<(usize, GpuPart)>,
    /// Cooked batches not drawn at all.
    hide: Vec<usize>,
}

/// An actor's skeleton and pose as it is drawn now, for what is cut from it.
pub struct SkinPose {
    pub names: Vec<String>,
    pub parents: Vec<Option<usize>>,
    /// Each bone's matrix in the world.
    pub bone_world: Vec<Mat4>,
    /// Each bone's skinning matrix in the world (the bone's x the inverse of its bind).
    pub skin: Vec<Mat4>,
}

/// What a creature's clip calls for as it plays (`sound/creature_calls.txt`): its length, and
/// at which moments, a type of the creature's sounds or a sound.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipCalls {
    pub len: f32,
    pub at: Vec<(f32, u32)>,
}

impl ClipCalls {
    /// What was passed as the clip went from `from` (None: from its start) to `to`, times
    /// that go on past its length as it goes round.
    fn passed(&self, from: Option<f32>, to: f32, round: bool, out: &mut dyn FnMut(u32)) {
        let at = |t: f32| if round && self.len > 0.01 { t.rem_euclid(self.len) } else { t };
        let (a, b) = (from.map_or(-1.0, at), at(to));
        for &(t, what) in &self.at {
            // Went round the end: the rest of it, then its start. A clip played once that
            // stepped back (its loop) begins again from there.
            let went = if b >= a { t > a && t <= b } else { round && (t > a || t <= b) };
            if went {
                out(what);
            }
        }
    }
}

/// A clip's number: its cooked file's name, sixteen hexadecimal digits before `.nvk`.
fn clip_key(name: &str) -> Option<u64> {
    u64::from_str_radix(name.get(..16)?, 16).ok()
}

/// Creatures further than this are not heard moving, units [NVForever audio.md §14.1].
const CALLS_REACH: f32 = 3000.0;

struct AnimRt {
    fps: f32,
    bones: Vec<usize>,
    frames: Vec<Vec<Pose>>,
}

fn affine(p: &Pose) -> Affine3A {
    Affine3A::from_scale_rotation_translation(Vec3::splat(p.s), Quat::from_xyzw(p.q[1], p.q[2], p.q[3], p.q[0]).normalize(), Vec3::from(p.t))
}

/// What an actor is doing, for its clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clip {
    Idle,
    Walk,
    Run,
    Attack,
    /// On a seat: the seated loop of its skeleton (`ActorSet::sit`), else its idle.
    Sit,
}

/// The clip file an actor plays for `clip`: its walk (`walk.txt`), else its run; its run,
/// else its idle; its attack, else its idle.
fn clip_file<'a>(p: &'a Placed, walk: Option<&'a String>, clip: Clip) -> Option<&'a str> {
    match clip {
        Clip::Walk => walk.map(String::as_str).or(p.run.as_deref()).or(p.anim.as_deref()),
        Clip::Run => p.run.as_deref().or(p.anim.as_deref()),
        Clip::Attack => p.attack.as_deref().or(p.anim.as_deref()),
        Clip::Idle | Clip::Sit => p.anim.as_deref(),
    }
}

/// A held weapon being put away or drawn, or away: on the back or at the hip.
#[derive(Clone, Debug)]
pub struct Stow {
    /// The weapon type's clips of drawing it and putting it away. The last frame of the
    /// second holds the weapon's place at `parent` [observed by NVForever, animation.md
    /// §9.10: the clips' `Weapon` track jumps between the hand's pose and the holster's].
    pub equip: Option<String>,
    pub unequip: String,
    /// The holster clip, the weapon's place at `parent` to the letter; without it the second
    /// clip's last frame (the same for the heavy weapons and launchers, near it for rifles).
    pub rest: Option<String>,
    /// How it is held out standing (its aim clip) and walked with, while it is out.
    pub ready: Option<String>,
    pub walk: Option<String>,
    pub parent: String,
    pub away: bool,
    /// Seconds since it last changed.
    pub t: f32,
}

impl Stow {
    /// Where a weapon type hangs when away (holster clips' `prn:` keys, NVForever actors.md
    /// §9.2). The heavy ones (a minigun, a Flamer) are carried in the right hand, turned the
    /// way their holster clip has them. None for those worn on the arm.
    pub fn parent_of(prefix: &str) -> Option<&'static str> {
        match prefix {
            "2hh" => Some("Bip01 R Hand"),
            "1hp" | "1hm" | "1gt" | "1lm" | "1md" => Some("Bip01 Pelvis"),
            "2hr" | "2ha" | "2hm" | "2hl" => Some("Bip01 Spine2"),
            _ => None,
        }
    }
}

/// Seconds a clip change takes to blend from the pose shown into the new clip [design: the
/// game crosses between clips; the length is a guess].
const BLEND: f32 = 0.25;
/// The furthest a head turns to look at something, radians (neck and head together)
/// [design].
const LOOK_LIMIT: f32 = 1.05;

/// An object drawn with a texture the game's scripts swapped onto it (SwapTexture: the
/// psych test's card), while the game has it in the world.
#[derive(Clone, Debug)]
pub struct SwapObject {
    pub place: Place,
    pub world: Mat4,
    /// One-bone model in `actors/models`.
    pub model: String,
    pub texture: Option<glow::Texture>,
    pub shown: bool,
}

/// An object that moves in place (`nvv_cooked::objects`: a door that opens where it
/// stands, an object scripts animate): drawn from its own nodes with the clip it plays.
#[derive(Clone, Debug)]
pub struct AnimObject {
    pub place: Place,
    pub world: Mat4,
    /// Its nodes (`actors/skeletons`) and its model bound to them (`actors/models`).
    pub skeleton: String,
    pub model: String,
    /// The clip it plays, seconds into it and whether it holds at its end (a clamped
    /// sequence); none: its stored pose.
    pub clip: Option<(String, f32, bool)>,
    pub shown: bool,
}

/// The models an actor is drawn from when its clothes changed in play.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layers {
    pub models: Vec<String>,
    pub body: Option<String>,
    pub hands: Option<String>,
    /// A colour each layer is drawn in instead of its own (hair and beards cooked white,
    /// HCLR × 2), by position in `models`; empty: none.
    pub tints: Vec<Option<[f32; 3]>>,
}

/// Packs the 64-bone V.A.T.S. highlight mask into 4 × 16-bit integer bitmasks (`0..=65535.0`)
/// stored in a single `highp vec4 u_hl` uniform instead of `float u_hl[64]`.
fn pack_part_mask(palette: &[usize], parents: &[Option<usize>], part: Option<usize>) -> [f32; 4] {
    let Some(part) = part else { return [0.0; 4] };
    let mut bits = [0u16; 4];
    for (slot, &bone) in palette.iter().take(64).enumerate() {
        let mut b = bone;
        for _ in 0..parents.len() {
            if b == part {
                bits[slot >> 4] |= 1u16 << (slot & 15);
                break;
            }
            let Some(parent) = parents.get(b).copied().flatten() else { break };
            b = parent;
        }
    }
    bits.map(|w| w as f32)
}

/// A placed actor as the game moves it: where it is, how it faces, its health and clip.
#[derive(Clone, Copy, Debug)]
pub struct ActorState {
    pub pos: Vec3,
    /// The z rotation as the records store it (radians, clockwise from north).
    pub rot_z: f32,
    pub health: f32,
    pub max_health: f32,
    pub clip: Clip,
    /// Seconds into the current clip.
    pub anim_t: f32,
    pub dead: bool,
    /// 0 standing .. 1 lying (the fall after death).
    pub fall: f32,
    /// How far above `pos` it is drawn, struck and falls dead: `pos` keeps to the navmesh,
    /// whose large flat triangles cut through a rise and hang over a dip, and the feet go on
    /// the floor that is there (`World::feet_frame`).
    pub lift: f32,
}

/// Statistics for the log.
#[derive(Default, Clone, Copy, Debug)]
pub struct ActorStats {
    pub placed: usize,
    pub drawn: usize,
    pub models_loaded: usize,
    pub triangles: u64,
}

/// The actors about the camera among all that are placed (thousands, a worldspace's and every
/// interior's together): looked through a share a frame, whoever has come within reach added,
/// whoever has gone out of it dropped. All of them were asked about each frame, for their place,
/// whether they are hidden and how far they are: about 0.11 ms on the PC, some 2 ms on the Vita.
#[derive(Default)]
struct About {
    list: Vec<usize>,
    on: Vec<bool>,
    next: usize,
    /// The place, the camera and how many there were at the last look.
    at: Option<(Place, Vec3, usize)>,
}

/// Every actor is looked at again within this many frames.
const ABOUT_ROUND: usize = 12;
const ABOUT_FEW: usize = 256;
/// One is about from this much past [`ACTOR_DISTANCE`], units: no one gets there and into view
/// within a round.
const ABOUT_ROOM: f32 = 1500.0;

impl About {
    /// `is(i, reach)`: whether actor `i` of `n` is in the place and within `reach` of the camera.
    fn look(&mut self, n: usize, place: Place, camera: Vec3, is: impl Fn(usize, f32) -> bool) {
        let reach = ACTOR_DISTANCE + ABOUT_ROOM;
        // A new place, someone new, or the camera put elsewhere: everyone at once. A few are
        // always looked at all: the player's arms are a copy a clip, put in and out of the
        // place from one frame to the next.
        let afresh = n <= ABOUT_FEW || self.at.is_none_or(|(p, c, m)| p != place || m != n || c.distance_squared(camera) > 400.0 * 400.0);
        if afresh {
            self.on.clear();
            self.on.extend((0..n).map(|i| is(i, reach)));
            self.list.clear();
            self.list.extend((0..n).filter(|&i| self.on[i]));
            self.next = 0;
        } else {
            for _ in 0..n.div_ceil(ABOUT_ROUND) {
                let i = self.next;
                self.next = (i + 1) % n.max(1);
                if is(i, reach) != self.on[i] {
                    self.on[i] = !self.on[i];
                    match self.on[i] {
                        true => self.list.push(i),
                        false => self.list.retain(|&k| k != i),
                    }
                }
            }
        }
        self.at = Some((place, camera, n));
    }
}

pub struct ActorSet {
    dir: PathBuf,
    /// Each actor's walk clip (`actors/walk.txt`), when cooked.
    pub walk: Vec<Option<String>>,
    /// Actors not in the world now (disabled by the game's scripts): not drawn, shot or
    /// talked to.
    pub hidden: std::collections::HashSet<usize>,
    /// Actors drawn see-through by their scripts (`SetActorAlpha`: Dead Money's holograms,
    /// Lonesome Road's Marked Men): their opacity, below 1; at 0 not drawn (still in the
    /// world: shot and talked to as before).
    pub opacity: HashMap<usize, f32>,
    /// V.A.T.S.'s highlight: the actor, the skeleton bone of the part picked, its strength
    /// (0 to 1, pulsing) and its colour (New Vegas's HUD amber).
    pub highlight: Option<(usize, Option<usize>, f32, [f32; 3])>,
    pub placed: Vec<Placed>,
    pub states: Vec<ActorState>,
    skeletons: HashMap<String, Option<Rc<SkelRt>>>,
    models: HashMap<String, Option<Rc<ModelRt>>>,
    anims: HashMap<String, Option<Rc<AnimRt>>>,
    programs: [(glow::Program, Uniforms); 2],
    pub stats: ActorStats,
    /// Load models on the calling thread (the PC examples); else on workers.
    pub sync: bool,
    /// Models held in the hand (actor index → one-bone model in `actors/models`).
    pub held: HashMap<usize, String>,
    /// The held weapons that can be put away, by actor (none: always in the hand).
    pub stow: HashMap<usize, Stow>,
    /// A person's own run, kept where the run with a weapon out took its place.
    pub plain_run: HashMap<usize, Option<String>>,
    /// A change laid over an actor's whole pose (model space), its weapon included: the
    /// first-person arms brought up onto the eye down the sights (true iron sights).
    pub adjust: HashMap<usize, Mat4>,
    /// Models drawn at an actor's weapon node, each with its place under the node (the
    /// muzzle flash), while `attached_on`.
    pub attached: HashMap<usize, Vec<(String, Mat4)>>,
    pub attached_on: bool,
    /// The heavy guns' packs and moving parts, and whether the packs are drawn: not on the
    /// first-person arms, which have no back.
    heavy: Rc<crate::heavy::Heavy>,
    pub packs: bool,
    /// The muzzle flashes of the frame drawn next (actor index → model and its place under the
    /// weapon node).
    pub flashes: HashMap<usize, (String, Mat4)>,
    /// Models the game hangs on a skeleton's `AddOnNode<n>` nodes (`actors/addons.txt`: Mr.
    /// Handy's thruster flame), by skeleton file: (bone name, `_` for spaces, model).
    pub addons: HashMap<String, Vec<(String, String)>>,
    /// Lines for the log about the add-ons (first drawn, or their node not found), taken
    /// by the caller.
    pub addon_log: Vec<String>,
    addon_told: HashSet<(String, String)>,
    /// A texture drawn on an actor instead of its own (the Pip-Boy's glass shows the menu).
    pub texture_override: HashMap<usize, glow::Texture>,
    /// A clip laid over an actor's upper body and its time (the player aiming while walking).
    pub overlay: HashMap<usize, (String, f32)>,
    pub(crate) overlay_whole: HashSet<usize>,
    /// The creatures' own moves, by skeleton file.
    pub rig_moves: HashMap<String, Rc<RigMoves>>,
    /// Creatures with their guard up (or coming down): whether it is up, and for how long.
    stance: HashMap<usize, (bool, f32)>,
    /// Creatures in water over their heads: they swim.
    pub swims: HashSet<usize>,
    /// Creatures that strike as they run: the time into the run their legs keep to.
    pub legs: HashMap<usize, f32>,
    turning: HashMap<usize, Turning>,
    /// An idle the game asks an actor to play (a speaker idle, a script's PlayIdle, a
    /// talking gesture): its clip, its time and its weight (0 to 1, its fades), laid over
    /// the bones the clip moves (the game's `crate::gameidles` drives it).
    pub idle_layer: HashMap<usize, (String, f32, f32)>,
    /// A speaking actor's own copies of its head parts' batches (by the cooked model's
    /// batch), their vertices moved by its lip sync (`face_begin`, `face_update`).
    face: HashMap<usize, Vec<(usize, GpuPart)>>,
    /// Bones a ragdoll moves, in the world (bone, matrix): they replace the clip's, and the
    /// bones under them follow (`nvv_ragdoll`).
    pub ragdoll: HashMap<usize, Vec<(usize, Mat4)>>,
    /// The seated loop by skeleton (`actors/sit.txt`): what an actor on a seat plays.
    pub sit: HashMap<String, String>,
    /// An actor's own clip on furniture (getting on, the marker's loop, getting off),
    /// played for `Clip::Sit` instead of its skeleton's seated loop.
    pub seat_clip: HashMap<usize, String>,
    /// Actors whose next clip change is a cut, not a blend (furniture clips play in
    /// different frames, NVForever furniture.md §7).
    no_fade: std::collections::HashSet<usize>,
    /// Actors whose pose came out broken (a bone not finite or flung far off), logged once.
    broken_pose: std::collections::HashSet<usize>,
    /// What [`Self::take_broken_poses`] hands the log.
    broken_notes: Vec<String>,
    /// What the creatures' clips call for, by the clip's number ([`ClipCalls`]); where each
    /// creature's clip (0) and what plays over it (1 a strike, 2 an idle) stood last frame;
    /// and what was called for since [`Self::take_called`].
    pub calls: HashMap<u64, ClipCalls>,
    /// The lamps of the room, for what stands in it (`crate::lamps`); empty outdoors.
    pub lamps: std::rc::Rc<Vec<crate::lamps::Lamp>>,
    /// Who glows, and which loose models do, in what colour.
    pub glowing: HashMap<usize, [f32; 3]>,
    pub glowing_models: HashMap<String, [f32; 3]>,
    calls_at: HashMap<(usize, u8), (u64, f32)>,
    called: Vec<(usize, u32)>,
    /// Where an actor looks (a point in the world): its neck and head turn toward it within
    /// [`LOOK_LIMIT`], easing there and back.
    pub look_at: HashMap<usize, Vec3>,
    /// An actor drawn in layers (its clothes changed in play, `actors/outfits.txt`): the
    /// models drawn (the head first), and its bare body's and hands' models, whose skins its
    /// worn layers take.
    pub layers: HashMap<usize, Layers>,
    /// A speaking actor's head turn from its voice's lip file (pitch up, roll right, yaw to
    /// its right; radians), on top of its pose and its look (NVForever lipsync.md §5.1).
    pub nod: HashMap<usize, [f32; 3]>,
    /// What was cut from an actor (dismemberment): by actor, then by cooked model's name.
    cut: HashMap<usize, HashMap<String, CutSet>>,
    look_now: HashMap<usize, glam::Quat>,
    /// The clip each actor was last drawn with and that pose's bones (its parents' space),
    /// and a pose being blended out of after a change (bones, seconds since).
    shown: HashMap<usize, (Option<String>, Vec<Affine3A>)>,
    fading: HashMap<usize, (Vec<Affine3A>, f32)>,
    last_seconds: f32,
    /// Objects drawn with a swapped texture (`SwapObject`).
    pub objects: Vec<SwapObject>,
    /// Models that must be there the moment they are wanted (a shot's beam or streak, which
    /// lasts a few frames: read when first drawn it was over before it came): read ahead and
    /// kept.
    pub ready: Vec<String>,
    /// The loose objects near the player (items, clutter that can be held), drawn on
    /// their own within [`LOOSE_DISTANCE`] and the view.
    pub loose: Vec<SwapObject>,
    /// The big fixed pieces of the scenery the game shows and hides (a town's outer walls),
    /// drawn as the pieces baked into a cell are: wherever their cell is loaded
    /// ([`ActorSet::near_cells`]), as far as the fog. Not in [`ActorSet::loose`] as well.
    pub walls: Vec<SwapObject>,
    /// Bodies not drawn yet: how they lie is being worked out.
    pub unlaid: std::collections::HashSet<usize>,
    about: About,
    /// Clips asked for ([`Self::ask_clip`]).
    wanted: Vec<String>,
    /// The grid cells loaded in full, whose distant versions are left out, and how far a
    /// loaded cell's middling pieces reach (`cooked::draw_world` sets both).
    pub near_cells: Vec<(i32, i32)>,
    pub medium_reach: f32,
    /// The objects that move in place in the place shown (`AnimObject`).
    pub animated: Vec<AnimObject>,
    pending: std::collections::HashSet<String>,
    tx: Sender<ModelLoad>,
    rx: Receiver<ModelLoad>,
    /// Clips read on the workers (the streamed set: a clip read on the main thread on first
    /// use, run or attack when a fight starts, cost frames of 170 ms on the Vita, observed
    /// 2026-11-28).
    clip_tx: Sender<(String, Option<AnimFile>)>,
    clip_rx: Receiver<(String, Option<AnimFile>)>,
    clips_pending: std::collections::HashSet<String>,
    /// Skeletons read on the workers likewise: on the main thread the first actor of a kind
    /// held the drawing 80 to 786 ms while a cell came off the card (device log 2026-12-24).
    skel_tx: Sender<(String, Option<SkeletonFile>)>,
    skel_rx: Receiver<(String, Option<SkeletonFile>)>,
    skels_pending: std::collections::HashSet<String>,
    /// Longest main-thread upload in one frame since the last `take_upload_ms`.
    upload_ms_max: f32,
}

/// The cooked name of the human body skeleton (`meshes\characters\_male\skeleton.nif`, NVForever's
/// `HUMAN_SKELETON`): the cooker names a skeleton by the FNV-1a hash of its path
/// (`nvv_cook::hash_name`), `.nvb`. The weapons' body clips (`tp_aim`, `tp_attack`...) are
/// cooked on it, by its bone numbers.
pub fn human_skeleton() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in r"meshes\characters\_male\skeleton.nif".bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}.nvb")
    })
}

/// Marks a clip cooked on the human skeleton (a weapon's body clip, `tp_aim`, `tp_attack`):
/// an actor on another skeleton plays it retargeted onto its own bones by name (`retarget`).
pub const HUMAN_CLIP: &str = "human:";

/// `clip`, marked as cooked on the human skeleton.
pub fn human_clip(clip: &str) -> String {
    format!("{HUMAN_CLIP}{clip}")
}

/// `clip` (cooked on skeleton `from`) moved onto skeleton `to`, bone by bone by name: each
/// bone keeps `to`'s own rest pose and takes the clip's turn away from `from`'s rest
/// (`to_rest * from_rest^-1 * clip`); its length is `to`'s (a human's offsets would stretch
/// a super mutant's bones). Bones `to` lacks are left out. Before, the human weapon clips
/// were played on a super mutant's or a swampfolk's skeleton by bone number, and the
/// numbers named other bones: the body twisted (device log 2026-12-07).
fn retarget(clip: &AnimRt, from: &SkelRt, to: &SkelRt) -> AnimRt {
    let mut bones = Vec::new();
    let mut map = Vec::new();
    for (k, &b) in clip.bones.iter().enumerate() {
        let (Some(name), Some(from_rest)) = (from.names.get(b), from.bind_local.get(b)) else { continue };
        let Some(j) = to.names.iter().position(|n| n.eq_ignore_ascii_case(name)) else { continue };
        if bones.contains(&j) {
            continue;
        }
        let (_, from_rot, _) = from_rest.to_scale_rotation_translation();
        let (to_scale, to_rot, to_t) = to.bind_local[j].to_scale_rotation_translation();
        bones.push(j);
        map.push((k, to_rot * from_rot.inverse(), to_t, to_scale.x));
    }
    let frames = clip
        .frames
        .iter()
        .map(|f| {
            map.iter()
                .map(|&(k, turn, t, scale)| {
                    let q = f.get(k).map_or(Quat::IDENTITY, |p| Quat::from_xyzw(p.q[1], p.q[2], p.q[3], p.q[0]).normalize());
                    let r = (turn * q).normalize();
                    Pose { t: t.to_array(), q: [r.w, r.x, r.y, r.z], s: scale }
                })
                .collect()
        })
        .collect();
    AnimRt { fps: clip.fps, bones, frames }
}

impl ActorSet {
    /// Set a committed attack that animates the whole skeleton.
    pub fn full_attack(&mut self, actor: usize, clip: Option<(&str, f32)>) {
        if let Some((file, elapsed)) = clip {
            self.overlay.insert(actor, (file.to_string(), elapsed));
            self.overlay_whole.insert(actor);
        } else if self.overlay_whole.remove(&actor) {
            self.overlay.remove(&actor);
        }
    }

    /// Creature `i` is alerted (or calm again): its guard goes up, or comes down.
    pub fn set_alert(&mut self, i: usize, alert: bool) {
        let has = self.placed.get(i).and_then(|p| self.rig_moves.get(&p.skeleton)).is_some_and(|m| m.aim.is_some());
        match self.stance.get(&i) {
            Some((up, _)) if *up == alert => {}
            None if !alert || !has => {}
            _ => {
                self.stance.insert(i, (alert, 0.0));
            }
        }
    }

    /// Actor `i` takes the body of `like` (a template): its skeleton, model, clips and figures,
    /// at `scale` of the template's size. What it was doing with the old one is over.
    pub fn take_body(&mut self, i: usize, like: usize, scale: f32) {
        let t = self.placed[like].clone();
        let p = &mut self.placed[i];
        p.scale = t.scale * scale;
        (p.skeleton, p.model, p.anim, p.run, p.attack) = (t.skeleton, t.model, t.anim, t.run, t.attack);
        (p.health, p.damage, p.aggression, p.aggro_radius, p.name) = (t.health, t.damage, t.aggression, t.aggro_radius, t.name);
        self.walk[i] = self.walk[like].clone();
        let s = &mut self.states[i];
        s.health = s.health / s.max_health.max(1.0) * t.health.max(1) as f32;
        s.max_health = t.health.max(1) as f32;
        (s.clip, s.anim_t) = (Clip::Idle, (i % 97) as f32 * 0.37);
        self.held.remove(&i);
        self.stow.remove(&i);
        self.plain_run.remove(&i);
        self.adjust.remove(&i);
        self.attached.remove(&i);
        self.overlay.remove(&i);
        self.overlay_whole.remove(&i);
        self.stance.remove(&i);
        self.swims.remove(&i);
        self.legs.remove(&i);
        self.turning.remove(&i);
        self.idle_layer.remove(&i);
        self.face.remove(&i);
        self.seat_clip.remove(&i);
        self.look_at.remove(&i);
        self.layers.remove(&i);
        self.no_fade.insert(i);
    }

    /// The clip a creature's own moves put in the place of `st`'s: swimming, or turning on the
    /// spot (its time with it), or the walk its cook left out.
    fn own_move(&mut self, i: usize, rig: &RigMoves, st: &ActorState, dt: f32) -> Option<(String, Option<f32>)> {
        let moving = match st.clip {
            Clip::Idle => None,
            Clip::Walk => Some(false),
            Clip::Run => Some(true),
            Clip::Attack | Clip::Sit => return None,
        };
        if self.swims.contains(&i) {
            if let Some(c) = rig.swim_for(moving) {
                return Some((c.to_string(), None));
            }
        }
        if moving == Some(false) && self.walk.get(i).cloned().flatten().is_none() {
            return rig.walk.clone().map(|c| (c, None));
        }
        if rig.turn.iter().all(Option::is_none) {
            return None;
        }
        let turn = self.turning.entry(i).or_insert_with(|| Turning::new(st.rot_z));
        let side = turn.step(st.rot_z, dt).filter(|_| moving.is_none())?;
        Some((rig.turn[usize::from(side)].clone()?, Some(turn.t)))
    }

    /// Reads `dir/actors/actors.txt` and builds the skinning shaders; None without actors.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<ActorSet, String>> {
        let text = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("actors.txt")).ok()?;
        let placed = fmt::read_placed(&text);
        // Walk clips by reference (`nvv-actors`: `actors/walk.txt`, "REF clip" a line).
        let walks: HashMap<u32, String> = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("walk.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (r, c) = l.split_once(' ')?;
                Some((u32::from_str_radix(r, 16).ok()?, c.trim().to_string()))
            })
            .collect();
        let mut walk: Vec<Option<String>> = Vec::with_capacity(placed.len() + fmt::ROOM_FOR_BORN);
        walk.extend(placed.iter().map(|p| walks.get(&p.form_id).cloned()));
        // Initially disabled (`actors/disabled.txt`): hidden until the game enables them.
        let disabled: std::collections::HashSet<u32> = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("disabled.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| u32::from_str_radix(l.trim(), 16).ok())
            .collect();
        let hidden: std::collections::HashSet<usize> = placed.iter().enumerate().filter(|(_, p)| disabled.contains(&p.form_id)).map(|(i, _)| i).collect();
        let programs = match shared_programs(r) {
            Ok(p) => p,
            Err(e) => return Some(Err(e)),
        };
        let stats = ActorStats { placed: placed.len(), ..Default::default() };
        let mut states = Vec::with_capacity(placed.len() + fmt::ROOM_FOR_BORN);
        states.extend(placed.iter().map(|p| ActorState {
                pos: Vec3::from(p.pos),
                rot_z: p.rot[2],
                health: p.health.max(1) as f32,
                max_health: p.health.max(1) as f32,
                clip: Clip::Idle,
                anim_t: (p.form_id % 997) as f32 * 0.37,
                dead: false,
                fall: 0.0,
                lift: 0.0,
            }));
        let (tx, rx) = channel();
        let (clip_tx, clip_rx) = channel();
        let (skel_tx, skel_rx) = channel();
        // The seated loop by skeleton (`nvv-actors --opening`): "<skeleton> <clip> ...".
        let sit_text = std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("sit.txt")).unwrap_or_default();
        let sit: HashMap<String, String> = sit_text
            .lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                Some((f.next()?.to_string(), f.next()?.to_string()))
            })
            .collect();
        let addons = read_addons(dir);
        Some(Ok(ActorSet {
            heavy: crate::heavy::of(dir),
            packs: true,
            flashes: HashMap::new(),
            dir: dir.to_path_buf(),
            placed,
            walk,
            hidden,
            opacity: HashMap::new(),
            highlight: None,
            states,
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            programs,
            stats,
            sync: false,
            held: HashMap::new(),
            stow: HashMap::new(),
            plain_run: HashMap::new(),
            adjust: HashMap::new(),
            attached: HashMap::new(),
            attached_on: false,
            addons,
            addon_log: Vec::new(),
            addon_told: HashSet::new(),
            texture_override: HashMap::new(),
            overlay: HashMap::new(),
            overlay_whole: HashSet::new(),
            rig_moves: HashMap::new(),
            stance: HashMap::new(),
            swims: HashSet::new(),
            legs: HashMap::new(),
            turning: HashMap::new(),
            idle_layer: HashMap::new(),
            face: HashMap::new(),
            ragdoll: HashMap::new(),
            cut: HashMap::new(),
            sit,
            look_at: HashMap::new(),
            layers: HashMap::new(),
            nod: HashMap::new(),
            look_now: HashMap::new(),
            shown: HashMap::new(),
            fading: HashMap::new(),
            seat_clip: HashMap::new(),
            no_fade: Default::default(),
            broken_pose: Default::default(),
            broken_notes: Vec::new(),
            calls: HashMap::new(),
            lamps: Default::default(),
            glowing: HashMap::new(),
            glowing_models: HashMap::new(),
            calls_at: HashMap::new(),
            called: Vec::new(),
            last_seconds: 0.0,
            objects: Vec::new(),
            ready: Vec::new(),
            loose: Vec::new(),
            walls: Vec::new(),
            unlaid: Default::default(), about: About::default(), wanted: Vec::new(),
            near_cells: Vec::new(),
            medium_reach: LOOSE_DISTANCE,
            animated: Vec::new(),
            pending: Default::default(),
            tx,
            rx,
            clip_tx,
            clip_rx,
            clips_pending: Default::default(),
            skel_tx,
            skel_rx,
            skels_pending: Default::default(),
            upload_ms_max: 0.0,
        }))
    }

    /// A set with no placed actors (actors are pushed by the caller: the Pip-Boy rig).
    pub fn empty(r: &mut Renderer, dir: &Path) -> Result<ActorSet, String> {
        let programs = shared_programs(r)?;
        let (tx, rx) = channel();
        let (clip_tx, clip_rx) = channel();
        let (skel_tx, skel_rx) = channel();
        Ok(ActorSet {
            heavy: crate::heavy::of(dir),
            packs: true,
            flashes: HashMap::new(),
            dir: dir.to_path_buf(),
            placed: Vec::new(),
            walk: Vec::new(),
            hidden: Default::default(),
            opacity: HashMap::new(),
            highlight: None,
            states: Vec::new(),
            skeletons: HashMap::new(),
            models: HashMap::new(),
            anims: HashMap::new(),
            programs,
            stats: ActorStats::default(),
            sync: true,
            held: HashMap::new(),
            stow: HashMap::new(),
            plain_run: HashMap::new(),
            adjust: HashMap::new(),
            attached: HashMap::new(),
            attached_on: false,
            addons: HashMap::new(),
            addon_log: Vec::new(),
            addon_told: HashSet::new(),
            texture_override: HashMap::new(),
            overlay: HashMap::new(),
            overlay_whole: HashSet::new(),
            rig_moves: HashMap::new(),
            stance: HashMap::new(),
            swims: HashSet::new(),
            legs: HashMap::new(),
            turning: HashMap::new(),
            idle_layer: HashMap::new(),
            face: HashMap::new(),
            ragdoll: HashMap::new(),
            sit: HashMap::new(),
            look_at: HashMap::new(),
            layers: HashMap::new(),
            cut: HashMap::new(),
            nod: HashMap::new(),
            look_now: HashMap::new(),
            shown: HashMap::new(),
            fading: HashMap::new(),
            seat_clip: HashMap::new(),
            no_fade: Default::default(),
            broken_pose: Default::default(),
            broken_notes: Vec::new(),
            calls: HashMap::new(),
            lamps: Default::default(),
            glowing: HashMap::new(),
            glowing_models: HashMap::new(),
            calls_at: HashMap::new(),
            called: Vec::new(),
            last_seconds: 0.0,
            objects: Vec::new(),
            ready: Vec::new(),
            loose: Vec::new(),
            walls: Vec::new(),
            unlaid: Default::default(), about: About::default(), wanted: Vec::new(),
            near_cells: Vec::new(),
            medium_reach: LOOSE_DISTANCE,
            animated: Vec::new(),
            pending: Default::default(),
            tx,
            rx,
            clip_tx,
            clip_rx,
            clips_pending: Default::default(),
            skel_tx,
            skel_rx,
            skels_pending: Default::default(),
            upload_ms_max: 0.0,
        })
    }

    /// Reads and uploads every placed actor's skeleton, model and idle clip now (a small set
    /// drawn all at once later: the Pip-Boy rig).
    pub fn preload(&mut self, r: &mut Renderer) {
        for i in 0..self.placed.len() {
            let p = self.placed[i].clone();
            let _ = self.skeleton(&p.skeleton);
            let _ = self.model(r, &p.model, &|_| {});
            if let Some(a) = p.anim.as_deref() {
                let _ = self.anim(a);
            }
        }
    }

    fn read(&self, sub: &str, name: &str) -> Option<Vec<u8>> {
        nvv_cooked::texpak::read_actor_file(&self.dir, sub, name)
    }

    /// Lays corpse `i` out in the pose its reference stores (`XRGD`, cooked as
    /// `actors/poses.txt`), as NVForever does for a corpse placed by the designers
    /// (dead-on-spawn.md §5, engine `authored_pose`): `bodies` are its skeleton's ragdoll
    /// bodies in order, each (position, angles, node name); the first, the root body, lies
    /// at the reference (`at`, its `angles` and drawn `scale`) turned by its own angles; the
    /// others are their bone's transform under its parent node; the nodes without a body
    /// keep their bind pose. Drawn as a ragdoll at rest (its bones' world matrices), it does
    /// not fall. False when the skeleton or the root body's node is missing.
    pub fn set_stored_pose(&mut self, i: usize, at: Vec3, angles: [f32; 3], scale: f32, bodies: &[([f32; 3], [f32; 3], String)]) -> bool {
        let Some(p) = self.placed.get(i).cloned() else { return false };
        let Some(sk) = self.skeleton(&p.skeleton) else { return false };
        let find = |n: &str| sk.names.iter().position(|m| m.eq_ignore_ascii_case(n));
        let Some((first, rest)) = bodies.split_first() else { return false };
        let Some(root) = find(&first.2) else { return false };
        // A reference's rotation: Rx(-x) Ry(-y) Rz(-z) (`nvv_esm::typed::Placement::rotation`).
        let turn = |a: [f32; 3]| glam::Mat3::from_rotation_x(-a[0]) * glam::Mat3::from_rotation_y(-a[1]) * glam::Mat3::from_rotation_z(-a[2]);
        let mut local = sk.bind_local.clone();
        for (pos, ang, name) in rest {
            let Some(b) = find(name) else { continue };
            let (sc, _, _) = local[b].to_scale_rotation_translation();
            local[b] = Affine3A::from_mat3_translation(turn(*ang) * glam::Mat3::from_diagonal(sc), Vec3::from(*pos));
        }
        let reference = turn(angles);
        let root_world = Affine3A::from_mat3_translation(reference * turn(first.1) * glam::Mat3::from_diagonal(Vec3::splat(scale)), at + reference * (Vec3::from(first.0) * scale));
        let mut world: Vec<Option<Affine3A>> = vec![None; sk.parents.len()];
        world[root] = Some(root_world);
        // Parents come before their children in the cooked skeleton.
        for b in 0..world.len() {
            if b == root {
                continue;
            }
            if let Some(pw) = sk.parents[b].filter(|&p| p < b).and_then(|p| world[p]) {
                world[b] = Some(pw * local[b]);
            }
        }
        let rag: Vec<(usize, Mat4)> = world.iter().enumerate().filter_map(|(b, w)| Some((b, Mat4::from(*w.as_ref()?)))).collect();
        self.ragdoll.insert(i, rag);
        true
    }

    /// Overlay clip `name` for an actor on skeleton `to_name` (`to`): a clip marked
    /// `HUMAN_CLIP` retargeted onto it when it is not the human skeleton (kept as
    /// `<clip>@<skeleton>` among the clips); any other as it is.
    fn overlay_clip(&mut self, name: &str, to_name: &str, to: &SkelRt, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<AnimRt>> {
        let Some(clip) = name.strip_prefix(HUMAN_CLIP) else { return self.anim_async(name, spawn) };
        if to_name == human_skeleton() {
            return self.anim_async(clip, spawn);
        }
        let key = format!("{clip}@{to_name}");
        if let Some(Some(a)) = self.anims.get(&key) {
            return Some(a.clone());
        }
        let a = self.anim_async(clip, spawn)?;
        let from = self.skeleton(human_skeleton())?;
        let a = Rc::new(retarget(&a, &from, to));
        self.anims.insert(key, Some(a.clone()));
        Some(a)
    }

    fn skeleton(&mut self, name: &str) -> Option<Rc<SkelRt>> {
        if let Some(s) = self.skeletons.get(name) {
            return s.clone();
        }
        let s = self.read("skeletons", name).and_then(|b| SkeletonFile::from_bytes(&b).ok()).map(|f| Rc::new(skel_rt(&f)));
        self.skeletons.insert(name.to_string(), s.clone());
        s
    }

    /// A skeleton for drawing: at once in a set read in place (`sync`), else once a worker has
    /// read it (None until then, as with the model it is drawn with).
    fn skeleton_async(&mut self, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<SkelRt>> {
        if self.sync {
            return self.skeleton(name);
        }
        if let Some(s) = self.skeletons.get(name) {
            return s.clone();
        }
        if self.skels_pending.insert(name.to_string()) {
            let (dir, n, tx) = (self.dir.clone(), name.to_string(), self.skel_tx.clone());
            spawn(Box::new(move || {
                let s = nvv_cooked::texpak::read_actor_file(&dir, "skeletons", &n).and_then(|b| SkeletonFile::from_bytes(&b).ok());
                let _ = tx.send((n, s));
            }));
        }
        None
    }

    /// Sets `bone_name`'s rest local transform on `actor`'s skeleton from the last frame of
    /// `clip_name` when that clip keys it, or restores the skeleton bind pose when absent
    /// [NVForever weapons.rs `WeaponHold::rest`].
    pub fn set_bone_rest_from_clip(&mut self, actor: usize, bone_name: &str, clip_name: Option<&str>) {
        let Some(skel_name) = self.placed.get(actor).map(|p| p.skeleton.clone()) else { return };
        let _ = self.skeleton(&skel_name);
        let anim = clip_name.and_then(|c| self.anim(c));
        let Some(Some(rc)) = self.skeletons.get_mut(&skel_name) else { return };
        let sk = Rc::make_mut(rc);
        let Some(b) = sk.names.iter().position(|n| n.eq_ignore_ascii_case(bone_name)) else { return };
        sk.bind_local[b] = anim
            .as_ref()
            .and_then(|a| {
                let k = a.bones.iter().position(|&ab| ab == b)?;
                a.frames.last()?.get(k).map(affine)
            })
            .unwrap_or(sk.orig_bind_local[b]);
    }

    fn anim(&mut self, name: &str) -> Option<Rc<AnimRt>> {
        if let Some(a) = self.anims.get(name) {
            return a.clone();
        }
        let t = std::time::Instant::now();
        let a = self.read("anims", name).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty()).map(|a| {
            Rc::new(AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames })
        });
        SYNC_LOAD_US[2].fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        SYNC_LOAD_US[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.anims.insert(name.to_string(), a.clone());
        a
    }

    /// Every bone of actor `i` in the world as it is drawn now (where a ragdoll starts) and
    /// its skeleton's file name.
    pub fn bones_world(&mut self, i: usize) -> Option<(String, Vec<Mat4>)> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let walk = self.walk.get(i).cloned().flatten();
        // Seated: the seated loop, as drawn (the idle put a sitting actor's head where a
        // standing one's is).
        let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
        // In the water it lies along its way: where it is drawn is where it is hit.
        let rig = self.rig_moves.get(&p.skeleton).cloned().filter(|_| self.swims.contains(&i));
        let swim = rig.as_ref().and_then(|m| m.swim_for(match st.clip {
            Clip::Walk => Some(false),
            Clip::Run => Some(true),
            _ => None,
        })).filter(|_| matches!(st.clip, Clip::Idle | Clip::Walk | Clip::Run));
        let clip = sit.as_deref().or(swim).or(clip_file(&p, walk.as_ref(), st.clip));
        let anim = clip.and_then(|a| self.anims.get(a).cloned().flatten());
        let world_m = state_matrix(&p, &ActorState { fall: 0.0, ..st });
        let w = pose(&sk, anim.as_deref(), st.anim_t);
        Some((p.skeleton.clone(), w.iter().map(|b| world_m * Mat4::from(*b)).collect()))
    }

    /// Reads clip `name` now (a clip laid over later); its length in seconds.
    /// Reads model `name` now (a weapon's attached model).
    /// Gives actor `i` its own copies of batches of its model (cooked batch, vertices,
    /// indices), drawn instead of the shared ones until [`Self::face_end`]: a speaking
    /// face. False when its model is not in.
    pub fn face_begin(&mut self, r: &mut Renderer, i: usize, batches: &[(usize, &[u8], &[u16])]) -> bool {
        self.face_end(r, i);
        let Some(name) = self.model_of(i).map(|(n, _)| n.to_string()) else { return false };
        let Some(m) = self.models.get(&name).cloned().flatten() else { return false };
        let mut own = Vec::new();
        for (fb, verts, idx) in batches {
            let Some(k) = m.file_index.iter().position(|x| x == fb) else { continue };
            let shared = &m.batches[k];
            if let Ok(mut p) = r.upload_actor(verts, idx, shared.texture, shared.alpha) {
                p.both = shared.both;
                own.push((*fb, p));
            }
        }
        let any = !own.is_empty();
        if any {
            self.face.insert(i, own);
        }
        any
    }

    /// New vertices for actor `i`'s own copy of cooked batch `fb`.
    pub fn face_update(&mut self, r: &mut Renderer, i: usize, fb: usize, verts: &[u8]) {
        if let Some(p) = self.face.get(&i).and_then(|f| f.iter().find(|(b, _)| *b == fb)) {
            r.update_vertices(&p.1, verts);
        }
    }

    /// Actor `i` back on its model's shared batches.
    pub fn face_end(&mut self, r: &mut Renderer, i: usize) {
        if let Some(own) = self.face.remove(&i) {
            for (_, p) in own {
                r.delete_part(p);
            }
        }
    }

    /// Actor `i`'s skeleton and pose as it is drawn now (a ragdoll included), for the parts
    /// cut from it: the names and parents of its bones, the bones' matrices and their
    /// skinning matrices in the world.
    pub fn skin_pose(&mut self, i: usize) -> Option<SkinPose> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let walk = self.walk.get(i).cloned().flatten();
        let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
        let clip = sit.as_deref().or(clip_file(&p, walk.as_ref(), st.clip));
        let anim = clip.and_then(|a| self.anims.get(a).cloned().flatten());
        let ragdolled = self.ragdoll.contains_key(&i);
        let world_m = if ragdolled { state_matrix(&p, &ActorState { fall: 0.0, ..st }) } else { state_matrix(&p, &st) };
        let mut world = pose(&sk, anim.as_deref(), st.anim_t);
        if let Some(rag) = self.ragdoll.get(&i) {
            apply_ragdoll(&sk, &mut world, rag, &world_m);
        }
        let bone_world: Vec<Mat4> = world.iter().map(|b| world_m * Mat4::from(*b)).collect();
        let skin: Vec<Mat4> = world.iter().enumerate().map(|(b, w)| world_m * Mat4::from(*w * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY))).collect();
        Some(SkinPose { names: sk.names.clone(), parents: sk.parents.clone(), bone_world, skin })
    }

    /// The cooked model `name` of an actor, as the renderer holds it: how many of its cooked
    /// batches there are (the caps included) and which it uploaded, for a cut to be made.
    pub fn model_batches(&mut self, r: &mut Renderer, name: &str) -> Option<usize> {
        let m = self.model(r, name, &|_| {})?;
        Some(m.file_batches.len())
    }

    /// Gives actor `i` its own copies of batches of its model `model` (cooked batch,
    /// vertices, indices), drawn instead of the shared ones, and leaves `hide` out: what is
    /// left of it with parts gone, and the caps of those. A batch past the model's uploaded
    /// ones is a cap, drawn too. False when the model is not in.
    pub fn cut_begin(&mut self, r: &mut Renderer, i: usize, model: &str, batches: &[(usize, &[u8], &[u16])], hide: &[usize]) -> bool {
        let Some(m) = self.models.get(model).cloned().flatten() else { return false };
        let mut set = CutSet { hide: hide.to_vec(), ..Default::default() };
        for (fb, verts, idx) in batches {
            let Some((tex, alpha)) = m.file_batches.get(*fb).copied() else { continue };
            if idx.is_empty() {
                set.hide.push(*fb);
                continue;
            }
            if let Ok(p) = r.upload_actor(verts, idx, tex, alpha) {
                set.parts.push((*fb, p));
            }
        }
        // What was cut before is replaced.
        if let Some(old) = self.cut.entry(i).or_default().insert(model.to_string(), set) {
            for (_, p) in old.parts {
                r.delete_part(p);
            }
        }
        true
    }

    /// Takes back what was cut from actor `i` (it is whole again).
    pub fn cut_end(&mut self, r: &mut Renderer, i: usize) {
        if let Some(all) = self.cut.remove(&i) {
            for (_, set) in all {
                for (_, p) in set.parts {
                    r.delete_part(p);
                }
            }
        }
    }

    /// Whether actor `i` has had parts cut.
    pub fn is_cut(&self, i: usize) -> bool {
        self.cut.contains_key(&i)
    }

    /// Makes model `name` from a cooked model made now (a severed limb: its triangles skinned
    /// where they were), drawn like any one-bone model (`SwapObject`). The textures it names
    /// are those of models already up.
    pub fn add_model(&mut self, r: &mut Renderer, name: &str, f: &ModelFile) {
        let m = upload_model(r, Some(&self.dir), f, &[], false, true);
        if let Some(Some(old)) = self.models.insert(name.to_string(), Some(Rc::new(m))) {
            if let Ok(old) = Rc::try_unwrap(old) {
                free_model_rt(r, old);
            }
        }
    }

    /// Forgets a model made by [`ActorSet::add_model`] (its parts' memory is let go).
    pub fn drop_model(&mut self, r: &mut Renderer, name: &str) {
        if let Some(Some(m)) = self.models.remove(name) {
            if let Ok(m) = Rc::try_unwrap(m) {
                free_model_rt(r, m);
            }
        }
    }

    /// Lets go of these models and clips, read before and no longer drawn (a weapon put away
    /// on the player's rigs, which `trim_away` leaves alone): each weapon ever held kept its
    /// model and its dozen clips in memory for good, and the heap crept up with each change
    /// (Tale of Two Wastelands, +2-4 MiB a weapon, out of memory after 20 minutes,
    /// 2026-12-10). One still in use (held elsewhere) or custom stays; one asked for again is
    /// read again.
    pub fn forget(&mut self, r: &mut Renderer, models: &[String], anims: &[String]) {
        for name in models {
            let drop = self.models.get(name).is_some_and(|m| m.as_ref().is_none_or(|rc| !rc.custom && Rc::strong_count(rc) == 1));
            if drop {
                if let Some(Some(rc)) = self.models.remove(name) {
                    if let Ok(m) = Rc::try_unwrap(rc) {
                        free_model_rt(r, m);
                    }
                }
            }
        }
        for name in anims {
            let drop = self.anims.get(name).is_some_and(|a| a.as_ref().is_none_or(|rc| Rc::strong_count(rc) == 1));
            if drop {
                self.anims.remove(name);
            }
        }
    }

    /// Evicts cached disk-backed actor models and distant clips not needed near `(here, camera)`
    /// (called on interior/exterior transitions and worldspace switches). Custom models created
    /// by [`Self::add_model`] and models referenced by active `face`/`cut` overrides are kept.
    pub fn trim_away(&mut self, r: &mut Renderer, here: Place, camera: Vec3) {
        if self.sync {
            return;
        }
        let mut keep_models: HashSet<String> = HashSet::new();
        let mut keep_anims: HashSet<String> = HashSet::new();
        let keep_dist = ACTOR_DISTANCE * 2.0;
        for (i, p) in self.placed.iter().enumerate() {
            let active_override = self.face.contains_key(&i) || self.cut.contains_key(&i);
            let near = p.place == here && !self.hidden.contains(&i) && self.states[i].pos.distance(camera) < keep_dist;
            if !near && !active_override {
                continue;
            }
            keep_models.insert(p.model.clone());
            for (_, m) in self.addons.get(&p.skeleton).into_iter().flatten() {
                keep_models.insert(m.clone());
            }
            if let Some(l) = self.layers.get(&i) {
                for m in &l.models {
                    keep_models.insert(m.clone());
                }
                if let Some(b) = &l.body {
                    keep_models.insert(b.clone());
                }
                if let Some(h) = &l.hands {
                    keep_models.insert(h.clone());
                }
            }
            if let Some(h) = self.held.get(&i) {
                keep_models.insert(h.clone());
                keep_models.extend(self.heavy.models(h));
            }
            if let Some((m, _)) = self.flashes.get(&i) {
                keep_models.insert(m.clone());
            }
            if let Some(att) = self.attached.get(&i) {
                for (m, _) in att {
                    keep_models.insert(m.clone());
                }
            }
            if let Some(cuts) = self.cut.get(&i) {
                for m in cuts.keys() {
                    keep_models.insert(m.clone());
                }
            }
            if let Some(a) = &p.anim {
                keep_anims.insert(a.clone());
            }
            if let Some(a) = &p.run {
                keep_anims.insert(a.clone());
            }
            if let Some(a) = &p.attack {
                keep_anims.insert(a.clone());
            }
            if let Some(Some(w)) = self.walk.get(i) {
                keep_anims.insert(w.clone());
            }
            if let Some(s) = self.sit.get(&p.skeleton) {
                keep_anims.insert(s.clone());
            }
            if let Some((c, _)) = self.overlay.get(&i) {
                match c.strip_prefix(HUMAN_CLIP) {
                    Some(n) => {
                        keep_anims.insert(n.to_string());
                        keep_anims.insert(format!("{n}@{}", p.skeleton));
                    }
                    None => {
                        keep_anims.insert(c.clone());
                    }
                }
            }
            if let Some((c, _, _)) = self.idle_layer.get(&i) {
                keep_anims.insert(c.clone());
            }
        }
        keep_models.extend(self.ready.iter().cloned());
        for o in self.objects.iter().chain(&self.loose).chain(&self.walls) {
            if o.shown && o.place == here {
                keep_models.insert(o.model.clone());
            }
        }
        for o in &self.animated {
            if o.shown && o.place == here {
                keep_models.insert(o.model.clone());
                if let Some((c, _, _)) = &o.clip {
                    keep_anims.insert(c.clone());
                }
            }
        }
        let drop_names: Vec<String> = self
            .models
            .iter()
            .filter_map(|(name, opt)| {
                let rc = opt.as_ref()?;
                if rc.custom || keep_models.contains(name) || Rc::strong_count(rc) > 1 {
                    return None;
                }
                Some(name.clone())
            })
            .collect();
        for name in drop_names {
            if let Some(Some(rc)) = self.models.remove(&name) {
                if let Ok(m) = Rc::try_unwrap(rc) {
                    free_model_rt(r, m);
                }
            }
        }
        if self.anims.len() > 96 {
            self.anims.retain(|name, opt| opt.is_none() || keep_anims.contains(name));
        }
    }

    /// Forgets the poses shown (no blend from them into the next clips): a weapon change on
    /// the player's rigs.
    pub fn forget_poses(&mut self) {
        self.shown.clear();
        self.fading.clear();
    }

    /// The cooked model file name of actor `i`, and whether it is uploaded.
    pub fn model_of(&self, i: usize) -> Option<(&str, bool)> {
        let p = self.placed.get(i)?;
        let name = self.layers.get(&i).and_then(|l| l.models.first()).unwrap_or(&p.model);
        Some((name.as_str(), self.models.get(name).is_some_and(|m| m.is_some())))
    }

    pub fn preload_model(&mut self, r: &mut Renderer, name: &str) {
        let _ = self.model(r, name, &|_| {});
    }

    /// The models held gun `name` is drawn with besides its own (a minigun's pack and barrels).
    pub fn gun_parts(&self, name: &str) -> Vec<String> {
        self.heavy.models(name)
    }

    /// Actor `i`'s clip on furniture (None: its skeleton's seated loop), changed with a
    /// cut. Whether it is this actor's skeleton's clip to play is the caller's to know.
    pub fn seat_clip_of(&self, i: usize) -> Option<&str> {
        self.seat_clip.get(&i).map(String::as_str)
    }

    pub fn set_seat_clip(&mut self, i: usize, clip: Option<&str>) {
        if self.seat_clip.get(&i).map(String::as_str) == clip {
            return;
        }
        match clip {
            Some(c) => {
                self.seat_clip.insert(i, c.to_string());
            }
            None => {
                self.seat_clip.remove(&i);
            }
        }
        self.no_fade.insert(i);
    }

    /// Where the muzzle of held gun `gun` is under the place its cooked flash is given in
    /// (a barrel that turns).
    pub fn heavy_muzzle(&self, gun: &str) -> Mat4 {
        self.heavy.muzzle(gun, None)
    }

    /// The index of bone `name` in actor `i`'s skeleton (as [`Self::bones_world`] orders them).
    pub fn bone_index(&mut self, i: usize, name: &str) -> Option<usize> {
        let skeleton = self.placed.get(i)?.skeleton.clone();
        let sk = self.skeleton(&skeleton)?;
        sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// Actor `i`'s next clip change is a cut, not a blend.
    pub fn cut(&mut self, i: usize) {
        self.no_fade.insert(i);
    }

    /// Clip `name` is wanted soon: a worker reads it (at the next drawing).
    pub fn ask_clip(&mut self, name: &str) {
        if !self.anims.contains_key(name) && !self.wanted.iter().any(|n| n == name) {
            self.wanted.push(name.to_string());
        }
    }

    pub fn preload_clip(&mut self, name: &str) -> Option<f32> {
        let a = self.anim(name)?;
        Some((a.frames.len().max(2) - 1) as f32 / a.fps)
    }

    /// An actor's bounding sphere in the world (once its model is in).
    pub fn bounds(&self, i: usize) -> Option<(Vec3, f32)> {
        let p = &self.placed[i];
        let m = self.models.get(&p.model)?.as_ref()?;
        let w = state_matrix(p, &self.states[i]);
        Some((w.transform_point3(m.center), m.radius * p.scale.abs()))
    }

    /// Horizontal radius and height for movement around actors, separate from hit volumes.
    pub fn movement_body_size(&self, i: usize) -> (f32, f32) {
        let p = &self.placed[i];
        let (radius, height) = self.models.get(&p.model).and_then(Option::as_ref).map_or((22.0, 128.0), |m| m.body_size);
        let scale = p.scale.abs();
        ((radius * scale).clamp(10.0, 64.0), (height * scale).clamp(24.0, 240.0))
    }

    /// The length (seconds) of the clip `name`, once it is in.
    pub fn clip_secs(&self, name: &str) -> Option<f32> {
        let a = self.anims.get(name)?.as_ref()?;
        Some((a.frames.len().max(2) - 1) as f32 / a.fps)
    }

    /// The length (seconds) of an actor's clip, once it is in.
    pub fn clip_length(&self, i: usize, clip: Clip) -> Option<f32> {
        let p = &self.placed[i];
        let name = clip_file(p, self.walk.get(i).and_then(|w| w.as_ref()), clip)?;
        let a = self.anims.get(name)?.as_ref()?;
        Some((a.frames.len().max(2) - 1) as f32 / a.fps)
    }

    /// The nearest living actor of `place` a ray from `o` along unit `d` hits within `max`,
    /// tested against a sphere of 0.6 × its bounding radius around its bounds' centre.
    pub fn hit(&self, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32)> {
        self.hit_in(0..self.placed.len(), place, o, d, max)
    }

    /// [`ActorSet::hit`] among the actors `ids` only (the fight's near list).
    pub fn hit_in(&self, ids: impl IntoIterator<Item = usize>, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for i in ids {
            if self.placed[i].place != place || self.states[i].dead || self.hidden.contains(&i) || self.states[i].pos.distance(o) > max + 500.0 {
                continue;
            }
            let Some((c, r)) = self.bounds(i) else { continue };
            let r = r * 0.6;
            let oc = c - o;
            let t = oc.dot(d);
            if t < 0.0 || t > max {
                continue;
            }
            if (oc - d * t).length_squared() <= r * r && best.is_none_or(|b| t < b.1) {
                best = Some((i, t));
            }
        }
        best
    }

    /// The corpse among `ids` a line from `o` along `d` (a unit vector) strikes first within
    /// `max`: its index, how far along, and the bone nearest the line (within 22 units of
    /// it; a head's 14). Bodies lying as ragdolls are read by their bones as they lie.
    pub fn corpse_in(&mut self, ids: impl IntoIterator<Item = usize>, place: Place, o: Vec3, d: Vec3, max: f32) -> Option<(usize, f32, usize)> {
        let mut best: Option<(usize, f32, usize)> = None;
        for i in ids {
            if i >= self.placed.len() || self.placed[i].place != place || !self.states[i].dead || self.hidden.contains(&i) || self.states[i].pos.distance(o) > max + 500.0 {
                continue;
            }
            // Far from the line: no need to read its bones (a body's reach is about 200).
            let c = self.states[i].pos + Vec3::Z * 40.0;
            let oc = c - o;
            let t = oc.dot(d);
            if t < -150.0 || t > max + 150.0 || (oc - d * t).length() > 230.0 {
                continue;
            }
            let bones: Vec<(usize, Vec3)> = match self.ragdoll.get(&i) {
                Some(r) => r.iter().map(|(b, m)| (*b, m.w_axis.truncate())).collect(),
                None => match self.bones_world(i) {
                    Some((_, ws)) => ws.iter().enumerate().map(|(b, m)| (b, m.w_axis.truncate())).collect(),
                    None => continue,
                },
            };
            let skel = self.placed[i].skeleton.clone();
            let names = self.skeleton(&skel).map(|s| s.names.clone());
            for (b, p) in bones {
                let along = (p - o).dot(d);
                if along <= 0.0 || along > max {
                    continue;
                }
                let off = (p - (o + d * along)).length();
                let head = names.as_ref().and_then(|n| n.get(b)).is_some_and(|n| n.to_ascii_lowercase().contains("head"));
                if off < if head { 14.0 } else { 22.0 } && best.is_none_or(|x| along < x.1) {
                    best = Some((i, along, b));
                }
            }
        }
        best
    }

    /// Where bone `name` of actor `i` is in the world, posed by its idle clip at its clip
    /// time (`None` without the skeleton or the bone). For placing a camera (the Pip-Boy bake).
    pub fn bone_world(&mut self, i: usize, name: &str) -> Option<Mat4> {
        let p = self.placed.get(i)?.clone();
        let st = self.states[i];
        let sk = self.skeleton(&p.skeleton)?;
        let b = sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))?;
        let anim = p.anim.as_deref().and_then(|a| self.anim(a));
        let world = pose(&sk, anim.as_deref(), st.anim_t);
        Some(state_matrix(&p, &st) * Mat4::from(world[b]))
    }

    /// Longest main-thread upload in one frame since the last call (for the log).
    pub fn take_upload_ms(&mut self) -> f32 {
        std::mem::take(&mut self.upload_ms_max)
    }

    /// What the creatures' clips called for since the last call: who, and a type of its
    /// sounds or a sound.
    pub fn take_called(&mut self) -> Vec<(usize, u32)> {
        std::mem::take(&mut self.called)
    }

    /// Whether actor `i` is on a skeleton whose clips call for sounds.
    fn placed_calls(&self, i: usize) -> bool {
        // (People too: their idles name sounds, as the heart monitor at the birth.)
        i < self.placed.len()
    }

    /// Notes what actor `i`'s clip of `layer` calls for up to its time `t`; `clip` None: the
    /// layer plays nothing.
    fn note_calls(&mut self, i: usize, layer: u8, clip: Option<&str>, t: f32, round: bool) {
        let Some(k) = clip.and_then(clip_key).filter(|k| self.calls.contains_key(k)) else {
            self.calls_at.remove(&(i, layer));
            return;
        };
        let was = self.calls_at.insert((i, layer), (k, t));
        let from = match was {
            Some((c, at)) if c == k => Some(at),
            // Just begun; one seen in the middle of its clip starts from there.
            _ if t < 0.2 => None,
            _ => return,
        };
        let called = &mut self.called;
        if called.len() < 64 {
            self.calls[&k].passed(from, t, round, &mut |what| called.push((i, what)));
        }
    }

    /// What clip `clip` calls for as it goes from `from` (None: its start) to `to`: for the
    /// player's own scene clip, which plays on a body of its own.
    pub fn passed_in(&self, clip: &str, from: Option<f32>, to: f32) -> Vec<u32> {
        let mut out = Vec::new();
        if let Some(c) = clip_key(clip).and_then(|k| self.calls.get(&k)) {
            c.passed(from, to, false, &mut |w| out.push(w));
        }
        out
    }

    /// The actors that came out in a broken pose since the last call (for the log).
    pub fn take_broken_poses(&mut self) -> Vec<String> {
        std::mem::take(&mut self.broken_notes)
    }

    /// Reads a model and its textures (on a worker).
    /// The models among `names` that are not in yet, with the folder to read them from: the
    /// caller reads them on its workers ([`ActorSet::read_model_file`]) and hands them back
    /// ([`ActorSet::take_model`]), so several are read at once instead of one after another in
    /// the frame (a new look in the Reflectron held it for 5 s on the device).
    pub fn missing_models(&self, names: &[String]) -> (std::path::PathBuf, Vec<String>) {
        (self.dir.clone(), names.iter().filter(|n| !self.models.contains_key(*n)).cloned().collect())
    }

    /// A model's file and textures read (any thread).
    pub fn read_model_file(dir: &Path, name: &str) -> ModelRead {
        Self::read_model(dir, name)
    }

    /// A model read by [`ActorSet::read_model_file`] is uploaded and kept.
    pub fn take_model(&mut self, r: &mut Renderer, name: &str, load: ModelRead) {
        if !self.models.contains_key(name) {
            let _ = self.upload(r, name, load);
        }
    }

    fn read_model(dir: &Path, name: &str) -> Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)> {
        use std::sync::atomic::Ordering::Relaxed;
        let t = std::time::Instant::now();
        let bytes = nvv_cooked::texpak::read_actor_file(dir, "models", name)?;
        let t1 = t.elapsed().as_micros() as u64;
        let mut f = ModelFile::from_bytes(&bytes).ok()?;
        f.make_coarse(COARSE.map(|c| c.1));
        let t2 = t.elapsed().as_micros() as u64;
        let tex: Vec<(String, Option<Vec<u8>>)> = f.textures.iter().map(|n| (n.clone(), nvv_cooked::read_texture(dir, n))).collect();
        let t3 = t.elapsed().as_micros() as u64;
        MODEL_READ_US[0].fetch_add(t1, Relaxed);
        MODEL_READ_US[1].fetch_add(t2 - t1, Relaxed);
        MODEL_READ_US[2].fetch_add(t3 - t2, Relaxed);
        MODEL_READ_US[3].fetch_add((bytes.len() + tex.iter().map(|x| x.1.as_ref().map_or(0, |b| b.len())).sum::<usize>()) as u64 / 1024, Relaxed);
        Some((f, tex))
    }

    /// The model if it is in; otherwise asks for it (read on a worker, or here when `sync`).
    fn model(&mut self, r: &mut Renderer, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<ModelRt>> {
        if let Some(m) = self.models.get(name) {
            return m.clone();
        }
        if self.sync {
            let t = std::time::Instant::now();
            let load = Self::read_model(&self.dir, name);
            let read = t.elapsed().as_micros() as u64;
            let out = self.upload(r, name, load);
            SYNC_LOAD_US[0].fetch_add(read, std::sync::atomic::Ordering::Relaxed);
            SYNC_LOAD_US[1].fetch_add((t.elapsed().as_micros() as u64).saturating_sub(read), std::sync::atomic::Ordering::Relaxed);
            SYNC_LOAD_US[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return out;
        }
        if !self.pending.contains(name) && self.pending.len() < MAX_MODEL_READS {
            self.pending.insert(name.to_string());
            let (dir, n, tx) = (self.dir.clone(), name.to_string(), self.tx.clone());
            spawn(Box::new(move || {
                let load = Self::read_model(&dir, &n);
                let _ = tx.send((n, load));
            }));
        }
        None
    }

    /// A clip for drawing: at once in a set read in place (`sync`), else once a worker has
    /// read it (None until then).
    fn anim_async(&mut self, name: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<Rc<AnimRt>> {
        if self.sync {
            return self.anim(name);
        }
        if let Some(a) = self.anims.get(name) {
            return a.clone();
        }
        if self.clips_pending.insert(name.to_string()) {
            let (dir, n, tx) = (self.dir.clone(), name.to_string(), self.clip_tx.clone());
            spawn(Box::new(move || {
                let a = nvv_cooked::texpak::read_actor_file(&dir, "anims", &n).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty());
                let _ = tx.send((n, a));
            }));
        }
        None
    }

    /// Keeps `about` up with who is near `camera` in `place`.
    fn look_about(&mut self, place: Place, camera: Vec3) {
        let (placed, states) = (&self.placed, &self.states);
        self.about.look(placed.len(), place, camera, |i, reach| placed[i].place == place && states[i].pos.distance_squared(camera) < reach * reach);
    }

    /// Uploads models the workers read, within the frame budget.
    fn collect(&mut self, r: &mut Renderer) {
        while let Ok((name, a)) = self.clip_rx.try_recv() {
            self.clips_pending.remove(&name);
            let a = a.map(|a| Rc::new(AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames }));
            self.anims.insert(name, a);
        }
        while let Ok((name, s)) = self.skel_rx.try_recv() {
            self.skels_pending.remove(&name);
            // One read in place meanwhile stays (its rest pose may have been changed).
            self.skeletons.entry(name).or_insert_with(|| s.map(|f| Rc::new(skel_rt(&f))));
        }
        let t = Instant::now();
        while t.elapsed().as_secs_f32() * 1000.0 < UPLOAD_BUDGET_MS {
            let Ok((name, load)) = self.rx.try_recv() else { break };
            self.pending.remove(&name);
            self.upload(r, &name, load);
        }
        self.upload_ms_max = self.upload_ms_max.max(t.elapsed().as_secs_f32() * 1000.0);
    }

    fn upload(&mut self, r: &mut Renderer, name: &str, load: Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>) -> Option<Rc<ModelRt>> {
        let streamed = !self.sync;
        let dir = &self.dir;
        let m = load.map(|(f, tex)| Rc::new(upload_model(r, Some(dir), &f, &tex, streamed, false)));
        if m.is_some() {
            self.stats.models_loaded += 1;
        }
        // What is asked for and cannot be seen is told once: not cooked, or a model of
        // nothing (clothes on the ground were, 2026-12-28, and no log said so).
        if m.as_ref().is_none_or(|m| m.batches.is_empty()) && self.broken_notes.len() < 64 {
            self.broken_notes.push(format!("model {name} {}", if m.is_none() { "is not among the cooked ones: it is not drawn" } else { "has nothing in it to draw" }));
        }
        if let Some(Some(old)) = self.models.insert(name.to_string(), m.clone()) {
            if let Ok(old) = Rc::try_unwrap(old) {
                free_model_rt(r, old);
            }
        }
        m
    }

    /// Draws the actors of `place` near `camera`. `seconds` drives their idle clips; models
    /// not in yet are read with `spawn` (a worker) and drawn once uploaded.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        r: &mut Renderer,
        place: Place,
        viewproj: &Mat4,
        planes: &[Vec4; 6],
        camera: Vec3,
        light: &Lighting,
        seconds: f32,
        spawn: &dyn Fn(Box<dyn FnOnce() + Send>),
    ) {
        self.collect(r);
        for name in std::mem::take(&mut self.wanted) {
            let _ = self.anim_async(&name, spawn);
        }
        for k in 0..self.ready.len() {
            let name = self.ready[k].clone();
            let _ = self.model(r, &name, spawn);
        }
        self.stats.drawn = 0;
        self.stats.triangles = 0;
        let lamps = self.lamps.clone();
        let dt = (seconds - self.last_seconds).clamp(0.0, 0.1);
        self.last_seconds = seconds;
        self.look_about(place, camera);
        let near: Vec<usize> = self.about.list.iter().copied()
            .filter(|&i| self.placed[i].place == place && !self.hidden.contains(&i) && !self.unlaid.contains(&i) && self.opacity.get(&i).is_none_or(|&o| o > 0.0) && self.states[i].pos.distance(camera) < ACTOR_DISTANCE)
            .collect();
        let objects: Vec<SwapObject> = self.objects.iter().filter(|o| o.shown && o.place == place && o.world.w_axis.truncate().distance(camera) < ACTOR_DISTANCE).cloned().collect();
        if near.is_empty() && objects.is_empty() && self.loose.is_empty() && self.walls.is_empty() && self.animated.is_empty() {
            return;
        }
        let mut drew_any = false;
        let mut glows: Vec<(String, Mat4)> = Vec::new();
        for i in near {
            let p = self.placed[i].clone();
            let st = self.states[i];
            let (Some(sk), Some(m)) = (self.skeleton_async(&p.skeleton, spawn), self.model(r, &p.model, spawn)) else { continue };
            // In layers: each layer's model (all in before it is drawn so), and the skins.
            let layered: Option<(Vec<Rc<ModelRt>>, Skins, Vec<Option<[f32; 3]>>)> = self.layers.get(&i).cloned().and_then(|l| {
                let ms: Vec<Option<Rc<ModelRt>>> = l.models.iter().map(|n| self.model(r, n, spawn)).collect();
                // The skin texture of the body (hands) layer: its batch marked as skin (the
                // race upper body's underwear is a batch of its own), else its first.
                let mut skin_of = |this: &mut Self, n: &Option<String>, kind: u8| {
                    let m = n.as_ref().and_then(|n| this.model(r, n, spawn));
                    let k = m.as_ref().map_or(0, |m| m.skin.iter().position(|&s| s == kind).unwrap_or(0));
                    (m.as_ref().and_then(|m| m.batches.get(k)?.texture), m.and_then(|m| m.tones[kind as usize - 1]))
                };
                let (body, hands) = (skin_of(self, &l.body, 1), skin_of(self, &l.hands, 2));
                let skins = Skins { textures: [body.0, hands.0], tones: [body.1, hands.1] };
                ms.into_iter().collect::<Option<Vec<_>>>().map(|v| (v, skins, l.tints.clone()))
            });
            let walk = self.walk.get(i).cloned().flatten();
            let sit = if st.clip == Clip::Sit { self.seat_clip.get(&i).or_else(|| self.sit.get(&p.skeleton)).cloned() } else { None };
            let stow = self.stow.get(&i).cloned().filter(|_| !st.dead);
            let plain = self.plain_run.get(&i).cloned().flatten().filter(|_| st.clip == Clip::Run && stow.as_ref().is_some_and(|s| s.away));
            // A creature's own: it swims, turns on the spot, strikes with its legs running on.
            let rig = self.rig_moves.get(&p.skeleton).cloned().filter(|_| !st.dead);
            let own = rig.as_ref().and_then(|m| self.own_move(i, m, &st, dt));
            let striking = self.overlay.get(&i).filter(|_| self.overlay_whole.contains(&i)).map(|(c, _)| c.clone());
            let legs = self.legs.get(&i).copied().zip(striking.as_ref().and_then(|c| rig.as_ref()?.strikes.iter().find(|s| s.clip == *c)).cloned()).filter(|_| p.run.is_some());
            // Any other whole-body clip (a man's swing, his gun held out) over legs that run:
            // the run underneath, the clip from the waist up.
            let running = self.legs.get(&i).copied().filter(|_| legs.is_none() && striking.is_some() && p.run.is_some());
            let anim_t = running.or(legs.as_ref().map(|l| l.0)).or(own.as_ref().and_then(|o| o.1)).unwrap_or(st.anim_t);
            // On foot with its weapon out: the weapon type's own walk.
            let armed_walk = stow.as_ref().filter(|s| !s.away && st.clip == Clip::Walk).and_then(|s| s.walk.as_deref());
            let clip_name = sit.as_deref().or(plain.as_deref()).or(own.as_ref().map(|o| o.0.as_str())).or(p.run.as_deref().filter(|_| legs.is_some() || running.is_some())).or(armed_walk).or(clip_file(&p, walk.as_ref(), st.clip));
            // A clip still being read: the idle one meanwhile. The walk and fight clips are
            // asked for as soon as the actor is drawn, before it needs them.
            for c in [walk.as_deref(), p.run.as_deref(), p.attack.as_deref()].into_iter().flatten() {
                let _ = self.anim_async(c, spawn);
            }
            let anim = clip_name.and_then(|a| self.anim_async(a, spawn)).or_else(|| p.anim.as_deref().and_then(|a| self.anim_async(a, spawn)));
            // Not drawn until a clip is in: in its bind pose it stood a frame or more with
            // its arms out (a T-pose) as it came into view.
            if anim.is_none() && p.anim.is_some() && !self.ragdoll.contains_key(&i) {
                continue;
            }
            let drawn_clip = if anim.is_some() { clip_name.map(str::to_string) } else { None };
            // A ragdoll lies where its bodies are: no falling over on top.
            let ragdolled = self.ragdoll.contains_key(&i);
            // What it is heard to do, on the screen or not (a dog trotting behind).
            if !self.calls.is_empty() && self.placed_calls(i) {
                let alive = !st.dead && !ragdolled && st.pos.distance_squared(camera) < CALLS_REACH * CALLS_REACH;
                let over = self.overlay.get(&i).cloned().filter(|_| alive);
                let idle = self.idle_layer.get(&i).map(|l| (l.0.clone(), l.1)).filter(|_| alive);
                // A strike of the whole body takes its feet along.
                let under = alive && !(over.is_some() && legs.is_none() && running.is_none() && self.overlay_whole.contains(&i));
                self.note_calls(i, 0, clip_name.filter(|_| under), anim_t, true);
                self.note_calls(i, 1, over.as_ref().map(|o| o.0.as_str()), over.as_ref().map_or(0.0, |o| o.1), false);
                self.note_calls(i, 2, idle.as_ref().map(|o| o.0.as_str()), idle.as_ref().map_or(0.0, |o| o.1), false);
            }
            let world_m = if ragdolled { state_matrix(&p, &ActorState { fall: 0.0, ..st }) } else { state_matrix(&p, &st) };
            let world_m = self.adjust.get(&i).map_or(world_m, |a| world_m * *a);
            let c = world_m.transform_point3(m.center);
            let rad = m.radius * p.scale.abs();
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad) {
                continue;
            }
            let _ = seconds;
            let over = self.overlay.get(&i).cloned().and_then(|(c, t)| Some((self.overlay_clip(&c, &p.skeleton, &sk, spawn)?, c, t)));
            // Drawing the weapon or putting it away: the weapon type's own clip, once, over
            // the aim. How far through it is says where the weapon is.
            let mut drawn = 1.0f32;
            let mut stowed_at: Option<Affine3A> = None;
            // Where the weapon lies in the hand: where drawing it left it, as the clips of
            // holding it out and running with it do not say. Without this it lay as the
            // skeleton has it, which is an assault rifle's place: a minigun 23 degrees off its
            // own, a hunting rifle 35 (the super mutants' clips, 2026-12-25).
            let mut in_hand: Option<Affine3A> = None;
            let mut ready = false;
            let mut over = over;
            if let Some(s) = &stow {
                let place = |a: &Rc<AnimRt>, last: bool| {
                    let k = a.bones.iter().position(|&b| Some(b) == sk.weapon_bone)?;
                    Some(affine(if last { a.frames.last() } else { a.frames.first() }?.get(k)?))
                };
                let put = self.anim_async(&s.unequip, spawn);
                let rest = s.rest.as_ref().and_then(|n| self.anim_async(n, spawn));
                stowed_at = rest.as_ref().or(put.as_ref()).and_then(|a| place(a, true));
                if !s.away {
                    let out = s.equip.as_ref().and_then(|n| self.anim_async(n, spawn));
                    in_hand = out.as_ref().and_then(|a| place(a, true)).or_else(|| put.as_ref().and_then(|a| place(a, false)));
                }
                let name = if s.away { Some(&s.unequip) } else { s.equip.as_ref() };
                if let Some((a, n)) = name.and_then(|n| Some((self.anim_async(n, spawn)?, n.clone()))) {
                    let len = (a.frames.len().max(2) - 1) as f32 / a.fps;
                    drawn = (s.t / len.max(0.05)).min(1.0);
                    if s.t < len - 0.001 {
                        over = Some((a, n, s.t));
                    }
                }
                if s.away {
                    drawn = 1.0 - drawn;
                } else if over.is_none() && st.clip == Clip::Idle {
                    // Standing with it out and nothing else to do with it: held at the ready.
                    if let Some((a, n)) = s.ready.as_ref().and_then(|n| Some((self.anim_async(n, spawn)?, n.clone()))) {
                        over = Some((a, n, st.anim_t));
                        ready = true;
                    }
                }
            }
            let whole = running.is_none() && (ready || self.overlay_whole.contains(&i));
            // The clip its gun goes by, for what a firing clip moves on it.
            let gun_clip: Option<(String, f32, Option<f32>)> = self.held.contains_key(&i).then(|| match &over {
                Some((a, n, t)) => Some((n.strip_prefix(HUMAN_CLIP).unwrap_or(n).to_string(), *t, Some((a.frames.len().max(2) - 1) as f32 / a.fps))),
                None => clip_name.map(|c| (c.to_string(), anim_t, None)),
            }).flatten();
            let mut local = pose_locals(&sk, anim.as_deref(), anim_t, over.as_ref().filter(|_| legs.is_none()).map(|(a, _, t)| (a.as_ref(), *t, whole)));
            if let (Some((_, strike)), Some((a, _, t))) = (&legs, &over) {
                sample_into(&mut local, a, *t, Some(&strike.mask(sk.parents.len())), sk.accum);
            }
            if let (Some(place), Some(b), true) = (in_hand, sk.weapon_bone, drawn >= 0.5) {
                let says = |a: &AnimRt| a.bones.contains(&b);
                if b < local.len() && !anim.as_deref().is_some_and(says) && !over.as_ref().is_some_and(|(a, ..)| says(a)) {
                    local[b] = place;
                }
            }
            // Its guard: over the whole body where it stands, over its run's arms on the move.
            // A strike, a weapon held and the water have the body to themselves.
            let mut guard: Option<String> = None;
            if let Some((up, t)) = self.stance.get_mut(&i) {
                *t += dt;
                let (up, t) = (*up, *t);
                match rig.as_ref().and_then(|m| m.stance(up, t)) {
                    Some((layer, at, round)) if over.is_none() && !self.swims.contains(&i) => {
                        if let Some(a) = self.anim_async(&layer.clip, spawn) {
                            let turning = own.as_ref().is_some_and(|o| o.1.is_some());
                            let mask = (turning || matches!(st.clip, Clip::Walk | Clip::Run)).then(|| layer.mask(sk.parents.len()));
                            let at = if round { at } else { at.min(layer.len - 0.001).max(0.0) };
                            sample_into(&mut local, &a, at, mask.as_deref(), sk.accum);
                            guard = Some(layer.clip.clone());
                        }
                    }
                    Some(_) => {}
                    None => {
                        self.stance.remove(&i);
                    }
                }
            }
            let drawn_clip = if whole || p.form_id == crate::thirdperson::PLAYER_BODY_REF {
                over.as_ref().map(|(_, n, _)| format!("{}|{n}", drawn_clip.as_deref().unwrap_or(""))).or(drawn_clip)
            } else {
                drawn_clip
            };
            let drawn_clip = match guard {
                Some(g) => Some(format!("{}|{g}", drawn_clip.as_deref().unwrap_or(""))),
                None => drawn_clip,
            };
            // The idle the game asks for, over the bones its clip moves; a clip that is not
            // in yet is asked for and left out this frame.
            let idle = self.idle_layer.get(&i).cloned().and_then(|(c, t, w)| Some((self.anim_async(&c, spawn)?, c, t, w)));
            if let (Some((a, _, t, w)), false) = (&idle, st.dead) {
                layer_idle(&mut local, a, *t, *w, sk.accum);
            }
            // The clip and the idle shown: a change of either blends in from the pose shown
            // before it (two idles in a row cross-fade).
            let drawn_clip = match (&drawn_clip, &idle) {
                (Some(c), Some((_, n, ..))) => Some(format!("{c}|{n}")),
                _ => drawn_clip,
            };
            // A new clip blends in from the pose shown before it, when this set's clock runs:
            // the player's rigs draw with no time (`seconds` 0), and a blend that never moved
            // on held the old weapon's pose on the new one (the 9mm drawn in the Varmint
            // Rifle's hands, 2026-11-30).
            let changed = self.shown.get(&i).is_some_and(|(c, _)| *c != drawn_clip);
            if changed && self.no_fade.remove(&i) {
                self.fading.remove(&i);
            } else if changed && !ragdolled && seconds > 0.0 {
                if let Some((_, before)) = self.shown.get(&i) {
                    self.fading.insert(i, (before.clone(), 0.0));
                }
            }
            if let Some((from, age)) = self.fading.get_mut(&i) {
                *age += dt;
                let k = (*age / BLEND).clamp(0.0, 1.0);
                if k >= 1.0 || from.len() != local.len() {
                    self.fading.remove(&i);
                } else {
                    let k = k * k * (3.0 - 2.0 * k);
                    for (l, f) in local.iter_mut().zip(from.iter()) {
                        *l = blend_affine(f, l, k);
                    }
                }
            }
            self.shown.insert(i, (drawn_clip, local.clone()));
            let mut world = compose(&sk, &local);
            if let Some(rag) = self.ragdoll.get(&i) {
                apply_ragdoll(&sk, &mut world, rag, &world_m);
            } else if !st.dead {
                // The head turned toward what it looks at, eased.
                let want = self.look_at.get(&i).map(|t| Affine3A::from_mat4(world_m.inverse()).transform_point3(*t));
                let now = self.look_now.get(&i).copied().unwrap_or(glam::Quat::IDENTITY);
                let goal = want.and_then(|t| look_rotation(&sk, &world, t)).unwrap_or(glam::Quat::IDENTITY);
                let eased = now.slerp(goal, 1.0 - (-dt * 5.0).exp());
                if eased.angle_between(glam::Quat::IDENTITY) > 0.002 {
                    turn_head(&sk, &mut world, eased);
                    self.look_now.insert(i, eased);
                } else {
                    self.look_now.remove(&i);
                }
                if let Some(n) = self.nod.get(&i).copied().filter(|_| bone(&sk, "Bip01 Head Dome").is_none()) {
                    nod_head(&sk, &mut world, n);
                }
            }
            // A broken pose is not drawn: the clip's own pose instead (no idle, fade, ragdoll
            // or head turn), else nothing this frame; and it is not kept to fade from.
            if !world_m.is_finite() || !world.iter().all(sane_bone) {
                if self.broken_pose.insert(i) {
                    self.broken_notes.push(format!(
                        "Actors: {:08X} ({}) came out in a broken pose (clip {:?}, idle {:?}, ragdoll {}, world {}): drawn in its clip's own pose",
                        p.form_id,
                        p.model,
                        clip_name,
                        idle.as_ref().map(|(_, n, ..)| n.as_str()),
                        ragdolled,
                        world_m.is_finite()
                    ));
                }
                self.shown.remove(&i);
                self.fading.remove(&i);
                self.look_now.remove(&i);
                if !world_m.is_finite() {
                    continue;
                }
                world = compose(&sk, &pose_locals(&sk, anim.as_deref(), st.anim_t, None));
                if !world.iter().all(sane_bone) {
                    continue;
                }
            }
            let mut pal = Vec::with_capacity(m.palette.len() * 12);
            for &b in &m.palette {
                let k = world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY);
                let mm = Mat4::from(k);
                for row in 0..3 {
                    let r4 = mm.row(row);
                    pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
                }
            }
            if !sane_palette(&pal) {
                continue;
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let lamp_light = crate::lamps::lit(light, &lamps, self.states[i].pos + Vec3::new(0.0, 0.0, 70.0));
            let own_glow = self.glowing.get(&i).copied();
            let lamp_light = own_glow.map_or(lamp_light, |c| crate::lamps::aglow(&lamp_light, c, seconds));
            let light = &lamp_light;
            let over = self.texture_override.get(&i).copied();
            let highlight = self.highlight.filter(|h| h.0 == i);
            let fade = 1.0 - self.opacity.get(&i).copied().unwrap_or(1.0);
            let look = |model: &ModelRt, tint: Option<[f32; 3]>| {
                let glow = highlight.map(|(_, part, strength, colour)| {
                    (pack_part_mask(&model.palette, &sk.parents, part), [colour[0], colour[1], colour[2], strength])
                });
                // What glows does so most at its edges (no part picked: the rim alone).
                let glow = glow.or(own_glow.map(|c| ([0.0; 4], [c[0], c[1], c[2], crate::lamps::pulse(seconds)])));
                SkinLook { tint, glow, fade, pull: 0 }
            };
            let face = self.face.get(&i).map(Vec::as_slice);
            let cuts = self.cut.get(&i);
            match &layered {
                Some((ms, skins, tints)) => {
                    let names = self.layers.get(&i).map(|l| l.models.clone()).unwrap_or_default();
                    for (k, lm) in ms.iter().enumerate() {
                        let mut lpal = Vec::with_capacity(lm.palette.len() * 12);
                        for &b in &lm.palette {
                            let km = world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY);
                            let mm = Mat4::from(km);
                            for row in 0..3 {
                                let r4 = mm.row(row);
                                lpal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
                            }
                        }
                        if !sane_palette(&lpal) {
                            continue;
                        }
                        let f = if k == 0 { face } else { None };
                        let tint = tints.get(k).copied().flatten();
                        let cut_k = names.get(k).and_then(|n| cuts.and_then(|c| c.get(n)));
                        self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, lm, &lpal, viewproj, &world_m, camera, light, over, &look(lm, tint), f, *skins, cut_k) };
                    }
                }
                None => {
                    let cut_m = cuts.and_then(|c| c.get(&p.model));
                    self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &m, &pal, viewproj, &world_m, camera, light, over, &look(&m, None), face, Skins::default(), cut_m) }
                }
            }
            // A weapon in hand, at the skeleton's weapon node (not on the dead).
            if let (Some(name), Some(b), false) = (self.held.get(&i).cloned(), sk.weapon_bone, st.dead) {
                // Away (or not yet out): hung from the hip or the back; without its place
                // there, not drawn rather than left in an empty hand's pose.
                let put = stow.as_ref().filter(|_| drawn < 0.5);
                let heavy = self.heavy.clone();
                // Its pack on the back, whether the gun is out or away.
                let packs = if self.packs { heavy.hung(&name) } else { &[] };
                for (pack, on) in packs {
                    let at = bone(&sk, &on.replace('_', " ")).and_then(|b| world.get(b)).map(|w| world_m * Mat4::from(*w));
                    if let (Some(pm), Some(at)) = (self.model(r, pack, spawn), at) {
                        self.stats.triangles += unsafe { draw_model(r, &self.programs, &pm, &ONE_BONE, viewproj, &at, camera, light, None, None) };
                    }
                }
                let at = match put {
                    // A gun with a pack is not seen while it is away, only the pack [observed
                    // in the original: NVForever animation.md §9.7].
                    Some(_) if !heavy.hung(&name).is_empty() => None,
                    Some(s) => stowed_at.zip(bone(&sk, &s.parent).and_then(|p| world.get(p))).map(|(l, p)| *p * l),
                    None => world.get(b).copied(),
                };
                let clip = gun_clip.as_ref().map(|(n, t, len)| (n.as_str(), *t, *len));
                if let (Some(hm), Some(bw)) = (self.model(r, &name, spawn), at) {
                    let hand = world_m * Mat4::from(bw);
                    if let Some((flash, local)) = self.flashes.get(&i).filter(|_| put.is_none()) {
                        glows.push((flash.clone(), hand * heavy.muzzle(&name, clip) * *local));
                    }
                    // One whose parts a clip moves now and then: whole till one does, and till
                    // they and what is left of it then are all in.
                    let split = heavy.body(&name, clip.map(|c| c.0));
                    let rest = split.filter(|s| s.1).and_then(|s| {
                        let mut all = true;
                        for m in heavy.moving(&name).filter_map(|p| p.model.as_deref()) {
                            all &= self.model(r, m, spawn).is_some();
                        }
                        self.model(r, s.0, spawn).filter(|_| all)
                    });
                    let apart = split.is_none() || rest.is_some();
                    for part in heavy.moving(&name).filter(|p| apart && heavy.seen(p, clip)) {
                        if let Some(pm) = part.model.as_deref().and_then(|m| self.model(r, m, spawn)) {
                            let at = hand * heavy.place(part, clip);
                            self.stats.triangles += unsafe { draw_model(r, &self.programs, &pm, &ONE_BONE, viewproj, &at, camera, light, None, None) };
                        }
                    }
                    if self.attached_on {
                        for (an, local) in self.attached.get(&i).cloned().unwrap_or_default() {
                            if let Some(am) = self.model(r, &an, spawn) {
                                let at = hand * heavy.muzzle(&name, clip) * local;
                                self.stats.triangles += unsafe { draw_model(r, &self.programs, &am, &ONE_BONE, viewproj, &at, camera, light, None, None) };
                            }
                        }
                    }
                    self.stats.triangles += unsafe { draw_model(r, &self.programs, rest.as_ref().unwrap_or(&hm), &ONE_BONE, viewproj, &hand, camera, light, None, None) };
                }
            }
            // The skeleton's add-on models at their nodes (a robot's thruster flame; not on
            // the dead).
            if !st.dead {
                if let Some(list) = self.addons.get(&p.skeleton).cloned() {
                    for (bone, name) in list {
                        // `#<n>`: the skeleton's node number n; else its name (an older file).
                        let found = match bone.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
                            Some(n) => (n < sk.names.len()).then_some(n),
                            None => sk.names.iter().position(|n| n.replace(' ', "_") == bone),
                        };
                        let Some(b) = found else {
                            if self.addon_told.insert((p.skeleton.clone(), bone.clone())) {
                                self.addon_log.push(format!("Add-on: {} has no node {bone} in skeleton {} (model {name} not drawn)", p.name, p.skeleton));
                            }
                            continue;
                        };
                        if let (Some(am), Some(bw)) = (self.model(r, &name, spawn), world.get(b)) {
                            if self.addon_told.insert((p.skeleton.clone(), bone.clone())) {
                                self.addon_log.push(format!("Add-on: {} wears {name} at {bone} ({} batches)", p.name, am.batches.len()));
                            }
                            let at = world_m * Mat4::from(*bw);
                            self.stats.triangles += unsafe { draw_model(r, &self.programs, &am, &ONE_BONE, viewproj, &at, camera, light, None, None) };
                        }
                    }
                }
            }
            self.stats.drawn += 1;
        }
        for o in objects {
            let Some(m) = self.model(r, &o.model, spawn) else { continue };
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let light = &crate::lamps::lit(light, &lamps, o.world.transform_point3(m.center));
            self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &m, &ONE_BONE, viewproj, &o.world, camera, light, o.texture, &sheet_look(&m), None, Skins::default(), None) };
        }
        // The loose objects: within their distance (a small one nearer) and the view.
        let loose = std::mem::take(&mut self.loose);
        for o in loose.iter().filter(|o| o.shown && o.place == place) {
            let d = o.world.w_axis.truncate().distance(camera);
            if d > LOOSE_DISTANCE {
                continue;
            }
            let Some(m) = self.model(r, &o.model, spawn) else { continue };
            let rad = m.radius * o.world.x_axis.truncate().length();
            if rad < SMALL_RADIUS && d > SMALL_DISTANCE {
                continue;
            }
            let c = o.world.transform_point3(m.center);
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad) {
                continue;
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let light = &crate::lamps::lit(light, &lamps, o.world.transform_point3(m.center));
            let own = self.glowing_models.get(&o.model).map(|c| crate::lamps::aglow(light, *c, seconds));
            let light = own.as_ref().unwrap_or(light);
            self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &m, &ONE_BONE, viewproj, &o.world, camera, light, o.texture, &sheet_look(&m), None, Skins::default(), None) };
        }
        self.loose = loose;
        // The big pieces: asked for before their cell is in (the list goes a cell further
        // than is loaded), so they stand when their distant version goes.
        let walls = std::mem::take(&mut self.walls);
        for o in walls.iter().filter(|o| o.shown && o.place == place) {
            let Some(m) = self.model(r, &o.model, spawn) else { continue };
            let (c, rad) = (o.world.transform_point3(m.center), m.radius * o.world.x_axis.truncate().length());
            if !wall_in_reach(o.world.w_axis.truncate(), c, rad, camera, &self.near_cells, self.medium_reach, light.fog_far) {
                continue;
            }
            if !planes.iter().all(|pl| pl.truncate().dot(c) + pl.w >= -rad) {
                continue;
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let light = &crate::lamps::lit(light, &lamps, o.world.transform_point3(m.center));
            self.stats.triangles += unsafe { draw_model_skin(r, &self.programs, &m, &ONE_BONE, viewproj, &o.world, camera, light, o.texture, &sheet_look(&m), None, Skins::default(), None) };
        }
        self.walls = walls;
        // The objects that move in place: posed by their clip, within their distance.
        let animated = std::mem::take(&mut self.animated);
        for o in animated.iter().filter(|o| o.shown && o.place == place) {
            let origin = o.world.w_axis.truncate();
            let d = origin.distance(camera);
            // Their parts swing about the origin, out of their rest pose's sphere: the sphere
            // that holds every pose is about the origin, as wide as the rest pose reaches
            // from it (the Rivet City bridge, swung 90 degrees, went in and out of sight
            // while the player stood on it, 2026-12-09). Its size, once the model is read.
            let reach = self.models.get(&o.model).and_then(|m| m.as_ref()).map_or(0.0, |m| (m.center.length() + m.radius) * o.world.x_axis.truncate().length());
            // A big one (a town's gate) as far as the walls it stands in.
            let far = reach >= FAR_RADIUS && self.near_cells.contains(&((origin.x / 4096.0).floor() as i32, (origin.y / 4096.0).floor() as i32));
            if d - reach > if far { ACTOR_DISTANCE.max(light.fog_far) } else { ACTOR_DISTANCE } {
                continue;
            }
            let (Some(sk), Some(m)) = (self.skeleton_async(&o.skeleton, spawn), self.model(r, &o.model, spawn)) else { continue };
            let scale = o.world.x_axis.truncate().length();
            let rad = m.radius * scale;
            // (A door until its far stand-in is sure to be there: `cooked::draw_world`.)
            let most = if rad < SMALL_RADIUS { SMALL_DISTANCE } else if rad < DOOR_RADIUS { LOOSE_DISTANCE } else if rad < BIG_RADIUS { LOOSE_DISTANCE.max(self.medium_reach + STAND_IN_MORE) } else { f32::MAX };
            if d > most {
                continue;
            }
            let reach = (m.center.length() + m.radius) * scale;
            if !planes.iter().all(|pl| pl.truncate().dot(origin) + pl.w >= -reach) {
                continue;
            }
            let world = self.object_pose(&sk, o, Some(spawn)).unwrap_or_else(|| compose(&sk, &sk.bind_local));
            let mut pal = Vec::with_capacity(m.palette.len() * 12);
            for &b in &m.palette {
                let k = world.get(b).copied().unwrap_or(Affine3A::IDENTITY) * sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY);
                let mm = Mat4::from(k);
                for row in 0..3 {
                    let r4 = mm.row(row);
                    pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
                }
            }
            if !sane_palette(&pal) || !o.world.is_finite() {
                continue;
            }
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            let light = &crate::lamps::lit(light, &lamps, o.world.transform_point3(m.center));
            self.stats.triangles += unsafe { draw_model(r, &self.programs, &m, &pal, viewproj, &o.world, camera, light, None, None) };
        }
        self.animated = animated;
        // The flashes last: they add their light to what stands behind them.
        for (name, at) in glows {
            let Some(m) = self.model(r, &name, spawn) else { continue };
            if !drew_any {
                unsafe { begin(r) };
                drew_any = true;
            }
            self.stats.triangles += unsafe { draw_model(r, &self.programs, &m, &ONE_BONE, viewproj, &at, camera, light, None, None) };
        }
        if drew_any {
            unsafe { finish(r) };
        }
    }

    /// An animated object's bones in its model's space, posed by its clip (a clip not read
    /// yet is asked for with `spawn`, else only looked up): None while it is not in.
    fn object_pose(&mut self, sk: &SkelRt, o: &AnimObject, spawn: Option<&dyn Fn(Box<dyn FnOnce() + Send>)>) -> Option<Vec<Affine3A>> {
        let mut local = sk.bind_local.clone();
        if let Some((c, t, clamp)) = &o.clip {
            let a = match spawn {
                Some(sp) => self.anim_async(c, sp)?,
                None => self.anims.get(c).cloned().flatten()?,
            };
            if *clamp {
                layer_idle(&mut local, &a, *t, 1.0, None);
            } else {
                sample_into(&mut local, &a, *t, None, None);
            }
        }
        // The root node's own transform is the placement's, not added to it (NVForever
        // world.md §4, as the static models are cooked, `nvv_mesh`): taken back out of
        // every bone under it. Rivet City's RCSmDoor01 has a root turned 90 degrees (and
        // its NonAccum node another 90): drawn with both, the doors stood a quarter turn
        // across their doorways, turned about their middles (2026-12-10).
        let mut world = compose(sk, &local);
        let roots: Vec<Option<Affine3A>> = (0..sk.parents.len())
            .map(|b| {
                let mut r = b;
                while let Some(p) = sk.parents[r].filter(|&p| p < r) {
                    r = p;
                }
                (local[r] != Affine3A::IDENTITY).then(|| local[r].inverse())
            })
            .collect();
        for (w, inv) in world.iter_mut().zip(&roots) {
            if let Some(inv) = inv {
                *w = *inv * *w;
            }
        }
        Some(world)
    }

    /// Animated object `k`'s bones in the world as it is drawn now (its collision follows
    /// them), None while its skeleton or clip is not in: asked for with `spawn` (what the
    /// player stands on is solid whether or not it was drawn yet), else left to the draw.
    pub fn object_bones(&mut self, k: usize, spawn: Option<&dyn Fn(Box<dyn FnOnce() + Send>)>) -> Option<Vec<Mat4>> {
        let o = self.animated.get(k)?.clone();
        let sk = match spawn {
            Some(sp) => self.skeleton_async(&o.skeleton, sp)?,
            None => self.skeletons.get(&o.skeleton).cloned().flatten()?,
        };
        let world = self.object_pose(&sk, &o, spawn)?;
        Some(world.iter().map(|b| o.world * Mat4::from(*b)).collect())
    }
}

/// Animated objects from this radius on (a door's leaf) have a stand-in from afar (`nvv-mid`),
/// drawn once the middle of their chunk is `CHUNK_MORE` past the middling things' reach. A
/// chunk's corner is 724 from its middle: they themselves are drawn that much farther yet.
const DOOR_RADIUS: f32 = 40.0;
const STAND_IN_MORE: f32 = crate::cooked::CHUNK_MORE + 750.0;

/// Animated objects smaller than this radius are drawn within [`LOOSE_DISTANCE`], bigger
/// ones (gates, reflectors) within [`ACTOR_DISTANCE`] [design].
const BIG_RADIUS: f32 = 250.0;

/// Loose objects are drawn within this many units of the camera, and those smaller than
/// [`SMALL_RADIUS`] within [`SMALL_DISTANCE`] [design: a cup is a few pixels beyond it].
pub const LOOSE_DISTANCE: f32 = 3500.0;
const SMALL_RADIUS: f32 = 12.0;
/// A piece of scenery with this radius is drawn from a loaded cell as far as the fog
/// (`nvv_cook::MEDIUM_RADIUS`).
const FAR_RADIUS: f32 = 500.0;

/// Whether a big piece placed at `origin` (its sphere `centre`, `rad`) is drawn from
/// `camera`: near its origin as every loose object is, and wherever its cell is loaded (its
/// distant version is left out there), up to its surface at `medium` units, a large one's
/// at `fog` ([`ActorSet::walls`]).
fn wall_in_reach(origin: Vec3, centre: Vec3, rad: f32, camera: Vec3, cells: &[(i32, i32)], medium: f32, fog: f32) -> bool {
    if origin.distance(camera) <= LOOSE_DISTANCE {
        return true;
    }
    let cell = ((origin.x / 4096.0).floor() as i32, (origin.y / 4096.0).floor() as i32);
    let reach = if rad >= FAR_RADIUS { fog } else { medium.min(fog) };
    cells.contains(&cell) && centre.distance(camera) - rad < reach
}
const SMALL_DISTANCE: f32 = 1800.0;

/// Blends two bone transforms: `k` 0 is `a`, 1 is `b`.
/// A bone with a zero scale (or one already broken) cannot be taken apart into scale,
/// turn and place: then the nearer of the two is kept as it is.
fn blend_affine(a: &Affine3A, b: &Affine3A, k: f32) -> Affine3A {
    let (sa, ra, ta) = a.to_scale_rotation_translation();
    let (sb, rb, tb) = b.to_scale_rotation_translation();
    let m = Affine3A::from_scale_rotation_translation(sa.lerp(sb, k), ra.slerp(rb, k), ta.lerp(tb, k));
    if sane_bone(&m) {
        m
    } else if (k >= 0.5 && sane_bone(b)) || !sane_bone(a) {
        *b
    } else {
        *a
    }
}

/// A bone that can be drawn: every number finite, and not flung past any cell or blown up.
/// A broken one (a clip key with a zero turn, a zero scale taken apart in a blend) put
/// NaN or huge numbers in the skinning palette, and the actor's triangles were stretched
/// across the whole screen in flat colours (the Citadel's lab, 2026-12-11; Rivet City's
/// market, 2026-12-09); a broken pose kept for the next fade carried it on.
fn sane_bone(a: &Affine3A) -> bool {
    a.is_finite() && a.translation.length_squared() < 1.0e12 && a.matrix3.x_axis.length_squared() < 1.0e6 && a.matrix3.y_axis.length_squared() < 1.0e6 && a.matrix3.z_axis.length_squared() < 1.0e6
}

/// The turn `u` of the way from `q0` to `q1`, unit length; `q0` (or none) when that
/// cannot be had (a zero or broken key).
fn key_turn(q0: Quat, q1: Quat, u: f32) -> Quat {
    let q = q0.slerp(q1, u);
    if q.is_finite() && q.length_squared() > 1.0e-12 {
        q.normalize()
    } else if q0.is_finite() && q0.length_squared() > 1.0e-12 {
        q0.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// A skinning palette that can be drawn (see [`sane_bone`]).
fn sane_palette(pal: &[f32]) -> bool {
    pal.iter().all(|v| v.is_finite() && v.abs() < 1.0e6)
}

/// The bone named `name`, if the skeleton has it.
fn bone(sk: &SkelRt, name: &str) -> Option<usize> {
    sk.names.iter().position(|n| n == name)
}

/// The turn (in the actor's space) that brings the head's ahead toward `target` (a point
/// in the actor's space), None past [`LOOK_LIMIT`] (behind it) or without a head.
fn look_rotation(sk: &SkelRt, world: &[Affine3A], target: Vec3) -> Option<glam::Quat> {
    // A Protectron's head is fixed to its body and its dome sits on it: turned as a person's
    // is, the head moved by itself and the dome sat crooked [owner 2026-12-24]. Only its
    // skeleton has this bone.
    if bone(sk, "Bip01 Head Dome").is_some() {
        return None;
    }
    let head = bone(sk, "Bip01 Head")?;
    let w = world.get(head)?;
    // The head's ahead in its own space, from the bind pose (where the body faces +Y).
    let ahead_local = sk.inv_bind_world.get(head)?.transform_vector3(Vec3::Y).normalize_or_zero();
    let ahead = w.transform_vector3(ahead_local).normalize_or_zero();
    let to = (target - Vec3::from(w.translation)).normalize_or_zero();
    if ahead == Vec3::ZERO || to == Vec3::ZERO {
        return None;
    }
    let q = glam::Quat::from_rotation_arc(ahead, to);
    (q.angle_between(glam::Quat::IDENTITY) <= LOOK_LIMIT).then_some(q)
}

/// Turns the neck (two fifths) and the head (the rest) by `q`, the bones under each with
/// them.
fn turn_head(sk: &SkelRt, world: &mut [Affine3A], q: glam::Quat) {
    let under = |b: usize, root: usize| {
        let mut x = Some(b);
        for _ in 0..64 {
            match x {
                Some(y) if y == root => return true,
                Some(y) => x = sk.parents.get(y).copied().flatten(),
                None => return false,
            }
        }
        false
    };
    let parts = [("Bip01 Neck1", 0.4), ("Bip01 Head", 1.0)];
    let mut done = glam::Quat::IDENTITY;
    for (name, share) in parts {
        let Some(root) = bone(sk, name) else { continue };
        // What is left of the turn for this bone after the ones above it.
        let step = done.inverse() * glam::Quat::IDENTITY.slerp(q, share);
        done *= step;
        let pivot: Vec3 = world[root].translation.into();
        let m = Affine3A::from_translation(pivot) * Affine3A::from_quat(step) * Affine3A::from_translation(-pivot);
        for b in 0..world.len() {
            if under(b, root) {
                world[b] = m * world[b];
            }
        }
    }
}

/// Turns the head (and the bones under it) by `[pitch, roll, yaw]` in its own frame as it
/// faces now: pitch tips it up, roll tips its top to its right, yaw turns it to its right
/// (NVForever lipsync.md §3.3, §5.1).
fn nod_head(sk: &SkelRt, world: &mut [Affine3A], [pitch, roll, yaw]: [f32; 3]) {
    let Some(head) = bone(sk, "Bip01 Head") else { return };
    let (Some(w), Some(inv)) = (world.get(head).copied(), sk.inv_bind_world.get(head)) else { return };
    let ahead = w.transform_vector3(inv.transform_vector3(Vec3::Y)).normalize_or_zero();
    let up0 = w.transform_vector3(inv.transform_vector3(Vec3::Z)).normalize_or_zero();
    let right = ahead.cross(up0).normalize_or_zero();
    if right == Vec3::ZERO {
        return;
    }
    let up = right.cross(ahead);
    let frame = glam::Quat::from_mat3(&glam::Mat3::from_cols(right, ahead, up));
    let local = glam::Quat::from_rotation_z(-yaw) * glam::Quat::from_rotation_x(pitch) * glam::Quat::from_rotation_y(roll);
    let q = frame * local * frame.inverse();
    let pivot: Vec3 = w.translation.into();
    let m = Affine3A::from_translation(pivot) * Affine3A::from_quat(q) * Affine3A::from_translation(-pivot);
    for b in 0..world.len() {
        let mut x = Some(b);
        let mut under = false;
        for _ in 0..64 {
            match x {
                Some(y) if y == head => {
                    under = true;
                    break;
                }
                Some(y) => x = sk.parents.get(y).copied().flatten(),
                None => break,
            }
        }
        if under {
            world[b] = m * world[b];
        }
    }
}

/// Puts a ragdoll's bones (world matrices) into a pose in the actor's space: those bones
/// where the bodies are, the others kept where they hang from their parents.
fn apply_ragdoll(sk: &SkelRt, world: &mut [Affine3A], rag: &[(usize, Mat4)], world_m: &Mat4) {
    let inv = Affine3A::from_mat4(world_m.inverse());
    let mut set: Vec<Option<Affine3A>> = vec![None; world.len()];
    for (b, m) in rag {
        if *b < set.len() {
            set[*b] = Some(inv * Affine3A::from_mat4(*m));
        }
    }
    let before = world.to_vec();
    for b in 0..world.len() {
        if let Some(m) = set[b] {
            world[b] = m;
        } else if let Some(p) = sk.parents[b].filter(|&p| p < b) {
            // Its place under its parent as the clip had it.
            let local = before[p].inverse() * before[b];
            world[b] = world[p] * local;
        }
    }
}

/// A skeleton's bones in the actor's space (bind locals, the clip's bones replaced at `t`
/// seconds, composed down the skeleton).
fn pose(sk: &SkelRt, anim: Option<&AnimRt>, t: f32) -> Vec<Affine3A> {
    pose_over(sk, anim, t, None)
}

/// A skeleton file as the draw uses it.
fn skel_rt(f: &SkeletonFile) -> SkelRt {
    let parents: Vec<Option<usize>> = f.bones.iter().map(|b| b.parent.map(|p| p as usize)).collect();
    let bind_local: Vec<Affine3A> = f.bones.iter().map(|b| affine(&b.bind)).collect();
    let mut world: Vec<Affine3A> = Vec::with_capacity(bind_local.len());
    for (i, l) in bind_local.iter().enumerate() {
        let w = match parents[i] {
            Some(p) if p < i => world[p] * *l,
            _ => *l,
        };
        world.push(w);
    }
    let find = |n: &str| f.bones.iter().position(|b| b.name.eq_ignore_ascii_case(n));
    let weapon_bone = find("Weapon").or_else(|| find("Bip01 R Hand"));
    let mut upper = vec![false; parents.len()];
    for b in 0..parents.len() {
        upper[b] = f.bones[b].name == "Bip01 Spine" || parents[b].is_some_and(|p| p < b && upper[p]);
    }
    let orig_bind_local = bind_local.clone();
    SkelRt { parents, bind_local, orig_bind_local, inv_bind_world: world.iter().map(|w| w.inverse()).collect(), weapon_bone, names: f.bones.iter().map(|b| b.name.clone()).collect(), upper, accum: find("Bip01") }
}

/// Sets the bones clip `a` keys at `t` seconds (looping) in `local`; with `mask`, only the
/// bones it marks.
fn sample_into(local: &mut [Affine3A], a: &AnimRt, t: f32, mask: Option<&[bool]>, accum: Option<usize>) {
    let n = a.frames.len();
    let f = (t * a.fps).rem_euclid((n.max(2) - 1) as f32);
    let (f0, u) = (f.floor() as usize, f.fract());
    let f1 = (f0 + 1).min(n - 1);
    for (k, &b) in a.bones.iter().enumerate() {
        if b >= local.len() || mask.is_some_and(|m| !m.get(b).copied().unwrap_or(false)) {
            continue;
        }
        let (p0, p1) = (&a.frames[f0][k], &a.frames[f1][k]);
        let q0 = Quat::from_xyzw(p0.q[1], p0.q[2], p0.q[3], p0.q[0]);
        let q1 = Quat::from_xyzw(p1.q[1], p1.q[2], p1.q[3], p1.q[0]);
        let mut tr = Vec3::from(p0.t).lerp(Vec3::from(p1.t), u);
        if Some(b) == accum {
            // The clip's travel taken out (its first key's place kept), its rise and fall kept.
            let first = Vec3::from(a.frames[0][k].t);
            tr.x = first.x;
            tr.y = first.y;
        }
        let m = Affine3A::from_scale_rotation_translation(Vec3::splat(p0.s), key_turn(q0, q1, u), tr);
        if sane_bone(&m) {
            local[b] = m;
        }
    }
}

/// An idle clip at `t` laid over the bones it moves with weight `w`; held at its last
/// frame past its end (a one-shot idle holds its last pose while it fades out).
fn layer_idle(local: &mut [Affine3A], a: &AnimRt, t: f32, w: f32, accum: Option<usize>) {
    let n = a.frames.len();
    if w <= 0.001 || n == 0 {
        return;
    }
    let f = (t * a.fps).clamp(0.0, (n - 1) as f32);
    let (f0, u) = (f.floor() as usize, f.fract());
    let f1 = (f0 + 1).min(n - 1);
    for (k, &b) in a.bones.iter().enumerate() {
        if b >= local.len() {
            continue;
        }
        let (p0, p1) = (&a.frames[f0][k], &a.frames[f1][k]);
        let q0 = Quat::from_xyzw(p0.q[1], p0.q[2], p0.q[3], p0.q[0]);
        let q1 = Quat::from_xyzw(p1.q[1], p1.q[2], p1.q[3], p1.q[0]);
        let mut tr = Vec3::from(p0.t).lerp(Vec3::from(p1.t), u);
        if Some(b) == accum {
            let first = Vec3::from(a.frames[0][k].t);
            tr.x = first.x;
            tr.y = first.y;
        }
        let pose = Affine3A::from_scale_rotation_translation(Vec3::splat(p0.s), key_turn(q0, q1, u), tr);
        if !sane_bone(&pose) {
            continue;
        }
        local[b] = if w >= 0.999 { pose } else { blend_affine(&local[b], &pose, w) };
    }
}

/// [`pose`] with a second clip laid over the first's upper body (`over`: the clip and its
/// time).
fn pose_over(sk: &SkelRt, anim: Option<&AnimRt>, t: f32, over: Option<(&AnimRt, f32, bool)>) -> Vec<Affine3A> {
    compose(sk, &pose_locals(sk, anim, t, over))
}

/// The bones of a clip at `t` (with `over` laid over the upper body) in their parents' space.
fn pose_locals(sk: &SkelRt, anim: Option<&AnimRt>, t: f32, over: Option<(&AnimRt, f32, bool)>) -> Vec<Affine3A> {
    let mut local = sk.bind_local.clone();
    if let Some(a) = anim {
        sample_into(&mut local, a, t, None, sk.accum);
    }
    if let Some((a, t2, whole)) = over {
        sample_into(&mut local, a, t2, (!whole).then_some(sk.upper.as_slice()), sk.accum);
    }
    local
}

/// Bones in their parents' space composed down the skeleton into the actor's space.
fn compose(sk: &SkelRt, local: &[Affine3A]) -> Vec<Affine3A> {
    let mut world: Vec<Affine3A> = Vec::with_capacity(local.len());
    for (b, l) in local.iter().enumerate() {
        let w = match sk.parents[b] {
            Some(par) if par < b => world[par] * *l,
            _ => *l,
        };
        world.push(w);
    }
    world
}

/// Uploads a cooked model and the textures it names that are not up yet.
/// Where reading models went since the start, microseconds: the file read, its unpacking and
/// parsing, its textures' reads; and the KiB read.
pub static MODEL_READ_US: [std::sync::atomic::AtomicU64; 4] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// A model's file and its textures' bytes, as read from the cooked folder.
pub type ModelRead = Option<(ModelFile, Vec<(String, Option<Vec<u8>>)>)>;

/// Time spent loading in place (the player's rigs at boot), microseconds: models read and
/// unpacked, models uploaded, clips read and parsed; and how many files.
pub static SYNC_LOAD_US: [std::sync::atomic::AtomicU64; 4] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

fn free_model_rt(r: &mut Renderer, m: ModelRt) {
    for p in m.batches {
        r.delete_part(p);
    }
    for id in m.tex_ids {
        r.textures.release(id);
    }
}

/// The mean of the colours of `vertices` (as `nvv_cooked::actors::pack_vertex` lays them), from
/// some fifty of them, 0 to 1.
fn mean_colour(vertices: &[u8]) -> Option<[f32; 3]> {
    const COLOUR: usize = 24;
    let n = vertices.len() / fmt::VERTEX_BYTES;
    let step = (n / 50).max(1);
    let mut sum = [0u32; 3];
    let mut count = 0;
    for v in vertices.chunks_exact(fmt::VERTEX_BYTES).step_by(step) {
        for (s, c) in sum.iter_mut().zip(&v[COLOUR..]) {
            *s += *c as u32;
        }
        count += 1;
    }
    (count > 0).then(|| sum.map(|s| s as f32 / (count * 255) as f32))
}

fn upload_model(r: &mut Renderer, dir: Option<&Path>, f: &ModelFile, tex: &[(String, Option<Vec<u8>>)], streamed: bool, custom: bool) -> ModelRt {
    let tex_ids: Vec<Option<usize>> = f
        .textures
        .iter()
        .map(|n| {
            let known = if streamed { r.textures.lookup_shared(n) } else { r.textures.lookup(n) };
            if let Some(k) = known {
                return k;
            }
            let from_slice = tex.iter().find(|(t, _)| t == n).and_then(|(_, b)| b.as_deref());
            let fallback = if from_slice.is_none() { dir.and_then(|d| nvv_cooked::read_texture(d, n)) } else { None };
            let bytes = from_slice.or(fallback.as_deref())?;
            let gl = &r.gl;
            if streamed {
                r.textures.load_dds_streamed(gl, n, bytes, 0)
            } else {
                r.textures.load_dds(gl, n, bytes, 0)
            }
        })
        .collect();
    let retained_tex: Vec<usize> = if streamed {
        let mut ids: Vec<usize> = tex_ids.iter().flatten().copied().collect();
        ids.sort_unstable();
        ids.dedup();
        for &id in &ids {
            r.textures.retain(id);
        }
        ids
    } else {
        Vec::new()
    };
    let mut batches = Vec::new();
    // Opaque and tested batches first, then blended, then additive: a see-through batch
    // drawn before what is behind it in the same model hid it (Victor's face under its
    // screen's noise).
    let mut order: Vec<_> = f.batches.iter().enumerate().collect();
    order.sort_by_key(|(_, b)| match b.alpha & 0x0F {
        0 | 1 => 0,
        4 => 2,
        _ => 1,
    });
    let mut unlit = Vec::new();
    let mut skin = Vec::new();
    let mut tones = [None; 2];
    let mut file_index = Vec::new();
    let mut file_batches: Vec<(Option<usize>, Alpha)> = Vec::new();
    for b in &f.batches {
        let alpha = match b.alpha & 0x0F {
            1 => Alpha::Test(b.alpha_ref),
            2 | 3 => Alpha::Blend,
            4 => Alpha::Add,
            _ => Alpha::Opaque,
        };
        file_batches.push((tex_ids.get(b.texture as usize).copied().flatten(), alpha));
    }
    for (fi, b) in order {
        // A dismemberment cap is drawn only where its part is gone (`cut_begin`).
        if b.alpha & fmt::ALPHA_CAP != 0 {
            continue;
        }
        let alpha = match b.alpha & 0x0F {
            1 => Alpha::Test(b.alpha_ref),
            2 | 3 => Alpha::Blend,
            4 => Alpha::Add,
            _ => Alpha::Opaque,
        };
        let tex = tex_ids.get(b.texture as usize).copied().flatten();
        let none = [Vec::new(), Vec::new()];
        if let Ok(mut p) = r.upload_actor_coarse(&b.vertices, &b.indices, f.coarse.get(fi).unwrap_or(&none), tex, alpha) {
            p.both = crate::both_sides(f.textures.get(b.texture as usize).map(String::as_str));
            batches.push(p);
            unlit.push(b.alpha & 0x10 != 0);
            let kind = if b.alpha & 0x20 != 0 { 1 } else if b.alpha & 0x40 != 0 { 2 } else { 0 };
            if kind > 0 && tones[kind - 1].is_none() {
                tones[kind - 1] = mean_colour(&b.vertices);
            }
            skin.push(kind as u8);
            file_index.push(fi);
        }
    }
    let (lo, hi) = (Vec3::from(f.min), Vec3::from(f.max));
    let size = hi - lo;
    // The narrower horizontal dimension avoids counting arms or tails as body width.
    let body_size = ((size.z * 0.17).max(size.x.min(size.y) * 0.375), size.z);
    ModelRt { palette: f.palette.iter().map(|&p| p as usize).collect(), batches, tex_ids: retained_tex, custom, file_index, unlit, skin, tones, center: (lo + hi) * 0.5, radius: size.length() * 0.5, thin: size.min_element() < SHEET, body_size, additive: f.batches.iter().any(|b| b.alpha & 0x0F == 3), file_batches }
}

/// Turns on the skinning attributes before the first skinned model of a pass.
unsafe fn begin(r: &Renderer) {
    use glow::HasContext;
    r.gl.enable_vertex_attrib_array(ATTR_BONES);
    r.gl.enable_vertex_attrib_array(ATTR_WEIGHTS);
    r.gl.depth_mask(true);
}

unsafe fn finish(r: &mut Renderer) {
    use glow::HasContext;
    r.gl.disable_vertex_attrib_array(ATTR_BONES);
    r.gl.disable_vertex_attrib_array(ATTR_WEIGHTS);
    r.gl.disable(glow::BLEND);
    r.release_program();
}

/// Draws one model with its palette (3 rows of 4 floats per slot); returns its triangles.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
unsafe fn draw_model(r: &mut Renderer, programs: &[(glow::Program, Uniforms); 2], m: &ModelRt, pal: &[f32], viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, tex_override: Option<glow::Texture>, face: Option<&[(usize, GpuPart)]>) -> u64 {
    draw_model_skin(r, programs, m, pal, viewproj, world_m, camera, light, tex_override, &SkinLook::default(), face, Skins::default(), None)
}

/// From how far a model's cut-down copies are drawn, and the size of what they merge (game
/// units): about two pixels each on the Vita's screen, 0.85 and 0.36 pixels to a unit there
/// at the widest view (compared at that size on five Fallout 3 outfits: 28 to 44 % and 52 to
/// 64 % fewer triangles, the pictures all but the same). A person is some 20,000 triangles, more than their picture has pixels
/// across the street, and a room of them was half of what the GPU had to do (device log
/// 2026-12-24: 68,000 for three).
const COARSE: [(f32, f32); 2] = [(500.0, 2.5), (1200.0, 6.0)];

/// Which copy of `m` to draw: 0 the whole, else 1 + an index into [`COARSE`]. A narrower view
/// (aiming, a scope, V.A.T.S.) counts as nearer.
fn detail_level(viewproj: &Mat4, world_m: &Mat4, m: &ModelRt, camera: Vec3) -> usize {
    let scale = world_m.x_axis.truncate().length();
    if !(scale > 0.0) {
        return 0;
    }
    let far = world_m.transform_point3(m.center).distance(camera) - m.radius * scale;
    // How much the view magnifies: 1.57 at the 65 degrees outside of any zoom.
    let zoom = viewproj.row(1).truncate().length() / 1.57;
    // A model drawn larger than it was made has its detail larger too.
    let far = far / (zoom.max(0.1) * scale.max(1.0));
    COARSE.iter().rposition(|c| far >= c.0).map_or(0, |k| k + 1)
}

/// A wearer's own skins, for the skin a worn model shows: the body's and the hands' textures,
/// and the colour of each.
#[derive(Clone, Copy, Default)]
struct Skins {
    textures: [Option<usize>; 2],
    tones: [Option<[f32; 3]>; 2],
}

impl Skins {
    /// The colour of skin of `kind` (1 the body's, 2 the hands', 0 no skin).
    fn tone(&self, kind: u8) -> Option<[f32; 3]> {
        match kind {
            1 => self.tones[0],
            2 => self.tones[1].or(self.tones[0]),
            _ => None,
        }
    }
}

#[derive(Default)]
struct SkinLook {
    tint: Option<[f32; 3]>,
    glow: Option<([f32; 4], [f32; 4])>,
    /// How see-through (1 - the script's actor alpha): 0 draws it as it is.
    fade: f32,
    /// How far it is pulled toward the eye (`GpuPart::pull`'s steps): a thing as thin as a
    /// sheet of paper, lying on another.
    pull: u8,
}

/// [`draw_model`] with the wearer's skins (body, hands: texture ids) on a worn model's skin
/// batches.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_model_skin(r: &mut Renderer, programs: &[(glow::Program, Uniforms); 2], m: &ModelRt, pal: &[f32], viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, tex_override: Option<glow::Texture>, look: &SkinLook, face: Option<&[(usize, GpuPart)]>, skins: Skins, cut_set: Option<&CutSet>) -> u64 {
    use glow::HasContext;
    let mut tris = 0;
    // V.A.T.S.'s light on the picked part only for one it is on: it was worked out
    // for every vertex of everyone in sight and then left out.
    let lighter = if look.glow.is_some() { None } else if pal.len() == ONE_BONE.len() { r.rigid_programs } else { r.skin_programs };
    let programs = lighter.as_ref().unwrap_or(programs);
    let level = detail_level(viewproj, world_m, m, camera);
    let straight = crate::fronts_only() && crate::keeps_turn(&(*viewproj * *world_m));
    let gl = &r.gl;
    // The batches to draw: the model's (with an actor's own copies where it has them, and
    // some left out), then the caps of what is gone.
    let mut items: Vec<(&GpuPart, bool, u8)> = Vec::with_capacity(m.batches.len() + 2);
    for (k, part) in m.batches.iter().enumerate() {
        let fbi = m.file_index.get(k).copied();
        if cut_set.is_some_and(|c| fbi.is_some_and(|f| c.hide.contains(&f))) {
            continue;
        }
        // A speaking face's own copy of this batch, when it has one.
        let part = face.and_then(|f| f.iter().find(|(fb, _)| Some(fb) == m.file_index.get(k))).map_or(part, |(_, p)| p);
        let part = cut_set.and_then(|c| c.parts.iter().find(|(fb, _)| Some(*fb) == fbi)).map_or(part, |(_, p)| p);
        items.push((part, m.unlit.get(k).copied().unwrap_or(false), m.skin.get(k).copied().unwrap_or(0)));
    }
    if let Some(c) = cut_set {
        for (fb, p) in &c.parts {
            if !m.file_index.contains(fb) {
                items.push((p, false, 0));
            }
        }
    }
    for (part, unlit, skin_kind) in items {
        let cut = matches!(part.alpha, Alpha::Test(_));
        let (program, u) = &programs[cut as usize];
        gl.use_program(Some(*program));
        gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
        gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &world_m.to_cols_array());
        gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
        gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
        // An unlit batch shows its texture as it is: no sun, full ambient.
        if unlit {
            gl.uniform_3_f32(u.sun_col.as_ref(), 0.0, 0.0, 0.0);
            gl.uniform_3_f32(u.ambient.as_ref(), 1.0, 1.0, 1.0);
        } else {
            gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
            gl.uniform_3_f32(u.ambient.as_ref(), light.ambient.x, light.ambient.y, light.ambient.z);
        }
        gl.uniform_3_f32(u.fog_col.as_ref(), light.fog_col.x, light.fog_col.y, light.fog_col.z);
        gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
        gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
        gl.uniform_1_i32(u.tex.as_ref(), 0);
        crate::set_grade(gl, &u.grade, &light.grade);
        crate::set_point(gl, &u.point, &u.point_col, light);
        // Added light (a laser's beam, a flash, a jet's flame) fades out with distance, not
        // into the fog's colour, which added on top washed it out; nor does the picture's
        // own lift belong in it. Unlit, no lamp shines on it either.
        if part.alpha == Alpha::Add || (m.additive && part.alpha.blended()) {
            gl.uniform_3_f32(u.fog_col.as_ref(), 0.0, 0.0, 0.0);
            gl.uniform_3_f32(u.grade[3].as_ref(), 0.0, 0.0, 0.0);
        }
        if unlit {
            gl.uniform_3_f32(u.point_col.as_ref(), 0.0, 0.0, 0.0);
        }
        gl.uniform_4_f32_slice(u.pal.as_ref(), pal);
        match &look.glow {
            Some((mask, c)) => {
                gl.uniform_4_f32(u.hl.as_ref(), mask[0], mask[1], mask[2], mask[3]);
                gl.uniform_4_f32(u.hlcol.as_ref(), c[0], c[1], c[2], c[3]);
            }
            None => {
                gl.uniform_4_f32(u.hl.as_ref(), 0.0, 0.0, 0.0, 0.0);
                gl.uniform_4_f32(u.hlcol.as_ref(), 0.0, 0.0, 0.0, 0.0);
            }
        }
        // Skin that shows from clothes made for anyone (an open neck, bare arms) in the
        // wearer's own colour: it was the pale one the clothes were cooked in.
        let tint = skins.tone(skin_kind).or(look.tint).map_or([0.0; 4], |c| [c[0], c[1], c[2], 1.0]);
        gl.uniform_4_f32(u.skin_tint.as_ref(), tint[0], tint[1], tint[2], tint[3]);
        let alpha_ref = match part.alpha {
            Alpha::Test(t) => t as f32 / 255.0,
            _ => -1.0,
        };
        gl.uniform_1_f32(u.pull.as_ref(), look.pull as f32 * crate::DECAL_PULL);
        let opacity = (1.0 - look.fade).clamp(0.0, 1.0);
        gl.uniform_1_f32(u.opacity.as_ref(), opacity);
        // A cut-out's edge where it was, the alpha being lowered with the rest.
        gl.uniform_1_f32(u.alpha_ref.as_ref(), if alpha_ref > 0.0 { alpha_ref * opacity } else { alpha_ref });
        gl.uniform_1_f32(u.tex_alpha.as_ref(), 1.0);
        if opacity < 1.0 && !part.alpha.blended() {
            // See-through by script: blended over what is behind, leaving the depth as it
            // was (its own far side shows through, as a hologram's does).
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
        } else if part.alpha.blended() {
            // Additive: the whole model (a muzzle flash, code 3) or this batch (code 4: a
            // Securitron's screen noise and glass).
            let additive = m.additive || part.alpha == Alpha::Add;
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, if additive { glow::ONE } else { glow::ONE_MINUS_SRC_ALPHA });
            gl.depth_mask(!additive);
        } else {
            gl.disable(glow::BLEND);
            gl.depth_mask(true);
        }
        let own = match skin_kind {
            1 => skins.textures[0],
            2 => skins.textures[1].or(skins.textures[0]),
            _ => None,
        };
        // No texture at all (see-through or not): an effect drawn with a shader of its own
        // (a Mister Gutsy's jet), a white sheet here; left out.
        let textured = own.or(part.texture).is_some();
        if tex_override.is_none() && (crate::see_through_untextured(part.alpha, textured) || crate::untextured_solid(part.alpha, textured)) {
            r.stats.skipped_untextured += 1;
            continue;
        }
        let tex = tex_override.unwrap_or_else(|| own.or(part.texture).map_or(r.textures.white(), |i| r.textures.get(i)));
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        crate::bind_part(gl, part);
        let (first, count) = part.detail(level);
        // Not one that is seen through: its far side shows.
        let front = straight && !part.both && opacity >= 1.0;
        if r.culling != front {
            match front {
                true => gl.enable(glow::CULL_FACE),
                false => gl.disable(glow::CULL_FACE),
            }
            r.culling = front;
        }
        if front {
            r.fronts += (count / 3) as u64;
        }
        gl.draw_elements(glow::TRIANGLES, count, part.index_type, first * 2);
        r.stats.draws += 1;
        r.stats.triangles += (count / 3) as u64;
        tris += (count / 3) as u64;
    }
    tris
}

/// A model held in front of the camera (the player's weapon): one bone at identity, drawn
/// last over a cleared depth buffer with its own projection, so it never sinks into walls.
pub struct ViewModel {
    model: ModelRt,
    programs: [(glow::Program, Uniforms); 2],
    pub triangles: u64,
}

/// Identity palette for one slot.
const ONE_BONE: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

impl ViewModel {
    /// Reads `actors/models/<name>` under the cooked folder `dir` and uploads it.
    pub fn load(r: &mut Renderer, dir: &Path, name: &str) -> Result<ViewModel, String> {
        let (f, tex) = ActorSet::read_model(dir, name).ok_or_else(|| format!("cannot read model {name}"))?;
        let programs = shared_programs(r)?;
        let model = upload_model(r, Some(dir), &f, &tex, false, false);
        let triangles = model.batches.iter().map(|b| b.triangles() as u64).sum();
        Ok(ViewModel { model, programs, triangles })
    }

    /// Replaces the held weapon model while reusing the compiled shader programs and freeing
    /// the previous model's vertex/index buffers.
    pub fn set_model(&mut self, r: &mut Renderer, dir: &Path, name: &str) -> Result<(), String> {
        let (f, tex) = ActorSet::read_model(dir, name).ok_or_else(|| format!("cannot read model {name}"))?;
        let next = upload_model(r, Some(dir), &f, &tex, false, false);
        let triangles = next.batches.iter().map(|b| b.triangles() as u64).sum();
        let old = std::mem::replace(&mut self.model, next);
        free_model_rt(r, old);
        self.triangles = triangles;
        Ok(())
    }

    /// Frees the model's GPU buffers (shader programs are shared on [`Renderer`]).
    pub fn free(self, r: &mut Renderer) {
        free_model_rt(r, self.model);
    }

    /// Draws the model at `world_m` (model to world), seen from `camera` with `viewproj`.
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting) {
        unsafe {
            use glow::HasContext;
            r.gl.depth_mask(true);
            r.gl.clear(glow::DEPTH_BUFFER_BIT);
            begin(r);
            draw_model(r, &self.programs, &self.model, &ONE_BONE, viewproj, world_m, camera, light, None, None);
            finish(r);
        }
    }
}

/// A model drawn on its own by its own nodes and their sequences' clips, with a camera of
/// its own: the lockpicking screen's lock and bobby pin (`actors/lockpick.txt`, nvv-actors
/// --lockpick) [NVForever lockpicking.md §2.1].
pub struct PosedView {
    sk: SkelRt,
    model: ModelRt,
    programs: [(glow::Program, Uniforms); 2],
    /// Its sequences' clips by name, and each one's length (seconds).
    clips: Vec<(String, AnimRt, f32)>,
}

impl PosedView {
    /// Reads the skeleton, the model and the clips (`(sequence, clip file, length)`) under
    /// the cooked folder `dir` and uploads the model.
    pub fn load(r: &mut Renderer, dir: &Path, skeleton: &str, model: &str, clips: &[(String, String, f32)]) -> Result<PosedView, String> {
        let sk = nvv_cooked::texpak::read_actor_file(dir, "skeletons", skeleton).and_then(|b| SkeletonFile::from_bytes(&b).ok()).ok_or_else(|| format!("cannot read skeleton {skeleton}"))?;
        let (f, tex) = ActorSet::read_model(dir, model).ok_or_else(|| format!("cannot read model {model}"))?;
        let programs = shared_programs(r)?;
        let model = upload_model(r, Some(dir), &f, &tex, false, false);
        let clips = clips
            .iter()
            .filter_map(|(name, file, len)| {
                let a = nvv_cooked::texpak::read_actor_file(dir, "anims", file).and_then(|b| AnimFile::from_bytes(&b).ok()).filter(|a| !a.frames.is_empty())?;
                Some((name.clone(), AnimRt { fps: a.fps.max(1.0), bones: a.bones.iter().map(|&b| b as usize).collect(), frames: a.frames }, *len))
            })
            .collect();
        Ok(PosedView { sk: skel_rt(&sk), model, programs, clips })
    }

    /// Its node called `name` (either case).
    pub fn bone(&self, name: &str) -> Option<usize> {
        self.sk.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// A sequence's length, seconds (0 without it).
    pub fn length(&self, clip: &str) -> f32 {
        self.clips.iter().find(|c| c.0.eq_ignore_ascii_case(clip)).map_or(0.0, |c| c.2)
    }

    /// Every node in the model's space (the root's own transform left out: the model is
    /// placed by the caller), posed by the sequence `clip` at `t` seconds (played once,
    /// held at its end; none or unknown: the stored pose); then each of `moves` (a node,
    /// a matrix in the model's space) put on that node and every node under it.
    pub fn pose(&self, clip: Option<&str>, t: f32, moves: &[(usize, Mat4)]) -> Vec<Mat4> {
        let mut local = self.sk.bind_local.clone();
        for (b, l) in local.iter_mut().enumerate() {
            if self.sk.parents[b].is_none() {
                *l = Affine3A::IDENTITY;
            }
        }
        if let Some(a) = clip.and_then(|c| self.clips.iter().find(|x| x.0.eq_ignore_ascii_case(c))) {
            layer_idle(&mut local, &a.1, t.max(0.0), 1.0, None);
        }
        let mut world: Vec<Mat4> = Vec::with_capacity(local.len());
        for (b, l) in local.iter().enumerate() {
            let parent = self.sk.parents[b].filter(|&p| p < b).map(|p| world[p]);
            let mut w = parent.unwrap_or(Mat4::IDENTITY) * Mat4::from(*l);
            // A moved node's: put on its world once, those under it get it from it.
            if let Some((_, m)) = moves.iter().find(|(n, _)| *n == b) {
                w = *m * w;
            }
            world.push(w);
        }
        world
    }

    /// Draws the model posed as `bones` (from [`PosedView::pose`]) at `world_m`, seen from
    /// `camera` with `viewproj`; `clear_depth`: the depth buffer cleared first (the first
    /// model drawn over the frame).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, world_m: &Mat4, camera: Vec3, light: &Lighting, bones: &[Mat4], clear_depth: bool) {
        let mut pal = Vec::with_capacity(self.model.palette.len() * 12);
        for &b in &self.model.palette {
            let k = bones.get(b).copied().unwrap_or(Mat4::IDENTITY) * Mat4::from(self.sk.inv_bind_world.get(b).copied().unwrap_or(Affine3A::IDENTITY));
            for row in 0..3 {
                let r4 = k.row(row);
                pal.extend_from_slice(&[r4.x, r4.y, r4.z, r4.w]);
            }
        }
        if !sane_palette(&pal) || !world_m.is_finite() {
            return;
        }
        unsafe {
            use glow::HasContext;
            r.gl.enable(glow::DEPTH_TEST);
            r.gl.depth_mask(true);
            if clear_depth {
                r.gl.clear(glow::DEPTH_BUFFER_BIT);
            }
            begin(r);
            draw_model(r, &self.programs, &self.model, &pal, viewproj, world_m, camera, light, None, None);
            finish(r);
        }
    }

    /// Frees the model's GPU buffers.
    pub fn free(self, r: &mut Renderer) {
        free_model_rt(r, self.model);
    }
}

/// World matrix of an actor where the game has it: its placement's x and y rotation, its
/// current z rotation and position, tipped over sideways as it falls dead.
fn state_matrix(p: &Placed, st: &ActorState) -> Mat4 {
    let mut q = p.clone();
    q.pos = (st.pos + Vec3::Z * st.lift).to_array();
    q.rot[2] = st.rot_z;
    let m = placement(&q);
    if st.fall > 0.0 {
        let a = st.fall * std::f32::consts::FRAC_PI_2;
        Mat4::from_translation(st.pos) * Mat4::from_rotation_z(-st.rot_z) * Mat4::from_rotation_y(a) * Mat4::from_rotation_z(st.rot_z) * Mat4::from_translation(-st.pos) * m
    } else {
        m
    }
}

/// World matrix of a placed actor: translation, rotation `Rx(−x)·Ry(−y)·Rz(−z)`, uniform scale
/// (as `crate::placement_matrix`).
fn placement(p: &Placed) -> Mat4 {
    let (sx, cx) = (-p.rot[0]).sin_cos();
    let (sy, cy) = (-p.rot[1]).sin_cos();
    let (sz, cz) = (-p.rot[2]).sin_cos();
    let rx = glam::Mat3::from_cols(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, cx, sx), Vec3::new(0.0, -sx, cx));
    let ry = glam::Mat3::from_cols(Vec3::new(cy, 0.0, -sy), Vec3::new(0.0, 1.0, 0.0), Vec3::new(sy, 0.0, cy));
    let rz = glam::Mat3::from_cols(Vec3::new(cz, sz, 0.0), Vec3::new(-sz, cz, 0.0), Vec3::new(0.0, 0.0, 1.0));
    let r = rx * ry * rz * p.scale;
    Mat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), Vec3::from(p.pos).extend(1.0))
}

/// Compiles the pair of actor skinning shaders once per [`Renderer`] and reuses it across
/// `ActorSet`, `FirstPersonRig`, `PlayerBody`, `PipBoyRig`, and `ViewModel`.
pub(crate) fn shared_programs(r: &mut Renderer) -> Result<[(glow::Program, Uniforms); 2], String> {
    if let Some(cached) = r.actor_programs {
        return Ok(cached);
    }
    let programs = unsafe { [build(r, "#define PICKED\n")?, build(r, "#define PICKED\n#define CUTOUT\n")?] };
    // The same without V.A.T.S.'s light on a picked part.
    r.skin_programs = unsafe { build(r, "").and_then(|a| Ok([a, build(r, "#define CUTOUT\n")?])) }.ok();
    // The same for a model on one bone (loose things, weapons, beams): a palette of one
    // instead of 64, so each of its draws writes about 3 KiB less for the GPU to read.
    // Without them such a model is drawn with the others.
    r.rigid_programs = unsafe { build(r, "#define ONE_BONE\n").and_then(|a| Ok([a, build(r, "#define ONE_BONE\n#define CUTOUT\n")?])) }.ok();
    r.actor_programs = Some(programs);
    Ok(programs)
}

unsafe fn build(r: &Renderer, defines: &str) -> Result<(glow::Program, Uniforms), String> {
    use glow::HasContext;
    let gl = &r.gl;
    let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
    let program = gl.create_program()?;
    if let Err(e) = crate::compile(gl, program, prelude, r.vita, defines, VS, crate::FS) {
        gl.delete_program(program);
        return Err(format!("actor {e}"));
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    Ok((
        program,
        Uniforms {
            viewproj: loc("u_viewproj"),
            model: loc("u_model"),
            camera: loc("u_camera"),
            sun_dir: loc("u_sun_dir"),
            fog_near: loc("u_fog_near"),
            fog_far: loc("u_fog_far"),
            pal: loc("u_pal[0]").or_else(|| loc("u_pal")),
            hl: loc("u_hl"),
            hlcol: loc("u_hlcol"),
            skin_tint: loc("u_skin_tint"),
            pull: loc("u_pull"),
            opacity: loc("u_opacity"),
            tex: loc("u_tex"),
            alpha_ref: loc("u_alpha_ref"),
            tex_alpha: loc("u_tex_alpha"),
            ambient: loc("u_ambient"),
            sun_col: loc("u_sun_col"),
            fog_col: loc("u_fog_col"),
            grade: ["u_grade_r", "u_grade_g", "u_grade_b", "u_grade_off"].map(|n| gl.get_uniform_location(program, n)),
            point: loc("u_point"),
            point_col: loc("u_point_col"),
        },
    ))
}

#[cfg(test)]
mod tests {
    /// A dog's trot of 1.5 s calls for its paws once a round, whatever the frame rate, and
    /// a clip played once for its bark once.
    #[test]
    fn a_clip_calls_for_each_sound_once_a_round() {
        let c = super::ClipCalls { len: 1.5, at: vec![(0.0, 7), (0.1, 2), (0.47, 3), (1.45, 4)] };
        let play = |step: f32, end: f32, round: bool| {
            let (mut got, mut from, mut t) = (Vec::new(), None, 0.0);
            while t < end {
                c.passed(from, t, round, &mut |w| got.push(w));
                from = Some(t);
                t += step;
            }
            got
        };
        assert_eq!(play(1.0 / 30.0, 1.49, true), [7, 2, 3, 4]);
        assert_eq!(play(1.0 / 30.0, 2.99, true), [7, 2, 3, 4, 7, 2, 3, 4]);
        assert_eq!(play(0.2, 1.49, true), [7, 2, 3], "the last is not reached yet");
        // Held on its last frame, or begun again: nothing twice.
        assert_eq!(play(1.0 / 30.0, 4.0, false), [7, 2, 3, 4]);
        let mut back = Vec::new();
        c.passed(Some(1.4), 0.2, false, &mut |w| back.push(w));
        assert!(back.is_empty());
        assert_eq!((super::clip_key("a9c5f4f3cc940b9a.nvk"), super::clip_key("human:a9c5f4f3cc940b9a.nvk"), super::clip_key("tp_x")), (Some(0xa9c5_f4f3_cc94_0b9a), None, None));
    }

    /// Megaton's outer wall (`megatonextwall01`, 3,327 units in radius) from the wasteland:
    /// it went out of sight 3,500 units from its origin while its distant version was left
    /// out for as long as its cell was loaded (device log 2026-12-24).
    /// Whoever comes near is in within a round, whoever leaves is out; a door, a jump of the
    /// camera and the player's own few copies are seen at once.
    /// A bare body cooked in its person's colour gives that colour to the skin their clothes
    /// show; clothes with none of theirs keep their own.
    #[test]
    fn a_wearers_skin_has_their_colour() {
        let mut v = Vec::new();
        for k in 0..200 {
            fmt::pack_vertex(&mut v, [k as f32, 0.0, 0.0], [0.0, 0.0, 1.0], [0.5, 0.5], [130, 104, 77, 255], [0; 4], [1.0, 0.0, 0.0, 0.0]);
        }
        let body = mean_colour(&v).unwrap();
        assert!((body[0] - 130.0 / 255.0).abs() < 1e-4 && (body[1] - 104.0 / 255.0).abs() < 1e-4 && (body[2] - 77.0 / 255.0).abs() < 1e-4, "{body:?}");
        assert_eq!(mean_colour(&[]), None);
        let hands = [0.4, 0.3, 0.2];
        let s = Skins { textures: [None; 2], tones: [Some(body), Some(hands)] };
        assert_eq!((s.tone(0), s.tone(1), s.tone(2)), (None, Some(body), Some(hands)));
        // No hands of their own: the body's.
        assert_eq!(Skins { tones: [Some(body), None], ..s }.tone(2), Some(body));
        assert_eq!(Skins::default().tone(1), None);
    }

    #[test]
    fn those_about_are_found_a_share_at_a_time() {
        let (here, other) = (Place::Exterior(1), Place::Interior(2));
        let n = 3000;
        let mut at: Vec<(Place, Vec3)> = (0..n).map(|i| (if i % 3 == 0 { here } else { other }, Vec3::new(i as f32 * 100.0, 0.0, 0.0))).collect();
        let look = |a: &mut About, at: &[(Place, Vec3)], place: Place, cam: Vec3| a.look(at.len(), place, cam, |i, reach| at[i].0 == place && at[i].1.distance(cam) < reach);
        let all = |at: &[(Place, Vec3)], place: Place, cam: Vec3| -> Vec<usize> { (0..at.len()).filter(|&i| at[i].0 == place && at[i].1.distance(cam) < ACTOR_DISTANCE + ABOUT_ROOM).collect() };
        let sorted = |a: &About| { let mut v = a.list.clone(); v.sort_unstable(); v };
        let mut a = About::default();
        look(&mut a, &at, here, Vec3::ZERO);
        assert_eq!(sorted(&a), all(&at, here, Vec3::ZERO));
        // Walking on, 30 units a frame: nobody within the drawing distance is ever missing.
        let mut cam = Vec3::ZERO;
        for _ in 0..400 {
            cam.x += 30.0;
            look(&mut a, &at, here, cam);
            assert!((0..n).filter(|&i| at[i].0 == here && at[i].1.distance(cam) < ACTOR_DISTANCE).all(|i| a.list.contains(&i)));
        }
        // One comes out of a door beside the player, another goes in by it.
        at[1000] = (here, cam);
        let gone = *a.list.first().unwrap();
        at[gone].0 = other;
        for _ in 0..ABOUT_ROUND {
            look(&mut a, &at, here, cam);
        }
        assert!(a.list.contains(&1000) && !a.list.contains(&gone));
        assert_eq!(sorted(&a), all(&at, here, cam));
        // Elsewhere at once: a door, and a fast travel.
        look(&mut a, &at, other, cam);
        assert_eq!(sorted(&a), all(&at, other, cam));
        look(&mut a, &at, other, Vec3::new(250_000.0, 0.0, 0.0));
        assert_eq!(sorted(&a), all(&at, other, Vec3::new(250_000.0, 0.0, 0.0)));
        // The arms: one copy in, the rest out, another the next frame.
        let mut arms = About::default();
        for k in [0, 7, 3] {
            arms.look(10, here, Vec3::ZERO, |i, _| i == k);
            assert_eq!(arms.list, [k]);
        }
    }

    #[test]
    fn a_big_wall_stands_for_as_long_as_its_distant_version_is_left_out() {
        use super::wall_in_reach;
        use glam::Vec3;
        let (at, rad, fog) = (Vec3::new(1000.0, 1000.0, 0.0), 3327.0, 12_000.0);
        let seen = |x: f32, cells: &[(i32, i32)], rad: f32| wall_in_reach(at, at, rad, Vec3::new(x, 1000.0, 0.0), cells, 6300.0, fog);
        // Every step away while the cell is loaded, to where the fog hides its surface.
        for k in 0..=14 {
            assert!(seen(1000.0 + k as f32 * 1000.0, &[(0, 0), (1, 0)], rad), "{k},000 units away");
        }
        assert!(!seen(17_000.0, &[(0, 0)], rad), "past the fog");
        // The cell not loaded: the distant version stands there instead.
        assert!(!seen(6000.0, &[(1, 0)], rad));
        assert!(seen(3000.0, &[], rad), "close by as before");
        // A middling piece as far as the ones baked into the cell.
        assert!(seen(7000.0, &[(0, 0)], 300.0) && !seen(8000.0, &[(0, 0)], 300.0));
    }

    use super::*;

    /// Exact CPU replica of the GLSL `hl_at` helper in `VS` using IEEE-754 `f32`.
    fn hl_at_cpu(u_hl: [f32; 4], b: f32) -> f32 {
        let g = (b * 0.0625_f32).floor();
        let mut m = if g < 1.5 { if g < 0.5 { u_hl[0] } else { u_hl[1] } } else if g < 2.5 { u_hl[2] } else { u_hl[3] };
        let mut bit = b - g * 16.0;
        if bit >= 8.0 {
            m *= 0.00390625_f32;
            bit -= 8.0;
        }
        if bit >= 4.0 {
            m *= 0.0625_f32;
            bit -= 4.0;
        }
        if bit >= 2.0 {
            m *= 0.25_f32;
            bit -= 2.0;
        }
        if bit >= 1.0 {
            m *= 0.5_f32;
        }
        let q = m.floor();
        q - 2.0 * (q * 0.5_f32).floor()
    }

    #[test]
    fn packed_highlight_mask_round_trips_all_64_bones() {
        // Chain of 64 bones: root 0 -> 1 -> ... -> 63; highlight subtree rooted at bone 23.
        let parents: Vec<Option<usize>> = (0..64usize).map(|i| i.checked_sub(1)).collect();
        let palette: Vec<usize> = (0..64).collect();
        let packed = pack_part_mask(&palette, &parents, Some(23));
        for slot in 0..64 {
            let expected = if slot >= 23 { 1.0 } else { 0.0 };
            assert_eq!(hl_at_cpu(packed, slot as f32), expected, "slot {slot}");
        }
        // Arbitrary alternating / edge-bit pattern (bits 0, 15, 16, 31, 32, 47, 48, 63).
        let u_hl = [0x8001u16 as f32, 0x8001u16 as f32, 0x8001u16 as f32, 0x8001u16 as f32];
        for slot in 0..64 {
            let expected = if slot % 16 == 0 || slot % 16 == 15 { 1.0 } else { 0.0 };
            assert_eq!(hl_at_cpu(u_hl, slot as f32), expected, "edge slot {slot}");
        }
        // All-ones mask (worst case for mantissa bits).
        let all = [65535.0_f32; 4];
        for slot in 0..64 {
            assert_eq!(hl_at_cpu(all, slot as f32), 1.0, "all-ones slot {slot}");
        }
    }

    #[test]
    fn pose_locals_keeps_weapon_rest_when_aim_clip_omits_weapon_bone() {
        let mut sk = SkelRt {
            parents: vec![None, Some(0)],
            bind_local: vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::new(1.0, 2.0, 3.0))],
            orig_bind_local: vec![Affine3A::IDENTITY, Affine3A::from_translation(Vec3::new(1.0, 2.0, 3.0))],
            inv_bind_world: vec![Affine3A::IDENTITY; 2],
            weapon_bone: Some(1),
            names: vec!["Bip01 R Hand".into(), "Weapon".into()],
            upper: vec![true, true],
            accum: None,
        };
        let equip = AnimRt {
            fps: 15.0,
            bones: vec![0, 1],
            frames: vec![
                vec![
                    Pose { t: [0.0; 3], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                    Pose { t: [10.0, 20.0, 30.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                ],
                vec![
                    Pose { t: [0.0; 3], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                    Pose { t: [4.0, 5.0, 6.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 },
                ],
            ],
        };
        // Simulate set_bone_rest_from_clip loading the equip clip's last Weapon pose into bind_local[1].
        if let Some(p) = equip.frames.last().and_then(|f| f.get(1)) {
            sk.bind_local[1] = affine(p);
        }
        // Aim clip only keys bone 0 ("Bip01 R Hand"), leaving bone 1 ("Weapon") unkeyed.
        let aim = AnimRt {
            fps: 15.0,
            bones: vec![0],
            frames: vec![vec![Pose { t: [2.0, 0.0, 0.0], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 }]],
        };
        let local = pose_locals(&sk, Some(&aim), 0.0, None);
        assert_eq!(Vec3::from(local[1].translation), Vec3::new(4.0, 5.0, 6.0));
        // Resetting back to orig_bind_local restores the skeleton's own bind pose.
        sk.bind_local[1] = sk.orig_bind_local[1];
        let local_reset = pose_locals(&sk, Some(&aim), 0.0, None);
        assert_eq!(Vec3::from(local_reset[1].translation), Vec3::new(1.0, 2.0, 3.0));
    }
}

/// `actors/addons.txt` (`nvv-actors --addons`): `<skeleton file> <bone> <model>` lines.
fn read_addons(dir: &Path) -> HashMap<String, Vec<(String, String)>> {
    let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for l in std::fs::read_to_string(dir.join(fmt::ACTOR_DIR).join("addons.txt")).unwrap_or_default().lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if let [skel, bone, model] = f.as_slice() {
            out.entry(skel.to_string()).or_default().push((bone.to_string(), model.to_string()));
        }
    }
    out
}
