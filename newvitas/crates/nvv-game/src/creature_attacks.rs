//! Small catalogue of strikes sampled from the installed game's creature rigs.

use crate::firing::FireClip;
use nvv_render::rigmoves::{LayerClip, RigMoves};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy)]
pub struct NaturalAttack {
    pub damage: f32,
    pub reach: f32,
    /// Standing power attack chance, 0..1.
    pub power_chance: f32,
}

pub struct Strike {
    pub clip: String,
    pub duration: f32,
    pub hit: f32,
    pub power: bool,
}

#[derive(Default)]
pub struct Catalogue {
    pub rigs: HashMap<String, Vec<Strike>>,
    /// A rig's own swings with a held melee weapon, by (rig, weapon type: `1hm`, `2hm`).
    pub weapons: HashMap<(String, String), Vec<Strike>>,
    /// A rig's own clips with a gun, by (rig, weapon type).
    pub guns: HashMap<(String, String), GunClips>,
    /// How fast a rig runs.
    pub paces: HashMap<String, Pacing>,
    /// How it stands in a fight, turns on the spot and swims (for the renderer).
    pub moves: HashMap<String, RigMoves>,
}

/// A rig's run (`p:<clip>:<fight>:<c|n>:<walk>` lines): the ground its run clip covers in a
/// second by its own root, its speed in a fight, and its walk's, units a second at a size
/// of 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pacing {
    pub clip: f32,
    pub fight: f32,
    /// People run at one speed whatever their size.
    pub person: bool,
    /// Its walk clip's own speed; 0 when it has none that moves it (or was cooked before
    /// 2026-12-25).
    pub walk: f32,
}

/// How a creature holds a gun, fires it, takes it up and carries it: its own clips.
#[derive(Default, Clone)]
pub struct GunClips {
    pub aim: Option<(String, f32)>,
    /// The plainest of its firing clips.
    pub attack: Option<(String, f32)>,
    /// Each by its name (`attackspin`): which one is the weapon's.
    pub fires: HashMap<String, (String, FireClip)>,
    pub equip: Option<String>,
    pub unequip: Option<String>,
    /// Its place while it is away, and the bone it hangs on.
    pub holster: Option<(String, String)>,
    /// It throws one: the clip, its length and when the hand lets go (Liberty Prime's bombs).
    pub throw: Option<(String, f32, f32)>,
}

impl GunClips {
    /// The clip it fires a weapon with whose attack animation is `stem`, or its plainest.
    pub fn firing(&self, stem: &str) -> Option<(&str, FireClip)> {
        if let Some((c, f)) = self.fires.get(stem) {
            return Some((c, *f));
        }
        let (c, len) = self.attack.as_ref()?;
        let known = self.fires.values().find(|(n, _)| n == c).map(|(_, f)| *f);
        Some((c, known.unwrap_or(FireClip::new(*len, None))))
    }
}

