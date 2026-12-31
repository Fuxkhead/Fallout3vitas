//! The player's arms in first person, as the game draws them: the first-person skeleton
//! with the sleeves, hands and Pip-Boy, the weapon at its `Weapon` node, the weapon type's
//! clips (cooked by `nvv-actors --firstperson`, `actors/firstperson.txt`). Seen from the
//! skeleton's `Camera1st` node looking ahead, over the world with its own depth and its own
//! field of view, lit by the world's light turned into the rig's space.
//!
//! The clip shown follows the weapon (`nvv_game::weapon::Gun`): drawing it plays the equip
//! clip, putting it away the unequip clip (the equip clip backwards for a weapon without
//! one), a shot the attack clip, a reload the reload clip stretched over the reload's
//! time, else the held pose (the aim clip, looped). The weapon's model is in the hand only
//! while the game says so ([`FirstPersonRig::show_weapon`]: from the equip clip's `Attach`
//! key to the unequip clip's `Detach` key).

use crate::actors::{ActorSet, ActorState, Clip};
use crate::{Lighting, Renderer};
use glam::{Mat4, Quat, Vec3, Vec4};
use nvv_cooked::actors::Placed;
use nvv_cooked::interiors::Place;
use std::path::Path;

const PLACE: Place = Place::Interior(0xFFFF_FFFD);
const HIDDEN: Place = Place::Interior(0xFFFF_FFFC);
/// `fDefault1stPersonFOV` [hypothesis: 55, horizontal at 4:3 like the Pip-Boy's 47].
const FOV_43: f32 = 55.0;
/// True iron sights [observed by NVForever, engine/nvforever/src/iron_sights.rs]: the
/// least the gripping hand lies ahead of the eye down the sights, units (the lever-action
/// rifles' sighting node lies on the receiver, the forearm would reach past the eye).
///
/// The sighting nodes are the models' own; Tale of Two Wastelands gives Fallout 3's guns
/// theirs. For all but a few of them the hand is this far ahead, or nearly, and they are held
/// as they always were here: the arms keep their own view, the sights follow the gun.
const MIN_GRIP_AHEAD: f32 = 12.0;
/// A gun whose hand lies nearer its sighting node than this (the grenade rifle's, about 6
/// units, the BB gun's, the Hunting Shotgun's, the Cowboy Repeater's) was pushed out by up to
/// a forearm's length, its sights small in the middle. Those are held by NVForever's newer
/// rule instead: only [`CLOSE_GRIP_AHEAD`] out, the arms zooming with the view, and a shot's
/// kick played over the hold [NVForever, the owner, 2026-11-29 and 30].
const CLOSE_GRIP: f32 = 9.0;
const CLOSE_GRIP_AHEAD: f32 = 3.0;
/// The most a shot's clip may bring the sights nearer the eye than they are held (NVForever
/// `KICK_BACK`: the Service Rifle's rear sight came through the camera with each shot).
const KICK_BACK: f32 = 0.5;

/// A gun to be lined up, in the rig's space: the eye, the sighting point, the barrel's way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    eye: Vec3,
    sight: Vec3,
    barrel: Vec3,
}

/// The change that takes `gun`'s sights a share `k` (eased) of the way onto its eye, `relief`
/// units ahead of it, the barrel along the view (+y).
fn line_up(gun: Held, relief: f32, k: f32) -> Mat4 {
    let turn = Quat::IDENTITY.slerp(Quat::from_rotation_arc(gun.barrel, Vec3::Y), k);
    let to = gun.sight + (gun.eye + Vec3::Y * relief - gun.sight) * k;
    Mat4::from_translation(to) * Mat4::from_quat(turn) * Mat4::from_translation(-gun.sight)
}

/// How far past the eye the sights go, the hand `ahead` of them, for a gun held `close` or not.
fn relief_of(ahead: f32, close: bool) -> f32 {
    ((if close { CLOSE_GRIP_AHEAD } else { MIN_GRIP_AHEAD }) - ahead).max(0.0)
}

/// How far on along the view a shot's clip has to be pushed, its sights at `sight` once lined
/// up and the eye at `eye`, so that they come no nearer than they are held.
fn kept_ahead(sight: Vec3, eye: Vec3, relief: f32) -> f32 {
    (relief - KICK_BACK - (sight - eye).y).max(0.0)
}

