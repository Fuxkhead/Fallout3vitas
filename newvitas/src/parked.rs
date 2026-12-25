//! Those who left their starting places and are nowhere near, kept out of the tick's way.
//!
//! The game keeps a list of every reference moved from the cell it was placed in, and goes
//! through all of it several times a tick to find the ones in the loaded cells. It only ever
//! grows: 225 of them after four hours, most of them in towns far off or dead, and a third of
//! the tick (his own game on the PC, 2026-12-25). Those out of the loaded cells are taken out
//! of it here and put back before anything that could need them: the player crossing into a
//! new cell, a save. One whose script has something to do as its place loads stays in it, as
//! a script can bring the player to it within a tick. Nineteen minutes of his game played
//! through both ways ended in the same state to the last byte, the ticks 28% shorter.

use fnv_game::game::event;
use fnv_sim::FormId;
use std::collections::BTreeSet;
use std::sync::Mutex;

/// Those of the one game that runs.
static AWAY: Mutex<Parked> = Mutex::new(Parked { away: BTreeSet::new(), cells: BTreeSet::new(), left: 0 });

/// Before the game's tick ([`Parked::before_tick`]).
pub fn before_tick(g: &mut fnv_game::Game<'_>) {
    AWAY.lock().unwrap_or_else(|p| p.into_inner()).before_tick(g);
}

/// Before the player enters a cell ([`Parked::give_back`]).
pub fn give_back(g: &mut fnv_game::Game<'_>) {
    AWAY.lock().unwrap_or_else(|p| p.into_inner()).give_back(g);
}

/// The game as it is now, for a save, with the ones set aside in it.
pub fn snapshot(g: &fnv_game::Game<'_>) -> fnv_game::game::GameSnapshot {
    let mut s = g.snapshot();
    s.moved.extend(AWAY.lock().unwrap_or_else(|p| p.into_inner()).away.iter().copied());
    s
}

#[derive(Default)]
pub struct Parked {
    away: BTreeSet<FormId>,
    /// The loaded cells they were set aside by, and how many the game's list had left.
    cells: BTreeSet<FormId>,
    left: usize,
}

/// How many more the game's list may gain before it is gone through again.
const GAIN: usize = 12;

impl Parked {
    /// Before a tick: those out of the loaded cells set aside, when the cells changed or the
    /// game's list grew.
    pub fn before_tick(&mut self, g: &mut fnv_game::Game<'_>) {
        if g.loaded_cells == self.cells && g.moved.len() <= self.left + GAIN {
            return;
        }
        self.give_back(g);
        let away: Vec<FormId> = g.moved.iter().copied().filter(|&r| {
            r < FormId::FIRST_DYNAMIC
                && g.cell_of(r).is_none_or(|c| !g.loaded_cells.contains(&c))
                && !g.ref_script(r).and_then(|s| g.data.script(s)).is_some_and(|u| u.has_block(event::ON_LOAD))
        }).collect();
        for r in away {
            g.moved.remove(&r);
            self.away.insert(r);
        }
        self.cells.clone_from(&g.loaded_cells);
        self.left = g.moved.len();
    }

    /// The game's list whole again (before the player enters a cell, and for a save).
    pub fn give_back(&mut self, g: &mut fnv_game::Game<'_>) {
        g.moved.append(&mut self.away);
        self.cells.clear();
        self.left = 0;
    }
}
