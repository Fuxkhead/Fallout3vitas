//! Who an NPC turns its fight on, among the others near it and the player.
//!
//! The engine's own choice weighs measurements of every pair of actors, more than the Vita
//! can make. This looks at the nearest enemies first, a few questions and sight lines a
//! round, each round going on with the actors the last one did not come to.

use glam::Vec3;

/// How far an NPC notices an enemy that is not the player, game units: outside, and in an
/// interior, whose scenes put enemies a room or two apart until their time comes.
pub const REACH: f32 = 3000.0;
pub const REACH_INSIDE: f32 = 1500.0;
/// One that would fight the player too turns back once the player is this much nearer than
/// its enemy.
pub const PLAYER_NEARER: f32 = 0.5;
/// One already in a fight turns to another enemy only when that is this much nearer
/// [design: keeps two at like distances from drawing it back and forth].
pub const NEARER: f32 = 0.7;

#[derive(Clone, Copy, Debug)]
pub struct Person {
    pub id: u32,
    pub feet: Vec3,
    /// How far off what it fights now is (the player or another); `None`: no fight.
    pub foe_away: Option<f32>,
    /// Fleeing, or otherwise not to be given a fight.
    pub out: bool,
}

/// The most asked in one round.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// Questions to the game (would it attack?) with no kept answer.
    pub asks: usize,
    /// Sight lines.
    pub lines: usize,
}

/// One round. `next` is the actor the round starts with, moved on for the following one.
/// `hostile(a, b, may_ask)`: whether a would attack b, `None` when there is no kept answer
/// and it may not ask; the second value says whether it asked. `sees(a, b, may_cast)` the
/// same for the line of sight. Back: who (index) takes up a fight with whom.
pub fn round(
    people: &[Person],
    reach: f32,
    next: &mut usize,
    mut left: Budget,
    mut hostile: impl FnMut(usize, usize, bool) -> (Option<bool>, bool),
    mut sees: impl FnMut(usize, usize, bool) -> (Option<bool>, bool),
) -> Vec<(usize, usize)> {
    let n = people.len();
    let mut out = Vec::new();
    if n == 0 {
        return out;
    }
    let start = *next % n;
    *next = start;
    let mut near: Vec<(f32, usize)> = Vec::with_capacity(n);
    for k in 0..n {
        let a = (start + k) % n;
        let me = &people[a];
        if me.out {
            continue;
        }
        let within = me.foe_away.map_or(reach, |d| (d * NEARER).min(reach));
        near.clear();
        near.extend(people.iter().enumerate().filter(|&(b, _)| b != a).map(|(b, p)| (me.feet.distance(p.feet), b)).filter(|x| x.0 < within));
        near.sort_by(|x, y| x.0.total_cmp(&y.0));
        for &(_, b) in &near {
            let (answer, asked) = hostile(a, b, left.asks > 0);
            left.asks -= usize::from(asked);
            let Some(would) = answer else {
                // Out of questions: the next round goes on from this one.
                *next = a;
                return out;
            };
            if !would {
                continue;
            }
            let (answer, cast) = sees(a, b, left.lines > 0);
            left.lines -= usize::from(cast);
            match answer {
                None => {
                    *next = a;
                    return out;
                }
                Some(true) => {
                    out.push((a, b));
                    break;
                }
                Some(false) => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn at(id: u32, x: f32, y: f32) -> Person {
        Person { id, feet: Vec3::new(x, y, 0.0), foe_away: None, out: false }
    }

    /// Rounds with kept answers, as the world keeps them, until nothing changes hands.
    fn play(people: &mut [Person], side: &dyn Fn(u32) -> u32, clear: &dyn Fn(u32, u32) -> bool, rounds: usize) -> HashMap<u32, u32> {
        let (mut asked, mut seen) = (HashMap::new(), HashMap::new());
        let mut next = 0;
        let mut fights = HashMap::new();
        for _ in 0..rounds {
            let ids: Vec<u32> = people.iter().map(|p| p.id).collect();
            let got = round(
                people,
                REACH,
                &mut next,
                Budget { asks: 40, lines: 3 },
                |a, b, may| match asked.get(&(a, b)) {
                    Some(&f) => (Some(f), false),
                    None if may => (Some(*asked.entry((a, b)).or_insert(side(ids[a]) != side(ids[b]))), true),
                    None => (None, false),
                },
                |a, b, may| {
                    let key = (a.min(b), a.max(b));
                    match seen.get(&key) {
                        Some(&f) => (Some(f), false),
                        None if may => (Some(*seen.entry(key).or_insert(clear(ids[a], ids[b]))), true),
                        None => (None, false),
                    }
                },
            );
            for (a, b) in got {
                people[a].foe_away = Some(people[a].feet.distance(people[b].feet));
                fights.insert(people[a].id, people[b].id);
            }
        }
        fights
    }

    /// 12 knights by the player and 12 mutants beyond them, nobody in a fight: with a
    /// third of a second a round, all are in one within six seconds. The old round never
    /// came past the first four.
    #[test]
    fn a_whole_battle_joins_in() {
        let mut people: Vec<Person> = (0..24).map(|k| at(k, (k % 12) as f32 * 120.0, if k < 12 { 0.0 } else { 1200.0 })).collect();
        let fights = play(&mut people, &|id| id / 12, &|_, _| true, 15);
        assert_eq!(fights.len(), 24, "{fights:?}");
        assert!(fights.iter().all(|(a, b)| a / 12 != b / 12));
    }

    /// Raiders and mutants all after a player far off turn on each other (Chevy Chase,
    /// device log 2026-12-09); one with the player at arm's length stays on the player.
    #[test]
    fn enemies_after_the_player_turn_on_each_other_when_nearer() {
        let mut people = vec![at(0, 0.0, 0.0), at(10, 400.0, 0.0), at(1, 300.0, 100.0)];
        people[0].foe_away = Some(1500.0);
        people[1].foe_away = Some(1500.0);
        people[2].foe_away = Some(90.0);
        let fights = play(&mut people, &|id| id / 10, &|_, _| true, 3);
        assert_eq!(fights.get(&10), Some(&1));
        assert_eq!(fights.get(&0), Some(&10));
        assert_eq!(fights.get(&1), None);
    }

    #[test]
    fn walls_and_friends_and_the_fleeing_are_left_alone() {
        let mut people = vec![at(0, 0.0, 0.0), at(1, 100.0, 0.0), at(10, 200.0, 0.0), at(2, 50.0, 0.0)];
        people[3].out = true;
        assert!(play(&mut people, &|id| id / 10, &|_, _| false, 5).is_empty());
        let fights = play(&mut people, &|id| id / 10, &|_, _| true, 5);
        assert!(!fights.contains_key(&2));
        assert_eq!(fights.get(&0), Some(&10));
    }

    /// The nearest is behind a wall: the next one is fought.
    #[test]
    fn the_nearest_in_sight_is_fought() {
        let mut people = vec![at(0, 0.0, 0.0), at(10, 200.0, 0.0), at(11, 600.0, 0.0)];
        let fights = play(&mut people, &|id| id / 10, &|a, b| a.max(b) != 10, 5);
        assert_eq!(fights.get(&0), Some(&11));
    }
}
