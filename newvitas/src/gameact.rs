//! What NVForever's game tells the layer that draws it, and that New Vitas used to drop: cell
//! resets (the dead that respawn), race and sex changes by scripts, the choices the player's
//! perks add to activating something (Devour, Murder, Deactivate), the activation idle
//! (drinking from water), notes given to the player, and the notices meant for the log.
//!
//! The rules are NVForever's (`respawn`, `appearance`, `activate_choices`, `idles`); this takes
//! what they ask for and hands it to `World`.

use crate::gamelayer::GameLayer;
use fnv_game::activate_choices::Picked;
use fnv_game::game::menus;
use fnv_sim::FormId;
use glam::Vec3;

/// Fallout 3's Megaton: the marker the detonator's script sets the nuke off at, and Mister
/// Burke's spot on Tenpenny Tower's roof (Fallout3.esm, loaded fifth in Tale of Two
/// Wastelands as 0A).
const MEGATON_BLAST_MARKER: u32 = 0x0A01_E6FA;
const MS11_BURKE_STAND: u32 = 0x0A01_E95D;
use nvv_cooked::interiors::Place;

/// A cell reset: which cell, how long it was left, the actors that came back, and how many
/// containers went back to their authored contents.
pub struct CellResetView {
    pub cell: u32,
    pub hours: f64,
    pub respawned: Vec<u32>,
    pub containers: usize,
}

/// What the player picked in the perks' choice list.
pub enum ActPick {
    /// A perk's choice (its label): its script ran.
    Choice(String),
    /// The default action of `target` (Talk, Search): the activation goes on as E does it.
    Default(u32),
    /// The list of a target with no default action was closed.
    Closed,
}

/// The heading and box of something placed upside down (half a turn about x or y, the last
/// turns of a placement): the grate out of the Memorial's intake pipe hangs from its
/// reference at the top, and its box was looked for above it (device log 2026-12-29).
fn turned_over(rot: [f32; 3], mut lo: [f32; 3], mut hi: [f32; 3]) -> (f32, [f32; 3], [f32; 3]) {
    let mut rz = rot[2];
    for (turn, side) in [(rot[1], 0), (rot[0], 1)] {
        if turn.cos() < -0.9 {
            for k in [side, 2] {
                (lo[k], hi[k]) = (-hi[k], -lo[k]);
            }
            rz = -rz;
        }
    }
    (rz, lo, hi)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_grate_hung_upside_down_has_its_box_below_and_behind_it() {
        let (rz, lo, hi) = super::turned_over([3.1416, 0.0, 4.712], [-101.0, -656.0, 2.0], [101.0, 66.0, 203.0]);
        assert_eq!((lo, hi), ([-101.0, -66.0, -203.0], [101.0, 656.0, -2.0]));
        assert!((rz.sin() - 1.0).abs() < 1e-3);
    }
}

