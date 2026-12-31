//! Fallout 3's own perks. The game's data comes through Tale of Two Wastelands, whose perks
//! are New Vegas's list with Fallout 3's put among them: the level-up offered the Mojave's
//! (Cowboy, Hunter, Pack Rat ...), the start offered New Vegas's traits, which Fallout 3
//! does not have, a perk came every other level, and those both games know followed New
//! Vegas's rules (Toughness added Damage Threshold, Educated two points, Cannibal came at
//! level 4) or had none left at all.
//!
//! [`apply`] sets the records right once, as they are read: every perk Fallout 3 offers has
//! its level, requirements, ranks and effect here (documented: strategywiki.org Fallout 3
//! Perks, gamepressure.com's perk pages, the game's own ability records that FalloutNV.esm
//! still carries: `PerkToughness` Damage Resistance +10, `PerkDaddysBoy1..3` ...); a perk of
//! no other kind is offered. What a perk does by a script or a check of the game's own
//! (Intense Training's page, the Mysterious Stranger, eating a corpse) stays the record's.
//! Nothing the player already has is taken away.

use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
use fnv_game::data::{EffectItem, EntryPointDef, PerkDef, PerkEffect, PerkEntry};
use fnv_game::GameData;
use fnv_script::vm::ArgValue;
use fnv_sim::FormId;

/// Actor values, by their codes.
mod av {
    pub const STR: u16 = 5;
    pub const PER: u16 = 6;
    pub const END: u16 = 7;
    pub const CHR: u16 = 8;
    pub const INT: u16 = 9;
    pub const AGL: u16 = 10;
    pub const LCK: u16 = 11;
    pub const ACTION_POINTS: u16 = 12;
    pub const DAMAGE_RESISTANCE: u16 = 18;
    pub const POISON_RESISTANCE: u16 = 19;
    pub const RADIATION_RESISTANCE: u16 = 20;
    pub const BARTER: u16 = 32;
    pub const ENERGY_WEAPONS: u16 = 34;
    pub const EXPLOSIVES: u16 = 35;
    pub const LOCKPICK: u16 = 36;
    pub const MEDICINE: u16 = 37;
    pub const MELEE_WEAPONS: u16 = 38;
    pub const REPAIR: u16 = 39;
    pub const SCIENCE: u16 = 40;
    /// Fallout 3's Small Guns.
    pub const GUNS: u16 = 41;
    pub const SNEAK: u16 = 42;
    pub const SPEECH: u16 = 43;
    pub const UNARMED: u16 = 45;
    pub const UNARMED_DAMAGE: u16 = 56;
}

/// The base effects that raise an actor value, in every load order (FalloutNV.esm): the
/// editor name and the record's number.
fn raises(code: u16) -> Option<(&'static str, u32)> {
    Some(match code {
        av::STR => ("IncreaseStrength", 0x0001_515C),
        av::ACTION_POINTS => ("IncreaseActionPoints", 0x0003_1D77),
        av::DAMAGE_RESISTANCE => ("IncreaseDamageResistance", 0x0001_5170),
        av::POISON_RESISTANCE => ("IncreasePoisonResistance", 0x0003_1D79),
        av::RADIATION_RESISTANCE => ("IncreaseRadiationResistance", 0x0001_5179),
        av::BARTER => ("IncreaseSkillBarter", 0x0003_1D6A),
        av::ENERGY_WEAPONS => ("IncreaseSkillEnergyWeapons", 0x0003_1D6C),
        av::EXPLOSIVES => ("IncreaseSkillExplosives", 0x0003_1D6D),
        av::LOCKPICK => ("IncreaseSkillLockpick", 0x0003_1D6E),
        av::MEDICINE => ("IncreaseSkillMedicine", 0x0003_1D6F),
        av::MELEE_WEAPONS => ("IncreaseSkillMeleeWeapons", 0x0003_1D70),
        av::REPAIR => ("IncreaseSkillRepair", 0x0003_1D69),
        av::SCIENCE => ("IncreaseSkillScience", 0x0003_1D71),
        av::GUNS => ("IncreaseSkillGuns", 0x0003_1D72),
        av::SNEAK => ("IncreaseSkillSneak", 0x0003_1D73),
        av::SPEECH => ("IncreaseSkillSpeech", 0x0003_1D74),
        av::UNARMED_DAMAGE => ("IncreaseUnarmedDamage", 0x0003_1D7C),
        _ => return None,
    })
}