impl Catalogue {
    pub fn load(cooked: &Path) -> Self {
        let text = std::fs::read_to_string(cooked.join("actors").join("creature_attacks.txt")).unwrap_or_default();
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let mut catalogue = Self::default();
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let (Some(rig), Some(clip), Some(duration), Some(hit), Some(kind)) = (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
            let (Ok(duration), Ok(hit)) = (duration.parse::<f32>(), hit.parse::<f32>()) else { continue };
            if !duration.is_finite() || !(0.0 < hit && hit <= duration) {
                continue;
            }
            // The bones it moves over the run (`b=`, after the file's name): all without.
            let extra = parts.nth(1);
            let over = extra.and_then(|b| b.strip_prefix("b=")).filter(|b| *b != "*").map(|b| b.split(',').filter_map(|n| n.parse().ok()).collect::<Vec<u16>>());
            let layer = || LayerClip { clip: clip.to_string(), len: duration, over: over.clone() };
            if let Some(what) = kind.strip_prefix("s:") {
                let m = catalogue.moves.entry(rig.to_string()).or_default();
                match what {
                    "equip" => m.equip = Some(layer()),
                    "aim" => m.aim = Some(layer()),
                    "unequip" => m.unequip = Some(layer()),
                    _ => {}
                }
                continue;
            }
            if let Some(what) = kind.strip_prefix("m:") {
                let m = catalogue.moves.entry(rig.to_string()).or_default();
                let to = match what {
                    "walk" => &mut m.walk,
                    "turnleft" => &mut m.turn[0],
                    "turnright" => &mut m.turn[1],
                    "swim" => &mut m.swim[0],
                    "swimwalk" => &mut m.swim[1],
                    "swimrun" => &mut m.swim[2],
                    _ => continue,
                };
                *to = Some(clip.to_string());
                continue;
            }
            if let Some(w) = kind.strip_prefix("w:") {
                catalogue.weapons.entry((rig.to_string(), w.to_string())).or_default().push(Strike { clip: clip.to_string(), duration, hit, power: false });
                continue;
            }
            if let Some(w) = kind.strip_prefix("t:") {
                catalogue.guns.entry((rig.to_string(), w.to_string())).or_default().throw = Some((clip.to_string(), duration, hit));
                continue;
            }
            if let Some((w, what)) = kind.strip_prefix("g:").and_then(|k| k.split_once(':')) {
                let g = catalogue.guns.entry((rig.to_string(), w.to_string())).or_default();
                *(if what == "aim" { &mut g.aim } else { &mut g.attack }) = Some((clip.to_string(), duration));
                continue;
            }
            if let Some((w, what)) = kind.strip_prefix("h:").and_then(|k| k.split_once(':')) {
                let g = catalogue.guns.entry((rig.to_string(), w.to_string())).or_default();
                match what {
                    "equip" => g.equip = Some(clip.to_string()),
                    "unequip" => g.unequip = Some(clip.to_string()),
                    "holster" => g.holster = extra.and_then(|e| e.strip_prefix("on=")).map(|b| (clip.to_string(), b.replace('_', " "))),
                    _ => {
                        let round = extra.and_then(|e| e.strip_prefix("round=")?.split_once(':')).and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
                        g.fires.insert(what.to_string(), (clip.to_string(), FireClip::new(duration, round)));
                    }
                }
                continue;
            }
            if let Some(p) = kind.strip_prefix("p:") {
                let f: Vec<&str> = p.split(':').collect();
                if let [Ok(clip), Ok(fight)] = [0, 1].map(|k| f.get(k).copied().unwrap_or("").parse::<f32>()) {
                    if clip.is_finite() && fight.is_finite() && clip > 0.0 && fight > 0.0 {
                        let walk = f.get(3).and_then(|w| w.parse::<f32>().ok()).filter(|w| w.is_finite() && *w > 0.0).unwrap_or(0.0);
                        catalogue.paces.insert(rig.to_string(), Pacing { clip, fight, person: f.get(2) == Some(&"n"), walk });
                    }
                }
                continue;
            }
            if !matches!(kind, "strike" | "power") {
                continue;
            }
            catalogue.moves.entry(rig.to_string()).or_default().strikes.push(layer());
            catalogue.rigs.entry(rig.to_string()).or_default().push(Strike { clip: clip.to_string(), duration, hit, power: kind == "power" });
        }
        catalogue
    }
}

#[derive(Default)]
pub(crate) struct Swing {
    pub active: Option<(usize, f32)>,
    next: usize,
    /// The time into its run its legs are at while it strikes on the move, and how long
    /// ago it last moved.
    legs: f32,
    still: f32,
}

/// A creature that strikes as it goes keeps its legs running this long after it stops (a
/// step not taken for a frame or two is no stop).
const LEGS_HOLD: f32 = 0.25;

impl Swing {
    /// It moved on by `stride` seconds of its run this frame (0: it stood). The time its legs
    /// are at, while they run.
    pub fn run_on(&mut self, stride: f32, dt: f32) -> Option<f32> {
        if stride > 0.0 {
            self.still = 0.0;
            self.legs += stride;
        } else {
            self.still += dt;
        }
        (self.legs > 0.0 && self.still < LEGS_HOLD).then_some(self.legs)
    }