impl GameLayer {
    /// Reference `r`'s base OBND box as placed: position, z rotation (radians), scale, and
    /// the box's min and max corners in the model's space. None where the game has no
    /// bounds for its base.
    pub fn ref_box(&self, r: u32) -> Option<([f32; 3], f32, f32, [f32; 3], [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = g.world.placed.get(FormId(r))?;
        let b = g.data.object_bounds.get(&p.base)?;
        let lo = [b[0] as f32, b[1] as f32, b[2] as f32];
        let hi = [b[3] as f32, b[4] as f32, b[5] as f32];
        let (rz, lo, hi) = turned_over(p.rot, lo, hi);
        Some((p.pos, rz, p.scale.unwrap_or(1.0), lo, hi))
    }

    /// A reset `cell`'s dead that do not come back are taken away, as the original's reset
    /// removes them [documented: GECK wiki Category:NPC, the flag Quest Item, "Dead body
    /// isn't removed when the cell regenerates": the others are; NVForever's respawn.rs
    /// left this out, and bodies piled up for good]. Of the actors placed in the cell and
    /// those created there at run time (a script's spawns), each one dead and present that
    /// does not respawn (the reset brought those back) is disabled (a created one is also
    /// marked for deletion), unless:
    /// - its reference is persistent (named people: their bodies stay where they fell), or
    /// - it still carries a quest item: a body is not taken with a quest item on it until
    ///   the player has taken the item [design, the owner's rule, 2026-12-12: so nothing
    ///   the story needs can vanish].
    /// The actor base's own Quest Item flag is not in NVForever's data: a persistent
    /// reference stands for it (the quest's people are placed persistent as a rule).
    /// Returns the references taken away with their names.
    pub fn clear_dead_bodies(&mut self, cell: u32) -> Vec<(u32, String)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let cell = FormId(cell);
        let placed = g.world.placed;
        let mut bodies: Vec<FormId> = placed
            .by_cell
            .get(&cell)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&r| placed.get(r).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE") && p.flags & fnv_sim::refs::FLAG_PERSISTENT == 0 && !p.in_persistent_group))
            .collect();
        let created: Vec<FormId> = g
            .world
            .created()
            .filter(|(_, s)| s.cell == Some(cell) && g.world.forms.bases.get(&s.base).is_some_and(|b| matches!(&b.sig, b"NPC_" | b"CREA")))
            .map(|(r, _)| r)
            .collect();
        bodies.extend(created.iter().copied());
        let mut out = Vec::new();
        for r in bodies {
            if !g.present(r) || !g.is_dead(r) || g.respawns(r) {
                continue;
            }
            let quest_item = g.world.peek(r).and_then(|s| s.inventory.as_ref()).is_some_and(|inv| inv.groups().any(|(item, _, n)| n > 0 && g.world.is_quest_item(item)));
            if quest_item {
                continue;
            }
            let ctx = fnv_game::game::RunCtx { self_ref: Some(r), action_ref: None, quest: None };
            if g.run_source("Disable", ctx).is_err() {
                continue;
            }
            if created.contains(&r) {
                let _ = g.run_source("MarkForDelete", ctx);
            }
            out.push((r.0, g.data.name(r).to_string()));
        }
        out
    }

