//! Phases 5 and 6: the player's things and fights by NVForever's rules.
//!
//! - Inventory: the Pip-Boy's ITEMS pages list NVForever's own inventory of the player
//!   (weapons, apparel, aid, misc with caps, ammo); X equips, takes off or uses an item
//!   (`Game::consume` for aid: its real effects, a Stimpak heals as the game's does).
//! - Searching a body or a container takes what NVForever has in it (its rolled leveled
//!   lists), into the player's inventory.
//! - The player's health is NVForever's (its maximum by its rules, levels raising it); hits
//!   on the player and the player's hits on actors go through `Game::hit`: the actor's
//!   health, its death, the XP for it, the quests that wait on it.
//! - Levels: when NVForever says a level is due, the level-up screen spends its skill points
//!   (`SkillSheet`) and, every other level, takes a perk (`PerkSheet`).

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;
use nvv_cooked::interiors::Place;

/// Caps001.
const CAPS: FormId = FormId(0x0000_000F);

/// An item as the Pip-Boy lists it.
pub struct InvItem {
    pub id: u32,
    pub name: String,
    pub count: i32,
    /// The ITEMS sub-tab: 0 weapons, 1 apparel, 2 aid, 3 misc, 4 ammo.
    pub tab: usize,
    pub equipped: bool,
    pub weight: f32,
    pub value: i32,
    /// A key: on the keyring.
    pub key: bool,
}

/// What a hit did (`Game::hit`).
pub struct HitView {
    pub health: f32,
    pub max: f32,
    pub died: bool,
    pub xp: f32,
}

/// The player's level as NVForever counts it.
pub struct LevelView {
    pub level: i32,
    pub xp: f64,
    pub this: f64,
    pub next: f64,
    pub due: bool,
}

/// The level-up screen's state: the skills page, then (every other level) the perks page.
pub struct LevelUp {
    pub level: i32,
    pub skills: fnv_game::levelup::SkillSheet,
    pub perks: Option<fnv_game::levelup::PerkSheet>,
    /// Names: of each skill, and of each perk with its required level.
    pub skill_names: Vec<String>,
    pub perk_names: Vec<(String, u8)>,
    /// What each perk offered does (its PERK description), shown beside the list when the
    /// cooked pictures have no words of their own for it.
    pub perk_descs: Vec<String>,
    /// The ranks the player has of each, and how many there are.
    pub perk_ranks: Vec<(u8, u8)>,
    pub on_perks: bool,
    pub sel: usize,
}

/// The page an item is listed on. A book that teaches a skill is with the aid items, where it
/// is read; those that teach nothing are among the rest [the player,
/// 2026-12-28; NVForever menu/model.rs `Category::of`].
pub(crate) fn tab_of(item: &fnv_sim::forms::Item) -> Option<usize> {
    use fnv_sim::forms::ItemKind::*;
    Some(match item.kind {
        Weapon => 0,
        Armor => 1,
        Aid => 2,
        Book if item.teaches.is_some() => 2,
        Ammo => 4,
        Book | Key | Misc | Note | CasinoChip | CaravanCard | CaravanMoney | ItemMod | Light => 3,
    })
}

/// An item in the world that no plugin placed there ([`GameLayer::made_items`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MadeItem {
    pub reference: u32,
    pub base: u32,
    pub count: i32,
    pub place: Place,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
}

/// "Stimpak (10)", one alone without its number, as the original writes a stack.
fn counted(name: &str, n: i32) -> String {
    if n > 1 { format!("{name} ({n})") } else { name.to_string() }
}

/// Where the next thing let go by one standing at `feet`, facing `heading` (z rotation), is
/// put: ahead, else beside it to the right and the left, else a row further on, away from
/// what lies there (`taken`); straight ahead when all of it is full.
fn front_place(feet: [f32; 3], heading: f32, taken: &[[f32; 3]]) -> [f32; 2] {
    /// The first row's distance (the original's own drop), the next rows' and the places'
    /// in a row [design].
    const AHEAD: f32 = 50.0;
    const ROW: f32 = 24.0;
    const ASIDE: [f32; 5] = [0.0, 22.0, -22.0, 44.0, -44.0];
    const CLEAR: f32 = 18.0;
    let (sin, cos) = heading.sin_cos();
    let at = |slot: usize| {
        let (ahead, right) = (AHEAD + ROW * (slot / ASIDE.len()) as f32, ASIDE[slot % ASIDE.len()]);
        [feet[0] + sin * ahead + cos * right, feet[1] + cos * ahead - sin * right]
    };
    (0..3 * ASIDE.len()).map(at).find(|p| taken.iter().all(|t| (t[0] - p[0]).hypot(t[1] - p[1]) >= CLEAR)).unwrap_or_else(|| at(0))
}

