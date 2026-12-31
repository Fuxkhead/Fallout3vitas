//! The player's weapon: its numbers and sounds from `cooked/weapon/weapon.txt` (made by
//! `nvv-actors --weapon`, from the WEAP record through NVForever's `fnv_combat`), the magazine
//! and the reload, and where the model is held in front of the camera (raised when drawn,
//! kicked back by a shot, lowered and tilted while reloading, swaying while walking).
//!
//! A semi-automatic weapon fires once per pull of the trigger, at most once per `delay`; an
//! empty magazine clicks, and the next pull reloads.

use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::path::Path;

/// Unarmed weapon FormID in FalloutNV.esm (`Fists`).
pub const FISTS_ID: u32 = 0x0000_01F4;

/// Rounds carried besides the magazine at the start [hypothesis: until the inventory is in].
pub const START_RESERVE: u32 = 120;
/// Seconds the draw and the putting away take without the weapon's clips.
const DRAW_TIME: f32 = 0.45;
/// Grace buffer for semi-automatic trigger pulls slightly before recovery ends.
const SEMI_GRACE: f32 = 0.08;
/// Grace buffer for trigger pulls near the end of a round-by-round close (`SHOT_GRACE`).
const ROUND_CLOSE_GRACE: f32 = 0.25;

/// The parts of a looping round-by-round reload, seconds at speed 1.0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundReload {
    pub open: f32,
    pub round: f32,
    pub close: f32,
}

/// The draw cycle [NVForever docs/spec-notes/actors.md, "Draw cycle"]: away → equipping
/// (the equip clip) → out → unequipping (the unequip clip) → away; equip and unequip play
/// to their end before the next change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Draw {
    Away,
    /// Seconds into the equip clip.
    Equipping(f32),
    Out,
    /// Seconds into the unequip clip.
    Unequipping(f32),
}

/// The draw cycle's clip timing: each clip's length and the moment the weapon reaches
/// the hand (the equip clip's `Attach` key) and leaves it (the unequip clip's `Detach`
/// key) [observed by NVForever: the clips' `Weapon` track jumps between holster and hand
/// at `Attach` and `Detach`, docs/spec-notes/actors.md].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawClips {
    pub equip: f32,
    pub attach: f32,
    pub unequip: f32,
    pub detach: f32,
}

impl Default for DrawClips {
    fn default() -> Self {
        DrawClips { equip: DRAW_TIME, attach: 0.0, unequip: DRAW_TIME, detach: DRAW_TIME }
    }
}
/// Where the reload's sounds fall, as fractions of the reload (magazine out, in, slide)
/// [hypothesis: spaced over the reload; the game times them by the clip's text keys].
pub(crate) const RELOAD_SOUND_AT: [f32; 4] = [0.08, 0.45, 0.78, 0.9];

#[derive(Clone, Debug)]
pub struct WeaponDef {
    pub name: String,
    pub model: Option<String>,
    pub damage: f32,
    pub clip: u32,
    pub delay: f32,
    pub reload: f32,
    pub ammo: String,
    /// The ammunition's FormIDs (NVForever's inventory counts them, phase 5).
    pub ammo_ids: Vec<u32>,
    /// The weapon's Sight FOV (degrees, the game's 4:3 horizontal FOV) down the sights; 0
    /// when not cooked.
    pub sight_fov: f32,
    /// Sound kind (`fire`, `dry`, `equip`, `reload1`…) to files under `sound/`.
    pub sounds: HashMap<String, Vec<String>>,
    /// The weapon's form id (0 for the old single `weapon.txt`).
    pub id: u32,
    /// The player's clips for it (`fp_aim`, `tp_forward` … to cooked clip files) and its
    /// animation type (`1hp`, `2hr` …).
    pub clips: HashMap<String, String>,
    pub prefix: String,
    /// VATS: AP a shot and the cone its shots leave in (half-angle, degrees).
    pub vats_ap: f32,
    pub vats_cone: f32,
    /// True iron sights: the model's `##SightingNode` (where the eye goes down the sights)
    /// in the model's space, when it has one.
    pub sighting: Option<[f32; 3]>,
    /// The muzzle flash: model, seconds, its place under the weapon node (column-major
    /// 4 x 4).
    pub muzzle: Option<(String, f32, [f32; 16])>,
    /// Impact textures by material (organic, stone, dirt, metal, wood) and seconds.
    pub impacts: HashMap<String, (String, f32)>,
    /// What it does to each material it strikes (an IPCT of `combat/explosion_fx.json.gz`).
    pub hits: HashMap<String, u32>,
    /// The streak its bullets draw, when they strike at once.
    pub tracer: Option<Tracer>,
    /// A shot that flies (not hitscan): its projectile's model, when it has one.
    pub projectile: Option<Flying>,
    /// The picture of a shot that does NOT fly: a laser's beam, a flamer's jet, a Gauss
    /// rifle's trail (`effect <PROJ id> <model> <how> <range> <fade>`).
    pub effect: Option<ShotEffect>,
    /// What its shots set off.
    pub explosion: Option<Blast>,
    /// The node of the body a built-in weapon's shots leave from (`node <name>`).
    pub node: Option<String>,
    /// Thrown from the hand (grenades, dynamite, spears): its own ammunition.
    pub thrown: bool,
    /// A melee or unarmed weapon: its reach multiplier (× fCombatDistance), from
    /// `melee <x>` (`nvv-actors --weapons`).
    pub melee: Option<f32>,
    /// The models with its mods on (`model_mod <1-7> <file>`: the WEAP's MWD1…MWD7, mod 1,
    /// 2, 1+2, 3, 1+3, 2+3, all; NVForever `Weapon::modded_model`) and their sights.
    pub mod_models: [Option<String>; 7],
    pub mod_sightings: [Option<[f32; 3]>; 7],
}

/// `effect <PROJ id> <model> <how> <range> <fade>`: a shot with a picture but no flight.
/// `how` says what to do with the model, because none of these travel: `beam` is stretched
/// from the muzzle to what the shot struck, `jet` from the muzzle out to `range` while the
/// trigger is held, `tracer` along the shot's line and gone at once.
#[derive(Clone, Debug, PartialEq)]
pub struct ShotEffect {
    pub id: u32,
    pub model: String,
    pub how: String,
    pub range: f32,
    pub fade: f32,
    /// Which way the model lies: 0, 1 or 2 for X, Y or Z, its longest side.
    pub axis: usize,
    /// How long it is along that axis, so it can be stretched to span the shot.
    pub span: f32,
}

/// `tracer <model> <chance> <units a second> <its back>`: a bullet's streak.
#[derive(Clone, Debug, PartialEq)]
pub struct Tracer {
    pub model: String,
    pub chance: f32,
    pub speed: f32,
    /// How far it goes behind its origin (below 0).
    pub back: f32,
}

/// `projectile <PROJ id> <model|-> <kind> [billboard]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Flying {
    pub id: u32,
    pub model: Option<String>,
    pub kind: String,
    /// A flat sprite turned to face the view (the plasma bolt).
    pub billboard: bool,
}