    /// The cell resets since the last call.
    pub fn take_cell_resets(&mut self) -> Vec<CellResetView> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_cell_resets().into_iter().map(|r| CellResetView { cell: r.cell.0, hours: r.hours_away, respawned: r.respawned.iter().map(|x| x.0).collect(), containers: r.containers.len() }).collect()
    }

    /// Where NVForever's world has reference `r` now: its place, position and heading.
    pub fn ref_now(&self, r: u32) -> Option<(Place, Vec3, f32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let s = g.world.peek(FormId(r))?;
        let c = s.cell?;
        let place = match g.world.placed.world_of(c) {
            Some(w) => Place::Exterior(w.0),
            None => Place::Interior(c.0),
        };
        Some((place, Vec3::from(s.pos), s.rot[2]))
    }

    /// The race and sex changes scripts made since the last call: the actor, and whether the
    /// player's face is to become the race's first starting face (SexChange's reset).
    /// Where Fallout 3's TriggerLODApocalypse struck, once it has (Power of the Atom, stage
    /// 60: `FormChanges::lod_apocalypse`): Megaton's worldspace and its map marker's place.
    pub fn lod_apocalypse_at(&self) -> Option<(u32, [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        if !g.forms.lod_apocalypse {
            return None;
        }
        let marker = g.data.by_edid("MegatonMapMarkerREF").or_else(|| g.world.placed.by_edid("MegatonMapMarkerREF"))?;
        let at = fnv_ai::goal::place_of_ref(g, marker)?;
        match at.space {
            fnv_nav::Space::World(w) => Some((w, at.pos)),
            _ => None,
        }
    }

    /// Megaton and the spot on Tenpenny Tower's roof where Mister Burke stands for the
    /// detonation, in their worldspace: the far view New Vitas opens from that roof so the
    /// bomb can be watched going off. Megaton is where the bomb's blast is set off (the
    /// detonator's script: `0A01E6FA.PlaceAtMe` the nuke explosion), else its map marker;
    /// the roof is `xMS11BurkeStandHere`. Editor IDs of placed references are in the
    /// placed references' index, not the forms' (`MegatonMapMarkerREF` was looked up in
    /// the forms' alone and never found: device log 2026-12-08, no view, no LOD apocalypse).
    pub fn megaton_vista(&self) -> Option<(u32, [f32; 3], [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        let find = |edid: &str| g.data.by_edid(edid).or_else(|| g.world.placed.by_edid(edid));
        let place = |r: FormId| fnv_ai::goal::place_of_ref(g, r).and_then(|p| match p.space {
            fnv_nav::Space::World(w) => Some((w, p.pos)),
            _ => None,
        });
        let megaton = place(FormId(MEGATON_BLAST_MARKER)).or_else(|| find("MegatonMapMarkerREF").and_then(place));
        let roof = find("xMS11BurkeStandHere").and_then(place).or_else(|| place(FormId(MS11_BURKE_STAND)));
        match (megaton, roof) {
            (Some((w, m)), Some((w2, t))) if w == w2 => Some((w, m, t)),
            _ => None,
        }
    }

    /// The game's water type remaps (RemapWaterType: from, to).
    pub fn water_remaps(&self) -> Vec<(u32, u32)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.forms.water_remaps.iter().map(|(a, b)| (a.0, b.0)).collect()
    }

    /// The image space a script gave interior `cell` (SetCellImageSpace), if any.
    pub fn cell_image_space(&self, cell: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.forms.cell_image_spaces.get(&FormId(cell)).map(|x| x.0)
    }

    /// Actor `r`'s race now (the game's: a script's MatchRace or AgeRace changes it).
    pub fn actor_race(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.actor_race(FormId(r)).map(|x| x.0)
    }

    pub fn take_appearance_changes(&mut self) -> Vec<(u32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_appearance_changes().into_iter().map(|c| (c.actor.0, c.reset)).collect()
    }

    /// The player's scale (SetScale on the player: Fallout 3's Vault 101 childhood), 1 when
    /// none was set; kept between 0.2 and 2.
    pub fn player_scale(&self) -> f32 {
        let GameLayer::Running(g, ..) = self else { return 1.0 };
        g.world.peek(fnv_sim::FormId(0x14)).and_then(|s| s.scale).filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0).clamp(0.2, 2.0)
    }

    /// SetPCToddler 1 on the player (Fallout 3's Vault 101 birthday: the one-year-old).
    pub fn player_toddler(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.pc_toddler()
    }

    /// Fallout 3's escape (CG04): stage 140 enables Vault 101's last guards, stage 142 sends
    /// Amata to the vault door, and her goodbye (stage 145) is what makes the guards
    /// aggressive and unlocks their way in. Until then they wait: one that saw the player
    /// and took up a fight is called off, unless the player struck it first (a grudge).
    /// Amata talked only after the guards were dead (2026-12-14). How many were called off.
    pub fn escape_guards_wait(&mut self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let mut n = Vec::new();
        for r in escape_guards_held(g) {
            let struck = g.provocations.grudges.contains_key(&(r, fnv_sim::FormId::PLAYER_REF));
            if !struck && !g.is_dead(r) && g.awareness.state(r).in_combat() {
                g.stop_combat(r);
                n.push(r.0);
            }
        }
        n
    }

    /// One of the escape's last guards waiting for Amata's goodbye ([`escape_guards_held`]).
    pub fn escape_guard_held(&self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        escape_guards_held(g).contains(&fnv_sim::FormId(actor))
    }

    /// Actors `ids` choose their AI packages again now (not at their next round); the living
    /// and present only. How many chose.
    pub fn repick_packages(&mut self, ids: &[u32]) -> usize {
        let GameLayer::Running(g, ..) = self else { return 0 };
        let mut n = 0;
        for &r in ids {
            let f = fnv_sim::FormId(r);
            if g.present(f) && !g.is_dead(f) {
                g.evaluate_package(f);
                n += 1;
            }
        }
        n
    }

    /// Whether the player is a baby or a toddler: Fallout 3's birth (CG00) or first steps
    /// (CG01) running. Nobody is talked to then (the owner, 2026-12-14).
    pub fn player_a_baby(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        ["CG00", "CG01"].iter().any(|e| g.data.by_edid(e).is_some_and(|q| g.quest_state(q).running))
    }

    /// The player's race as drawn now: SetPCYoung's younger race (RACE YNAM) while young,
    /// and whether female.
    pub fn player_race_now(&self) -> Option<(u32, bool)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = fnv_sim::FormId(0x14);
        let race = g.actor_race(p)?;
        // The younger race's height only at ten (Fallout 3's birthday party, CG02): SetPCYoung
        // stays on through the G.O.A.T. at sixteen, where the player stands as tall as at
        // nineteen (the owner, 2026-12-06), and the toddler's 0.4 (SetScale) is of a
        // grown-up's height.
        let ten = g.data.by_edid("CG02").is_some_and(|q| g.quest_state(q).running);
        let race = if g.player.young && ten { g.data.race_younger.get(&race).copied().unwrap_or(race) } else { race };
        Some((race.0, g.actor_female(p)))
    }

    /// NPC `actor` walks up to door `door` (one that opens in place): it opens the door when
    /// the door is shut and not locked, and its OnActivate block lets it (`Game::npc_door`:
    /// the block runs for it). Whether it opened it now.
    pub fn npc_open_door(&mut self, actor: u32, door: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let d = fnv_sim::FormId(door);
        // A door for show (Inaccessible) leads nowhere: nobody opens it.
        if g.world.placed.get(d).is_some_and(|p| p.flags & fnv_sim::refs::INACCESSIBLE != 0) {
            return false;
        }
        // Shut, locked or not: a person walking through a locked door was let through it by
        // the AI's paths (fnv_nav: a locked door without its key is closed to them), as the
        // guards with their keys at Vault 101's entrance in the escape (2026-12-06). Only
        // those walking at the door are asked (`World::npc_doors_frame`).
        let shut = match g.world.peek(d) {
            Some(s) => !s.open,
            None => !g.world.default_open(d),
        };
        if !shut {
            return false;
        }
        // Creatures open doors unless flagged "Can't Open Doors" (the radroaches all are:
        // one fleeing the player had left Vault 101's room by a door, 2026-12-06). Leaving
        // every creature out kept Fawkes, a creature without the flag, from opening Vault
        // 87's doors: he walked through them shut (2026-12-11).
        let a = fnv_sim::FormId(actor);
        if g.cant_open_doors(a) {
            return false;
        }
        // The escape's last guards stay out of the room until Amata has said goodbye.
        if escape_guards_held(g).contains(&a) {
            return false;
        }
        use fnv_game::npc_doors::DoorAnswer;
        let answer = g.npc_door(fnv_sim::FormId(actor), d);
        g.npc_door_left(fnv_sim::FormId(actor), d);
        if !matches!(answer, DoorAnswer::NoBlock | DoorAnswer::Let) {
            return false;
        }
        g.set_ref_open(d, true).unwrap_or(false)
    }

    /// A door an NPC opened, shut again behind it (left alone when a script or the player
    /// has locked it since).
    pub fn npc_close_door(&mut self, door: u32) {
        let GameLayer::Running(g, ..) = self else { return };
        let d = fnv_sim::FormId(door);
        if g.world.peek(d).is_some_and(|s| s.open) {
            let _ = g.set_ref_open(d, false);
        }
    }

    /// Whether the player looks young (SetPCYoung: the race's own hair, no beard).
    pub fn player_young(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.player.young
    }

    /// The corner lines for the notes the player was given since the last call.
    pub fn take_note_notices(&mut self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let notes = g.take_note_notices();
        notes.into_iter().map(|n| g.note_notice_text(n)).collect()
    }

    /// What magic and the packages did that is only worth a line of the log (a Paralysis took
    /// hold, a cure ended effects, doors locked by a package).
    pub fn take_world_news(&mut self) -> Vec<String> {
        use fnv_game::magic_archetypes::MagicNews;
        let (magic, doors) = {
            let GameLayer::Running(g, ..) = self else { return Vec::new() };
            (g.take_magic_news(), std::mem::take(&mut g.package_door_notes))
        };
        let mut out = Vec::new();
        for m in magic {
            out.push(match m {
                MagicNews::Paralyzed { actor, seconds, .. } => format!("Magic: {} is paralysed for {seconds:.0} s", self.ref_name(actor.0)),
                MagicNews::Cured { actor, what, count } => format!("Magic: {what} ended {count} effects on {}", self.ref_name(actor.0)),
                MagicNews::Concussed { actor, seconds } => format!("Magic: {} is concussed for {seconds:.0} s", self.ref_name(actor.0)),
                MagicNews::Palm { target } => format!("Magic: the player's palm strike paralysed {}", self.ref_name(target.0)),
            });
        }
        for (actor, _package, locks, n) in doors {
            out.push(format!("Door: {} {} {n} doors for its package", self.ref_name(actor.0), if locks { "locks" } else { "unlocks" }));
        }
        out
    }

    /// The actors (the player) whose activation asks the idle tree for an animation.
    pub fn take_activate_idles(&mut self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.activate_idles).into_iter().map(|a| a.0).collect()
    }

    /// The player activates `target` by hand: when perks offer choices, their labels (the
    /// list is open in the game; `pick_activate` or `cancel_activate` closes it).
    pub fn open_activate_choices(&mut self, target: u32, no_default: bool) -> Option<Vec<String>> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(target);
        let opened = if no_default { g.open_activate_menu_only(id) } else { g.open_activate_menu(id) };
        if !opened {
            return None;
        }
        g.activate_menu.as_ref().map(|m| m.choices.iter().map(|c| c.label.clone()).collect())
    }

    /// The player picks button `index` of the list (the choices, then the default action).
    pub fn pick_activate(&mut self, index: usize) -> Option<ActPick> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(match g.pick_activate_choice(index)? {
            Picked::Choice(c) => ActPick::Choice(c.label),
            Picked::Default(t) => ActPick::Default(t.0),
            Picked::Closed(_) => ActPick::Closed,
        })
    }

    /// The list is put away with nothing done.
    pub fn cancel_activate(&mut self) {
        let GameLayer::Running(g, ..) = self else { return };
        g.activate_menu = None;
        if g.menu == Some(menus::MESSAGE) && g.boxes.is_empty() {
            g.close_menu();
        }
    }
}

/// Fallout 3's escape (CG04) between stage 140 (Vault 101's last guards enabled) and 145
/// (Amata's goodbye at the vault door: the guards made aggressive, their doors unlocked):
/// those guards, alive. Empty at any other time [Fallout3.esm CG04 stages 140-145].
pub fn escape_guards_held(g: &fnv_game::Game<'static>) -> Vec<fnv_sim::FormId> {
    let Some(q) = g.data.by_edid("CG04") else { return Vec::new() };
    let st = g.quest_state(q);
    if !st.running || !st.stages_done.contains(&140) || st.stages_done.contains(&145) {
        return Vec::new();
    }
    ["CG04Vault101Security07Ref", "CG04Vault101Security08Ref", "CG04Vault101Security03REF", "CG04Vault101Security02REF"]
        .iter()
        .filter_map(|e| g.world.placed.by_edid(e).or_else(|| g.data.by_edid(e)))
        .filter(|&r| !g.is_dead(r))
        .collect()
}