/// Half the arms' view (its tangent) when the world's is `zoom` of its own (tangents): down
/// the sights the arms are drawn as at the unzoomed view, so they zoom as the world does, a
/// share `k` (eased) of the way [NVForever `player_body.rs`, the lens].
fn arms_half(own: f32, zoom: f32, k: f32) -> f32 {
    let z = zoom.clamp(0.05, 1.0);
    own * z / (z + (1.0 - z) * k)
}

/// Smootherstep: no speed and no jolt at 0 and at 1.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// The clips, in the order of the rig's placed copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    Aim = 0,
    Attack = 1,
    Reload = 2,
    Equip = 3,
    /// Down the sights (held L): the iron-sights hold and its attack.
    AimSights = 4,
    AttackSights = 5,
    /// Putting the weapon away.
    Unequip = 6,
    /// A melee weapon's left swing (a right one chains into it) and its power attack.
    AttackLeft = 7,
    AttackPower = 8,
    /// Opening clip (`…reload*start.kf`) of a round-by-round reload.
    ReloadOpen = 9,
}

/// The rig's clips by [`Pose`] in `firstperson.txt` and a weapon's `weapon/<id>.txt`, and
/// the clip each falls back on when missing.
const CLIP_KEYS: [(&str, &str, Option<&str>); 10] = [
    ("aim ", "fp_aim", None),
    ("attack ", "fp_attack", None),
    ("reload ", "fp_reload", None),
    ("equip ", "fp_equip", None),
    ("aim ", "fp_aimis", Some("fp_aim")),
    ("attack ", "fp_attackis", Some("fp_attack")),
    ("unequip ", "fp_unequip", Some("fp_equip")),
    ("attack ", "fp_attackleft", Some("fp_attack")),
    ("attack ", "fp_attackpower", Some("fp_attack")),
    ("reload ", "fp_reloadstart", Some("fp_reload")),
];

/// A point light this near the eye (the Pip-Boy's, 30 units below it) is drawn as a lift of
/// the hands; one further off keeps its place in the rig's space [design].
const NEAR_EYE_LIGHT: f32 = 100.0;

pub struct FirstPersonRig {
    set: ActorSet,
    len: [f32; 10],
    /// The unequip pose plays the equip clip backwards (the weapon has no unequip clip).
    unequip_reversed: bool,
    /// Whether the active weapon has a dedicated opening clip (`fp_reloadstart`) for round reloads.
    has_reload_open: bool,
    /// The weapon's model, and whether it is in the hand now.
    weapon: Option<String>,
    weapon_shown: bool,
    /// The held weapon's hand model worn over the arms (`fp_worn`).
    worn: Option<String>,
    pose: Pose,
    t: f32,
    /// True iron sights: the weapon's `##SightingNode` in its model's space, the share of
    /// the way the sights are on the eye (0 to 1) and the eye relief measured in the
    /// sights' hold (how far past the eye the sights go so the hand is not at the eye).
    sighting: Option<Vec3>,
    share: f32,
    /// How far the world's view is narrowed while they are up (1: not).
    zoom: f32,
    relief: Option<f32>,
    /// Whether its hand lies so near its sighting node that the newer rule holds it
    /// ([`CLOSE_GRIP`]), found once for each weapon.
    close: Option<bool>,
    /// The gun as it was last only held down the sights (lined up during a shot's clip).
    held: Option<Held>,
    /// The muzzle flash's place under the weapon node.
    muzzle: Option<Mat4>,
    /// Where the muzzle was as last drawn, from the eye (to the right, ahead, up), and the
    /// tangent of half the view's height it was drawn with.
    pub muzzle_seen: Option<(Vec3, f32)>,
}