/// `explosion <EXPL id> <texture|-> <radius> <columns> <rows>`: the fireball's flipbook.
#[derive(Clone, Debug, PartialEq)]
pub struct Blast {
    pub id: u32,
    pub texture: Option<String>,
    pub radius: f32,
    pub grid: (u32, u32),
}

/// Every weapon's file as text, by its id, and the list of them, once [`read_all`] is done.
static READ: std::sync::OnceLock<(HashMap<u32, String>, Option<String>)> = std::sync::OnceLock::new();

/// Reads every weapon's file, for a worker once the game runs. A weapon was read when
/// someone first raised it: three small files, and with the streets of Grayditch still coming
/// off the card each waited its turn, so the first fire ant to see the player held the frame
/// 1.6 seconds (device log 2026-12-25). `rest` is called after each file, for the card to
/// serve others between them. How many weapons.
pub fn read_all(dir: &Path, rest: impl Fn()) -> usize {
    let dir = dir.join("weapon");
    let mut all = HashMap::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".txt")).filter(|n| n.len() == 8).and_then(|n| u32::from_str_radix(n, 16).ok()) else { continue };
        if let Ok(t) = std::fs::read_to_string(e.path()) {
            all.insert(id, t);
        }
        rest();
    }
    let n = all.len();
    // None read: the folder could not be listed, and each is read when wanted as before.
    if n > 0 {
        let _ = READ.set((all, std::fs::read_to_string(dir.join("list.txt")).ok()));
    }
    n
}

fn text_of(dir: &Path, id: u32) -> std::io::Result<String> {
    match READ.get() {
        Some((all, _)) => all.get(&id).cloned().ok_or_else(|| std::io::ErrorKind::NotFound.into()),
        None => std::fs::read_to_string(dir.join("weapon").join(format!("{id:08X}.txt"))),
    }
}

impl WeaponDef {
    /// Without a cooked weapon: about a 9mm pistol's numbers, no model or sounds of its own.
    pub fn fallback() -> WeaponDef {
        WeaponDef { name: "Pistol".into(), model: None, damage: 16.0, clip: 13, delay: 0.32, reload: 1.67, ammo: String::new(), ammo_ids: Vec::new(), sight_fov: 0.0, sounds: HashMap::new(), id: 0, clips: HashMap::new(), prefix: "1hp".into(), vats_ap: 20.0, vats_cone: 1.0, sighting: None, muzzle: None, impacts: HashMap::new(), hits: HashMap::new(), tracer: None, projectile: None, effect: None, explosion: None, node: None, thrown: false, melee: None, mod_models: Default::default(), mod_sightings: [None; 7] }
    }

    /// Unarmed (`Fists`, FormID `0x000001F4`): used when no weapon is equipped or a held weapon breaks.
    pub fn fists() -> WeaponDef {
        WeaponDef { name: "Fists".into(), model: None, damage: 6.0, clip: 0, delay: 0.63, reload: 0.0, ammo: String::new(), ammo_ids: Vec::new(), sight_fov: 0.0, sounds: HashMap::new(), id: FISTS_ID, clips: HashMap::new(), prefix: "h2h".into(), vats_ap: 18.0, vats_cone: 1.0, sighting: None, muzzle: None, impacts: HashMap::new(), hits: HashMap::new(), tracer: None, projectile: None, effect: None, explosion: None, node: None, thrown: false, melee: Some(0.55), mod_models: Default::default(), mod_sightings: [None; 7] }
    }

    /// Its model and sights with the mods `flags` on (bits 1, 2, 4): the combination's
    /// own model when the weapon has one, else the plain one (a mod with no model of its
    /// own changes nothing seen).
    pub fn with_mods(&self, flags: u8) -> (Option<String>, Option<[f32; 3]>) {
        let i = (flags & 7) as usize;
        match self.mod_models.get(i.wrapping_sub(1)).cloned().flatten() {
            Some(m) => (Some(m), self.mod_sightings[i - 1]),
            None => (self.model.clone(), self.sighting),
        }
    }

