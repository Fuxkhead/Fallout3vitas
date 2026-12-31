//! Hostile actors and their guns (`actors/arms.txt`, made by `nvv-hostility` and `nvv-actors
//! --arms`): who attacks the player at the start of a new game by NVForever's rules
//! (Aggression against the faction relation…), and the ranged weapon each fights with.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

/// A carried weapon with a committed attack instead of the firearm aim/fire cycle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Attack {
    Melee { reach: f32 },
    Throw { min: f32, max: f32 },
}

#[derive(Clone, Copy, Debug)]
pub struct TimedAttack {
    pub kind: Attack,
    pub contact: f32,
    pub duration: f32,
}

impl TimedAttack {
    pub fn new(kind: Attack, contact: Option<f32>, duration: f32) -> Self {
        let duration = duration.max(0.25);
        let contact = contact.filter(|t| *t > 0.0).unwrap_or(duration * 0.5);
        Self { kind, contact: contact.min(duration), duration }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NpcGun {
    /// One-bone model in `actors/models`, held at the skeleton's `Weapon` node.
    pub model: String,
    pub damage: f32,
    pub delay: f32,
    /// The spread cone's median angle (degrees).
    pub spread: f32,
    /// How far it is fired from.
    pub range: f32,
    /// The shot's 3D sound: attenuation distances and takes under `sound/`.
    pub min: f32,
    pub max: f32,
    pub files: Vec<String>,
    /// The sound that goes round while its shots keep coming (a flame's, a minigun's).
    pub round: Vec<String>,
    /// The weapon type's clips on the human skeleton: holding it out, firing, running with
    /// it (`clips` lines; None where missing).
    pub aim_clip: Option<String>,
    pub attack_clip: Option<String>,
    pub run_clip: Option<String>,
    /// The name of its attack animation (`attackspin`), and the times its firing clip goes
    /// round between (`crate::firing`), once the weapon's record is in (`paced`).
    pub stem: String,
    pub round_of: Option<(f32, f32)>,
    /// The weapon's animation type prefix (`2hm`, `1hp`...): a creature rig's own swings
    /// of that type are played when it has them (`Catalogue::weapons`).
    pub prefix: String,
    /// How an NPC paces its shots, from the weapon's record once the game's rules have
    /// it (`paced`): automatic weapons fire in bursts at `fire_rate`; after a
    /// semi-automatic shot the NPC waits the weapon's Semi-Automatic Fire Delay
    /// (min, max) besides `delay` [NVForever combat-rules.md §4.1, `npc_combat`].
    pub paced: bool,
    pub automatic: bool,
    pub fire_rate: f32,
    pub semi_delay: [f32; 2],
    /// It fires on in long bursts ([`long_burst`]).
    pub long: bool,
    /// Its reload, once the weapon's own file is in ([`Reload`]).
    pub reload: Option<Reload>,
}

/// How a gun is reloaded in a fight. A people's gun was never empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reload {
    /// Rounds it holds.
    pub rounds: u32,
    /// Seconds it takes; for one loaded round by round, its opening and all its rounds'.
    pub secs: f32,
    /// The weapon type's reload clip on the human skeleton, played once over `secs`, or, one
    /// loaded round by round, over and over.
    pub clip: Option<String>,
    pub by_round: bool,
    /// What is heard on the way, by the player's own four moments.
    pub sounds: Vec<Vec<String>>,
}

/// The most rounds an NPC is seen to put in one by one [design: it does not stand for a whole
/// shotgun's twelve].
const PUT_IN: u32 = 5;
/// How long the last shot's clip has before the reload starts, seconds [design].
const AFTER_SHOT: f32 = 0.35;

impl Reload {
    /// `def`'s: None for what has no magazine to change (the bare hands, a blade, a grenade).
    pub fn of(def: &crate::weapon::WeaponDef) -> Option<Reload> {
        let clip = def.clips.get("tp_reload").cloned()?;
        if def.melee.is_some() || def.thrown || def.clip == 0 {
            return None;
        }
        let by_round = def.clips.contains_key("fp_reloadstart");
        let secs = if by_round { def.reload.min(1.0) * def.clip.min(PUT_IN) as f32 } else { def.reload };
        let sounds = (1..=4).map(|k| def.sounds.get(&format!("reload{k}")).cloned().unwrap_or_default()).collect();
        Some(Reload { rounds: def.clip, secs: secs.clamp(0.5, 6.0), clip: Some(clip), by_round, sounds })
    }
}

/// What is left in one fighter's gun.
#[derive(Clone, Debug, Default)]
pub struct Magazine {
    /// The gun (its model) it is of, and the rounds left in it.
    of: String,
    left: u32,
    /// Seconds into its reload; below 0 while the last shot still shows.
    into: Option<f32>,
}

impl Magazine {
    /// `dt` on with `gun` in hand: how far its reload is on (seconds), while there is one, and
    /// which of its sounds falls now.
    pub fn step(&mut self, gun: &NpcGun, dt: f32) -> (Option<f32>, Option<usize>) {
        let Some(r) = &gun.reload else {
            self.into = None;
            return (None, None);
        };
        if self.of != gun.model {
            *self = Magazine { of: gun.model.clone(), left: r.rounds, into: None };
        }
        let Some(t) = self.into.as_mut() else { return (None, None) };
        let before = *t;
        *t += dt;
        let now = *t;
        if now >= r.secs {
            (self.left, self.into) = (r.rounds, None);
            return (None, None);
        }
        let sound = crate::weapon::RELOAD_SOUND_AT.iter().position(|at| before < at * r.secs && now >= at * r.secs);
        (Some(now), sound)
    }

