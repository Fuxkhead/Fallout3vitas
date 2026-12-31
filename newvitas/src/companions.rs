//! What Fallout 3's companions need beside NVForever's own rules (hiring, orders, following,
//! fights: `crate::gamewheel`): the health of the ones that are creatures, and their goodbye.
//!
//! **Health by level.** Dogmeat, Fawkes and Sergeant RL-3 are creatures whose level follows
//! the player's ("PC Level Mult"), as are the traders' pack brahmin, some dogs, turrets and
//! robots. In the original the record of such a creature holds its health for one level, and
//! it has that many times its level: Dogmeat's 24 is 480 at level 20 [observed upstream in
//! the original: NVForever #8386 and #9242, health is exactly the record's Health times the
//! level, and the level is cut to a whole number, not rounded; a creature of a fixed level
//! has just its record's Health]. The engine this port holds reads the record's Health alone,
//! so Dogmeat had 24, RL-3 35 and Fawkes 50 at every level (2026-12-28). The engine stays as
//! it is; the value is set here as `SetActorValue Health` sets it: the damage taken and what
//! scripts added stay, it is saved with the game, and setting it twice changes nothing.
//!
//! **Goodbye.** A companion let go has EvaluatePackage run by the line's first script and is
//! told where to wait by the second, which also sends it there with a fade
//! (MoveToMarkerWithFade). Between the two, Dogmeat took up the first of his packages that
//! fitted, "mourn", and came to talk to the player again; the conversation held the fade up.
//! Whoever is being sent off with a fade chooses its package again, and starts no
//! conversation meanwhile. The fade itself, which NVForever leaves to the engine that draws,
//! is drawn: out over the wait, and in where it comes to stand.

//!
//! **Let's go.** Each of the eight has a line of the GOODBYE topic to be left with, offered
//! once hired: "Let's go.", "Let's go, Dogmeat." [observed: Fallout3.esm, INFO 0009D245,
//! 0004BDB8 to 0004BDBC, 0001A32D, 00096E65, each on its `<Name>Hired`]. The engine offers
//! that topic only when nothing in the list ends the talk, and "Wait here." does; being
//! hired is what offers both, so the line could never have been read. It is put last on the
//! list here, and O says it.
//!
//! **Dogmeat** is not asked to use a gun: Tale of Two Wastelands gave him the orders of the
//! others, and as an answer to that one "[Dogmeat is incapable of ranged attacks and will
//! continue using melee.]" [observed: INFO 00007ECF]. Fallout 3 has neither. And his bite is
//! a dog's again. In Fallout 3 he bites as any dog does, for 5; Tale of Two Wastelands
//! raised its dogs to New Vegas's 12, whose armour takes off a fixed amount, and passed him
//! over, so that all his bites did the least a blow can, 1 (device log 2026-12-28).

use fnv_game::{actor_values::HEALTH, package::PackageType, functions::{actor_value_parts, base_of, FADE_OUT_HOLD}, game::RunCtx, Game};
use fnv_game::{cond::{Condition, Operand, RunOn}, dialogue::Choice, GameData};
use fnv_script::vm::{ArgValue, Value};
use fnv_sim::FormId;
use std::collections::{BTreeSet, HashMap};

/// Dogmeat's record (FFEU255Dogmeat), and a dog's bite in New Vegas (CrDog, whose bite is
/// his in Fallout 3).
const DOGMEAT: FormId = FormId(0x0A06_A772);
const DOGS_BITE: f64 = 12.0;

const GET_IS_ID: u16 = 0x48;
const GET_QUEST_VARIABLE: u16 = 0x4F;

/// The damage of a blow of `base`'s own, `damage` by its record.
pub fn bite(base: FormId, damage: f64) -> f64 {
    if base == DOGMEAT { damage.max(DOGS_BITE) } else { damage }
}

/// Whether `base` fights with nothing it carries.
pub fn never_armed(base: FormId) -> bool {
    base == DOGMEAT
}

/// Whether a line asks for `who` to say it.
fn asks_for(conditions: &[Condition], who: FormId) -> bool {
    conditions.iter().any(|c| {
        c.function == GET_IS_ID
            && matches!(c.run_on, RunOn::Subject)
            && matches!(c.params.first(), Some(ArgValue::Value(Value::Ref(id))) if FormId(*id) == who)
            && matches!(c.rhs, Operand::Value(want) if c.cmp.test(1.0, want))
    })
}