    pub fn parse(text: &str) -> WeaponDef {
        let mut w = WeaponDef::fallback();
        for l in text.lines() {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            match k {
                "name" => w.name = v.to_string(),
                "model" => w.model = Some(v.to_string()),
                "damage" => w.damage = v.parse().unwrap_or(w.damage),
                "clip" => w.clip = v.parse::<u32>().unwrap_or(w.clip).max(1),
                "delay" => w.delay = v.parse::<f32>().unwrap_or(w.delay).max(0.05),
                "reload" => w.reload = v.parse::<f32>().unwrap_or(w.reload).max(0.2),
                "ammo" => w.ammo = v.to_string(),
                "sight_fov" => w.sight_fov = v.parse().unwrap_or(0.0),
                "ammo_ids" => w.ammo_ids = v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect(),
                "prefix" => w.prefix = v.to_string(),
                "muzzle" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    let n: Vec<f32> = f.iter().skip(2).filter_map(|x| x.parse().ok()).collect();
                    if f.len() >= 2 && n.len() == 13 {
                        let (r, t, s) = (&n[0..9], &n[9..12], n[12]);
                        // p' = T + R (s p), R row-major.
                        let m = [r[0] * s, r[3] * s, r[6] * s, 0.0, r[1] * s, r[4] * s, r[7] * s, 0.0, r[2] * s, r[5] * s, r[8] * s, 0.0, t[0], t[1], t[2], 1.0];
                        w.muzzle = Some((f[0].to_string(), f[1].parse().unwrap_or(0.05), m));
                    }
                }
                "effect" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    if let (Some(id), Some(model), Some(how)) = (f.first().and_then(|h| u32::from_str_radix(h, 16).ok()), f.get(1), f.get(2)) {
                        let num = |k: usize, d: f32| f.get(k).and_then(|x| x.parse::<f32>().ok()).unwrap_or(d);
                        w.effect = Some(ShotEffect { id, model: model.to_string(), how: how.to_string(), range: num(3, 2000.0).max(1.0), fade: num(4, 0.05).clamp(0.01, 2.0), axis: (num(5, 1.0) as usize).min(2), span: num(6, 1.0).max(0.01) });
                    }
                }
                "tracer" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    let n: Vec<f32> = f.iter().skip(1).filter_map(|x| x.parse().ok()).collect();
                    if let (Some(model), [chance, speed, back, ..]) = (f.first(), n.as_slice()) {
                        w.tracer = Some(Tracer { model: model.to_string(), chance: *chance, speed: *speed, back: *back });
                    }
                }
                "hit" => {
                    if let Some((mat, id)) = v.split_once(' ').and_then(|(m, h)| Some((m, u32::from_str_radix(h.trim(), 16).ok()?))) {
                        w.hits.insert(mat.to_string(), id);
                    }
                }
                "thrown" => w.thrown = true,
                "node" => w.node = Some(v.trim().to_string()).filter(|n| !n.is_empty()),
                "melee" => w.melee = v.parse::<f32>().ok().filter(|r| r.is_finite() && *r > 0.0),
                "projectile" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    if let Some(id) = f.first().and_then(|h| u32::from_str_radix(h, 16).ok()) {
                        let model = f.get(1).filter(|m| **m != "-").map(|m| m.to_string());
                        w.projectile = Some(Flying { id, model, kind: f.get(2).unwrap_or(&"Missile").to_string(), billboard: f.get(3) == Some(&"billboard") });
                    }
                }
                "explosion" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    if let Some(id) = f.first().and_then(|h| u32::from_str_radix(h, 16).ok()) {
                        let texture = f.get(1).filter(|m| **m != "-").map(|m| m.to_string());
                        let num = |k: usize, d: f32| f.get(k).and_then(|x| x.parse::<f32>().ok()).unwrap_or(d);
                        w.explosion = Some(Blast { id, texture, radius: num(2, 300.0), grid: (num(3, 1.0).max(1.0) as u32, num(4, 1.0).max(1.0) as u32) });
                    }
                }
                "impact" => {
                    let f: Vec<&str> = v.split_whitespace().collect();
                    if f.len() >= 3 {
                        w.impacts.insert(f[0].to_string(), (f[1].to_string(), f[2].parse().unwrap_or(0.5)));
                    }
                }
                "model_mod" => {
                    if let Some((k, m)) = v.split_once(' ') {
                        if let Some(k) = k.parse::<usize>().ok().filter(|k| (1..=7).contains(k)) {
                            w.mod_models[k - 1] = Some(m.to_string());
                        }
                    }
                }
                "sighting_mod" => {
                    let f: Vec<f32> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                    if f.len() == 4 && (1.0..=7.0).contains(&f[0]) {
                        w.mod_sightings[f[0] as usize - 1] = Some([f[1], f[2], f[3]]);
                    }
                }
                "sighting" => {
                    let f: Vec<f32> = v.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                    if f.len() == 3 {
                        w.sighting = Some([f[0], f[1], f[2]]);
                    }
                }
                "vats" => {
                    let mut f = v.split_whitespace().filter_map(|x| x.parse::<f32>().ok());
                    w.vats_ap = f.next().unwrap_or(w.vats_ap).max(1.0);
                    w.vats_cone = f.next().unwrap_or(w.vats_cone).max(0.0);
                }
                _ if k.starts_with("fp_") || k.starts_with("tp_") => {
                    w.clips.insert(k.to_string(), v.to_string());
                }
                "sound" => {
                    if let Some((kind, files)) = v.split_once(' ') {
                        w.sounds.insert(kind.to_string(), files.split(',').map(|f| format!("sound/{f}")).collect());
                    }
                }
                _ => {}
            }
        }
        w
    }

    /// The times its firing clip on the body goes round between while it fires on
    /// (`tp_attack_loop`, `crate::firing`); None for one that has no such marks.
    pub fn fire_round(&self) -> Option<(f32, f32)> {
        self.round_of("tp_attack_loop")
    }

    fn round_of(&self, key: &str) -> Option<(f32, f32)> {
        let mut t = self.clips.get(key)?.split_whitespace().map(|v| v.parse::<f32>());
        Some((t.next()?.ok()?, t.next()?.ok()?)).filter(|(from, to)| *from >= 0.0 && to > from)
    }

    /// For a heavy gun in the player's hands ([`Gun::heavy`]): the first-person clip's own
    /// marks, else the body clip's where both begin to fire at the same time.
    pub fn heavy_round(&self) -> Option<Option<(f32, f32)>> {
        if self.prefix != "2hh" {
            return None;
        }
        let spin = self.clips.get("fp_spin_up").and_then(|v| v.parse::<f32>().ok());
        Some(self.round_of("fp_attack_loop").or_else(|| self.fire_round().filter(|r| spin.is_some_and(|s| (s - r.0).abs() < 0.02))))
    }

    /// Reads `weapon/weapon.txt` under the cooked folder; None without it.
    pub fn load(dir: &Path) -> Option<WeaponDef> {
        std::fs::read_to_string(dir.join("weapon").join("weapon.txt")).ok().map(|t| WeaponDef::parse(&t))
    }

    /// Reads weapon `id`'s `weapon/<id>.txt` (`nvv-actors --weapons`); falls back to `Fists` for [`FISTS_ID`],
    /// borrowing cooked `h2h` animations/impacts from an existing fist weapon when `000001F4.txt` is absent.
    pub fn load_id(dir: &Path, id: u32) -> Option<WeaponDef> {
        match text_of(dir, id) {
            Ok(text) => {
                let mut w = WeaponDef::parse(&text);
                w.id = id;
                Some(w)
            }
            Err(_) if id == FISTS_ID => {
                let mut w = WeaponDef::fists();
                for donor_id in [0x000E_5391u32, 0x0000_4347] {
                    if let Ok(text) = text_of(dir, donor_id) {
                        let donor = WeaponDef::parse(&text);
                        w.clips = donor.clips;
                        w.impacts = donor.impacts;
                        w.hits = donor.hits;
                        if let Some(eq) = donor.sounds.get("equip") {
                            w.sounds.insert("equip".to_string(), eq.clone());
                        }
                        break;
                    }
                }
                Some(w)
            }
            Err(_) => None,
        }
    }

    /// The weapons cooked for the player (`weapon/list.txt`: id and name).
    pub fn list(dir: &Path) -> Vec<(u32, String)> {
        let known = READ.get().and_then(|r| r.1.clone());
        known
            .unwrap_or_else(|| std::fs::read_to_string(dir.join("weapon").join("list.txt")).unwrap_or_default())
            .lines()
            .filter_map(|l| {
                let (h, n) = l.split_once(' ')?;
                Some((u32::from_str_radix(h, 16).ok()?, n.to_string()))
            })
            .collect()
    }
}