impl GameLayer {
    /// The player's inventory, as the Pip-Boy lists it (playable items, by tab and name).
    pub fn inventory(&self) -> Vec<InvItem> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let Some(inv) = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()) else { return Vec::new() };
        let equipped = inv.equipped();
        let forms = g.world.forms;
        let mut out: Vec<InvItem> = Vec::new();
        for (id, n) in inv.iter() {
            if n <= 0 {
                continue;
            }
            if let Some(row) = out.iter_mut().find(|r| r.id == id.0) {
                row.count += n;
                continue;
            }
            let Some(item) = forms.item(id) else { continue };
            if item.non_playable {
                continue;
            }
            let Some(tab) = tab_of(item) else { continue };
            // (One without a name is a script's token: never listed [NVForever menu/model.rs].)
            let Some(name) = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()) else { continue };
            out.push(InvItem { id: id.0, name, count: n, tab, equipped: equipped.contains(&id), weight: item.weight.unwrap_or(0.0), value: item.value.unwrap_or(0), key: item.kind == fnv_sim::forms::ItemKind::Key });
        }
        out.sort_by(|a, b| a.tab.cmp(&b.tab).then(a.name.cmp(&b.name)));
        out
    }

    /// How many of an item the player has.
    pub fn item_count(&self, id: u32) -> i32 {
        let GameLayer::Running(g, ..) = self else { return 0 };
        g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map_or(0, |i| i.count(FormId(id)))
    }

    pub fn caps(&self) -> i32 {
        self.item_count(CAPS.0)
    }

    /// How many rounds the player has of any of `ids` (a weapon's ammunition).
    pub fn ammo_count(&self, ids: &[u32]) -> i32 {
        ids.iter().map(|&a| self.item_count(a)).sum()
    }

    /// `n` rounds of a weapon's ammunition spent (the first kind there is some of).
    pub fn spend_ammo(&mut self, ids: &[u32], n: i32) {
        let Some(&id) = ids.iter().find(|&&a| self.item_count(a) > 0) else { return };
        if let GameLayer::Running(g, ..) = self {
            let _ = g.world.remove_item(FormId::PLAYER_REF, FormId(id), n);
        }
    }

    /// X on an item in the Pip-Boy: aid is used (its effects), a weapon or apparel put on or
    /// taken off. A line for the log; None when nothing happened.
    pub fn use_item(&mut self, id: u32) -> Option<String> {
        self.use_item_on(id, None)
    }

    /// [`GameLayer::use_item`] aimed at one limb (its condition code, 25-30): the Pip-Boy
    /// CND page's Stimpak on the limb chosen gives it the whole of its restore
    /// [NVForever aid.rs, `Game::ingest_on`].
    pub fn use_item_on(&mut self, id: u32, limb: Option<u16>) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let item = FormId(id);
        let forms = g.world.forms;
        let kind = forms.item(item)?.kind;
        let name = forms.get(item).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(item));
        use fnv_sim::forms::ItemKind::*;
        match kind {
            // A poison is not drunk: it goes on the melee or unarmed weapon in hand, the
            // first use asking, the second putting it on [NVForever weapon_poison.rs].
            Aid if g.is_poison(item) => {
                use fnv_game::weapon_poison::PoisonUse;
                if g.world.remove_item(FormId::PLAYER_REF, item, 1).unwrap_or(0) < 1 {
                    return None;
                }
                let used = g.use_poison(item);
                if !matches!(used, PoisonUse::Applied { .. }) {
                    let _ = g.world.add_item(FormId::PLAYER_REF, item, 1);
                }
                Some(match used {
                    PoisonUse::Applied { weapon } => format!("{} poisoned with {name}", g.data.name(weapon)),
                    PoisonUse::Asks { weapon } => format!("Use {name} again to poison your {}", g.data.name(weapon)),
                    PoisonUse::NoWeapon => match g.world.setting_value("sPoisonNoWeaponMessage") {
                        Some(fnv_sim::settings::Setting::Str(s)) if !s.trim().is_empty() => s.trim().to_string(),
                        _ => "Equip a weapon that can be poisoned first.".to_string(),
                    },
                })
            }
            Aid => {
                use fnv_game::{actor_values::HEALTH, aid::ChangeKind};
                g.forget_poison_question();
                let player = FormId::PLAYER_REF;
                let count = g.world.item_count(player, item).unwrap_or(0);
                let hp_before = g.health_of(player).0;
                let effects = match g.consume_on(player, item, limb) {
                    Ok(effects) => effects,
                    Err(e) => return Some(format!("{name} not used ({e})")),
                };
                if effects.is_empty() && g.world.item_count(player, item).unwrap_or(0) >= count {
                    return Some(format!("{name} not used"));
                }
                let gained = g.health_of(player).0 - hp_before;
                let healing = g.effects.iter().filter_map(|e| {
                    let c = e.change?;
                    (e.source == item && e.target == player && !e.inactive && !e.permanent
                        && c.code == HEALTH && c.kind == ChangeKind::PerSecond && c.amount > 0.0)
                        .then_some((c.amount, (e.duration - e.elapsed).max(0.0)))
                }).fold((0.0f64, 0.0f64), |(rate, time), (r, t)| (rate + r, time.max(t)));
                if healing.0 > 0.0 {
                    Some(format!("{name}: healing over time ({:.0}s)", healing.1.ceil()))
                } else if gained > 0.0 {
                    Some(format!("{name}: +{gained:.0} HP"))
                } else {
                    Some(format!("Used {name}"))
                }
            }
            // A skill book is read and used up: its skill's permanent value rises by the
            // book's points (Comprehension's more), Books Read counts one [NVForever
            // books.rs, skill-books.md].
            Book => {
                let skill = g.book_skill(item)?;
                if g.book_refused(item) {
                    return Some(format!("{name}: you know all it teaches"));
                }
                if g.world.remove_item(FormId::PLAYER_REF, item, 1).unwrap_or(0) < 1 {
                    return None;
                }
                let r = g.read_book(FormId::PLAYER_REF, item)?;
                let skill_name = g.data.actor_value_info(skill).map(|i| i.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| g.av_short_name(skill));
                Some(format!("{skill_name} increased by {:.0} ({name})", r.points))
            }
            Weapon | Armor => {
                let on = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&item));
                let edid = forms.get(item).and_then(|f| f.edid.clone())?;
                let verb = if on { "UnequipItem" } else { "EquipItem" };
                // The script functions, with their events (OnEquip, the slots, worn enchantments).
                let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
                match g.run_source(&format!("player.{verb} {edid}"), ctx) {
                    Ok(_) => Some(format!("{} {name}", if on { "Took off" } else { "Equipped" })),
                    Err(e) => Some(format!("{name}: {verb} refused ({e})")),
                }
            }
            _ => None,
        }
    }

    /// Whether the player wears or holds an item.
    pub fn is_equipped(&self, id: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&FormId(id)))
    }

    /// Display name of item `id`, if known.
    pub fn item_name(&self, id: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let item = FormId(id);
        let name = g.world.forms.get(item).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(item));
        (!name.trim().is_empty()).then_some(name)
    }

    /// How many of `id` the player carries and may drop, or why not.
    pub fn may_drop(&mut self, id: u32) -> Result<i32, String> {
        let GameLayer::Running(g, ..) = self else { return Err("Not in game.".into()) };
        let item = FormId(id);
        let Some(def) = g.world.forms.item(item) else {
            return Err("Cannot drop that.".into());
        };
        if item == CAPS {
            return Err("Bottle caps cannot be dropped.".into());
        }
        if def.non_playable || g.world.is_quest_item(item) || g.weapon_cant_drop(item) {
            return Err("Quest items cannot be dropped.".into());
        }
        match g.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0) {
            n if n > 0 => Ok(n),
            _ => Err("None carried.".into()),
        }
    }

    /// Drops `n` of `id` from the player's inventory (respecting quest-item / non-droppable
    /// rules in FNV), unequipping first if the last equipped copy is dropped. They lie in the
    /// world as references of their own, one for each condition among them, in front of the
    /// player or beside what was dropped there before [NVForever `World::player_drop_item`].
    /// What was dropped, and those references. (They were taken out of the inventory and put
    /// nowhere: gone for good.)
    pub fn drop_item(&mut self, id: u32, n: i32, heading: f32) -> Result<(String, Vec<u32>), String> {
        let count = self.may_drop(id)?;
        let GameLayer::Running(g, ..) = self else { return Err("Not in game.".into()) };
        let item = FormId(id);
        let forms = g.world.forms;
        let name = forms.get(item).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(item));
        let equipped = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&item));
        let n = n.clamp(1, count);
        if n == count && equipped {
            if let Some(edid) = forms.get(item).and_then(|f| f.edid.clone()) {
                let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
                let _ = g.run_source(&format!("player.UnequipItem {edid}"), ctx);
            }
        }
        let mut placed: Vec<[f32; 3]> = Vec::new();
        let made = match g.world.player_drop_item(item, n) {
            Ok(made) if !made.is_empty() => made,
            _ => return Err(format!("Cannot drop {name}.")),
        };
        // In front of the player, side by side, as the original drops them. NVForever's own
        // places go round to the player's back, where the third thing dropped in a row was
        // already out of sight (the player, 2026-12-28).
        let feet = g.world.peek(FormId::PLAYER_REF).map(|p| (p.pos, p.cell));
        for r in &made {
            let at = feet.map(|(feet, cell)| {
                let taken: Vec<[f32; 3]> = g.world.created().filter(|(id, s)| !made.contains(id) && s.cell == cell && !s.deleted() && s.enabled() && !s.shot).map(|(_, s)| s.pos).chain(placed.iter().copied()).collect();
                front_place(feet, heading, &taken)
            });
            if let Ok(s) = g.world.get(*r) {
                s.rot = [0.0, 0.0, heading];
                if let Some([x, y]) = at {
                    (s.pos[0], s.pos[1]) = (x, y);
                    placed.push(s.pos);
                }
            }
        }
        g.item_event(FormId::PLAYER_REF, item, fnv_game::game::event::ON_DROP, Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0)));
        Ok((format!("Dropped {}", counted(&name, n)), made.into_iter().map(|r| r.0).collect()))
    }

    /// The items lying in the world that the game made while it ran: dropped by the player or
    /// an actor, put there by a script, kept in the save. Not those taken since, hidden, or the
    /// stand-ins of flying shots.
    pub fn made_items(&self) -> Vec<MadeItem> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.world
            .created()
            .filter(|(id, s)| !s.deleted() && s.enabled() && !s.shot && g.present(*id))
            .filter(|(_, s)| g.world.forms.sig(s.base).is_some_and(|s| nvv_cooked::loose::ITEM_SIGS.contains(&s)))
            .filter_map(|(id, s)| {
                let cell = s.cell?;
                let place = g.world.placed.world_of(cell).map_or(Place::Interior(cell.0), |w| Place::Exterior(w.0));
                Some(MadeItem { reference: id.0, base: s.base.0, count: s.count.max(1), place, pos: s.pos, rot: s.rot })
            })
            .collect()
    }

    /// What the crosshair calls a made item: its name, and how many lie there as one.
    pub fn made_name(&self, m: &MadeItem) -> String {
        counted(&self.item_name(m.base).unwrap_or_else(|| "-".into()), m.count)
    }

    /// Keeps NVForever's equipped weapon in sync when the player switches from hotkeys or the weapon wheel.
    pub fn sync_equipped_weapon(&mut self, id: u32) {
        let GameLayer::Running(g, ..) = self else { return };
        let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
        if id == 0 || id == 0x0000_01F4 {
            let unequip: Vec<String> = g.world.peek(FormId::PLAYER_REF)
                .and_then(|s| s.inventory.as_ref())
                .map(|inv| {
                    inv.equipped().into_iter()
                        .filter(|&w| g.world.forms.item(w).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon))
                        .filter_map(|w| g.world.forms.get(w).and_then(|f| f.edid.clone()))
                        .collect()
                })
                .unwrap_or_default();
            for edid in unequip {
                let _ = g.run_source(&format!("player.UnequipItem {edid}"), ctx);
            }
            return;
        }
        let item = FormId(id);
        let on = g.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.equipped().contains(&item));
        if !on && g.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0) > 0 {
            if let Some(edid) = g.world.forms.get(item).and_then(|f| f.edid.clone()) {
                let _ = g.run_source(&format!("player.EquipItem {edid}"), ctx);
            }
        }
    }

    /// Everything in a container or a body moves to the player: (name, count) of each.
    pub fn take_all(&mut self, from: u32) -> Vec<(String, i32)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let from = FormId(from);
        let items: Vec<(FormId, i32)> = match g.world.inventory_mut(from) {
            Ok(inv) => {
                let mut v: Vec<(FormId, i32)> = Vec::new();
                for (id, n) in inv.iter() {
                    match v.iter_mut().find(|x| x.0 == id) {
                        Some(x) => x.1 += n,
                        None => v.push((id, n)),
                    }
                }
                v
            }
            Err(_) => return Vec::new(),
        };
        let forms = g.world.forms;
        let mut got = Vec::new();
        for (id, n) in items {
            if n <= 0 || forms.item(id).is_none_or(|i| i.non_playable) {
                continue;
            }
            let taken = g.world.remove_item(from, id, n).unwrap_or(0);
            if taken > 0 && g.world.add_item(FormId::PLAYER_REF, id, taken).is_ok() {
                let name = forms.get(id).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(id));
                got.push((name, taken));
            }
        }
        got
    }

    /// The player's health and its maximum.
    pub fn player_health(&mut self) -> Option<(f32, f32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (h, m) = g.health_of(FormId::PLAYER_REF);
        Some((h as f32, m as f32))
    }

    /// The player took `damage` from `attacker` (an NPC's shot or bite).
    pub fn hurt_player(&mut self, attacker: Option<u32>, damage: f32) {
        if let GameLayer::Running(g, ..) = self {
            let info = fnv_game::combat::HitInfo { attacker: attacker.map(FormId), ..Default::default() };
            g.hit(FormId::PLAYER_REF, damage as f64, info);
        }
    }

    /// A fall's hit: the health damage, and half of it taken straight off one leg's
    /// condition as points, which is what the game does. One leg, not both, and the leg's
    /// own pool is not involved [observed: NVForever's physics notes 6.12, three measured
    /// drops in the game: +700 took the right leg from 100 to 75.06, exactly half the
    /// 49.88 Health lost; +1000 and +1300 crippled a leg outright]. No limb damage
    /// multiplier and no Adjust Limb Damage perk applies, and at 0 the leg is crippled
    /// with everything that follows from it (the slower pace, the HUD's limb, the
    /// Crippled line).
    pub fn hurt_player_fall(&mut self, damage: f32, right_leg: bool) {
        if let GameLayer::Running(g, ..) = self {
            let limb = fnv_game::combat::LimbHit {
                condition: if right_leg { 30 } else { 29 },
                health_percent: 100.0,
                damage: damage as f64 / 2.0,
                points: true,
            };
            let info = fnv_game::combat::HitInfo { attacker: None, limb: Some(limb), ..Default::default() };
            g.hit(FormId::PLAYER_REF, damage as f64, info);
        }
    }

    /// The player is back after dying: alive, health whole.
    pub fn revive_player(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.resurrect(FormId::PLAYER_REF, false);
            g.restore_health(FormId::PLAYER_REF);
        }
    }

    /// The player's shot hit actor `target` for `damage` (New Vitas's weapon damage with the
    /// body part's multiplier): NVForever takes it (its health, its death, the XP).
    pub fn player_hit(&mut self, target: u32, weapon: u32, damage: f32, head: bool, sneak: bool) -> Option<HitView> {
        let GameLayer::Running(g, ..) = self else { return None };
        let info = fnv_game::combat::HitInfo {
            attacker: Some(FormId::PLAYER_REF),
            weapon: (weapon != 0).then_some(FormId(weapon)),
            // BPND part codes: 0 the torso, 1 the head [documented: GECK wiki Body Part Data].
            location: if head { 1 } else { 0 },
            sneak_attack: sneak,
            base_weapon_damage: damage as f64,
            ..Default::default()
        };
        crate::gamecombat::hit_magic(g, FormId::PLAYER_REF, (weapon != 0).then_some(FormId(weapon)), FormId(target));
        let r = g.hit(FormId(target), damage as f64, info);
        Some(HitView { health: r.health as f32, max: r.max_health as f32, died: r.died, xp: r.xp as f32 })
    }

    /// The player's weapon out or put away (IsWeaponOut for the scripts, NPCs' reactions).
    pub fn set_player_weapon_out(&mut self, out: bool) {
        if let GameLayer::Running(g, ..) = self {
            g.set_weapon_out(FormId::PLAYER_REF, out);
        }
    }

    /// The player's level and XP.
    pub fn level_view(&self) -> Option<LevelView> {
        let GameLayer::Running(g, ..) = self else { return None };
        let s = fnv_game::experience::standing(g);
        Some(LevelView { level: s.level, xp: s.xp, this: s.this, next: s.next, due: fnv_game::experience::level_up_due(g) })
    }

    /// A level is taken: the screen to spend its skill points and choose its perk.
    pub fn begin_level_up(&mut self) -> Option<LevelUp> {
        let GameLayer::Running(g, ..) = self else { return None };
        let level = fnv_game::experience::level_up(g);
        let skills = fnv_game::levelup::SkillSheet::of_player(g, level);
        let skill_names = skills.skills.iter().map(|&s| fnv_game::chargen::skill_name(g, s)).collect();
        // Fallout 3 brings a perk at every level, New Vegas at every other.
        let perks = (crate::f3perks::every_level(g) || fnv_game::levelup::perk_due(g, level)).then(|| fnv_game::levelup::PerkSheet::of_player(g, level));
        let perk_names = perks.as_ref().map_or(Vec::new(), |p| p.perks.iter().map(|&id| g.perk_def(id).map_or((g.data.name(id), 0), |d| (d.name.clone(), d.min_level))).collect());
        let perk_descs = perks.as_ref().map_or(Vec::new(), |p| p.perks.iter().map(|&id| g.perk_def(id).map_or(String::new(), |d| d.description.clone())).collect());
        let perk_ranks = perks.as_ref().map_or(Vec::new(), |p| p.perks.iter().map(|id| (g.player.perks.get(id).copied().unwrap_or(0), g.perk_def(*id).map_or(1, |d| d.ranks.max(1)))).collect());
        Some(LevelUp { level, skills, perks, skill_names, perk_names, perk_descs, perk_ranks, on_perks: false, sel: 0 })
    }

    /// The level-up screen is done: its skill points and perk taken, the menu closed.
    pub fn finish_level_up(&mut self, lu: &LevelUp) -> String {
        let GameLayer::Running(g, ..) = self else { return String::new() };
        lu.skills.apply(g);
        // The level-up menu is closed before the perks are gained: a perk's rank can open a
        // menu of its own (Intense Training's AddSPECIALPoints opens the attributes page),
        // and closing after closed that one instead, so its point was never given
        // (2026-12-13). The game has one menu open at a time.
        g.close_menu();
        let mut perk = String::new();
        if let Some(p) = &lu.perks {
            p.apply(g);
            perk = p.chosen.iter().filter_map(|id| g.perk_def(*id).map(|d| format!("{} (rank {} of {})", d.name, g.player.perks.get(id).copied().unwrap_or(0), d.ranks.max(1)))).collect::<Vec<_>>().join(", ");
        }
        if let Some(m) = g.menu {
            perk.push_str(&format!(" (it opened menu {m})"));
        }
        format!("Level {}: {} skill points spent{}", lu.level, lu.skills.points - lu.skills.remaining(), if perk.is_empty() { String::new() } else { format!(", perk {perk}") })
    }
}

