//! What the HUD reads from NVForever's game: the active quest's targets for the compass
//! (each where it is, or the door towards it in another place) and the sneak word (from the
//! actors' detection and awareness of the player) [NVForever docs/spec-notes/hud.md §9, §11].

use crate::gamelayer::GameLayer;
use fnv_game::quest_targets::{DoorGraph, Place as QuestPlace};
use fnv_sim::FormId;

/// The first doors of the ways to a quest's targets, as last found. Each took a search
/// through every place the game's doors join, twice where one is locked, for every target
/// twice a second; which door it is changes when the player goes elsewhere, or a lock does.
#[derive(Default)]
pub struct Ways {
    known: std::collections::HashMap<(QuestPlace, QuestPlace, bool), (Option<FormId>, u32)>,
}

/// Looks (two a second) a way found is taken for right.
const WAY_KEPT: u32 = 12;

impl Ways {
    /// The way from `here` to `there`: as known, or by `search`. Of those known too long one
    /// is looked for again a look (`fresh`), the rest wait their turn.
    fn first(&mut self, here: QuestPlace, there: QuestPlace, locks: bool, fresh: &mut bool, search: impl FnOnce() -> Option<FormId>) -> Option<FormId> {
        // Those from where the player no longer is.
        self.known.retain(|k, _| k.0 == here);
        match self.known.get_mut(&(here, there, locks)) {
            Some((door, age)) if *age < WAY_KEPT || !*fresh => {
                *age += 1;
                *door
            }
            _ => {
                *fresh = false;
                let door = search();
                self.known.insert((here, there, locks), (door, 0));
                door
            }
        }
    }
}

