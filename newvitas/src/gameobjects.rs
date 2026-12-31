//! The objects that move in place (`actors/objects.txt`, `nvv-actors --objects`): doors
//! that open where they stand, activators that open and close, and the objects scripts
//! play animation groups on (`PlayGroup`: traps, harvestable plants, fans). NVForever's
//! rules say what to play (`Game::anims`: the groups asked, a door's open flag); this plays
//! it (`nvv_game::objanim`), draws them through the renderer (`ActorSet::animated`), plays
//! their sounds and gives the doors' leaves their collision (solid at rest, open or shut;
//! not while they swing: NVForever doors.md §2).

use crate::gamelayer::GameLayer;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::objects::{flags, Kind, Objects};
use nvv_game::objanim::{ObjAnims, Out, Start};
use nvv_render::actors::{ActorSet, AnimObject};

/// How often the game's enabled state of the objects here is read again (seconds).
const ENABLED_EVERY: f32 = 0.5;
/// The objects within this of the camera are played and drawn (the draw reaches 6000),
/// looked at again every NEAR_EVERY seconds.
const NEAR_REACH: f32 = 9000.0;
const NEAR_EVERY: f32 = 1.0;
/// Objects whose collision the player meets: within this many units of the feet (plus
/// the object's own size).
const SOLID_NEAR: f32 = 300.0;

/// Runs a job on a worker.
type Spawn<'a> = &'a dyn Fn(Box<dyn FnOnce() + Send>);

pub struct ObjectDriver {
    pub objs: Objects,
    anims: ObjAnims,
    places: Vec<Option<Place>>,
    worlds: Vec<Mat4>,
    hidden: Vec<bool>,
    /// The place shown and the objects in it (their index in `ActorSet::animated` is
    /// their position here).
    shown: Option<Place>,
    /// The objects of the place shown, and those near the camera among them.
    in_place: Vec<usize>,
    here: Vec<usize>,
    near_in: f32,
    enabled_in: f32,
    /// Requests of objects in no cooked place, and of references that are not objects,
    /// counted for the log.
    pub elsewhere: usize,
    pub played: usize,
    /// The last group logged for each object (a script asking every frame is logged once).
    logged: std::collections::HashMap<u32, u16>,
    /// Each object's collision as last posed, kept while its pose stays as it was
    /// ([`Self::push_posed`]).
    posed: std::cell::RefCell<std::collections::HashMap<usize, Kept<PoseKey>>>,
    /// Whether NVForever's game ran at the last frame.
    ran: bool,
    /// Seconds the player was held for something big whose pose is still being read
    /// ([`Self::hold`]).
    held: f32,
}

/// Collision triangles as last posed, and what they were posed from.
struct Kept<K> {
    key: K,
    /// Times in a row they came out of the same pose ([`POSE_SETTLE`]).
    same: u32,
    tris: Vec<[Vec3; 3]>,
}

impl<K: PartialEq> Kept<K> {
    /// The triangles kept, when they are those of `key`, settled. Never another pose's: what
    /// was kept was handed out for the new pose once it had been asked for often enough, its
    /// clip still on its way from the card. The Rivet City bridge, seen folded away and then
    /// extended, stood there drawn but solid only where it had been (device log 2026-12-25).
    fn settled(&self, key: &K) -> Option<&[[Vec3; 3]]> {
        (self.same >= POSE_SETTLE && self.key == *key).then_some(&self.tris[..])
    }

    /// `tris` posed from `key` just now, after `was`.
    fn next(was: Option<Kept<K>>, key: K, tris: Vec<[Vec3; 3]>) -> Kept<K> {
        let same = was.filter(|w| w.key == key).map_or(0, |w| w.same.saturating_add(1));
        Kept { key, same, tris }
    }
}

/// What an object's pose comes from: its group and the time into it, its door's phase
/// (and the time into a swing), where it stands, its parts knocked loose.
#[derive(Clone, Copy, PartialEq)]
struct PoseKey {
    shown: Option<(usize, u16, u32)>,
    door: Option<(nvv_game::objanim::Phase, u32)>,
    world: [f32; 16],
    loose: usize,
}

/// Times the same pose is worked out before its triangles are kept: a clip's fade into the
/// next goes on in the draw for a moment after the group itself stood still.
const POSE_SETTLE: u32 = 20;
/// The player just put somewhere is held for an object whose pose is not in when it reaches
/// this far (a bridge may be what they stand on), and no longer than this many seconds.
const HOLD_REACH: f32 = 500.0;
const HOLD_MOST: f32 = 3.0;