/// A menu NVForever has open over the game (a script's message box, a tutorial, another
/// menu): what the screen shows and its buttons (index, label).
pub struct MenuView {
    pub code: u16,
    pub title: String,
    pub text: String,
    pub buttons: Vec<(usize, String)>,
}

impl GameLayer {
    /// The menu NVForever has open, if any (not its level-up menu: New Vitas draws that one).
    /// While one is open NVForever holds its game, conversations included (2026-11-28: a
    /// conversation's greeting never ended on the Vita).
    pub fn open_menu(&self) -> Option<MenuView> {
        let GameLayer::Running(g, ..) = self else { return None };
        let code = g.menu?;
        // Menus New Vitas draws itself: the level-up, barter, recipe menus, the companion
        // wheel (`crate::gamewheel`) and the Sleep/Wait menu (`World::wait_frame`; opened in
        // the game only for its scripts' MenuMode 1012 blocks: shown as a box "(menu 1012)"
        // over the Vita's own Wait menu, device 2026-12-01).
        if code == fnv_game::game::menus::LEVEL_UP || code == fnv_game::game::menus::BARTER || code == fnv_game::crafting::RECIPE_MENU || code == fnv_game::companion_wheel::MENU_CODE || code == fnv_game::game::menus::SLEEP_WAIT {
            return None;
        }
        // The perks' choice list for an activation is drawn by New Vitas (`crate::gameact`).
        if code == fnv_game::game::menus::MESSAGE && g.activate_menu.is_some() && g.boxes.is_empty() {
            return None;
        }
        let shown = |m: FormId| -> (String, String, Vec<String>) {
            let d = g.data.messages.get(&m);
            let title = d.and_then(|d| d.title.clone()).unwrap_or_default();
            let text = d.and_then(|d| d.text.clone()).map(|t| crate::gamelayer::vita_controls(&g.expand_codes(&t))).unwrap_or_default();
            (title, text, d.map(|d| d.buttons.clone()).unwrap_or_default())
        };
        if code == fnv_game::game::menus::MESSAGE {
            // The box on screen is the first of the queue (`Game::boxes`); its buttons are
            // asked only when it is the box waiting for an answer (`Game::message_box`),
            // else it shows OK (2026-11-28: answering the waiting box behind an OK box left
            // the OK box up for ever: Old World Blues' second message, 76 times).
            if let Some(&front) = g.boxes.first() {
                let (title, text, labels) = shown(front);
                let mut buttons: Vec<(usize, String)> = match &g.message_box {
                    Some(mb) if mb.message == front => labels.into_iter().enumerate().filter(|(i, _)| !mb.hidden.contains(i)).map(|(i, l)| (i, g.expand_codes(&l))).collect(),
                    _ => Vec::new(),
                };
                if buttons.is_empty() {
                    buttons.push((0, "OK".to_string()));
                }
                return Some(MenuView { code, title, text, buttons });
            }
        }
        if code == fnv_game::game::menus::TUTORIAL {
            if let Some(&m) = g.tutorial.first() {
                let (title, text, _) = shown(m);
                return Some(MenuView { code, title, text, buttons: vec![(0, "OK".to_string())] });
            }
        }
        Some(MenuView { code, title: String::new(), text: format!("(menu {code})"), buttons: vec![(0, "Close".to_string())] })
    }

