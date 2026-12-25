//! The topics nobody can ever talk about, taken off the list a conversation offers.
//!
//! After a greeting the game goes through every top-level topic of the whole load order to
//! find those this person has a line for, testing the conditions of each one's lines. With
//! Tale of Two Wastelands most of them are the Mojave's own people's, who are not in the
//! Capital Wasteland at all (the F3 cook leaves out their cells and everyone in them), and
//! going through them all held the picture for 395 to 474 ms each time (device log
//! 2026-12-24, build 1224u).
//!
//! A topic goes only when that is certain: every line of it asks for one particular person
//! (`GetIsID`, or a fixed speaker), and that person is placed nowhere, is on no list
//! anybody is picked from, and is named by no script that could bring them in. No line of
//! such a topic could be said by anyone, so what the player is offered does not change.
//!
//! The big topics (HELLO, GREETING, GOODBYE, Attack: thousands of lines each) are put in the
//! order the engine tries them once, here, without the lines of those same people
//! ([`sort_lines`]). It put them in that order again each time anybody opened their mouth:
//! 70% of choosing a line, 108 to 122 ms for every hello two people said to each other in
//! Rivet City's market, with the picture standing still (device log 2026-12-25).

use fnv_game::cond::{Condition, Operand, RunOn};
use fnv_game::data::{info_flag, InfoDef};
use fnv_game::GameData;
use fnv_script::unit::RefSlot;
use fnv_script::vm::{ArgValue, Value};
use fnv_sim::{FormId, RefTable};
use std::collections::HashSet;

const GET_IS_ID: u16 = 0x48;
/// Topics of this many lines are put in order beforehand ([`sort_lines`]).
const BIG: usize = 32;
/// The conditions that name who says a line (the engine's `VOICE_GATE_FUNCTIONS`): with one
/// of them a line's fixed speaker does not hold anyone back.
const NAMES_SPEAKER: [u16; 6] = [0x1AB, 0x48, 0x47, 0x44, 0x45, 0x174];

/// Which of the people the top-level lines ask for are nowhere: neither placed, nor on any
/// list, nor named by any script (the player never is).
pub fn nowhere(data: &GameData, refs: &RefTable) -> HashSet<FormId> {
    let asked_by = |c: &[Condition], out: &mut HashSet<FormId>| {
        for c in c.iter().filter(|c| c.function == GET_IS_ID) {
            if let Some(ArgValue::Value(Value::Ref(who))) = c.params.first() {
                out.insert(FormId(*who));
            }
        }
    };
    let mut asked: HashSet<FormId> = HashSet::new();
    let big = data.topics.values().filter(|l| l.len() >= BIG).flatten().copied();
    for line in data.top_level.iter().flat_map(|t| data.lines_tried(*t)).chain(big).filter_map(|i| data.infos.get(&i)) {
        asked_by(&line.conditions, &mut asked);
        asked.extend(line.speaker);
        if let Some(q) = line.quest.and_then(|q| data.quests.get(&q)) {
            asked_by(&q.conditions, &mut asked);
        }
    }
    asked.retain(|a| data.actors.contains_key(a) && *a != FormId::PLAYER_BASE);
    // Hundreds of thousands of forms are named by scripts and lists: a table of the low
    // bits first, so that nearly all of them cost one look.
    let mut low = vec![false; 1 << 16];
    for a in &asked {
        low[(a.0 & 0xFFFF) as usize] = true;
    }
    let mut found = |f: FormId| {
        if low[(f.0 & 0xFFFF) as usize] {
            asked.remove(&f);
        }
    };
    refs.refs.values().filter(|r| &r.sig != b"REFR").for_each(|r| found(r.base));
    data.leveled_actors.values().flat_map(|l| &l.entries).for_each(|e| found(e.1));
    data.form_lists.values().flatten().for_each(|f| found(*f));
    for u in &data.units {
        for r in &u.unit.refs {
            if let RefSlot::Form(f) = r {
                found(FormId(*f));
            }
        }
    }
    asked
}

/// Whether `c` can only hold for someone who is nowhere.
fn never(gone: &HashSet<FormId>, c: &Condition) -> bool {
    if c.function != GET_IS_ID || !matches!(c.run_on, RunOn::Subject) {
        return false;
    }
    let (Some(ArgValue::Value(Value::Ref(who))), Operand::Value(want)) = (c.params.first(), c.rhs) else { return false };
    // It answers 0 for everybody who is there.
    !c.cmp.test(0.0, want) && gone.contains(&FormId(*who))
}

/// Whether one of the groups of `conditions` (joined by OR, all of which must hold) never does.
fn never_all(gone: &HashSet<FormId>, conditions: &[Condition]) -> bool {
    let mut group = true;
    for (i, c) in conditions.iter().enumerate() {
        group &= never(gone, c);
        if !c.or || i + 1 == conditions.len() {
            if group {
                return true;
            }
            group = true;
        }
    }
    false
}

/// Whether nobody can ever say the line: it asks for one of those `gone`.
pub fn unsayable(data: &GameData, gone: &HashSet<FormId>, line: &InfoDef) -> bool {
    let quest = line.quest.and_then(|q| data.quests.get(&q)).map(|q| q.conditions.as_slice()).unwrap_or_default();
    if never_all(gone, &line.conditions) || never_all(gone, quest) {
        return true;
    }
    let named = |c: &Condition| NAMES_SPEAKER.contains(&c.function) && matches!(c.run_on, RunOn::Subject);
    line.speaker.is_some_and(|s| gone.contains(&s)) && !line.conditions.iter().any(named) && !quest.iter().any(named)
}