/// What the weapon did this frame, for sounds and the log.
#[derive(Clone, Debug, PartialEq)]
pub enum GunEvent {
    Drawn,
    /// The weapon starts going away (its unequip clip).
    Holstering,
    Shot,
    /// The trigger pulled on an empty magazine with nothing to reload.
    Dry,
    ReloadStart,
    /// Weapon jammed on reload/chambering (low condition).
    Jammed,
    /// Reload sound `n` (1-based) is due.
    ReloadSound(usize),
    ReloadDone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ReloadState {
    Whole { elapsed: f32, total: f32 },
    Open { elapsed: f32, total: f32, stop: bool },
    Round { elapsed: f32, total: f32, stop: bool },
    Close { elapsed: f32, total: f32 },
}

pub struct Gun {
    pub def: WeaponDef,
    pub mag: u32,
    pub reserve: u32,
    /// Automatic trigger behavior (`WEAP DNAM Is Automatic`).
    pub automatic: bool,
    /// Ammo consumed per shot (`WEAP DNAM ammo_use`, `0` = infinite/no ammo spent).
    pub ammo_use: u32,
    /// Every fourth shot consumes 0 ammo (`Regenerate Ammo (shots)` mod).
    pub free_fourth_shot: bool,
    /// Seconds per regenerated round (`WEAP DNAM regen_rate`, `0.0` = no recharge).
    pub regen_rate: f32,
    /// Reload speed multiplier (`fnv_combat::attack::reload_rate` * `RELOAD_SPEED` perks).
    pub reload_rate: f32,
    /// Attack rate multiplier (`MODIFY_ATTACK_SPEED` perks).
    pub attack_rate: f32,
    /// Rotary spin-up seconds before first shot on spin weapons (`Minigun`, `Gatling Laser`).
    pub spin_up: f32,
    /// Jam duration added on low condition reloads (`WEAP DNAM jam_time`).
    pub jam_time: f32,
    /// Normalized weapon condition `0.0..=1.0`.
    pub condition: f32,
    /// True when weapon condition reached zero.
    pub broken: bool,
    /// True when a Silence or Suppressor mod is attached.
    pub silenced: bool,
    /// Looping round-by-round reload clip parts when applicable.
    pub round_reload: Option<RoundReload>,
    /// Seconds of the arms' reload clip at speed 1.0 (a whole-magazine reload lasts the
    /// clip, sped up by the reload rate, as the game plays it), when the arms are loaded.
    pub reload_clip: Option<f32>,
    cooldown: f32,
    /// Active reload phase, if any.
    reloading: Option<ReloadState>,
    /// 1 right after a shot, easing to 0.
    recoil: f32,
    /// Where it is in the draw cycle, and the cycle's clip timing.
    draw: Draw,
    pub clips: DrawClips,
    /// Walking sway phase.
    sway: f32,
    sway_amount: f32,
    /// Seconds since the last shot (the first-person attack clip).
    since_shot: Option<f32>,
    /// A heavy gun that fires on (a minigun, a Gatling laser, a Flamer): the times its firing
    /// clip goes round between, if it has any, and where in the clip it is. Its clip is not
    /// begun again at each shot (`crate::firing` does this for everybody else's).
    pub heavy: Option<Option<(f32, f32)>>,
    fire_t: Option<f32>,
    /// Previous tick's trigger state for edge detection on semi-auto & spin-up.
    was_trigger_down: bool,
    /// Buffered semi-auto trigger press shortly before cooldown ends.
    semi_queued: Option<f32>,
    /// Remaining spin-up delay for the current trigger hold.
    spin_left: f32,
    /// True once spun up on the current hold.
    spun: bool,
    /// Seconds accumulated toward the next regenerated round.
    regen_bank: f32,
    /// Shots fired counter (used for `free_fourth_shot`).
    shots: u32,
    /// Whether the most recent `Shot` event consumed ammo (`false` on free 4th or `ammo_use == 0`).
    last_shot_spent: bool,
    /// Buffered trigger pull during stopped round-by-round closing.
    close_grace: Option<f32>,
    /// Optional fixed roll `[0, 1)` for deterministic jam tests.
    pub jam_roll_override: Option<f32>,
    rng: u32,
}

/// No firing clip is longer (seconds).
const FIRE_CLIP_MOST: f32 = 10.0;

/// What the first-person arms show of the weapon (`nvv_render::firstperson`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HandsPose {
    /// Held out (the aim clip, looped).
    Held,
    /// Drawing it: seconds into the equip clip.
    Equipping(f32),
    /// Putting it away: seconds into the unequip clip.
    Unequipping(f32),
    /// Seconds since the shot.
    Shot(f32),
    /// Opening clip progress (`0..1`) of a round-by-round reload.
    ReloadOpen(f32),
    /// The reload's progress (`0..1`).
    Reloading(f32),
}

impl Gun {
    pub fn new(def: WeaponDef) -> Gun {
        let mag = def.clip;
        Gun {
            def,
            mag,
            reserve: START_RESERVE,
            automatic: false,
            ammo_use: 1,
            free_fourth_shot: false,
            regen_rate: 0.0,
            reload_rate: 1.0,
            attack_rate: 1.0,
            spin_up: 0.0,
            jam_time: 0.0,
            condition: 1.0,
            broken: false,
            silenced: false,
            round_reload: None,
            reload_clip: None,
            cooldown: 0.0,
            reloading: None,
            recoil: 0.0,
            draw: Draw::Away,
            clips: DrawClips::default(),
            sway: 0.0,
            sway_amount: 0.0,
            since_shot: None,
            heavy: None,
            fire_t: None,
            was_trigger_down: false,
            semi_queued: None,
            spin_left: 0.0,
            spun: false,
            regen_bank: 0.0,
            shots: 0,
            last_shot_spent: true,
            close_grace: None,
            jam_roll_override: None,
            rng: 0x9E37_79B9,
        }
    }

    pub fn reloading(&self) -> bool {
        self.reloading.is_some()
    }

    pub fn last_shot_spent(&self) -> bool {
        self.last_shot_spent
    }

    pub fn was_trigger_down(&self) -> bool {
        self.was_trigger_down
    }