    /// A shot is fired: whether it was the last one and the reload is on.
    pub fn shot(&mut self, gun: &NpcGun) -> bool {
        self.left = self.left.saturating_sub(1);
        let empty = self.left == 0 && gun.reload.is_some() && self.into.is_none();
        if empty {
            self.into = Some(-AFTER_SHOT);
        }
        empty
    }
}

/// How long a gun marked Long Burst is fired at a time, seconds, shortest and longest: from the
/// game's own long burst in V.A.T.S. (`fVATSShotLongBurstTime`, 1.75 in Fallout3.esm) up
/// [design: the longest].
const LONG_BURST: (f32, f32) = (1.75, 4.0);

/// Whether a weapon of these flags is fired in long bursts: the WEAP's own mark (the miniguns,
/// the Gatling lasers, the Flamers), and the heavy automatics that lack it beside their like
/// (Fawkes' Gatling laser, Eugene). They were fired as a rifle is, 0.4 s at a time, which a
/// minigun spends on eight of its rounds.
pub fn fires_long(flags: &[String], automatic: bool, prefix: &str) -> bool {
    automatic && (prefix == "2hh" || flags.iter().any(|f| f == "Long Burst"))
}

/// The rounds of a burst of `gun`, `unit` a roll from 0 to 1.
pub fn burst_rounds(gun: &NpcGun, unit: f32) -> u32 {
    if gun.long {
        let secs = LONG_BURST.0 + (LONG_BURST.1 - LONG_BURST.0) * unit;
        return ((secs / gun.delay.max(0.02)) as u32).max(1);
    }
    fnv_combat::vats::burst_shots(gun.fire_rate)
}

#[derive(Default)]
pub struct Arms {
    pub guns: HashMap<u32, Rc<NpcGun>>,
    pub attacks: HashMap<u32, TimedAttack>,
    /// Hostile actors by reference, with their gun (None: they fight up close).
    pub hostile: HashMap<u32, Option<u32>>,
}

impl Arms {
    pub fn parse(text: &str) -> Arms {
        let mut a = Arms::default();
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        let mut last = None;
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.first().copied() {
                Some("weapon") if f.len() >= 10 => {
                    let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                    if let Some(id) = hex(f[1]) {
                        let files = if f[9] == "-" { Vec::new() } else { f[9].split(',').map(|s| format!("sound/{s}")).collect() };
                        a.guns.insert(id, Rc::new(NpcGun { model: f[2].to_string(), damage: n(3).max(1.0), delay: n(4).max(0.05), spread: n(5), range: n(6).max(300.0), min: n(7), max: n(8).max(1.0), files, round: Vec::new(), aim_clip: None, attack_clip: None, run_clip: None, stem: String::new(), round_of: None, prefix: String::new(), paced: false, automatic: false, fire_rate: 0.0, semi_delay: [0.0; 2], long: false, reload: None }));
                        last = Some(id);
                    }
                }
                // The clips of the weapon on the line before.
                Some("clips") if f.len() >= 4 => {
                    let c = |i: usize| (f[i] != "-").then(|| f[i].to_string());
                    if let Some(g) = last.and_then(|id| a.guns.get_mut(&id)).map(Rc::make_mut) {
                        g.aim_clip = c(1);
                        g.attack_clip = c(2);
                        g.run_clip = c(3);
                        if let Some(p) = f.get(4) {
                            g.prefix = p.to_string();
                        }
                    }
                }
                Some("hostile") if f.len() >= 3 => {
                    if let Some(r) = hex(f[1]) {
                        a.hostile.insert(r, hex(f[2]));
                    }
                }
                _ => {}
            }
        }
        a
    }

