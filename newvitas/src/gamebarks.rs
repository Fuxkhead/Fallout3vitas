//! What people and creatures call out as they notice, fight and lose somebody (the Detection
//! topics), said beside the drawing instead of on the main thread.
//!
//! The engine says such a line at the very moment a state changes, in `settle_awareness`:
//! each goes over every line its topic has with their conditions, about 10 ms on the Vita, on
//! the main thread in the middle of the fight step (12 to 27 ms often, 116 ms when eleven ants
//! noticed the player at once: device log 2026-12-24), most of it for creatures that have no
//! line to say. Here the states settle first, silently; who has something to call out waits in
//! line, and the game's tick, which runs beside the drawing, says one a frame. Nothing else of
//! it changes: the engine's own rules (the group's cooldown, one who talks already, a menu)
//! are asked when it is said.

use fnv_game::Game;
use fnv_sim::FormId;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// A line to call out: who, about whom, which topic and since when (game seconds).
type Held = (FormId, Option<FormId>, &'static str, f64);

#[derive(Default)]
struct Barks {
    held: VecDeque<Held>,
    /// Kinds (a base form and a topic) that found no line to say, and until when that is
    /// taken as known.
    mute: HashMap<(FormId, &'static str), f64>,
}

static BARKS: Mutex<Option<Barks>> = Mutex::new(None);

/// A line not said by then is no longer to the point.
const STALE: f64 = 2.5;
/// How long a kind that found no line is not asked again.
const MUTE: f64 = 60.0;
/// Any menu's code will do: the engine says nothing while one is open.
const HOLD: u16 = 1;

/// `Game::settle_awareness` with its lines kept for [`say_one`].
pub fn settle(g: &mut Game) {
    // A menu or a conversation: the engine would say nothing, nor is anything kept.
    if g.menu.is_some() || g.dialogue.is_some() {
        g.settle_awareness();
        return;
    }
    let now = g.time;
    let seen = g.awareness.changes.len();
    let idle: Vec<FormId> = g.awareness.actors.iter().filter(|(_, a)| a.state.idle_topic().is_some() && a.next_idle_bark.is_some_and(|due| now >= due)).map(|(id, _)| *id).collect();
    g.menu = Some(HOLD);
    g.settle_awareness();
    g.menu = None;
    let changed: Vec<Held> = g.awareness.changes.iter().skip(seen).filter_map(|c| Some((c.actor, c.about, c.from.topic_to(c.to)?, now))).collect();
    let idle = idle.into_iter().filter(|id| !g.awareness.changes.iter().skip(seen).any(|c| c.actor == *id)).filter_map(|id| {
        let a = g.awareness.actors.get(&id)?;
        Some((id, a.search_alarm().map(|x| x.owner).or(a.combat_target().map(|x| x.0)), a.state.idle_topic()?, now))
    });
    let mut lock = BARKS.lock().unwrap_or_else(|p| p.into_inner());
    let b = lock.get_or_insert_with(Barks::default);
    b.held.extend(changed.into_iter().chain(idle));
}

/// Says the first of the lines waiting that can be said (at most one search through a
/// topic's lines).
pub fn say_one(g: &mut Game) {
    let mut lock = BARKS.lock().unwrap_or_else(|p| p.into_inner());
    let Some(b) = lock.as_mut() else { return };
    let now = g.time;
    while let Some((who, about, topic, at)) = b.held.pop_front() {
        // Too late, or of a game loaded since.
        if !(0.0..STALE).contains(&(now - at)) || !g.present(who) || g.is_dead(who) {
            continue;
        }
        let kind = (g.world.get(who).map(|r| r.base).unwrap_or(who), topic);
        if b.mute.get(&kind).is_some_and(|until| now < *until && *until - now <= MUTE) {
            continue;
        }
        g.awareness.barks.clear();
        g.detection_bark(who, about, topic);
        // Nothing noted: held back by the cooldown, a menu or its own talking, which costs
        // nothing; the next may speak.
        let Some((_, _, line)) = g.awareness.barks.pop() else { continue };
        if line.is_none() {
            if b.mute.len() > 256 {
                b.mute.retain(|_, until| now < *until);
            }
            b.mute.insert(kind, now + MUTE);
        }
        return;
    }
}