impl FirstPersonRig {
    /// Reads `actors/firstperson.txt` under the cooked folder `dir`.
    pub fn load(r: &mut Renderer, dir: &Path) -> Result<FirstPersonRig, String> {
        let text = std::fs::read_to_string(dir.join("actors").join("firstperson.txt")).map_err(|e| format!("actors/firstperson.txt (nvv-actors --firstperson): {e}"))?;
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
        let skeleton = field("skeleton ").ok_or("firstperson.txt: no skeleton")?;
        let model = field("model ").ok_or("firstperson.txt: no model")?;
        let aim = field("aim ").ok_or("firstperson.txt: no aim clip")?;
        let mut set = ActorSet::empty(r, dir)?;
        set.packs = false;
        let unequip_reversed = field("unequip ").is_none();
        for (k, (clip, _, _)) in CLIP_KEYS.iter().enumerate() {
            // A missing unequip clip: the equip clip, played backwards.
            let clip: &str = if *clip == "unequip " && unequip_reversed { "equip " } else { clip };
            set.placed.push(Placed {
                form_id: 0xFFFF_FFFD,
                place: if k == 0 { PLACE } else { HIDDEN },
                pos: [0.0; 3],
                rot: [0.0; 3],
                scale: 1.0,
                skeleton: skeleton.clone(),
                model: model.clone(),
                anim: Some(field(clip).unwrap_or_else(|| aim.clone())),
                run: None,
                attack: None,
                health: 1,
                damage: 0,
                aggression: 0,
                aggro_radius: 0,
                name: "Player".into(),
            });
            set.states.push(ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 1.0, max_health: 1.0, clip: Clip::Idle, anim_t: 0.0, dead: false, fall: 0.0, lift: 0.0 });
            if let Some(w) = field("weapon ") {
                set.held.insert(k, w);
            }
        }
        set.preload(r);
        let len = std::array::from_fn(|i| set.clip_length(i, Clip::Idle).unwrap_or(1.0).max(0.05));
        let weapon = field("weapon ");
        Ok(FirstPersonRig { worn: None, set, len, unequip_reversed, has_reload_open: false, weapon_shown: weapon.is_some(), weapon, pose: Pose::Aim, t: 0.0, sighting: None, share: 0.0, zoom: 1.0, relief: None, close: None, held: None, muzzle: None, muzzle_seen: None })
    }

    /// The arms drawn are another model (the player's skin, a new race or sex): its file name.
    pub fn set_arms(&mut self, r: &mut Renderer, model: &str) {
        for p in self.set.placed.iter_mut() {
            p.model = model.to_string();
        }
        self.dress();
        self.set.preload(r);
    }

    /// The held weapon's hand model over the arms (`fp_worn`: the knuckles, a fist
    /// weapon's gauntlet), a layer of every placed copy; none: the arms alone.
    fn dress(&mut self) {
        self.set.layers.clear();
        if let Some(w) = &self.worn {
            for (k, p) in self.set.placed.iter().enumerate() {
                self.set.layers.insert(k, crate::actors::Layers { models: vec![p.model.clone(), w.clone()], body: None, hands: None, tints: Vec::new() });
            }
        }
    }

    /// Holds another weapon: its model at the `Weapon` node and its clips (`fp_aim`,
    /// `fp_attack`, `fp_reload`, `fp_equip` from its `weapon/<id>.txt`; a missing one keeps
    /// the one before). Reads them now.
    pub fn set_weapon(&mut self, r: &mut Renderer, model: Option<&str>, clips: &std::collections::HashMap<String, String>, sighting: Option<[f32; 3]>) {
        // What the weapon put away used, let go below once the new one is in.
        let old_anims: Vec<String> = self.set.placed.iter().filter_map(|p| p.anim.clone()).collect();
        let parts = |rig: &Self| rig.weapon.as_deref().map(|w| rig.set.gun_parts(w)).unwrap_or_default();
        let old_models: Vec<String> = self.weapon.iter().chain(self.worn.iter()).cloned().chain(parts(self)).collect();
        self.sighting = sighting.map(Vec3::from);
        self.relief = None;
        self.close = None;
        self.held = None;
        self.has_reload_open = clips.contains_key("fp_reloadstart");
        // The sights' clips fall back on the hip ones when a weapon has none, the unequip
        // clip on the equip clip (played backwards).
        if clips.contains_key("fp_equip") {
            self.unequip_reversed = !clips.contains_key("fp_unequip");
        }
        for (k, (_, key, fallback)) in CLIP_KEYS.iter().enumerate() {
            if let Some(c) = clips.get(*key).or_else(|| fallback.and_then(|f| clips.get(f))) {
                self.set.placed[k].anim = Some(c.clone());
            }
        }
        self.weapon = model.map(str::to_string);
        self.worn = clips.get("fp_worn").cloned();
        self.dress();
        self.set.forget_poses();
        let shown = self.weapon_shown;
        self.weapon_shown = !shown;
        self.show_weapon(shown);
        self.set.preload(r);
        // The gun itself and what is worn over the hand with it, now, while the files read
        // ahead are at hand: they came in as the gun was first seen in the hand, from the
        // card in the middle of a frame (115 to 543 ms, device log 2026-12-28).
        for m in self.weapon.iter().chain(self.worn.iter()).cloned().collect::<Vec<_>>() {
            self.set.preload_model(r, &m);
        }
        self.set.set_bone_rest_from_clip(0, "Weapon", clips.get("fp_equip").map(String::as_str));
        self.len = std::array::from_fn(|i| self.set.clip_length(i, Clip::Idle).unwrap_or(1.0).max(0.05));
        let now_anims: Vec<String> = self.set.placed.iter().filter_map(|p| p.anim.clone()).collect();
        let now_models: Vec<String> = self.weapon.iter().chain(self.worn.iter()).chain(self.set.placed.iter().map(|p| &p.model)).cloned().chain(parts(self)).collect();
        for m in parts(self) {
            self.set.preload_model(r, &m);
        }
        let gone_anims: Vec<String> = old_anims.into_iter().filter(|a| !now_anims.contains(a)).collect();
        let gone_models: Vec<String> = old_models.into_iter().filter(|m| !now_models.contains(m)).collect();
        self.set.forget(r, &gone_models, &gone_anims);
    }

    pub fn has_reload_open(&self) -> bool {
        self.has_reload_open
    }

    /// Puts the weapon's model in the hand or takes it out (the draw cycle's `Attach` and
    /// `Detach` moments, `nvv_game::weapon::Gun::in_hand`).
    pub fn show_weapon(&mut self, on: bool) {
        if on == self.weapon_shown {
            return;
        }
        self.weapon_shown = on;
        for k in 0..CLIP_KEYS.len() {
            match self.weapon.as_ref().filter(|_| on) {
                Some(m) => {
                    self.set.held.insert(k, m.clone());
                }
                None => {
                    self.set.held.remove(&k);
                }
            }
        }
    }

    /// Length of a clip in seconds.
    pub fn length(&self, p: Pose) -> f32 {
        self.len[p as usize]
    }

    /// Shows clip `p` at `t` seconds (clamped inside a one-off clip; the aim clip loops).
    pub fn set(&mut self, p: Pose, t: f32) {
        self.pose = p;
        let len = self.len[p as usize];
        self.t = if p == Pose::Aim || p == Pose::AimSights { t } else { t.clamp(0.0, len - 0.001) };
        // The equip clip standing in for a missing unequip clip runs backwards.
        if p == Pose::Unequip && self.unequip_reversed {
            self.t = (len - 0.001 - self.t).max(0.0);
        }
        for (i, pl) in self.set.placed.iter_mut().enumerate() {
            pl.place = if i == p as usize { PLACE } else { HIDDEN };
        }
        self.set.states[p as usize].anim_t = self.t;
    }

    /// How far the gun is up on the eye down the sights (0 the clip's own pose, 1 the
    /// sights on the eye), eased here.
    /// `zoom` is how far the world's view is narrowed meanwhile (the tangent of half its
    /// angle over that of the unzoomed one).
    pub fn set_sights(&mut self, share: f32, zoom: f32) {
        self.share = share.clamp(0.0, 1.0);
        self.zoom = zoom;
    }

    /// The weapon's muzzle flash (model and place under its weapon node), shown while
    /// `on`; read now so the first shot does not wait for it.
    pub fn set_muzzle(&mut self, r: &mut Renderer, muzzle: Option<(String, Mat4)>) {
        let old: Vec<String> = self.set.attached.values().flatten().map(|(m, _)| m.clone()).filter(|m| muzzle.as_ref().is_none_or(|(n, _)| n != m)).collect();
        self.set.attached.clear();
        let mut seen = std::collections::HashSet::new();
        let old: Vec<String> = old.into_iter().filter(|m| seen.insert(m.clone())).collect();
        self.set.forget(r, &old, &[]);
        if let Some((m, local)) = muzzle {
            self.set.preload_model(r, &m);
            for i in 0..self.set.placed.len() {
                self.set.attached.insert(i, vec![(m.clone(), local)]);
            }
            self.muzzle = Some(local);
        } else {
            self.muzzle = None;
        }
    }

    /// Whether the flash shows, rolled about the barrel by `roll` (radians).
    pub fn flash(&mut self, on: bool, roll: f32) {
        self.set.attached_on = on;
        if let Some(local) = self.muzzle.filter(|_| on) {
            for (_, at) in self.set.attached.values_mut().flatten() {
                *at = crate::heavy::rolled(local, roll);
            }
        }
    }

    /// Whether the weapon in hand has a sighting node (true iron sights).
    pub fn has_sights(&self) -> bool {
        self.sighting.is_some()
    }

    /// True iron sights (the original's setting; NVForever's iron_sights.rs): the change
    /// that turns the arms about the weapon's sighting point so its barrel (the model's +X)
    /// lies along the view (+y) and moves the point onto the eye `cam`, a share of the way.
    ///
    /// While a shot's clip moves the gun, the gun as it was last only held is lined up, so
    /// that the clip's kick plays over the lined-up hold as in the original: lined up on the
    /// moving gun, the sights undid the kick by turning the whole rig the other way (the BB
    /// gun's lever stroke put the forearm across the view) [NVForever `to_line_up`].
    fn sights_correction(&mut self, cam: Vec3) -> Option<Mat4> {
        let s = self.sighting?;
        if self.share <= 0.0 {
            self.held = None;
            return None;
        }
        let i = self.pose as usize;
        let w = self.set.bone_world(i, "Weapon")?;
        let sight = w.transform_point3(s);
        let barrel = w.transform_vector3(Vec3::X).normalize_or_zero();
        if barrel == Vec3::ZERO {
            return None;
        }
        let now = Held { eye: cam, sight, barrel };
        let held = self.pose == Pose::AimSights;
        // The eye relief, measured in the sights' hold (not during a shot's clip).
        if self.relief.is_none() || held {
            let grip = self.set.bone_world(i, "Bip01 R Hand").map(|h| h.transform_point3(Vec3::ZERO));
            let ahead = grip.map_or(f32::MAX, |g| (g - sight).dot(barrel));
            let close = *self.close.get_or_insert(ahead < CLOSE_GRIP);
            self.relief = Some(relief_of(ahead, close));
        }
        let relief = self.relief.unwrap_or(0.0);
        let k = ease(self.share);
        if self.close != Some(true) {
            return Some(line_up(now, relief, k));
        }
        if held {
            self.held = Some(now);
        }
        let m = line_up(self.held.unwrap_or(now), relief, k);
        if held {
            return Some(m);
        }
        let short = kept_ahead(m.transform_point3(sight), cam, relief) * k;
        Some(Mat4::from_translation(Vec3::Y * short) * m)
    }

    /// Draws the arms over what is on screen (their own depth), `width` × `height` pixels,
    /// for a view looking along `dir` (z up) lit by `light`; `offset` moves them in the
    /// view's (right, up, forward) units (the walking sway).
    /// `world_eye` is the player's eye in the world, where `light`'s point light is placed.
    pub fn draw(&mut self, r: &mut Renderer, width: f32, height: f32, dir: Vec3, light: &Lighting, offset: Vec3, world_eye: Vec3) {
        let i = self.pose as usize;
        let Some(cam) = self.set.bone_world(i, "Camera1st").map(|m| m.transform_point3(Vec3::ZERO)) else { return };
        // Down the sights the gun comes up onto the eye (the rig sits at the origin: its
        // model space is the world's).
        let adjust = self.sights_correction(cam);
        self.set.adjust.clear();
        if let Some(a) = adjust {
            self.set.adjust.insert(i, a);
        }
        // The rig looks along +y with +x to its right; the camera sits the other way round
        // of the offset, which moves the arms.
        let eye = cam - Vec3::new(offset.x, offset.z, offset.y);
        let half = arms_half((FOV_43.to_radians() * 0.5).tan() * 0.75, self.zoom, if adjust.is_some() && self.close == Some(true) { ease(self.share) } else { 0.0 });
        let vfov = 2.0 * half.atan();
        self.muzzle_seen = self.muzzle.and_then(|local| {
            let at = adjust.unwrap_or(Mat4::IDENTITY) * self.set.bone_world(i, "Weapon")? * local;
            Some((at.w_axis.truncate() - eye, half)).filter(|m| m.0.is_finite() && m.0.y > 4.0)
        });
        let vp = Mat4::perspective_rh_gl(vfov, width / height, 1.0, 2000.0) * Mat4::look_at_rh(eye, eye + Vec3::Y * 50.0, Vec3::Z);
        // The world's sun direction in the rig's space (+x right, +y ahead, +z up).
        let f = dir.normalize_or(Vec3::Y);
        let right = f.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = right.cross(f);
        let s = light.sun_dir;
        let mut l = light.clone();
        l.sun_dir = Vec3::new(s.dot(right), s.dot(f), s.dot(up)).normalize_or(Vec3::Z);
        l.fog_near = 100000.0;
        l.fog_far = 200000.0;
        // The point light in the rig's space. The Pip-Boy's light (at the eye) lifts the hands
        // and the weapon from just ahead of the eye, as before; any other (a blast's flash)
        // keeps its place and reach, so a blast far off no longer lights the hands at full
        // strength: every blast within 12,000 units lit them, Point Lookout's scripted ones
        // every second or two (device log 2026-12-07, "flash on the player").
        if l.point[3] > 0.0 {
            let d = Vec3::new(l.point[0], l.point[1], l.point[2]) - world_eye;
            l.point = if d.length() < NEAR_EYE_LIGHT {
                [eye.x, eye.y + 20.0, eye.z + 10.0, l.point[3]]
            } else {
                let p = eye + Vec3::new(d.dot(right), d.dot(f), d.dot(up));
                [p.x, p.y, p.z, l.point[3]]
            };
        }
        r.begin_overlay();
        self.set.draw(r, PLACE, &vp, &[Vec4::ZERO; 6], eye, &l, 0.0, &|_| {});
        r.end();
    }

    /// The camera, the weapon node and the right hand in the rig's space in the clip shown
    /// (for checks on the PC).
    pub fn points(&mut self) -> Option<[Vec3; 3]> {
        let i = self.pose as usize;
        let at = |m: Mat4| m.transform_point3(Vec3::ZERO);
        Some([at(self.set.bone_world(i, "Camera1st")?), at(self.set.bone_world(i, "Weapon")?), at(self.set.bone_world(i, "Bip01 R Hand")?)])
    }

    pub fn triangles(&self) -> u64 {
        self.set.stats.triangles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rifle() -> Held {
        // The grenade rifle's node 4 units behind the grip, the gun a little low and turned.
        Held { eye: Vec3::new(0.0, 0.0, 118.0), sight: Vec3::new(4.0, 12.0, 108.0), barrel: Vec3::new(0.05, 1.0, 0.08).normalize() }
    }

    #[test]
    fn the_sights_come_onto_the_eye_and_the_barrel_along_the_view() {
        let g = rifle();
        let m = line_up(g, 3.0, 1.0);
        assert!((m.transform_point3(g.sight) - (g.eye + Vec3::Y * 3.0)).length() < 1e-3);
        // A point down the barrel stays on the eye's line.
        let front = m.transform_point3(g.sight + g.barrel * 30.0);
        assert!((front.x - g.eye.x).abs() < 1e-3 && (front.z - g.eye.z).abs() < 1e-3 && front.y > 30.0);
        // Nothing moves before they start up.
        assert!((line_up(g, 3.0, 0.0).transform_point3(g.sight) - g.sight).length() < 1e-4);
    }

    /// The kick of a shot plays, but never brings the rear sight through the eye.
    #[test]
    fn a_kick_moves_the_gun_and_stays_off_the_eye() {
        let g = rifle();
        let m = line_up(g, 3.0, 1.0);
        // The clip draws the gun 6 back and tips it up.
        let kicked = g.sight + Vec3::new(0.0, -6.0, 1.5);
        let at = m.transform_point3(kicked);
        assert!(at.z - g.eye.z > 1.0, "the kick is seen");
        let on = kept_ahead(at, g.eye, 3.0);
        assert!((at.y + on - g.eye.y - (3.0 - KICK_BACK)).abs() < 1e-3);
        assert_eq!(kept_ahead(g.eye + Vec3::Y * 3.0, g.eye, 3.0), 0.0);
    }

    /// The guns whose hand is well ahead stay where they were; one held close comes near.
    #[test]
    fn only_a_close_held_gun_is_brought_nearer() {
        let of = |ahead: f32| relief_of(ahead, ahead < CLOSE_GRIP);
        // The Chinese Assault Rifle, the Hunting Rifle, the Service Rifle.
        assert_eq!((of(17.2), of(13.4)), (0.0, 0.0));
        assert!((of(11.6) - 0.4).abs() < 1e-5);
        // The grenade rifle: nothing to push, where it had been 5.7 further out.
        assert_eq!(of(6.3), 0.0);
        assert!((relief_of(6.3, false) - 5.7).abs() < 1e-5);
        assert!((of(1.0) - 2.0).abs() < 1e-5);
    }

    /// Down the sights the arms zoom as the world does; at the hip they keep their own view.
    #[test]
    fn the_arms_zoom_with_the_view_down_the_sights() {
        assert!((arms_half(0.4, 0.54, 1.0) - 0.4 * 0.54).abs() < 1e-5);
        assert!((arms_half(0.4, 0.54, 0.0) - 0.4).abs() < 1e-6);
        assert_eq!(arms_half(0.4, 1.0, 1.0), 0.4);
        let half = arms_half(0.4, 0.54, 0.5);
        assert!(half < 0.4 && half > 0.4 * 0.54);
    }
}