    pub fn load(dir: &Path) -> Arms {
        Arms::parse(&std::fs::read_to_string(dir.join("actors").join("arms.txt")).unwrap_or_default())
    }

    /// The gun actor `form_id` fights with, if it is hostile and has one.
    pub fn gun_of(&self, form_id: u32) -> Option<&Rc<NpcGun>> {
        self.guns.get(&(*self.hostile.get(&form_id)?)?)
    }
}

/// The chance that a shot from `dist` away hits the player [hypothesis: the game rolls the
/// spread cone, widened by the shooter's skill, against the player's body; here: closer and
/// steadier hits more].
pub fn hit_chance(gun: &NpcGun, dist: f32) -> f32 {
    (0.6 - dist / gun.range * 0.4 - gun.spread * 0.05).clamp(0.1, 0.65)
}

/// A gunman's shot does this part of its gun's damage [hypothesis: the guns actors carry are
/// worn (their condition lowers the damage) and the player's armour takes some].
pub const NPC_DAMAGE: f32 = 0.75;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minigun_is_fired_in_long_bursts_and_a_rifle_is_not() {
        let long = vec!["Override - Action Points".to_string(), "Long Burst".to_string()];
        assert!(fires_long(&long, true, "2hh") && fires_long(&[], true, "2hh") && fires_long(&long, true, "1hm"));
        assert!(!fires_long(&["Short Burst".to_string()], true, "2ha") && !fires_long(&long, false, "2hh"));
        let gun = |long| NpcGun { delay: 0.05, fire_rate: 20.0, long, automatic: true, ..Default::default() };
        assert_eq!((burst_rounds(&gun(true), 0.0), burst_rounds(&gun(true), 1.0)), (35, 80));
        assert_eq!(burst_rounds(&gun(false), 0.5), 8);
    }

    /// Eight shots, then the reload: the last shot shown, the sounds on the way, and full again;
    /// another gun in the hand is a full one.
    #[test]
    fn a_gun_is_reloaded_when_it_is_empty() {
        let g = NpcGun { model: "pistol".into(), reload: Some(Reload { rounds: 8, secs: 2.0, ..Default::default() }), ..Default::default() };
        let mut m = Magazine::default();
        assert_eq!(m.step(&g, 0.03), (None, None));
        assert!((0..7).all(|_| !m.shot(&g)) && m.shot(&g));
        assert!(m.step(&g, 0.1).0.is_some_and(|t| t < 0.0));
        let (mut heard, mut secs) = (Vec::new(), 0.1f32);
        while let (Some(_), s) = m.step(&g, 0.03) {
            heard.extend(s);
            secs += 0.03;
        }
        assert_eq!(heard, [0, 1, 2, 3]);
        assert!((secs - 2.35).abs() < 0.1, "{secs}");
        assert!(!m.shot(&g) && m.step(&g, 0.03).0.is_none());
        let other = NpcGun { model: "rifle".into(), reload: Some(Reload { rounds: 1, secs: 1.0, ..Default::default() }), ..Default::default() };
        assert!(m.step(&other, 0.03).0.is_none() && m.shot(&other));
        // One with nothing to reload fires on.
        let endless = NpcGun::default();
        let mut m = Magazine::default();
        assert!((0..50).all(|_| m.step(&endless, 0.03).0.is_none() && !m.shot(&endless)));
    }

    #[test]
    fn reads_guns_and_hostiles() {
        let a = Arms::parse("weapon 0008F21A abc.nvm 40 0.500 0.30 2000 255 2400 x.wav,y.wav\nhostile 000F36F2 0008F21A\nhostile 00012345 -\n");
        let g = a.gun_of(0x000F_36F2).expect("a gun");
        assert_eq!((g.damage, g.range, g.files.len()), (40.0, 2000.0, 2));
        assert!(a.hostile.contains_key(&0x0001_2345) && a.gun_of(0x0001_2345).is_none());
        assert!(hit_chance(g, 300.0) > hit_chance(g, 1800.0));
    }
}