impl ObjectDriver {
    pub fn load(dir: &std::path::Path) -> ObjectDriver {
        let objs = Objects::load(dir);
        let places = objs.objs.iter().map(|o| nvv_game::loose::parse_place(&o.place)).collect();
        let worlds = objs.objs.iter().map(|o| nvv_game::loose::placement(o.pos, o.rot, o.scale)).collect();
        let hidden = objs.objs.iter().map(|o| o.flags & flags::HIDDEN != 0).collect();
        let anims = ObjAnims::new(&objs);
        ObjectDriver { objs, anims, places, worlds, hidden, shown: None, in_place: Vec::new(), here: Vec::new(), near_in: 0.0, enabled_in: 0.0, elsewhere: 0, played: 0, logged: Default::default(), posed: Default::default(), ran: false, held: 0.0 }
    }

    /// A game was loaded: the objects here are shown again as it has them (the doors at
    /// rest, the groups last asked at their end).
    pub fn reshow(&mut self) {
        self.shown = None;
        self.posed.borrow_mut().clear();
    }

    /// Whether `r` is one of these objects (drawn here, not as a loose object).
    pub fn has(&self, r: u32) -> bool {
        self.anims.index(r).is_some()
    }

    /// Whether a script last had `r` play its Forward group: a pod's lid that is up.
    pub fn forward(game: &GameLayer, r: u32) -> bool {
        game.anim_asked(r).is_some_and(|(_, n)| n.eq_ignore_ascii_case("forward"))
    }