/// Where the perks and abilities made here are numbered (no plugin has these numbers).
const MADE_PERKS: u32 = 0xFE4F_0100;
const MADE_SPELLS: u32 = 0xFE4F_0400;
/// SPEL type Ability.
const ABILITY: i64 = 4;

const GET_IS_SEX: u16 = 0x46;
const GET_PERMANENT_ACTOR_VALUE: u16 = 0x1EF;
const GET_HEALTH_PERCENTAGE: u16 = 0x1AF;
const IS_WEAPON_SKILL_TYPE: u16 = 109;

/// Entry points (GECK wiki, GetNthPerkEntryFunction).
const CRITICAL_CHANCE: u8 = 1;
const GAINED_SKILL_POINTS: u8 = 10;
pub const BUY_PRICE: u8 = 17;
const DRINKING_RADIATION: u8 = 26;
const IGNORE_RUNNING: u8 = 31;
const KILL_AP_REWARD: u8 = 35;
/// Their functions.
const SET: u8 = 1;
const ADD: u8 = 2;
const MULTIPLY: u8 = 3;

/// What a perk does.
#[derive(Clone, Copy)]
enum Does {
    /// What its record says (a script, a check of the game's own, numbers both games share).
    Own,
    /// Raises these actor values by so much a rank.
    Raises(&'static [(u16, u32)]),
    /// One number of the game's changed: the entry point, the function, the value.
    Changes(u8, u8, f32),
    /// Silent Running: Sneak +10, and running is not heard.
    Silent,
    /// Nerd Rage!: at 20% Health or less Strength is 10 and Damage Resistance 50 higher.
    NerdRage,
    /// Impartial Mediation: its old ability, on while Karma is neutral.
    Mediation,
    /// Ninja: 15 points of critical chance with Melee and Unarmed; the rest its record's.
    Ninja,
    /// Size Matters: the game has no Big Guns skill any more, so [`big_guns`] adds it where
    /// a big gun's skill is read.
    BigGuns,
}

struct Perk {
    name: &'static str,
    edid: &'static str,
    level: u8,
    ranks: u8,
    needs: &'static [(u16, u8)],
    /// 0 for men only, 1 for women only.
    sex: Option<u16>,
    does: Does,
    /// What it does, in words, where the record's words would be wrong.
    words: Option<&'static str>,
}

const fn p(name: &'static str, edid: &'static str, level: u8, ranks: u8, needs: &'static [(u16, u8)], does: Does) -> Perk {
    Perk { name, edid, level, ranks, needs, sex: None, does, words: None }
}

impl Perk {
    const fn of(mut self, sex: u16) -> Perk {
        self.sex = Some(sex);
        self
    }
    const fn say(mut self, words: &'static str) -> Perk {
        self.words = Some(words);
        self
    }
}

use Does::*;

const FATHERS: Does = Raises(&[(av::SCIENCE, 5), (av::MEDICINE, 5)]);
const FATHERS_WORDS: &str = "Like your father, you have a head for books. Each rank adds 5 points to your Science and Medicine skills.";
const ACTION: Does = Raises(&[(av::ACTION_POINTS, 25)]);
const ACTION_WORDS: &str = "You have 25 more Action Points to use in V.A.T.S.";

/// The perks Fallout 3 offers at a level-up.
const PERKS: &[Perk] = &[
    p("Black Widow", "BlackWidow", 2, 1, &[], Own).of(1),
    p("Lady Killer", "LadyKiller", 2, 1, &[], Own).of(0),
    p("Daddy's Boy", "DaddysBoy", 2, 3, &[(av::INT, 4)], FATHERS).of(0).say(FATHERS_WORDS),
    p("Daddy's Girl", "DaddysGirl", 2, 3, &[(av::INT, 4)], FATHERS).of(1).say(FATHERS_WORDS),
    p("Gun Nut", "GunNut", 2, 3, &[(av::AGL, 4), (av::INT, 4)], Raises(&[(av::GUNS, 5), (av::REPAIR, 5)])).say("You know firearms inside out. Each rank adds 5 points to your Guns and Repair skills."),
    p("Intense Training", "IntenseTraining", 2, 10, &[], Own),
    p("Little Leaguer", "LittleLeaguer", 2, 3, &[(av::STR, 4)], Raises(&[(av::MELEE_WEAPONS, 5), (av::EXPLOSIVES, 5)])).say("All that swinging and throwing paid off. Each rank adds 5 points to your Melee Weapons and Explosives skills."),
    p("Swift Learner", "SwiftLearner", 2, 3, &[(av::INT, 4)], Own),
    p("Thief", "Thief", 2, 3, &[(av::AGL, 4), (av::PER, 4)], Raises(&[(av::SNEAK, 5), (av::LOCKPICK, 5)])).say("Light feet and quick fingers. Each rank adds 5 points to your Sneak and Lockpick skills."),
    p("Child at Heart", "ChildAtHeart", 4, 1, &[(av::CHR, 4)], Own),
    p("Comprehension", "Comprehension", 4, 1, &[(av::INT, 4)], Own),
    p("Educated", "Educated", 4, 1, &[(av::INT, 4)], Changes(GAINED_SKILL_POINTS, ADD, 3.0)).say("You gain 3 more skill points at every new level. The earlier you take it, the more it gives."),
    p("Entomologist", "Entomologist", 4, 1, &[(av::INT, 4), (av::SCIENCE, 40)], Own),
    p("Iron Fist", "IronFist", 4, 3, &[(av::STR, 4)], Raises(&[(av::UNARMED_DAMAGE, 5)])).say("Your fists hit harder. Each rank adds 5 points of Unarmed damage."),
    p("Scoundrel", "Scoundrel", 4, 3, &[(av::CHR, 4)], Raises(&[(av::SPEECH, 5), (av::BARTER, 5)])).say("You could talk anyone into anything. Each rank adds 5 points to your Speech and Barter skills."),
    p("Bloody Mess", "BloodyMess", 6, 1, &[], Own),
    p("Demolition Expert", "DemolitionExpert", 6, 3, &[(av::EXPLOSIVES, 50)], Own),
    p("Fortune Finder", "FortuneFinder", 6, 1, &[(av::LCK, 5)], Own),
    p("Gunslinger", "Gunslinger", 6, 1, &[], Own),
    p("Lead Belly", "LeadBelly", 6, 1, &[(av::END, 5)], Changes(DRINKING_RADIATION, MULTIPLY, 0.5)).say("You take 50% less radiation when you drink from an irradiated water source."),
    p("Toughness", "Toughness", 6, 1, &[(av::END, 5)], Raises(&[(av::DAMAGE_RESISTANCE, 10)])).say("You gain +10% Damage Resistance, up to the most of 85%."),
    p("Commando", "Commando", 8, 1, &[], Own),
    p("Impartial Mediation", "ImpartialMediation", 8, 1, &[(av::CHR, 5)], Mediation).say("While your Karma is neutral you have 30 more points of Speech."),
    p("Rad Resistance", "RadResistance", 8, 1, &[(av::END, 5)], Own),
    p("Scrounger", "Scrounger", 8, 1, &[(av::LCK, 5)], Own),
    p("Size Matters", "SizeMatters", 8, 3, &[(av::END, 5)], BigGuns).say("You handle the big ones. Each rank adds 15 points of skill with big guns: miniguns, Gatling lasers, flamers, missile launchers and the Fat Man."),
    p("Strong Back", "StrongBack", 8, 1, &[(av::STR, 5), (av::END, 5)], Own),
    p("Animal Friend", "AnimalFriend", 10, 2, &[(av::CHR, 6)], Own),
    p("Finesse", "Finesse", 10, 1, &[], Own),
    p("Here and Now", "HereandNow", 10, 1, &[], Own),
    p("Mister Sandman", "MisterSandman", 10, 1, &[(av::SNEAK, 60)], Own),
    p("Mysterious Stranger", "MysteriousStranger", 10, 1, &[(av::LCK, 6)], Own),
    p("Nerd Rage!", "NerdRage", 10, 1, &[(av::INT, 5), (av::SCIENCE, 50)], NerdRage).say("Pushed too far, you push back: at 20% Health or less your Strength is raised to 10 and you gain 50% Damage Resistance."),
    p("Night Person", "NightPerson", 10, 1, &[], Own),
    p("Cannibal", "Cannibal", 12, 1, &[], Own),
    p("Fast Metabolism", "FastMetabolism", 12, 1, &[], Own),
    p("Life Giver", "LifeGiver", 12, 1, &[(av::END, 6)], Own),
    p("Pyromaniac", "Pyromaniac", 12, 1, &[(av::EXPLOSIVES, 60)], Own),
    p("Robotics Expert", "RoboticsExpert", 12, 1, &[(av::SCIENCE, 50)], Own),
    p("Silent Running", "SilentRunning", 12, 1, &[(av::AGL, 6), (av::SNEAK, 50)], Silent).say("You gain 10 points of Sneak, and running no longer makes you easier to hear."),
    p("Sniper", "Sniper", 12, 1, &[(av::PER, 6), (av::AGL, 6)], Own),
    p("Adamantium Skeleton", "AdamantiumSkeleton", 14, 1, &[], Own),
    p("Chemist", "Chemist", 14, 1, &[(av::MEDICINE, 60)], Own),
    p("Contract Killer", "ContractKiller", 14, 1, &[], Own),
    p("Cyborg", "Cyborg", 14, 1, &[(av::MEDICINE, 60), (av::SCIENCE, 60)], Raises(&[(av::DAMAGE_RESISTANCE, 10), (av::POISON_RESISTANCE, 10), (av::RADIATION_RESISTANCE, 10), (av::ENERGY_WEAPONS, 10)])).say("Part of you is machine now: +10% to Damage, Poison and Radiation Resistance, and 10 points of Energy Weapons."),
    p("Lawbringer", "Lawbringer", 14, 1, &[], Own),
    p("Light Step", "LightStep", 14, 1, &[(av::PER, 6), (av::AGL, 6)], Own),
    p("Master Trader", "MasterTrader", 14, 1, &[(av::CHR, 6), (av::BARTER, 60)], Changes(BUY_PRICE, MULTIPLY, 0.75)).say("Everything you buy from a merchant costs 25% less."),
    p("Action Boy", "ActionBoy", 16, 1, &[(av::AGL, 6)], ACTION).of(0).say(ACTION_WORDS),
    p("Action Girl", "ActionGirl", 16, 1, &[(av::AGL, 6)], ACTION).of(1).say(ACTION_WORDS),
    p("Better Criticals", "BetterCriticals", 16, 1, &[(av::PER, 6), (av::LCK, 6)], Own),
    p("Chem Resistant", "ChemResistant", 16, 1, &[(av::MEDICINE, 60)], Own),
    p("Tag!", "Tag", 16, 1, &[], Own),
    p("Computer Whiz", "ComputerWhiz", 18, 1, &[(av::INT, 7), (av::SCIENCE, 70)], Own),
    p("Concentrated Fire", "ConcentratedFire", 18, 1, &[(av::GUNS, 60), (av::ENERGY_WEAPONS, 60)], Own),
    p("Infiltrator", "Infiltrator", 18, 1, &[(av::PER, 7), (av::LOCKPICK, 70)], Own),
    p("Paralyzing Palm", "ParalyzingPalm", 18, 1, &[(av::UNARMED, 70)], Own),
    p("Explorer", "Explorer", 20, 1, &[], Own),
    // The most Action Points anyone has is far under this: all of them come back.
    p("Grim Reaper's Sprint", "GrimReaperSprint", 20, 1, &[], Changes(KILL_AP_REWARD, ADD, 1000.0)).say("Kill a target in V.A.T.S. and all your Action Points are back when you leave it."),
    p("Ninja", "Ninja", 20, 1, &[(av::MELEE_WEAPONS, 80), (av::SNEAK, 80)], Ninja),
    p("Solar Powered", "SolarPowered", 20, 1, &[(av::END, 7)], Own),
];

/// The add-ons' level-up perks (Broken Steel's): offered as their records have them.
const ADDON_PERKS: [&str; 16] = [
    "Almost Perfect", "Deep Sleep", "Devil's Highway", "Escalator to Heaven", "Karmic Rebalance", "Nerves of Steel", "No Weaknesses", "Nuclear Anomaly",
    "Party Boy", "Party Girl", "Puppies!", "Quantum Chemist", "Rad Absorption", "Rad Tolerance", "Warmonger", "Ghoul Ecology",
];

/// A name with nothing but its letters and digits, for looking it up.
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

fn condition(function: u16, cmp: Cmp, params: Vec<ArgValue>, than: f64) -> Condition {
    Condition { cmp, or: false, run_on: RunOn::Subject, function, params, rhs: Operand::Value(than) }
}

fn changes(point: u8, function: u8, value: f32) -> PerkEffect {
    PerkEffect::EntryPoint(EntryPointDef { point, function, value: Some(value), param_type: Some(1), raw: value.to_le_bytes().to_vec(), conditions: Some(Vec::new()), ..Default::default() })
}

fn entry(rank: u8, ordinal: usize, effect: PerkEffect) -> PerkEntry {
    PerkEntry { rank, priority: 0, effect, ordinal: ordinal as u32 }
}

/// What [`apply`] did, for the log.
#[derive(Default, Debug)]
pub struct Done {
    /// Perks of Fallout 3 now offered, those no record of the load order had, and those the
    /// record gives no effect the game knows.
    pub offered: usize,
    pub made: Vec<&'static str>,
    pub empty: Vec<String>,
    /// New Vegas's perks and traits no longer offered.
    pub perks_out: usize,
    pub traits_out: usize,
}

/// Big guns' skill of `rank` ranks of Size Matters: 15 points each.
const BIG_GUNS_A_RANK: f32 = 15.0;
static SIZE_MATTERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The points of skill Size Matters adds with a big gun (WEAP animation types Handle, the
/// miniguns, the flamer and the Gatling laser, and Launcher), 0 with anything else.
pub fn big_guns(g: &fnv_game::Game, w: &fnv_combat::data::WeaponStats) -> f32 {
    let perk = SIZE_MATTERS.load(std::sync::atomic::Ordering::Relaxed);
    if perk == 0 || !matches!(w.anim_type.as_deref(), Some("Handle (2 Hand)" | "Launcher (2 Hand)")) {
        return 0.0;
    }
    g.player.perks.get(&FormId(perk)).map_or(0.0, |&r| BIG_GUNS_A_RANK * f32::from(r))
}

/// Whether the data is Fallout 3's (its opening quest is there).
fn is_fallout3(data: &GameData) -> bool {
    data.quests.values().any(|q| q.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case("CG00")))
}

/// Sets the perks right ([module notes](self)); None for a game without Fallout 3.
pub fn apply(data: &mut GameData) -> Option<Done> {
    is_fallout3(data).then(|| set_right(data))
}

struct Spells {
    next: u32,
}

impl Spells {
    /// An ability that raises `what`, each while `conditions` hold.
    fn ability(&mut self, data: &mut GameData, what: &[(u16, u32)], conditions: &[Condition]) -> Option<FormId> {
        let items: Vec<EffectItem> = what
            .iter()
            .filter_map(|&(code, points)| {
                let (edid, number) = raises(code)?;
                let effect = Some(FormId(number)).filter(|e| data.magic_effects.get(e).is_some_and(|m| m.actor_value == Some(code))).or_else(|| data.by_edid(edid))?;
                Some(EffectItem { effect, magnitude: points, area: 0, duration: 0, actor_value: Some(code), conditions: conditions.to_vec() })
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        let id = FormId(self.next);
        self.next += 1;
        data.effect_items.insert(id, items);
        data.spell_types.insert(id, ABILITY);
        data.perk_ability_spells.insert(id);
        Some(id)
    }
}

/// The record of the perk called `name`: the one offered, else the one that does something,
/// else any; the lowest number among equals.
fn find(data: &GameData, name: &str, edid: &str) -> Option<FormId> {
    let (name, edid) = (plain(name), plain(edid));
    data.perks
        .iter()
        .filter(|(id, p)| !p.is_trait && (plain(&p.name) == name || (plain(&p.name).is_empty() && data.edid_of.get(id).is_some_and(|e| plain(e) == edid))))
        .min_by_key(|(id, p)| (!(p.playable && !p.hidden), p.entries.is_empty(), id.0))
        .map(|(id, _)| *id)
}

fn set_right(data: &mut GameData) -> Done {
    let mut done = Done::default();
    let mut spells = Spells { next: MADE_SPELLS };
    let mut offered: std::collections::HashSet<FormId> = Default::default();
    for (k, perk) in PERKS.iter().enumerate() {
        let id = match find(data, perk.name, perk.edid) {
            Some(id) => id,
            // Nothing to show or do for a perk that only its record can explain.
            None if matches!(perk.does, Own) => {
                done.empty.push(format!("{} (no record)", perk.name));
                continue;
            }
            None => {
                done.made.push(perk.name);
                FormId(MADE_PERKS + k as u32)
            }
        };
        offered.insert(id);
        let mut def: PerkDef = data.perks.get(&id).cloned().unwrap_or_default();
        def.name = perk.name.to_string();
        def.is_trait = false;
        def.playable = true;
        def.hidden = false;
        def.min_level = perk.level;
        def.ranks = perk.ranks;
        if let Some(w) = perk.words {
            def.description = w.to_string();
        }
        let mut needs: Vec<Condition> = perk.needs.iter().map(|&(code, n)| condition(GET_PERMANENT_ACTOR_VALUE, Cmp::Ge, vec![ArgValue::Enum(code)], f64::from(n))).collect();
        needs.extend(perk.sex.map(|s| condition(GET_IS_SEX, Cmp::Eq, vec![ArgValue::Enum(s)], 1.0)));
        def.conditions = Some(needs);
        let made = match perk.does {
            Own => None,
            Raises(what) => Some(
                (0..perk.ranks)
                    .filter_map(|r| {
                        let whole: Vec<(u16, u32)> = what.iter().map(|&(c, n)| (c, n * (u32::from(r) + 1))).collect();
                        spells.ability(data, &whole, &[]).map(|s| entry(r, r as usize, PerkEffect::Ability(s)))
                    })
                    .collect(),
            ),
            Changes(point, function, value) => Some(vec![entry(0, 0, changes(point, function, value))]),
            Silent => {
                let mut e = vec![entry(0, 0, changes(IGNORE_RUNNING, SET, 1.0))];
                e.extend(spells.ability(data, &[(av::SNEAK, 10)], &[]).map(|s| entry(0, 1, PerkEffect::Ability(s))));
                Some(e)
            }
            NerdRage => {
                let low = condition(GET_HEALTH_PERCENTAGE, Cmp::Le, Vec::new(), f64::from(0.2f32));
                spells.ability(data, &[(av::STR, 10), (av::DAMAGE_RESISTANCE, 50)], &[low]).map(|s| vec![entry(0, 0, PerkEffect::Ability(s))])
            }
            Mediation => {
                let old = data.by_edid("PerkImpartialMediation").filter(|s| data.effect_items.get(s).is_some_and(|l| l.iter().any(|i| i.actor_value == Some(av::SPEECH) && !i.conditions.is_empty())));
                if let Some(s) = old {
                    data.perk_ability_spells.insert(s);
                }
                old.map(|s| vec![entry(0, 0, PerkEffect::Ability(s))])
            }
            Ninja => {
                let mut e: Vec<PerkEntry> = def.entries.iter().filter(|e| !matches!(&e.effect, PerkEffect::EntryPoint(x) if x.point == CRITICAL_CHANCE) && !matches!(e.effect, PerkEffect::Ability(_))).cloned().collect();
                let mut melee = condition(IS_WEAPON_SKILL_TYPE, Cmp::Eq, vec![ArgValue::Enum(av::MELEE_WEAPONS)], 1.0);
                melee.or = true;
                let unarmed = condition(IS_WEAPON_SKILL_TYPE, Cmp::Eq, vec![ArgValue::Enum(av::UNARMED)], 1.0);
                let PerkEffect::EntryPoint(mut more) = changes(CRITICAL_CHANCE, ADD, 15.0) else { unreachable!() };
                more.conditions = Some(vec![(1, melee), (1, unarmed)]);
                e.push(entry(0, e.len(), PerkEffect::EntryPoint(more)));
                Some(e)
            }
            BigGuns => {
                SIZE_MATTERS.store(id.0, std::sync::atomic::Ordering::Relaxed);
                Some(Vec::new())
            }
        };
        match made {
            Some(entries) => def.entries = entries,
            // These do nothing by their record: a line of dialogue, a stimpak's own effect
            // and a merchant's look for the perk itself.
            None if def.entries.is_empty() && !["Child at Heart", "Fast Metabolism"].contains(&perk.name) => done.empty.push(perk.name.to_string()),
            None => {}
        }
        data.perks.insert(id, def);
    }
    let addons: Vec<String> = ADDON_PERKS.iter().map(|n| plain(n)).collect();
    for (id, p) in data.perks.iter_mut() {
        if offered.contains(id) || !p.playable || p.hidden {
            continue;
        }
        if p.is_trait {
            done.traits_out += 1;
            p.playable = false;
        } else if p.min_level > 0 {
            if addons.contains(&plain(&p.name)) {
                offered.insert(*id);
            } else {
                done.perks_out += 1;
                p.playable = false;
            }
        }
    }
    done.offered = offered.len();
    done
}

/// Whether the player's Animal Friend holds `r` back: the perk taken, `r` a creature that is
/// in no fight the game knows of and would start none with the player (`Game::would_attack`:
/// its factions, and its grudge once struck).
pub fn befriended(g: &mut fnv_game::Game, r: FormId) -> bool {
    if !g.player.perks.keys().any(|p| g.perk_def(*p).is_some_and(|d| d.name == "Animal Friend")) {
        return false;
    }
    let Some(base) = g.world.peek(r).map(|s| s.base).or_else(|| g.world.placed.get(r).map(|p| p.base)) else { return false };
    g.data.sig(base).as_ref() == Some(b"CREA") && !g.awareness.state(r).in_combat() && !g.would_attack(r, FormId::PLAYER_REF)
}

/// Whether this data's level-ups bring a perk each (Fallout 3's do, New Vegas's every other).
pub fn every_level(g: &fnv_game::Game) -> bool {
    is_fallout3(g.data)
}