/// Takes the two orders about guns off Dogmeat's list; how many went.
pub fn no_guns_for_dogs(data: &mut GameData) -> usize {
    let topic = |name: &str| data.topic_defs.iter().find(|(_, t)| t.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(name))).map(|(id, _)| *id);
    let Some(orders) = topic("FollowersTacticsCombat") else { return 0 };
    let guns: Vec<FormId> = ["FollowersTacticsCombatRanged", "FollowersTacticsCombatMelee"].iter().filter_map(|n| topic(n)).collect();
    let lines = data.topics.get(&orders).cloned().unwrap_or_default();
    let mut gone = 0;
    for l in lines {
        let Some(def) = data.infos.get_mut(&l).filter(|d| asks_for(&d.conditions, DOGMEAT)) else { continue };
        let was = def.choices.len();
        def.choices.retain(|c| !guns.contains(c));
        gone += was - def.choices.len();
    }
    gone
}

/// Puts the companion's "Let's go." on the list the player chooses from, if it is not there;
/// `none` is who had none, and after how many lines, so as not to ask every frame. Its words.
pub fn farewell(g: &mut Game, none: &mut Option<(FormId, u32)>) -> Option<String> {
    let c = g.dialogue.as_ref()?;
    let (actor, bye, key) = (c.actor, g.data.goodbye?, (c.actor, c.lines));
    if c.line.is_some() || c.choices.is_empty() || !c.topic_list || c.choices.iter().any(|x| x.topic == bye) || *none == Some(key) || !g.is_teammate(actor) {
        return None;
    }
    let base = base_of(g, actor)?;
    let data = g.data;
    // Those it is given as a companion first (they ask whether it is hired).
    let mut lines: Vec<FormId> = data.lines_tried(bye).into_iter().filter(|l| data.infos.get(l).is_some_and(|d| d.prompt.is_some() && asks_for(&d.conditions, base))).collect();
    lines.sort_by_key(|l| !data.infos[l].conditions.iter().any(|c| c.function == GET_QUEST_VARIABLE));
    let Some(info) = lines.into_iter().find(|&l| g.can_say(actor, Some(FormId::PLAYER_REF), l)) else {
        *none = Some(key);
        return None;
    };
    let text = data.infos[&info].prompt.clone().unwrap_or_default();
    let c = g.dialogue.as_mut()?;
    c.choices.push(Choice { topic: bye, info, chars: text.chars().count(), prompt: true, goodbye: true, darkened: false, challenge: None, dumb: false });
    Some(text)
}

/// How many references are looked at in one go.
const AT_ONCE: usize = 12;

/// The references looked at, each with the player's level it was done for (`None`: its
/// health does not follow the player's level).
#[derive(Default)]
pub struct LevelHealth {
    done: HashMap<u32, Option<i32>>,
}

/// The game hours for which someone being sent off comes to talk to nobody (6 minutes: 12
/// seconds of play).
const NO_TALK_HOURS: f32 = 0.1;

/// How long whoever was sent off takes to fade in where it now stands, in seconds.
const FADE_IN: f64 = 1.0;

/// Those being sent off with a fade: who chose what it does next, and who comes back into
/// view (and since when).
#[derive(Default)]
pub struct Goodbye {
    /// Who had no "Let's go." ([`farewell`]).
    pub none: Option<(FormId, u32)>,
    seen: BTreeSet<FormId>,
    back: HashMap<FormId, f64>,
}

impl Goodbye {
    /// Every frame: who has just been sent off with a fade chooses its package again. Their
    /// names.
    pub fn frame(&mut self, g: &mut Game) -> Vec<String> {
        for (r, back_in) in std::mem::take(&mut g.script_looks.fades) {
            if back_in {
                self.back.insert(r, g.time);
            }
        }
        if !self.back.is_empty() {
            let now = g.time;
            self.back.retain(|_, since| (0.0..FADE_IN).contains(&(now - *since)));
        }
        if g.script_looks.fade_moves.is_empty() {
            self.seen.clear();
            return Vec::new();
        }
        let going: Vec<FormId> = g.script_looks.fade_moves.keys().copied().collect();
        self.seen.retain(|r| going.contains(r));
        let mut out = Vec::new();
        for r in going {
            if g.is_dead(r) {
                continue;
            }
            if self.seen.insert(r) {
                g.evaluate_package(r);
                out.push(g.data.name(r));
            }
            let talks = g.current_package(r).filter(|p| g.package_def(p).is_some_and(|d| d.ty == PackageType::Dialogue));
            if let Some(p) = talks {
                g.block_package(r, p, NO_TALK_HOURS);
            }
        }
        out
    }

    /// How much of each is seen now, 0 to 1 (only those that fade).
    pub fn looks(&self, g: &Game) -> Vec<(u32, f32)> {
        let left = g.script_looks.fade_moves.iter().map(|(r, m)| (r.0, ((m.at - g.time) / FADE_OUT_HOLD) as f32));
        let back = self.back.iter().map(|(r, since)| (r.0, ((g.time - since) / FADE_IN) as f32));
        left.chain(back).map(|(r, o)| (r, o.clamp(0.0, 1.0))).collect()
    }
}