    fn next_roll(&mut self) -> f32 {
        if let Some(r) = self.jam_roll_override {
            return r;
        }
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng % 10_000) as f32 / 10_000.0
    }

    fn effective_reload_rate(&self) -> f32 {
        if self.reload_rate.is_finite() && self.reload_rate > 0.0 {
            self.reload_rate.clamp(0.25, 4.0)
        } else {
            1.0
        }
    }

    fn effective_attack_rate(&self) -> f32 {
        if self.attack_rate.is_finite() && self.attack_rate > 0.0 {
            self.attack_rate.clamp(0.25, 4.0)
        } else {
            1.0
        }
    }

    fn shot_delay(&self) -> f32 {
        (self.def.delay / self.effective_attack_rate()).max(0.025)
    }

    fn has_round(&self) -> bool {
        self.ammo_use == 0
            || self.mag >= self.ammo_use
            || (self.free_fourth_shot && (self.shots + 1).is_multiple_of(4) && self.mag > 0)
    }

    fn can_manual_reload(&self) -> bool {
        !self.broken
            && self.def.melee.is_none()
            && !self.def.thrown
            && self.ammo_use > 0
            && self.regen_rate <= 0.0
            && self.def.clip > 0
            && self.mag < self.def.clip
            && self.reserve > 0
    }

    /// Starts a reload if the magazine is not full and there are rounds to put in.
    fn start_reload(&mut self, ev: &mut Vec<GunEvent>) {
        if self.reloading.is_some() || !self.can_manual_reload() {
            return;
        }
        let rel_rate = self.effective_reload_rate();
        let jam_extra = if self.condition < 0.75 && self.jam_time > 0.0 {
            let chance = ((0.75 - self.condition) * 0.4).clamp(0.0, 0.3);
            if self.next_roll() < chance {
                ev.push(GunEvent::Jammed);
                self.jam_time
            } else {
                0.0
            }
        } else {
            0.0
        };
        if let Some(rr) = self.round_reload {
            let open = (rr.open / rel_rate).max(0.0);
            if open > 0.0 {
                self.reloading = Some(ReloadState::Open { elapsed: 0.0, total: open, stop: false });
            } else {
                let round = (rr.round / rel_rate).max(0.05);
                self.reloading = Some(ReloadState::Round { elapsed: 0.0, total: round, stop: false });
            }
        } else {
            let base = self.reload_clip.filter(|l| *l > 0.1).unwrap_or(self.def.reload);
            let total = (base / rel_rate + jam_extra).max(0.05);
            self.reloading = Some(ReloadState::Whole { elapsed: 0.0, total });
        }
        self.spun = false;
        self.spin_left = self.spin_up;
        self.semi_queued = None;
        self.close_grace = None;
        ev.push(GunEvent::ReloadStart);
    }

    fn fire_shot(&mut self, ev: &mut Vec<GunEvent>) -> bool {
        if self.broken {
            return false;
        }
        let free = self.free_fourth_shot && (self.shots + 1).is_multiple_of(4);
        let need = if free { 0 } else { self.ammo_use };
        if !free && !self.has_round() {
            return false;
        }
        self.shots = self.shots.wrapping_add(1);
        self.mag = self.mag.saturating_sub(need);
        self.last_shot_spent = need > 0;
        self.cooldown = self.shot_delay() + self.cooldown.min(0.0);
        self.recoil = 1.0;
        self.since_shot = Some(0.0);
        ev.push(GunEvent::Shot);
        true
    }

    /// One frame: `trigger_down` whether the trigger is held this frame (edge-detected for
    /// semi-auto), `reload` the reload button pressed, `active` whether the weapon is out
    /// (not talking, not dead), `speed` the player's walking speed (units a second).
    pub fn update(&mut self, trigger_down: bool, reload: bool, active: bool, speed: f32, dt: f32) -> Vec<GunEvent> {
        let ev = self.pull(trigger_down, reload, active, speed, dt);
        self.fire_t = self.fire_clip(trigger_down, dt);
        ev
    }

    /// Where a heavy gun's firing clip is `dt` on: spinning up to its first shot, going round
    /// while the shots come, running out after the last.
    fn fire_clip(&self, trigger_down: bool, dt: f32) -> Option<f32> {
        let round = self.heavy.filter(|_| self.automatic && self.reloading.is_none() && self.draw == Draw::Out)?;
        let firing = self.since_shot.is_some_and(|t| t <= self.shot_delay() + 0.12);
        let on = self.fire_t.map(|t| t + dt);
        let Some((from, to)) = round else { return firing.then(|| on.unwrap_or(0.0)) };
        if firing {
            return Some(match on {
                Some(t) if t >= to => from + (t - from) % (to - from).max(0.01),
                Some(t) => t.max(from),
                None => from,
            });
        }
        if trigger_down && !self.spun && self.spin_up > 0.0 && self.has_round() && !self.broken {
            return Some(from * (1.0 - self.spin_left / self.spin_up).clamp(0.0, 1.0));
        }
        on.filter(|t| *t < FIRE_CLIP_MOST)
    }

    fn pull(&mut self, trigger_down: bool, reload: bool, active: bool, speed: f32, dt: f32) -> Vec<GunEvent> {
        let mut ev = Vec::new();
        let fresh = trigger_down && !self.was_trigger_down;
        self.was_trigger_down = trigger_down;
        if !trigger_down {
            self.spun = false;
            self.spin_left = self.spin_up;
        }
        // A gun firing on keeps what it is late by: a minigun's twenty shots a second are
        // fifteen at 30 frames a second without it.
        let late = if self.automatic && trigger_down && self.cooldown > 0.0 { dt.min(self.shot_delay()) } else { 0.0 };
        self.cooldown = (self.cooldown - dt).max(-late);
        self.recoil = (self.recoil - dt * 7.0).max(0.0);
        self.semi_queued = self.semi_queued.map(|q| q - dt).filter(|&q| q > 0.0);
        self.close_grace = self.close_grace.map(|q| q + dt).filter(|&q| q <= ROUND_CLOSE_GRACE);

        // Passive ammo regeneration (Recharger Pistol / Rifle, MF Hyperbreeder Alpha).
        if self.regen_rate > 0.0 && !self.broken && self.def.clip > 0 {
            if self.mag < self.def.clip {
                self.regen_bank += dt;
                while self.regen_bank >= self.regen_rate && self.mag < self.def.clip {
                    self.regen_bank -= self.regen_rate;
                    self.mag += 1;
                }
            } else {
                self.regen_bank = 0.0;
            }
        }

        // The draw cycle: a change starts only from rest (away or out), so a clip under
        // way plays to its end first.
        match self.draw {
            Draw::Away if active => {
                self.draw = Draw::Equipping(0.0);
                ev.push(GunEvent::Drawn);
            }
            Draw::Out if !active => {
                self.draw = Draw::Unequipping(0.0);
                ev.push(GunEvent::Holstering);
                // A reload under way is dropped with the weapon.
                self.reloading = None;
                self.semi_queued = None;
                self.close_grace = None;
                self.spun = false;
                self.spin_left = self.spin_up;
            }
            _ => {}
        }
        self.draw = match self.draw {
            Draw::Equipping(t) if t + dt >= self.clips.equip => Draw::Out,
            Draw::Equipping(t) => Draw::Equipping(t + dt),
            Draw::Unequipping(t) if t + dt >= self.clips.unequip => Draw::Away,
            Draw::Unequipping(t) => Draw::Unequipping(t + dt),
            d => d,
        };
        self.since_shot = self.since_shot.map(|t| t + dt);
        let moving = (speed / 400.0).clamp(0.0, 1.0);
        self.sway_amount += (moving - self.sway_amount) * (dt * 6.0).min(1.0);
        self.sway += dt * (4.0 + 6.0 * moving);

        if let Some(mut state) = self.reloading.take() {
            let rel_rate = self.effective_reload_rate();
            match &mut state {
                ReloadState::Whole { elapsed, total } => {
                    let before = *elapsed;
                    *elapsed += dt;
                    let after = *elapsed;
                    for (k, at) in RELOAD_SOUND_AT.iter().enumerate() {
                        if before < at * *total && after >= at * *total && self.def.sounds.contains_key(&format!("reload{}", k + 1)) {
                            ev.push(GunEvent::ReloadSound(k + 1));
                        }
                    }
                    if after >= *total {
                        let put = (self.def.clip - self.mag).min(self.reserve);
                        self.mag += put;
                        self.reserve -= put;
                        ev.push(GunEvent::ReloadDone);
                    } else {
                        self.reloading = Some(state);
                    }
                }
                ReloadState::Open { elapsed, total, stop } => {
                    if fresh {
                        if *stop {
                            self.close_grace = Some(0.0);
                        } else {
                            *stop = true;
                        }
                    }
                    *elapsed += dt;
                    if *elapsed >= *total {
                        let rr = self.round_reload.unwrap_or(RoundReload { open: 0.0, round: 0.5, close: 0.5 });
                        let round = (rr.round / rel_rate).max(0.05);
                        self.reloading = Some(ReloadState::Round { elapsed: *elapsed - *total, total: round, stop: *stop });
                        if self.def.sounds.contains_key("reload1") {
                            ev.push(GunEvent::ReloadSound(1));
                        }
                    } else {
                        self.reloading = Some(state);
                    }
                }
                ReloadState::Round { elapsed, total, stop } => {
                    if fresh {
                        if *stop {
                            self.close_grace = Some(0.0);
                        } else {
                            *stop = true;
                        }
                    }
                    *elapsed += dt;
                    if *elapsed >= *total {
                        let overflow = *elapsed - *total;
                        if self.reserve > 0 && self.mag < self.def.clip {
                            self.mag += 1;
                            self.reserve -= 1;
                        }
                        if *stop || self.mag >= self.def.clip || self.reserve == 0 {
                            let rr = self.round_reload.unwrap_or(RoundReload { open: 0.0, round: 0.5, close: 0.5 });
                            let close = (rr.close / rel_rate).max(0.05);
                            if self.def.sounds.contains_key("reload2") {
                                ev.push(GunEvent::ReloadSound(2));
                            }
                            self.reloading = Some(ReloadState::Close { elapsed: overflow, total: close });
                        } else {
                            if self.def.sounds.contains_key("reload1") {
                                ev.push(GunEvent::ReloadSound(1));
                            }
                            self.reloading = Some(ReloadState::Round { elapsed: overflow, total: *total, stop: false });
                        }
                    } else {
                        self.reloading = Some(state);
                    }
                }
                ReloadState::Close { elapsed, total } => {
                    if fresh {
                        self.close_grace = Some(0.0);
                    }
                    *elapsed += dt;
                    if *elapsed >= *total {
                        ev.push(GunEvent::ReloadDone);
                        if self.close_grace.take().is_some() && active && self.draw == Draw::Out && self.cooldown <= 0.0 && self.has_round() {
                            let _ = self.fire_shot(&mut ev);
                        }
                    } else {
                        self.reloading = Some(state);
                    }
                }
            }
            return ev;
        }

        if !active || self.draw != Draw::Out {
            return ev;
        }
        if self.broken {
            if fresh {
                self.cooldown = self.shot_delay();
                ev.push(GunEvent::Dry);
            }
            return ev;
        }
        if reload {
            self.start_reload(&mut ev);
            return ev;
        }
        if !self.automatic && fresh && self.cooldown > 0.0 {
            self.semi_queued = Some(SEMI_GRACE);
        }
        let wants_fire = if self.automatic {
            if !trigger_down {
                false
            } else if self.spin_up > 0.0 && !self.spun {
                if self.spin_left > dt {
                    self.spin_left -= dt;
                    false
                } else {
                    self.spun = true;
                    self.spin_left = 0.0;
                    true
                }
            } else {
                true
            }
        } else {
            self.cooldown <= 0.0 && (fresh || self.semi_queued.take().is_some())
        };

        if wants_fire && self.cooldown <= 0.0 {
            if self.has_round() {
                let _ = self.fire_shot(&mut ev);
            } else if self.can_manual_reload() {
                self.start_reload(&mut ev);
            } else if fresh {
                self.cooldown = self.shot_delay();
                ev.push(GunEvent::Dry);
            }
        }
        ev
    }

    /// A shot VATS fires (no trigger, no cooldown wait): a round leaves if `ammo_use` (or free 4th) allows.
    pub fn fire_now(&mut self) -> bool {
        if self.broken || self.reloading.is_some() || self.draw != Draw::Out || !self.has_round() {
            return false;
        }
        let free = self.free_fourth_shot && (self.shots + 1).is_multiple_of(4);
        let need = if free { 0 } else { self.ammo_use };
        self.shots = self.shots.wrapping_add(1);
        self.mag = self.mag.saturating_sub(need);
        self.last_shot_spent = need > 0;
        self.cooldown = self.shot_delay();
        self.recoil = 1.0;
        self.since_shot = Some(0.0);
        true
    }

    /// The camera cuts to a drawn weapon when V.A.T.S. starts with the weapon holstered.
    pub fn ready_for_vats(&mut self) {
        self.draw = Draw::Out;
        self.since_shot = None;
    }

    /// The shot just fired was a mine laid by a clip of its own: the arms do not play the
    /// attack again for it, and the next waits only the `rest` of that clip.
    pub fn laid(&mut self, rest: f32) {
        self.since_shot = None;
        self.recoil = 0.0;
        self.cooldown = rest.max(0.05);
    }

    /// What the first-person arms show now; `shot_len` is the attack clip's length.
    pub fn hands(&self, shot_len: f32) -> HandsPose {
        match self.reloading {
            Some(ReloadState::Whole { elapsed, total }) => {
                return HandsPose::Reloading((elapsed / total.max(0.01)).clamp(0.0, 1.0));
            }
            Some(ReloadState::Open { elapsed, total, .. }) => {
                return HandsPose::ReloadOpen((elapsed / total.max(0.01)).clamp(0.0, 1.0));
            }
            Some(ReloadState::Round { elapsed, total, .. }) => {
                let split = self.round_reload.map_or(0.6, |r| r.round / (r.round + r.close).max(0.01));
                let k = (elapsed / total.max(0.01)).clamp(0.0, 1.0) * split;
                return HandsPose::Reloading(k);
            }
            Some(ReloadState::Close { elapsed, total }) => {
                let split = self.round_reload.map_or(0.6, |r| r.round / (r.round + r.close).max(0.01));
                let k = split + (elapsed / total.max(0.01)).clamp(0.0, 1.0) * (1.0 - split);
                return HandsPose::Reloading(k);
            }
            None => {}
        }
        match self.draw {
            Draw::Equipping(t) => return HandsPose::Equipping(t),
            Draw::Unequipping(t) => return HandsPose::Unequipping(t),
            Draw::Away => return HandsPose::Unequipping(self.clips.unequip),
            Draw::Out => {}
        }
        if let (Some(round), true) = (self.heavy, self.automatic) {
            return match self.fire_t {
                Some(t) if round.is_none() => HandsPose::Shot(t % shot_len.max(0.05)),
                Some(t) if t < shot_len => HandsPose::Shot(t),
                _ => HandsPose::Held,
            };
        }
        match self.since_shot {
            Some(t) if t < shot_len => HandsPose::Shot(t),
            _ => HandsPose::Held,
        }
    }

    /// Whether the weapon is out or on its way in or out (the arms are drawn).
    pub fn shown(&self) -> bool {
        self.draw != Draw::Away
    }

    /// Whether it is out and done drawing: it can fire, aim down the sights, reload.
    pub fn ready(&self) -> bool {
        self.draw == Draw::Out
    }

    /// Whether it is on its way out or away (firing, the sights and V.A.T.S. wait).
    pub fn changing(&self) -> bool {
        matches!(self.draw, Draw::Equipping(_) | Draw::Unequipping(_))
    }

    /// Whether the weapon's model is in the hand now: from the equip clip's `Attach` key
    /// to the unequip clip's `Detach` key.
    pub fn in_hand(&self) -> bool {
        match self.draw {
            Draw::Away => false,
            Draw::Out => true,
            Draw::Equipping(t) => t >= self.clips.attach,
            Draw::Unequipping(t) => t < self.clips.detach,
        }
    }

    /// The draw cycle now.
    pub fn draw_state(&self) -> Draw {
        self.draw
    }

    /// 0 down .. 1 up, for the fallback weapon held without arms.
    fn raised(&self) -> f32 {
        match self.draw {
            Draw::Away => 0.0,
            Draw::Out => 1.0,
            Draw::Equipping(t) => (t / self.clips.equip.max(0.01)).clamp(0.0, 1.0),
            Draw::Unequipping(t) => 1.0 - (t / self.clips.unequip.max(0.01)).clamp(0.0, 1.0),
        }
    }

    /// The walking sway of the arms in the view's (right, up, forward) units.
    pub fn sway(&self) -> glam::Vec3 {
        let (s1, s2) = (self.sway.sin(), (self.sway * 2.0).sin());
        glam::Vec3::new(0.45 * s1, 0.35 * s2, 0.0) * self.sway_amount
    }

    /// Model to world for the weapon held in front of the camera at `eye` looking along `dir`.
    /// The weapon's model has its barrel along +x and its top along +y [observed: the 9mm
    /// pistol's bounds and picture].
    pub fn held(&self, eye: Vec3, dir: Vec3) -> Mat4 {
        let f = dir.normalize_or_zero();
        let r = f.cross(Vec3::Z).normalize_or(Vec3::X);
        let u = r.cross(f);
        // Camera basis: model x → forward, y → up, z → right.
        let basis = Mat4::from_cols(f.extend(0.0), u.extend(0.0), r.extend(0.0), eye.extend(1.0));
        let rel = match self.reloading {
            Some(ReloadState::Whole { elapsed, total }) => (elapsed / total.max(0.01)).clamp(0.0, 1.0),
            Some(ReloadState::Open { .. }) => 0.15,
            Some(ReloadState::Round { .. }) => 0.5,
            Some(ReloadState::Close { .. }) => 0.85,
            None => 0.0,
        };
        let dip = (rel * std::f32::consts::PI).sin();
        let low = 1.0 - self.raised();
        let k = self.recoil * self.recoil;
        let (s1, s2) = (self.sway.sin(), (self.sway * 2.0).sin());
        // Offsets in (forward, up, right).
        let pos = Vec3::new(23.0 - 3.5 * k, -8.5 - 3.5 * dip - 14.0 * low + 0.35 * s2 * self.sway_amount, 7.5 - 2.0 * dip + 0.45 * s1 * self.sway_amount);
        // Turned a little toward the crosshair, pitched up by the shot, turned in and rolled
        // while reloading.
        let rot = Quat::from_rotation_y(0.06 + 0.35 * dip) * Quat::from_rotation_z(0.18 * k - 0.5 * low + 0.15 * dip) * Quat::from_rotation_x(-0.45 * dip);
        basis * Mat4::from_rotation_translation(rot, pos)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_mod_combination_draws_its_own_model() {
        let w = WeaponDef::parse("model plain.nvm\nsighting 1 2 3\nmodel_mod 1 ext.nvm\nmodel_mod 5 scope.nvm\nsighting_mod 5 4 5 6\n");
        assert_eq!(w.with_mods(0), (Some("plain.nvm".into()), Some([1.0, 2.0, 3.0])));
        assert_eq!(w.with_mods(1), (Some("ext.nvm".into()), None));
        assert_eq!(w.with_mods(5), (Some("scope.nvm".into()), Some([4.0, 5.0, 6.0])));
        assert_eq!(w.with_mods(2), (Some("plain.nvm".into()), Some([1.0, 2.0, 3.0])), "no model of its own");
    }
    use super::*;

    fn drawn() -> Gun {
        let mut g = Gun::new(WeaponDef::parse("clip 2\ndelay 0.2\nreload 1.0\nsound reload1 a.wav\nsound reload2 b.wav"));
        g.reserve = 3;
        let ev = g.update(false, false, true, 0.0, 1.0);
        assert_eq!(ev, vec![GunEvent::Drawn]);
        g
    }

    /// A minigun held for two seconds from a standstill, then let go: where its clip is.
    #[test]
    fn a_minigun_in_the_players_hands_spins_up_goes_round_and_runs_out() {
        for fps in [30.0f32, 60.0] {
            let mut g = Gun::new(WeaponDef::parse("clip 240\ndelay 0.05\nreload 1.0\ntype 2hh\nfp_spin_up 0.967\nfp_attack_loop 0.967 1.633\n"));
            g.def.prefix = "2hh".into();
            (g.automatic, g.spin_up, g.heavy) = (true, 0.967, g.def.heavy_round());
            assert_eq!(g.heavy, Some(Some((0.967, 1.633))));
            g.update(false, false, true, 0.0, 2.0);
            let (mut shots, mut seen) = (0, Vec::new());
            for k in 0..(4.0 * fps) as usize {
                let t = k as f32 / fps;
                shots += g.update(t < 3.0, false, true, 0.0, 1.0 / fps).iter().filter(|e| **e == GunEvent::Shot).count();
                seen.push((t, g.hands(2.5)));
            }
            let at = |t: f32| match seen[(t * fps) as usize].1 {
                HandsPose::Shot(x) => x,
                p => panic!("{p:?} at {t}"),
            };
            assert!((at(0.5) - 0.5).abs() < 0.06, "spinning up: {}", at(0.5));
            for t in [1.1, 1.9, 2.5, 2.9] {
                assert!((0.967..1.634).contains(&at(t)), "going round at {t}: {}", at(t));
            }
            assert!(at(3.8) > 1.7, "running out: {}", at(3.8));
            // Two seconds of fire at twenty a second.
            assert!((39..=42).contains(&shots), "{shots} shots at {fps}");
        }
    }

    #[test]
    fn a_gatling_laser_goes_round_its_short_clip() {
        let mut g = Gun::new(WeaponDef::parse("clip 240\ndelay 0.05\nreload 1.0\n"));
        g.def.prefix = "2hh".into();
        (g.automatic, g.heavy) = (true, g.def.heavy_round());
        assert_eq!(g.heavy, Some(None));
        g.update(false, false, true, 0.0, 2.0);
        let mut most = 0.0f32;
        for _ in 0..30 {
            g.update(true, false, true, 0.0, 1.0 / 30.0);
            match g.hands(0.2) {
                HandsPose::Shot(t) => most = most.max(t),
                p => panic!("{p:?}"),
            }
        }
        assert!(most > 0.12 && most < 0.2, "{most}");
        for _ in 0..12 {
            g.update(false, false, true, 0.0, 1.0 / 30.0);
        }
        assert_eq!(g.hands(0.2), HandsPose::Held);
    }

    #[test]
    fn shots_wait_for_the_delay_and_empty_the_magazine() {
        let mut g = drawn();
        g.automatic = true;
        assert_eq!(g.update(true, false, true, 0.0, 0.01), vec![GunEvent::Shot]);
        assert!(g.update(true, false, true, 0.0, 0.1).is_empty(), "too soon");
        assert_eq!(g.update(true, false, true, 0.0, 0.15), vec![GunEvent::Shot]);
        assert_eq!(g.mag, 0);
        // The next pull reloads, with the two sounds, and fills from the reserve.
        assert_eq!(g.update(true, false, true, 0.0, 0.3), vec![GunEvent::ReloadStart]);
        let mut sounds = Vec::new();
        for _ in 0..20 {
            sounds.extend(g.update(false, false, true, 0.0, 0.06));
        }
        assert_eq!(sounds, vec![GunEvent::ReloadSound(1), GunEvent::ReloadSound(2), GunEvent::ReloadDone]);
        assert_eq!((g.mag, g.reserve), (2, 1));
    }

    #[test]
    fn semi_auto_requires_fresh_pull_and_uses_grace() {
        let mut g = drawn();
        g.def.clip = 5;
        g.mag = 5;
        g.automatic = false;
        assert_eq!(g.update(true, false, true, 0.0, 0.01), vec![GunEvent::Shot]);
        // Holding the trigger past cooldown does not fire semi-auto again.
        assert!(g.update(true, false, true, 0.0, 0.3).is_empty());
        // Release, then pull cleanly -> 2nd shot.
        g.update(false, false, true, 0.0, 0.02);
        assert_eq!(g.update(true, false, true, 0.0, 0.02), vec![GunEvent::Shot]);
        g.update(false, false, true, 0.0, 0.15);
        // Pull at remaining 0.05s (< SEMI_GRACE 0.08s), then release and tick past cooldown -> 3rd shot.
        assert!(g.update(true, false, true, 0.0, 0.01).is_empty());
        assert_eq!(g.update(false, false, true, 0.0, 0.05), vec![GunEvent::Shot]);
    }

    #[test]
    fn ammo_use_free_fourth_shot_and_regen_work() {
        let mut g = drawn();
        g.def.clip = 10;
        g.mag = 10;
        g.ammo_use = 3;
        g.free_fourth_shot = true;
        // Shot 1..3 spend 3 rounds each -> 1 left; Shot 4 is free -> still 1 left!
        for expected_mag in [7, 4, 1, 1] {
            g.update(false, false, true, 0.0, 0.01);
            assert_eq!(g.update(true, false, true, 0.0, 0.25), vec![GunEvent::Shot]);
            assert_eq!(g.mag, expected_mag);
        }
        assert!(!g.last_shot_spent());
        // Ammo use 0 (Laser Detonator): fires with mag = 0 and never reloads.
        g.ammo_use = 0;
        g.mag = 0;
        g.update(false, false, true, 0.0, 0.01);
        assert_eq!(g.update(true, false, true, 0.0, 0.25), vec![GunEvent::Shot]);
        assert!(g.update(false, true, true, 0.0, 0.05).is_empty());

        // Recharger weapon: regenerates 1 round every regen_rate seconds and skips manual reload.
        let mut r = drawn();
        r.def.clip = 5;
        r.mag = 0;
        r.ammo_use = 1;
        r.regen_rate = 0.5;
        assert!(r.update(false, true, true, 0.0, 0.1).is_empty(), "cannot manually reload recharger");
        r.update(false, false, true, 0.0, 1.0);
        assert_eq!(r.mag, 2);
    }

    #[test]
    fn round_reload_interrupt_and_broken_gate() {
        let mut g = drawn();
        g.def.clip = 6;
        g.mag = 0;
        g.reserve = 10;
        g.round_reload = Some(RoundReload { open: 0.2, round: 0.4, close: 0.3 });
        assert_eq!(g.update(false, true, true, 0.0, 0.05), vec![GunEvent::ReloadStart]);
        // Finish open + load 2 rounds (0.2 + 0.4 + 0.4 = 1.0s).
        g.update(false, false, true, 0.0, 0.22);
        g.update(false, false, true, 0.0, 0.4);
        assert_eq!(g.mag, 1);
        // Pull trigger while loading 2nd round -> stops after round in hand and closes cleanly without shooting.
        assert!(g.update(true, false, true, 0.0, 0.1).is_empty());
        g.update(false, false, true, 0.0, 0.32);
        assert_eq!(g.mag, 2);
        assert!(g.reloading(), "should now be closing");
        assert_eq!(g.update(false, false, true, 0.0, 0.35), vec![GunEvent::ReloadDone]);
        assert!(!g.reloading());

        // Broken weapon emits Dry once on fresh press and blocks firing.
        g.broken = true;
        assert_eq!(g.update(true, false, true, 0.0, 0.05), vec![GunEvent::Dry]);
        assert!(g.update(true, false, true, 0.0, 0.3).is_empty());
        assert!(!g.fire_now());
    }

    #[test]
    fn fists_fallback_loads_without_file() {
        let dir = Path::new(".");
        let fists = WeaponDef::load_id(dir, FISTS_ID).expect("Fists fallback");
        assert_eq!(fists.id, FISTS_ID);
        assert_eq!(fists.prefix, "h2h");
        assert!(fists.melee.is_some());
    }

    #[test]
    fn nothing_left_clicks() {
        let mut g = drawn();
        g.reserve = 0;
        g.update(true, false, true, 0.0, 0.01);
        g.update(false, false, true, 0.0, 0.01);
        g.update(true, false, true, 0.0, 0.3);
        g.update(false, false, true, 0.0, 0.01);
        assert_eq!(g.update(true, false, true, 0.0, 0.3), vec![GunEvent::Dry]);
        assert!(g.update(false, true, true, 0.0, 0.3).is_empty(), "no reload without rounds");
    }

    #[test]
    fn the_draw_cycle_plays_its_clips_to_the_end_and_moves_the_weapon_at_the_keys() {
        let mut g = Gun::new(WeaponDef::parse("clip 2\ndelay 0.2\nreload 1.0"));
        g.clips = DrawClips { equip: 0.6, attach: 0.2, unequip: 0.5, detach: 0.3 };
        assert_eq!(g.update(false, false, true, 0.0, 0.1), vec![GunEvent::Drawn]);
        assert!(!g.in_hand(), "before Attach");
        assert!(g.update(true, false, true, 0.0, 0.15).is_empty(), "no shot while equipping");
        assert!(g.in_hand() && g.changing());
        // Put away half way: the equip plays to its end first.
        g.update(false, false, false, 0.0, 0.1);
        assert!(matches!(g.draw_state(), Draw::Equipping(_)));
        g.update(false, false, false, 0.0, 0.3);
        assert_eq!(g.draw_state(), Draw::Out);
        assert_eq!(g.update(false, false, false, 0.0, 0.1), vec![GunEvent::Holstering]);
        assert!(g.in_hand(), "before Detach");
        g.update(false, false, false, 0.0, 0.25);
        assert!(!g.in_hand(), "after Detach");
        g.update(false, false, false, 0.0, 0.3);
        assert_eq!(g.draw_state(), Draw::Away);
        assert!(!g.shown());
    }

    #[test]
    fn the_weapon_is_held_in_front_lower_right() {
        let mut g = drawn();
        g.update(false, false, true, 0.0, 1.0);
        let m = g.held(Vec3::ZERO, Vec3::Y);
        let p = m.transform_point3(Vec3::ZERO);
        assert!(p.y > 10.0 && p.z < -5.0 && p.x > 5.0, "{p}");
        // The barrel points ahead.
        let b = m.transform_vector3(Vec3::X);
        assert!(b.y > 0.9, "{b}");
    }
}