    pub fn begin(&mut self, strikes: &[Strike], try_power: bool) {
        let power = try_power.then(|| strikes.iter().position(|s| s.power)).flatten();
        let choice = power.or_else(|| {
            for index in (self.next..strikes.len()).chain(0..self.next) {
                if !strikes[index].power {
                    self.next = (index + 1) % strikes.len();
                    return Some(index);
                }
            }
            strikes.iter().position(|s| s.power)
        });
        self.active = choice.map(|index| (index, 0.0));
    }

    /// Current clip, sample time, and whether this frame crossed the impact key.
    pub fn step(&mut self, strikes: &[Strike], dt: f32) -> Option<(usize, f32, bool)> {
        let (index, before) = self.active?;
        let strike = strikes.get(index)?;
        let now = before + dt;
        self.active = (now < strike.duration).then_some((index, now));
        Some((index, now.min((strike.duration - 0.001).max(0.0)), before < strike.hit && now >= strike.hit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Protectron fires with its own clip and holds its own aim.
    #[test]
    fn a_robot_fires_with_its_own_clips() {
        let data = Catalogue::parse("rig aim.nvk 1.6 1.6 g:1hp:aim 1hpaim.kf\nrig fire.nvk 1.633 1.633 g:1hp:attack 1hpattackright.kf\n");
        let g = &data.guns[&("rig".to_string(), "1hp".to_string())];
        assert_eq!(g.firing("attackright"), Some(("fire.nvk", FireClip { len: 1.633, round: None })));
        assert_eq!(g.aim, Some(("aim.nvk".to_string(), 1.6)));
        assert!(data.rigs.is_empty() && g.holster.is_none());
    }

    /// A super mutant's lines for its heavy weapons (its folder, 2026-12-25).
    #[test]
    fn a_super_mutant_fires_carries_and_draws_a_minigun() {
        let data = Catalogue::parse(
            "smut aim.nvk 2.0000 2.0000 g:2hh:aim 2hhaim.kf\nsmut spin.nvk 2.5000 2.5000 g:2hh:attack 2hhattackspin.kf\nsmut spin.nvk 2.5000 2.5000 h:2hh:attackspin 2hhattackspin.kf round=0.9667:1.6333\nsmut spin2.nvk 2.5000 2.5000 h:2hh:attackspin2 2hhattackspin2.kf round=0.9667:1.6333\nsmut loop.nvk 0.2000 0.2000 h:2hh:attackloop 2hhattackloop.kf\nsmut up.nvk 2.3333 2.3333 h:2hh:equip 2hhequip.kf\nsmut down.nvk 3.0000 3.0000 h:2hh:unequip 2hhunequip.kf\nsmut away.nvk 0.1333 0.1333 h:2hh:holster 2hhholster.kf on=Bip01_R_Hand\n",
        );
        let g = &data.guns[&("smut".to_string(), "2hh".to_string())];
        assert_eq!(g.firing("attackspin2"), Some(("spin2.nvk", FireClip { len: 2.5, round: Some((0.9667, 1.6333)) })));
        assert_eq!(g.firing("attackloop"), Some(("loop.nvk", FireClip { len: 0.2, round: None })));
        // One it has none of its own for: the plainest, with its marks.
        assert_eq!(g.firing("attack7"), Some(("spin.nvk", FireClip { len: 2.5, round: Some((0.9667, 1.6333)) })));
        assert_eq!(g.holster, Some(("away.nvk".to_string(), "Bip01 R Hand".to_string())));
        assert_eq!((g.equip.as_deref(), g.unequip.as_deref()), (Some("up.nvk"), Some("down.nvk")));
    }

    #[test]
    fn a_rig_has_its_own_speed() {
        let data = Catalogue::parse("rig - 1 1 p:412.5:520.0:c run\nman - 1 1 p:330:344:n run\nbad - 1 1 p:0:344:n run\nrig a.nvk 1.1 0.30 strike\n");
        assert_eq!(data.paces["rig"], Pacing { clip: 412.5, fight: 520.0, person: false, walk: 0.0 });
        assert!(data.paces["man"].person && !data.paces.contains_key("bad"));
        assert_eq!(data.rigs["rig"].len(), 1);
    }

    /// The mirelurk's lines as cooked (its folder, 2026-12-25).
    #[test]
    fn a_creature_has_its_stance_its_turns_and_its_swim() {
        let data = Catalogue::parse(
            "crab - 1 1 p:256.0:256.0:c:76.8 run\ncrab aim.nvk 2.0000 2.0000 s:aim h2haim.kf b=21,22,23\ncrab up.nvk 1.0000 1.0000 s:equip h2hequip.kf b=17,21\ncrab walk.nvk 1.6667 1.6667 m:walk mtforward.kf\ncrab tl.nvk 1.6 1.6 m:turnleft mtturnleft.kf\ncrab s.nvk 4.0 4.0 m:swim swimmtidle.kf\ncrab left.nvk 1.0000 0.3333 strike h2hattackleft.kf b=17,18\ncrab pow.nvk 2.0 0.9 power h2hattackpower.kf b=*\nold bite.nvk 1.0 0.3 strike h2hattackleft.kf\n",
        );
        assert_eq!(data.paces["crab"].walk, 76.8);
        let m = &data.moves["crab"];
        assert_eq!(m.aim, Some(LayerClip { clip: "aim.nvk".into(), len: 2.0, over: Some(vec![21, 22, 23]) }));
        assert!(m.equip.is_some() && m.unequip.is_none());
        assert_eq!((m.walk.as_deref(), m.turn[0].as_deref(), m.turn[1].as_deref(), m.swim[0].as_deref()), (Some("walk.nvk"), Some("tl.nvk"), None, Some("s.nvk")));
        assert_eq!(m.strikes.iter().map(|s| (s.clip.as_str(), s.over.clone())).collect::<Vec<_>>(), [("left.nvk", Some(vec![17, 18])), ("pow.nvk", None)]);
        assert_eq!(data.rigs["crab"].len(), 2);
        // Cooked before: it strikes as it did, whole.
        assert_eq!(data.moves["old"].strikes[0].over, None);
        assert!(data.moves["old"].aim.is_none());
    }

    #[test]
    fn legs_run_on_through_a_missed_step() {
        let mut s = Swing::default();
        assert_eq!(s.run_on(0.0, 0.03), None);
        assert_eq!(s.run_on(0.02, 0.03), Some(0.02));
        assert_eq!(s.run_on(0.0, 0.03), Some(0.02));
        assert_eq!((0..10).map(|_| s.run_on(0.0, 0.03)).last(), Some(None));
    }

    #[test]
    fn swings_alternate_and_only_land_on_the_selected_clips_key() {
        let data = Catalogue::parse("rig a.nvk 1.1 0.30 strike\nrig p.nvk 1.6 1.25 power\nrig b.nvk 1.2 0.65 strike\nrig invalid.nvk 0.1 0.2 strike\n");
        let strikes = &data.rigs["rig"];
        assert_eq!(strikes.len(), 3);
        let mut state = Swing::default();
        state.begin(strikes, false);
        assert!(!state.step(strikes, 0.24).unwrap().2);
        assert!(state.step(strikes, 0.07).unwrap().2);
        assert!(!state.step(strikes, 2.0).unwrap().2);
        assert!(state.active.is_none());
        state.begin(strikes, true);
        assert_eq!(state.active.unwrap().0, 1);
        assert!(state.step(strikes, 1.6).unwrap().2);
        state.begin(strikes, false);
        assert_eq!(state.active.unwrap().0, 2);
        assert!(!state.step(strikes, 0.50).unwrap().2);
        assert!(state.step(strikes, 0.20).unwrap().2);
    }
}