    /// The doors that open in place, for the activation pick: (reference, place, the point
    /// a look picks it by: its leaf's middle, low), and its name.
    pub fn doors(&self) -> Vec<(u32, Place, Vec3, String)> {
        self.objs
            .objs
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind == Kind::Door)
            .filter_map(|(i, o)| {
                let m = &self.objs.models[o.model];
                let c = Vec3::new((m.min[0] + m.max[0]) * 0.5, (m.min[1] + m.max[1]) * 0.5, m.min[2] + 40.0);
                let name = if o.name.is_empty() { "Door".to_string() } else { o.name.clone() };
                Some((o.form_id, self.places[i]?, self.worlds[i].transform_point3(c), name))
            })
            .collect()
    }

    /// One frame: the game's requests, the doors' states, the clocks, the sounds, and what
    /// the renderer draws in `place`. Returns lines for the log.
    pub fn frame(&mut self, game: &mut GameLayer, place: Place, dt: f32, actors: &mut ActorSet, sound: &mut nvv_game::sound::GameSound, ear: Vec3, forward: Vec3) -> Vec<String> {
        let mut log = Vec::new();
        let mut out = Out::default();
        // The saved game has just begun: what its scripts last asked of the objects is known
        // only now. It is read some 30 s after the save's own part has put the world back,
        // and the objects near the player had been shown at rest since: saved beside it, the
        // Rivet City bridge came back folded away though the intercom counted it as extended,
        // and would not extend it again (device logs 2026-12-09 and 2026-12-25).
        let runs = game.running();
        if runs && !self.ran {
            self.reshow();
        }
        let began = runs && !self.ran;
        self.ran = runs;
        let entered = self.shown != Some(place);
        if entered {
            self.shown = Some(place);
            self.in_place = (0..self.objs.objs.len()).filter(|&i| self.places[i] == Some(place)).collect();
            self.here.clear();
            self.near_in = 0.0;
            self.enabled_in = 0.0;
            let doors = self.in_place.iter().filter(|&&i| self.objs.objs[i].kind == Kind::Door).count();
            if !self.in_place.is_empty() {
                log.push(format!("Objects that move here: {} ({doors} doors that open in place)", self.in_place.len()));
            }
        }
        // Those near the camera are the ones played and drawn (the Mojave holds 895: going
        // through all of them each frame cost the frame time, 2026-11-30); looked at again
        // every NEAR_EVERY.
        self.near_in -= dt;
        if self.near_in <= 0.0 {
            self.near_in = NEAR_EVERY;
            // From the origin, plus how far the model reaches from it (a long swinging part,
            // the Rivet City bridge, is far from its pivot).
            let near: Vec<usize> = self.in_place.iter().copied().filter(|&i| self.worlds[i].w_axis.truncate().distance(ear) < NEAR_REACH + self.reach(i)).collect();
            if near != self.here {
                for &i in near.iter().filter(|i| !self.here.contains(i)) {
                    let r = self.objs.objs[i].form_id;
                    self.anims.states[i].door = None;
                    if self.objs.objs[i].kind != Kind::Door {
                        let asked = game.anim_asked(r);
                        if began {
                            if let Some((_, n)) = &asked {
                                log.push(format!("Object {} ({r:08X}) is shown as the save has it: {n}", self.label(i)));
                            }
                        }
                        self.anims.show_asked(&self.objs, i, asked.as_ref().map(|(g, n)| (*g, n.as_str())));
                    }
                }
                self.here = near;
                actors.animated = self
                    .here
                    .iter()
                    .map(|&i| {
                        let m = &self.objs.models[self.objs.objs[i].model];
                        AnimObject { place, world: self.worlds[i], skeleton: m.skeleton.clone(), model: m.model.clone(), clip: None, shown: !self.hidden[i] }
                    })
                    .collect();
                self.enabled_in = 0.0;
            }
        }
        // The groups scripts asked for.
        let (reqs, resets) = game.take_anim_requests();
        for r in resets {
            self.anims.reset(r);
        }
        for (r, group, name, flag) in reqs {
            let drawn = self.anims.index(r).is_some_and(|i| self.here.contains(&i));
            let known = match name.as_deref() {
                Some(n) => self.anims.request(&self.objs, r, group, n, Start::from_flag(flag), drawn, &mut out),
                None => false,
            };
            if known {
                self.played += 1;
                if drawn && self.logged.insert(r, group) != Some(group) {
                    let i = self.anims.index(r).unwrap_or(0);
                    log.push(format!("Object {} ({r:08X}) plays {}", self.label(i), name.as_deref().unwrap_or("?")));
                }
            } else {
                self.elsewhere += 1;
                out.playing.push((r, None));
            }
        }
        // The game shows and hides them.
        self.enabled_in -= dt;
        let check = self.enabled_in <= 0.0;
        if check {
            self.enabled_in = ENABLED_EVERY;
        }
        for (k, &i) in self.here.iter().enumerate() {
            let o = &self.objs.objs[i];
            if check && game.running() {
                self.hidden[i] = !game.ref_enabled(o.form_id);
            }
            if o.kind == Kind::Door {
                let open = game.ref_open(o.form_id, o.flags & flags::OPEN != 0);
                let was = self.anims.door_opens(i);
                let seen = self.anims.states[i].door.is_some();
                self.anims.door_state(&self.objs, i, open, &mut out);
                if seen && was != open {
                    log.push(format!("Door {} ({:08X}) {}", self.label(i), o.form_id, if open { "opens" } else { "closes" }));
                }
            }
            self.anims.step(&self.objs, i, dt, &mut out);
            if let Some(a) = actors.animated.get_mut(k) {
                a.shown = !self.hidden[i];
                a.clip = self.anims.pose(&self.objs, i).map(|(c, t, clamp)| (c.to_string(), t, clamp));
            }
        }
        for (r, g) in out.playing {
            game.set_anim_playing(r, g);
        }
        for (r, n) in out.missing {
            game.anim_not_in_model(r, &n);
            log.push(format!("Object {r:08X} has no sequence {n}"));
        }
        for (i, s) in out.sounds {
            let at = self.worlds[i].w_axis.truncate();
            sound.scripted(s, Some(at), ear, forward);
        }
        log
    }

    /// How far object `i`'s model reaches from its origin (its rest bounds' farthest
    /// corner, scaled).
    fn reach(&self, i: usize) -> f32 {
        let o = &self.objs.objs[i];
        let m = &self.objs.models[o.model];
        let mut reach = 0.0f32;
        for x in [m.min[0], m.max[0]] {
            for y in [m.min[1], m.max[1]] {
                for z in [m.min[2], m.max[2]] {
                    reach = reach.max(Vec3::new(x, y, z).length());
                }
            }
        }
        reach * o.scale
    }

    /// Whether `i` is a force field's glow on its way out (`Backward`): nobody is held by it
    /// from that moment. Its script takes it away only once the clip is over, and Liberty
    /// Prime's second gate held the player 23 seconds and more after he had put it out and
    /// walked on (device log 2026-12-31). The walls a hit makes ripple (`Impact`) play that
    /// group too and stay.
    fn fading_field(&self, i: usize) -> bool {
        const GLOWS: [u32; 14] = [0x08C7E1, 0x08C7E5, 0x08C7E6, 0x08C7E7, 0x0740B3, 0x0740B5, 0x0740B8, 0x0740B9, 0x0AAE4A, 0x0AAE4D, 0x0AAE4F, 0x04C6FB, 0x04C6FE, 0x04C6FF];
        let o = &self.objs.objs[i];
        GLOWS.contains(&(o.base & 0x00FF_FFFF)) && self.anims.states.get(i).and_then(|s| s.shown).is_some_and(|p| self.objs.models[o.model].seqs.get(p.seq).is_some_and(|q| q.name.eq_ignore_ascii_case("backward")))
    }

    fn label(&self, i: usize) -> String {
        let o = &self.objs.objs[i];
        if o.name.is_empty() {
            format!("{:08X}", o.base)
        } else {
            o.name.clone()
        }
    }

    /// The animated object a shot from `from` along `dir` (unit) strikes first within `max`
    /// units: (reference, distance, where). Tested against each shown object's box at its
    /// placement (its rest pose; a target's board swung over stays inside it). Shots struck
    /// only loose objects before: Fallout 3's BB gun targets in Vault 101 (Fallout3.esm
    /// SCPT 000304D8, OnHitWith) are animated and never counted (2026-12-06). Doors and the
    /// objects with no box are left out.
    pub fn shot(&self, from: Vec3, dir: Vec3, max: f32) -> Option<(u32, f32, Vec3)> {
        let mut best: Option<(u32, f32, Vec3)> = None;
        for &i in &self.here {
            if self.hidden[i] {
                continue;
            }
            let o = &self.objs.objs[i];
            if o.kind == Kind::Door {
                continue;
            }
            let m = &self.objs.models[o.model];
            let (lo, hi) = (Vec3::from(m.min), Vec3::from(m.max));
            if !(hi - lo).cmpgt(Vec3::ZERO).all() {
                continue;
            }
            let inv = self.worlds[i].inverse();
            let a = inv.transform_point3(from);
            let d = inv.transform_vector3(dir);
            // Slabs, in the object's own space (its scale in the transform: t stays in
            // world units as d keeps the world length's share).
            let (mut t0, mut t1) = (0.0f32, max);
            let mut hit = true;
            for k in 0..3 {
                if d[k].abs() < 1e-6 {
                    if a[k] < lo[k] || a[k] > hi[k] {
                        hit = false;
                        break;
                    }
                    continue;
                }
                let (mut n, mut f) = ((lo[k] - a[k]) / d[k], (hi[k] - a[k]) / d[k]);
                if n > f {
                    std::mem::swap(&mut n, &mut f);
                }
                t0 = t0.max(n);
                t1 = t1.min(f);
                if t0 > t1 {
                    hit = false;
                    break;
                }
            }
            if hit && best.is_none_or(|b| t0 < b.1) {
                best = Some((o.form_id, t0, from + dir * t0));
            }
        }
        best
    }

    /// The collision triangles of the objects near `feet` as they stand now (a swinging
    /// door's leaf left out), added to `out`. Returns, for each object with collision near
    /// the feet: its reference, the triangles added, whether its pose was there to place
    /// them by, and the top of those under the feet (for the log).
    /// Object `i` (`k` among those here): its collision triangles as posed now, added to
    /// `out`; false with no pose yet. Posing it (its skeleton sampled at its clip's time)
    /// is the cost: every moving object within 4,000 units was posed again each frame,
    /// twice (the fight's walls and the player's), standing still or not: about 8 ms a
    /// frame in Union Station (device log 2026-12-13). Its last triangles are kept while
    /// nothing its pose comes from has changed.
    /// `spawn`: its skeleton and clip are read when they are not in (else only the draw
    /// asks for them, once it is in view).
    fn push_posed(&self, actors: &mut ActorSet, k: usize, i: usize, spawn: Option<Spawn>, out: &mut Vec<[Vec3; 3]>) -> bool {
        use nvv_game::objanim::Phase;
        let st = self.anims.states.get(i);
        if self.fading_field(i) {
            return true;
        }
        let loose = self.anims.loose_bones(&self.objs, i);
        let key = PoseKey {
            shown: st.and_then(|s| s.shown).map(|p| (p.seq, p.group, p.t.to_bits())),
            door: st.and_then(|s| s.door).map(|d| (d.phase, if matches!(d.phase, Phase::Closed | Phase::Open) { 0 } else { d.t.to_bits() })),
            world: self.worlds[i].to_cols_array(),
            loose: loose.len(),
        };
        let mut cache = self.posed.borrow_mut();
        if let Some(tris) = cache.get(&i).and_then(|c| c.settled(&key)) {
            out.extend_from_slice(tris);
            return true;
        }
        let Some(bones) = actors.object_bones(k, spawn) else { return false };
        let m = &self.objs.models[self.objs.objs[i].model];
        let mut tris = Vec::new();
        for (b, ts) in &m.colls {
            if loose.contains(b) {
                continue;
            }
            let Some(w) = bones.get(*b as usize) else { continue };
            for t in ts {
                tris.push(t.map(|v| w.transform_point3(Vec3::from(v))));
            }
        }
        out.extend_from_slice(&tris);
        if cache.len() > 96 {
            cache.retain(|j, _| self.here.contains(j));
        }
        let was = cache.remove(&i);
        cache.insert(i, Kept::next(was, key, tris));
        true
    }

    /// [`Self::shot`] against what each object is now: its collision as posed (a door swung
    /// open leaves its doorway clear), not its rest pose's box. Union Station's blast doors,
    /// drawn open, still took the crosshair across the doorway behind them and the player
    /// could not reach the station's door (2026-12-13). An object with no collision or no
    /// pose yet is tried by its box as before.
    pub fn shot_posed(&self, actors: &mut ActorSet, from: Vec3, dir: Vec3, max: f32) -> Option<(u32, f32, Vec3)> {
        let mut best: Option<(u32, f32, Vec3)> = None;
        let mut boxed: Vec<usize> = Vec::new();
        for (k, &i) in self.here.iter().enumerate() {
            if self.hidden[i] {
                continue;
            }
            let o = &self.objs.objs[i];
            if o.kind == Kind::Door {
                continue;
            }
            let m = &self.objs.models[o.model];
            if m.colls.is_empty() {
                boxed.push(i);
                continue;
            }
            let origin = self.worlds[i].w_axis.truncate();
            if origin.distance(from) > max + self.reach(i) {
                continue;
            }
            let _ = m;
            let mut tris = Vec::new();
            if !self.push_posed(actors, k, i, None, &mut tris) {
                boxed.push(i);
                continue;
            }
            for [a, b2, c] in tris {
                if let Some(d) = ray_triangle(from, dir, a, b2, c, max) {
                    if best.is_none_or(|x| d < x.1) {
                        best = Some((o.form_id, d, from + dir * d));
                    }
                }
            }
        }
        // Those with no collision or no pose: their box, as `shot`.
        if let Some(b) = self.shot(from, dir, max) {
            let by_box = self.objs.objs.iter().position(|o| o.form_id == b.0).is_some_and(|i| boxed.contains(&i));
            if by_box && best.is_none_or(|x| b.1 < x.1) {
                best = Some(b);
            }
        }
        best
    }

    /// The collision of the moving objects by the player's feet, their poses read with
    /// `spawn` when they are not in.
    pub fn walls(&self, actors: &mut ActorSet, feet: Vec3, spawn: Spawn, out: &mut Vec<[Vec3; 3]>) -> Vec<(u32, usize, bool, Option<f32>)> {
        self.walls_within(actors, feet, SOLID_NEAR, Some(spawn), out)
    }

    /// Whether the player, just `put` here (a save, a fast travel, a door) and on no ground
    /// yet, waits there: something big by their feet has no pose (`told`, from
    /// [`Self::walls`]), and it may be what they are to stand on (a game saved on the
    /// bridge). For [`HOLD_MOST`] seconds: a pose that never comes holds nobody for ever.
    /// Whoever walks up to one is not stopped.
    pub fn hold(&mut self, told: &[(u32, usize, bool, Option<f32>)], put: bool, dt: f32) -> bool {
        let waits = put && told.iter().any(|t| !t.2 && self.anims.index(t.0).is_some_and(|i| self.reach(i) > HOLD_REACH));
        self.held = if waits { self.held + dt } else { 0.0 };
        waits && self.held < HOLD_MOST
    }

    /// [`Self::walls`] for every moving object within `near` (plus its reach) of `feet`:
    /// the closed doors between actors fighting away from the player, which the player's
    /// own 300 units left out (Vault 87's super mutants walked through a shut door to
    /// shoot the player, 2026-12-11).
    pub fn walls_within(&self, actors: &mut ActorSet, feet: Vec3, near: f32, spawn: Option<Spawn>, out: &mut Vec<[Vec3; 3]>) -> Vec<(u32, usize, bool, Option<f32>)> {
        let mut told = Vec::new();
        for (k, &i) in self.here.iter().enumerate() {
            if self.hidden[i] {
                continue;
            }
            let o = &self.objs.objs[i];
            let m = &self.objs.models[o.model];
            if m.colls.is_empty() {
                continue;
            }
            // Its reach from its own origin, which it turns about: its bounds are its rest
            // pose's, and a part swung out leaves them (the Rivet City bridge's walkway,
            // swung 90 degrees about its pivot, was 5,000 units from the bounds' middle
            // while the player stood on it: never solid, device log 2026-12-09).
            let reach = self.reach(i);
            let origin = self.worlds[i].w_axis.truncate();
            if origin.distance(feet) > near + reach {
                continue;
            }
            let before = out.len();
            if !self.push_posed(actors, k, i, spawn, out) {
                told.push((o.form_id, 0, false, None));
                continue;
            }
            // The highest point of the added triangles within a step of the feet across.
            let under = out[before..]
                .iter()
                .filter(|t| {
                    let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
                    feet.x >= lo.x - 30.0 && feet.x <= hi.x + 30.0 && feet.y >= lo.y - 30.0 && feet.y <= hi.y + 30.0
                })
                .map(|t| t[0].z.max(t[1].z).max(t[2].z))
                .filter(|z| *z < feet.z + 60.0)
                .fold(None, |a: Option<f32>, z| Some(a.map_or(z, |a| a.max(z))));
            told.push((o.form_id, out.len() - before, true, under));
        }
        told
    }
}