/// Takes the topics no one can talk about off the top-level list. The topics and their lines
/// before and after (top-level only).
pub fn prune(data: &mut GameData, gone: &HashSet<FormId>) -> [usize; 4] {
    let count = |d: &GameData, list: &[FormId]| list.iter().map(|t| d.lines_tried(*t).len()).sum::<usize>();
    let (topics, lines) = (data.top_level.len(), count(data, &data.top_level));
    let keep: Vec<FormId> = data
        .top_level
        .iter()
        .copied()
        .filter(|t| data.lines_tried(*t).iter().any(|i| data.infos.get(i).is_some_and(|d| !unsayable(data, gone, d))))
        .collect();
    let left = count(data, &keep);
    data.top_level = keep;
    [topics, lines, data.top_level.len(), left]
}

/// Puts the big topics' lines in the order they are tried (`GameData::lines_tried`: the
/// quests' priority, then as stored), without those nobody can say. Kept where the engine
/// takes a topic's merged lines from (`GameData::shared_lines`), so that its own sort finds
/// them in order; the topics themselves stay as they are. The topics, their lines before and
/// after.
pub fn sort_lines(data: &mut GameData, gone: &HashSet<FormId>) -> [usize; 3] {
    let big: Vec<FormId> = data.topics.iter().filter(|(t, l)| l.len() >= BIG || data.shared_lines.get(t).is_some_and(|l| l.len() >= BIG)).map(|(t, _)| *t).collect();
    let mut n = [big.len(), 0, 0];
    for topic in big {
        let lines = data.lines_tried(topic);
        let kinds: Vec<Line> = lines
            .iter()
            .map(|i| {
                let def = data.infos.get(i);
                let has = |f: u16| def.is_some_and(|d| d.has(f));
                Line { random: has(info_flag::RANDOM), end: has(info_flag::RANDOM_END), said: def.is_none_or(|d| !unsayable(data, gone, d)) }
            })
            .collect();
        let kept: Vec<FormId> = keep(&kinds).into_iter().map(|k| lines[k]).collect();
        n[1] += lines.len();
        n[2] += kept.len();
        data.shared_lines.insert(topic, kept);
    }
    n
}

/// A line as [`keep`] sees it: Random, Random End, and whether anybody can say it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    random: bool,
    end: bool,
    said: bool,
}

/// Where the group of lines that begins at `at` ends (the engine's `group_end`): a plain line
/// alone, else the Random ones up to a plain one or through a Random End.
fn group_end(lines: &[Line], at: usize) -> usize {
    if !lines[at].random {
        return at + 1;
    }
    let mut end = at;
    while end < lines.len() && lines[end].random {
        end += 1;
        if lines[end - 1].end {
            break;
        }
    }
    end
}

/// Which `lines` stay: those somebody can say, and of the others the few that keep the Random
/// pools as they are (a pool's Random End, a plain line between two pools), so that each pick
/// is made among the same lines as before.
fn keep(lines: &[Line]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut between = None;
    let mut at = 0;
    while at < lines.len() {
        let end = group_end(lines, at);
        let mut group: Vec<usize> = (at..end).filter(|&k| lines[k].said).collect();
        if group.is_empty() {
            if !lines[at].random {
                between = Some(at);
            }
        } else {
            if lines[end - 1].end && group.last() != Some(&(end - 1)) {
                group.push(end - 1);
            }
            let runs_on = out.last().is_some_and(|&k| lines[k].random && !lines[k].end) && lines[at].random;
            out.extend(between.filter(|_| runs_on));
            out.extend(group);
            between = None;
        }
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pools of `lines`: for each group in turn the lines of it that can be said.
    fn pools(lines: &[Line], ids: &[usize]) -> Vec<Vec<usize>> {
        let (mut out, mut at) = (Vec::new(), 0);
        while at < lines.len() {
            let end = group_end(lines, at);
            let g: Vec<usize> = (at..end).filter(|&k| lines[k].said).map(|k| ids[k]).collect();
            if !g.is_empty() {
                out.push(g);
            }
            at = end;
        }
        out
    }

    #[test]
    fn every_pick_is_among_the_same_lines() {
        // Every list of six lines: plain or Random, ending a pool or not, said or not.
        let kinds: Vec<Line> = (0..6).map(|k| Line { random: k >= 2, end: k >= 4, said: k % 2 == 0 }).collect();
        for n in 0..6usize.pow(6) {
            let lines: Vec<Line> = (0..6).map(|d| kinds[n / 6usize.pow(d) % 6]).collect();
            let ids: Vec<usize> = (0..6).collect();
            let kept = keep(&lines);
            assert!(kept.windows(2).all(|w| w[0] < w[1]), "{lines:?}: {kept:?}");
            let after: Vec<Line> = kept.iter().map(|&k| lines[k]).collect();
            assert_eq!(pools(&after, &kept), pools(&lines, &ids), "{lines:?}: {kept:?}");
        }
    }

    #[test]
    fn those_nobody_says_go() {
        let plain = |said| Line { random: false, end: false, said };
        assert_eq!(keep(&[plain(false), plain(true), plain(false), plain(false), plain(true)]), [1, 4]);
    }
}
