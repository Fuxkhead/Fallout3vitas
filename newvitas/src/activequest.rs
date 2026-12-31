//! The active quest: the one whose targets the compass and the maps mark, picked as the
//! original picks it, and the order the quests came in (the Pip-Boy lists the newest first).
//!
//! - The player's pick in the Pip-Boy stays, whatever other quests begin.
//! - A stage that completes a quest and names a Next Quest makes that one active, as the
//!   scripts' ForceActiveQuest does [documented: GECK wiki Quest Stages Tab; NVForever
//!   `Game::set_stage`, `UiRequests::active_quest`].
//! - With no quest active, the next one that shows an objective, or has one done, becomes
//!   it [documented: Stewie's Tweaks, what `bDontSetQuestWhenObjectivesAdded` and
//!   `bDontSetQuestWhenCompletingObjectives` stop the original from doing].
//! - One that is over is active no more; until another is, nothing is marked.
//!
//! (The port took the first running quest by its name: with two or three on the go the
//! arrow led to whichever came first in the alphabet, 2026-12-28.)

use fnv_game::{trace::EventKind, Game};
use fnv_sim::FormId;

#[derive(Default)]
pub struct Active {
    now: Option<FormId>,
    /// Quests an objective of which was shown or done since the last look, in that order.
    news: Vec<FormId>,
    /// `UiRequests::active_quest_count` when last looked at.
    forced: u64,
    /// The quests as they came onto the Pip-Boy's list, the oldest first.
    order: Vec<u32>,
    /// What the save had is taken over ([`Active::begin`]).
    begun: bool,
    /// The active one has been on the Pip-Boy's list (a Next Quest may show its first
    /// objective only later: it waits).
    listed: bool,
}

/// Whether the Pip-Boy lists `q` as one to do: running, named, an objective shown.
fn open(g: &Game, q: FormId) -> bool {
    g.quests.get(&q).is_some_and(|s| s.running && !s.completed && !s.failed && s.objectives.values().any(|o| o.displayed)) && name(g, q).is_some()
}

fn over(g: &Game, q: FormId) -> bool {
    g.quests.get(&q).is_some_and(|s| s.completed || s.failed)
}

/// Whether an objective of it is still to do.
fn to_do(g: &Game, q: FormId) -> bool {
    g.quests.get(&q).is_some_and(|s| s.objectives.values().any(|o| o.displayed && !o.completed))
}

pub fn name(g: &Game, q: FormId) -> Option<String> {
    g.data.quests.get(&q)?.name.clone().filter(|n| !n.trim().is_empty())
}

/// The quest of this name: one still open before one that is over.
pub fn named(g: &Game, wanted: &str) -> Option<FormId> {
    let mut all: Vec<FormId> = g.quests.keys().copied().filter(|&q| name(g, q).is_some_and(|n| n == wanted)).collect();
    all.sort_by_key(|&q| (!open(g, q), !to_do(g, q), q));
    all.first().copied()
}

impl Active {
    /// The quest marked now.
    pub fn now(&self) -> Option<FormId> {
        self.now
    }

    /// The quests as they came, for the save.
    pub fn order(&self) -> &[u32] {
        &self.order
    }

    /// How new `q` is: larger for one that came later.
    pub fn newness(&self, q: FormId) -> usize {
        self.order.iter().position(|&o| o == q.0).map_or(0, |i| i + 1)
    }

    /// An event of the game's.
    pub fn hear(&mut self, e: &EventKind) {
        match e {
            EventKind::ObjectiveDisplayed { quest, on: true, .. } => {
                self.news.push(*quest);
                if !self.order.contains(&quest.0) {
                    self.order.push(quest.0);
                }
            }
            EventKind::ObjectiveCompleted { quest, on: true, silent: false, .. } => self.news.push(*quest),
            _ => {}
        }
    }

    /// Takes over what the save had: the active quest's name and the quests' order. A save
    /// without an active quest (one from before this) takes the main story's, else the
    /// newest. True the first time.
    pub fn begin(&mut self, g: &mut Game, wish: Option<&str>, order: &[u32]) -> bool {
        if self.begun {
            return false;
        }
        self.begun = true;
        let late = std::mem::take(&mut self.order);
        self.order = order.to_vec();
        // Those the save says nothing of, seen together, by their numbers.
        let mut others: Vec<u32> = g.quests.iter().filter(|(_, s)| s.objectives.values().any(|o| o.displayed)).map(|(q, _)| q.0).filter(|q| !order.contains(q) && !late.contains(q)).collect();
        others.sort_unstable();
        self.order.extend(others);
        for q in late {
            if !self.order.contains(&q) {
                self.order.push(q);
            }
        }
        let story = |q: FormId| g.data.quests.get(&q).and_then(|d| d.edid.clone()).filter(|e| e.to_ascii_uppercase().starts_with("MQ")).unwrap_or_default();
        self.now = wish.and_then(|w| named(g, w)).filter(|&q| !over(g, q)).or_else(|| {
            let all = g.quests.keys().copied().filter(|&q| open(g, q) && to_do(g, q));
            all.max_by_key(|&q| (story(q), self.newness(q)))
        });
        self.follow(g);
        true
    }

    /// The player picked `q` in the Pip-Boy.
    pub fn choose(&mut self, g: &mut Game, q: FormId) {
        if open(g, q) {
            self.now = Some(q);
            g.ui.active_quest = self.now;
            g.refresh_current_objective();
        }
    }

    /// After a frame of the game's: what became of the active quest. The new one, when it
    /// is another than before.
    pub fn follow(&mut self, g: &mut Game) -> Option<Option<FormId>> {
        if !self.begun {
            return None;
        }
        let was = self.now;
        if g.ui.active_quest_count != self.forced {
            self.forced = g.ui.active_quest_count;
            self.now = g.ui.active_quest;
        }
        self.listed = match self.now {
            Some(q) => open(g, q) || (self.listed && self.now == was),
            None => false,
        };
        if self.now.is_some_and(|q| over(g, q) || (self.listed && !open(g, q))) {
            self.now = None;
        }
        let news = std::mem::take(&mut self.news);
        if !self.now.is_some_and(|q| open(g, q)) {
            self.now = news.into_iter().find(|&q| open(g, q)).or(self.now);
        }
        if self.now != g.ui.active_quest {
            g.ui.active_quest = self.now;
            g.refresh_current_objective();
        }
        (self.now != was).then_some(self.now)
    }
}