/// Where a ray from `from` along `dir` (unit) meets triangle `a b c`, within `max` units
/// (either face; Moller-Trumbore).
fn ray_triangle(from: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3, max: f32) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv = 1.0 / det;
    let s = from - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0 && t <= max).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(x: f32) -> Vec<[Vec3; 3]> {
        vec![[Vec3::new(x, 0.0, 0.0), Vec3::new(x + 1.0, 0.0, 0.0), Vec3::new(x, 1.0, 0.0)]]
    }

    /// One call as `push_posed` makes it: the triangles handed out for `key`, `read` being
    /// what its pose gives now (none: its clip is not in).
    fn call(kept: &mut Option<Kept<u8>>, key: u8, read: Option<Vec<[Vec3; 3]>>) -> Option<Vec<[Vec3; 3]>> {
        if let Some(t) = kept.as_ref().and_then(|k| k.settled(&key)) {
            return Some(t.to_vec());
        }
        let tris = read?;
        *kept = Some(Kept::next(kept.take(), key, tris.clone()));
        Some(tris)
    }

    #[test]
    fn a_new_pose_is_never_given_the_old_triangles() {
        let (folded, out) = (deck(0.0), deck(500.0));
        let mut kept = None;
        // Folded away for a long while: settled.
        for _ in 0..200 {
            assert_eq!(call(&mut kept, 0, Some(folded.clone())), Some(folded.clone()));
        }
        // Extended, its clip a while in coming: nothing, however often it is asked for.
        for _ in 0..200 {
            assert_eq!(call(&mut kept, 1, None), None);
        }
        // In: the new ones, at once and for good.
        for _ in 0..200 {
            assert_eq!(call(&mut kept, 1, Some(out.clone())), Some(out.clone()));
        }
        // Settled, it is not worked out again.
        assert_eq!(call(&mut kept, 1, None), Some(out));
    }

    #[test]
    fn a_pose_still_fading_is_worked_out_until_it_settles() {
        let mut kept = None;
        for k in 0..POSE_SETTLE {
            assert_eq!(call(&mut kept, 0, Some(deck(k as f32))), Some(deck(k as f32)));
        }
        // The last worked out before it settled is what stays.
        let last = deck(99.0);
        assert_eq!(call(&mut kept, 0, Some(last.clone())), Some(last.clone()));
        assert_eq!(call(&mut kept, 0, Some(deck(5.0))), Some(last));
    }
}