impl GameLayer {
    /// The active quest's marked targets, as world positions in the player's place
    /// (`interior`, else the Mojave): a target here where it is, one elsewhere at the first
    /// door of the shortest way to it. The active quest is the Pip-Boy's (the first running
    /// one with an objective shown, by name); `doors` keeps the door graph between calls.
    pub fn quest_marks(&mut self, interior: Option<u32>, world: u32, active: Option<&str>, doors: &mut Option<DoorGraph>, ways: &mut Ways) -> Vec<[f32; 3]> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let mut running: Vec<(String, FormId)> = g
            .quests
            .iter()
            .filter(|(_, st)| st.running && !st.completed && st.objectives.values().any(|o| o.displayed))
            .filter_map(|(id, _)| Some((g.data.quests.get(id)?.name.clone()?, *id)))
            .filter(|(n, _)| !n.trim().is_empty())
            .collect();
        running.sort();
        // The one the player made active while it runs, else the first.
        let Some(&(_, quest)) = active.and_then(|a| running.iter().find(|(n, _)| n == a)).or_else(|| running.first()) else { return Vec::new() };
        let checks = g.check_quest_targets(quest);
        let here = match interior {
            Some(c) => QuestPlace::Interior(FormId(c)),
            None => QuestPlace::World(FormId(world)),
        };
        let refs = g.world.placed;
        let graph = doors.get_or_insert_with(|| DoorGraph::build(refs));
        let mut out = Vec::new();
        let mut fresh = true;
        for c in checks.iter().filter(|c| c.shown) {
            let at = match g.world.peek(c.target) {
                Some(s) => s.cell.map(|cell| (cell, s.pos)),
                None => refs.get(c.target).and_then(|p| Some((p.cell?, p.pos))),
            };
            let Some((cell, pos)) = at else { continue };
            let there = QuestPlace::of_cell(refs, cell);
            if there == here {
                out.push(pos);
                continue;
            }
            if let Some(door) = ways.first(here, there, c.ignores_locks, &mut fresh, || graph.first_door(&g.world, here, there, c.ignores_locks)) {
                if let Some(p) = g.world.peek(door).map(|s| s.pos).or_else(|| refs.get(door).map(|d| d.pos)) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// The active quest's marked targets for the Pip-Boy's world map, each as its way from
    /// the player: the stops outdoors (worldspace, position) of the doors on the shortest
    /// way there, then the target itself outdoors, or the door outdoors its way starts from
    /// for one indoors (NVForever's `outdoor_marker_door`, as the original's world map
    /// marks it). A stop is a door standing outdoors on the way, or where a door on the
    /// way comes out outdoors: the Metro stations through the D.C. ruins [observed: the
    /// original's world map trail, its bigger dots at the stations]. `interior` is the
    /// player's place indoors, else `world` theirs; `active` and `doors` as for
    /// [`Self::quest_marks`].
    pub fn quest_map_marks(&mut self, interior: Option<u32>, world: u32, active: Option<&str>, doors: &mut Option<DoorGraph>) -> Vec<Vec<(u32, [f32; 3])>> {
        let Some(quest) = self.active_quest(active) else { return Vec::new() };
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let checks = g.check_quest_targets(quest);
        let refs = g.world.placed;
        let graph = doors.get_or_insert_with(|| DoorGraph::build(refs));
        let here = match interior {
            Some(c) => QuestPlace::Interior(FormId(c)),
            None => QuestPlace::World(FormId(world)),
        };
        let outdoors = |cell: FormId| match QuestPlace::of_cell(refs, cell) {
            QuestPlace::World(w) => Some(w.0),
            QuestPlace::Interior(_) => None,
        };
        let mut out = Vec::new();
        for c in checks.iter().filter(|c| c.shown) {
            let at = match g.world.peek(c.target) {
                Some(s) => s.cell.map(|cell| (cell, s.pos)),
                None => refs.get(c.target).and_then(|p| Some((p.cell?, p.pos))),
            };
            let Some((cell, pos)) = at else { continue };
            let there = QuestPlace::of_cell(refs, cell);
            // The end of the way: the target outdoors, or its door outdoors.
            let end = match there {
                QuestPlace::World(w) => Some((w.0, pos)),
                QuestPlace::Interior(_) => {
                    let direct = g.doors_into(cell);
                    fnv_game::quest_targets::outdoor_marker_door(&g.world, graph, &direct, cell, c.ignores_locks).and_then(|door| {
                        let now = g.world.peek(door).and_then(|s| Some((s.cell?, s.pos)));
                        let (dcell, dpos) = now.or_else(|| refs.get(door).and_then(|d| Some((d.cell?, d.pos))))?;
                        Some((outdoors(dcell)?, dpos))
                    })
                }
            };
            let Some(end) = end else { continue };
            // The stops on the way: each door's own spot outdoors, and where it comes out
            // outdoors.
            let mut way = Vec::new();
            for door in graph.path(&g.world, here, there, c.ignores_locks).unwrap_or_default() {
                let Some(d) = refs.get(door) else { continue };
                if let Some(w) = d.cell.and_then(outdoors) {
                    way.push((w, d.pos));
                }
                if let Some(t) = d.teleport() {
                    if let Some(w) = refs.teleport_cell(&t).and_then(outdoors) {
                        way.push((w, t.pos));
                    }
                }
            }
            way.push(end);
            out.push(way);
        }
        out
    }

    /// The active quest: the one the player made active while it runs, else the first
    /// running one with an objective shown, by name.
    fn active_quest(&self, active: Option<&str>) -> Option<FormId> {
        let GameLayer::Running(g, ..) = self else { return None };
        let mut running: Vec<(String, FormId)> = g
            .quests
            .iter()
            .filter(|(_, st)| st.running && !st.completed && st.objectives.values().any(|o| o.displayed))
            .filter_map(|(id, _)| Some((g.data.quests.get(id)?.name.clone()?, *id)))
            .filter(|(n, _)| !n.trim().is_empty())
            .collect();
        running.sort();
        active.and_then(|a| running.iter().find(|(n, _)| n == a)).or_else(|| running.first()).map(|r| r.1)
    }

    /// The sneak word: Danger when an actor fights the player, Caution when one is alert to
    /// (or searching for) the player, Detected when one has the player in its detected band,
    /// else Hidden; companions count for none [NVForever hud.md §9].
    pub fn sneak_word(&self) -> nvv_game::hud::SneakWord {
        use fnv_game::awareness::State;
        use nvv_game::hud::SneakWord;
        let GameLayer::Running(g, ..) = self else { return SneakWord::Hidden };
        let me = FormId::PLAYER_REF;
        let companion = |d: FormId| g.is_teammate(d) || g.with_player(d);
        let mut word = SneakWord::Hidden;
        for (&who, w) in &g.awareness.actors {
            if !w.targets.contains_key(&me) || companion(who) {
                continue;
            }
            match w.state {
                State::Combat => return SneakWord::Danger,
                State::Alert | State::Lost => word = SneakWord::Caution,
                _ => {}
            }
        }
        if word == SneakWord::Hidden && !g.detection.detected_by(me, |d| !companion(d)).is_empty() {
            word = SneakWord::Detected;
        }
        word
    }

    /// Whether world reference `r` is owned by someone other than the player (taking/opening
    /// it would be a crime).
    pub fn is_owned_by_other(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.owned_by_other(FormId(r)).is_some()
    }

    /// Locked level (`0..=100`, or `255` Requires Key) when `r` has an active lock.
    pub fn lock_prompt(&self, r: u32) -> Option<u8> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.lock_of(FormId(r)).filter(|l| l.locked).map(|l| l.level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_is_looked_for_once_and_again_after_a_while_one_at_a_time() {
        let (a, b, c) = (QuestPlace::World(FormId(1)), QuestPlace::Interior(FormId(2)), QuestPlace::Interior(FormId(3)));
        let mut w = Ways::default();
        let mut searched = 0;
        let look = |w: &mut Ways, here: QuestPlace, searched: &mut i32| {
            let mut fresh = true;
            [b, c].map(|t| {
                w.first(here, t, false, &mut fresh, || {
                    *searched += 1;
                    Some(FormId(if t == b { 0xB } else { 0xC }))
                })
            })
        };
        // Both are needed at once the first time.
        assert_eq!(look(&mut w, a, &mut searched), [Some(FormId(0xB)), Some(FormId(0xC))]);
        assert_eq!(searched, 2);
        for _ in 0..WAY_KEPT {
            look(&mut w, a, &mut searched);
        }
        assert_eq!(searched, 2);
        // Too old now: one a look.
        look(&mut w, a, &mut searched);
        assert_eq!(searched, 3);
        look(&mut w, a, &mut searched);
        assert_eq!(searched, 4);
        // Elsewhere: afresh.
        look(&mut w, b, &mut searched);
        assert!(searched >= 5 && w.known.keys().all(|k| k.0 == b));
    }
}