/// One creature's health put right: who, its health now and the most it can have.
#[derive(Debug, Clone, PartialEq)]
pub struct Put {
    pub r: u32,
    pub name: String,
    pub level: i64,
    pub health: f32,
    pub max: f32,
}

/// The level of a creature with PC Level Mult: the player's times the multiplier (in
/// thousandths), cut to a whole number, within the record's range (a most of 0: no most).
pub fn level(player: i64, mult_raw: i64, min: i64, max: i64) -> i64 {
    let l = (player * mult_raw).div_euclid(1000).max(min);
    if max > 0 { l.min(max) } else { l }.max(1)
}

/// Whether `base` is a health this module (or the engine) gave: the record's own, or a whole
/// number of times it. Any other was set by a script, and stays.
fn ours(base: f64, record: i64) -> bool {
    let n = base / record as f64;
    (1.0..=1000.0).contains(&n) && (n - n.round()).abs() < 1e-6
}

impl LevelHealth {
    /// Another game was loaded or begun.
    pub fn clear(&mut self) {
        self.done.clear();
    }

    /// Whether `r` is still to be looked at with the player at `player_level`.
    pub fn wants(&self, r: u32, player_level: i32) -> bool {
        match self.done.get(&r) {
            None => true,
            Some(None) => false,
            Some(Some(l)) => *l != player_level,
        }
    }

    /// The creatures of `near` still to be looked at get the health of their level.
    pub fn settle(&mut self, g: &mut Game, near: impl IntoIterator<Item = u32>) -> Vec<Put> {
        let player = g.player_level() as i32;
        let todo: Vec<u32> = near.into_iter().filter(|&r| self.wants(r, player)).take(AT_ONCE).collect();
        let mut out = Vec::new();
        for r in todo {
            let follows = put(g, FormId(r), player, &mut out);
            self.done.insert(r, follows.then_some(player));
        }
        out
    }
}

/// `r`'s health for the player's level. Whether its health follows that level at all.
fn put(g: &mut Game, r: FormId, player: i32, out: &mut Vec<Put>) -> bool {
    let Some(base) = g.world.placed.get(r).map(|p| p.base).or_else(|| g.world.peek(r).map(|s| s.base)) else { return false };
    let Some((_, d)) = g.template_source(base, r, |d| d.template_stats) else { return false };
    if &d.sig != b"CREA" || !d.pc_level_mult || d.base_health <= 0 {
        return false;
    }
    let (record, (mult, min, max)) = (d.base_health, (d.level_raw, d.calc_min, d.calc_max));
    if g.is_dead(r) {
        return true;
    }
    // A level a script gave (SetLevel) counts before the record's.
    let level = match g.extra.get(&r).and_then(|e| e.level) {
        Some(l) => (l as i64).max(1),
        None => level(player as i64, mult, min, max),
    };
    let Ok([had, _, _]) = actor_value_parts(g, r, HEALTH) else { return true };
    let wanted = (record * level) as f64;
    if had == wanted || !ours(had, record) {
        return true;
    }
    if g.run_source(&format!("SetActorValue Health {wanted:.0}"), RunCtx { self_ref: Some(r), action_ref: None, quest: None }).is_err() {
        return true;
    }
    if let Ok([base, more, hurt]) = actor_value_parts(g, r, HEALTH) {
        out.push(Put { r: r.0, name: g.data.name(r), level, health: (base + more - hurt) as f32, max: (base + more) as f32 });
    }
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn dogmeat_bites_as_a_dog_and_nobody_elses_changes() {
        use super::{bite, FormId, DOGMEAT};
        assert_eq!((bite(DOGMEAT, 5.0), bite(DOGMEAT, 40.0), bite(FormId(0x0A03_D34E), 5.0)), (12.0, 40.0, 5.0));
    }

    use super::*;

    #[test]
    fn the_level_follows_the_player_cut_to_a_whole_number_within_its_range() {
        // Dogmeat: x1, 5 to 50.
        assert_eq!([1, 5, 12, 20, 60].map(|p| level(p, 1000, 5, 50)), [5, 5, 12, 20, 50]);
        // A pack brahmin: x1.25, 5 to 20.
        assert_eq!([3, 7, 10, 30].map(|p| level(p, 1250, 5, 20)), [5, 8, 12, 20]);
        // No range.
        assert_eq!([1, 30].map(|p| level(p, 500, 0, 0)), [1, 15]);
    }

    #[test]
    fn a_health_a_script_set_stays() {
        assert!(ours(24.0, 24) && ours(480.0, 24));
        assert!(!ours(100.0, 24) && !ours(0.0, 24));
    }
}