    /// A button of NVForever's open menu. Its script reads the answer before the menu closes.
    pub fn menu_button(&mut self, view: &MenuView, index: usize) -> String {
        match self.answer_script_menu(view.code, index) {
            Ok(()) => format!("Game layer: menu {} answered with button {index}", view.code),
            Err(error) => format!("Game layer: menu {} rejected button {index} ({error})", view.code),
        }
    }

    /// Whether NVForever has `r` fighting the player (a combat state with the player as
    /// one of its targets).
    pub fn fights_player(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.awareness.actors.get(&FormId(r)).is_some_and(|a| a.state.in_combat() && a.targets.contains_key(&FormId::PLAYER_REF))
    }

    /// The weapon NVForever's actor `r` holds (its equipped weapon).
    pub fn held_weapon(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let inv = g.world.peek(FormId(r)).and_then(|s| s.inventory.as_ref())?;
        inv.equipped().into_iter().find(|id| g.world.forms.item(*id).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon)).map(|id| id.0)
    }
}

impl GameLayer {
    /// A game setting's number (its default when the load order sets none).
    pub fn setting(&self, name: &str, default: f64) -> f64 {
        match self {
            GameLayer::Running(g, ..) => g.setting_number(name, default),
            _ => default,
        }
    }

    /// The player's Action Points by NVForever's rules (Agility, perks, level).
    pub fn player_ap(&mut self) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let ap = g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::ACTION_POINTS) as f32;
        (ap > 0.0).then_some(ap)
    }
}
