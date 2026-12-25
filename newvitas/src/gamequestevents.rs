//! The order in which Vita input and cell arrivals are handed to mission scripts.

use fnv_game::{game::menus, Game};
use fnv_sim::FormId;

pub struct MenuAnswer {
    menu: u16,
    front: Option<FormId>,
}

impl MenuAnswer {
    /// Expose the button while its menu is still visible to `MenuMode` and close it
    /// only after the rules tick, as NVForever's play loop does.
    pub fn queue(game: &mut Game, menu: u16, button: usize) -> Result<Self, String> {
        if game.menu != Some(menu) {
            return Err(format!("menu {menu} is no longer open"));
        }
        let front = (menu == menus::MESSAGE).then(|| game.boxes.first().copied()).flatten();
        if let Some(message) = game.message_box.as_mut().filter(|m| Some(m.message) == front && m.waiting()) {
            if button >= message.buttons.max(1) {
                return Err(format!("button {button} is outside the message box"));
            }
            message.can_press(button as i32)?;
            message.pressed = Some(button as i32);
        }
        Ok(Self { menu, front })
    }

    fn finish(self, game: &mut Game) {
        if game.menu == Some(self.menu) && (self.menu != menus::MESSAGE || game.boxes.first().copied() == self.front) {
            game.close_menu();
        }
    }
}

pub fn frame(game: &mut Game, tick: bool, loading: bool, answer: &mut Option<MenuAnswer>) {
    if tick || answer.is_some() {
        if tick && !loading && !game.in_menu() {
            spread_quests(game);
        }
        crate::parked::before_tick(game);
        game.loading = loading;
        game.tick();
        game.loading = false;
        if let Some(answer) = answer.take() {
            answer.finish(game);
        }
        // One of these a frame: each goes over a topic's lines.
        if !crate::gametapes::radio_choose(game) {
            crate::gamebarks::say_one(game);
        }
    }
}

/// The tick's length (`GameConfig::frame_seconds`).
const TICK: f64 = crate::gameclock::TICK;
/// Quests with a delay under a second that start on one tick, at most; more where there are
/// so many that this would not do ([`room`]).
const TOGETHER: usize = 4;
/// Ticks between looks at which quests those are.
const LOOK_AGAIN: u32 = 45;

/// Moves the quests due on one tick apart. `due`: for each, the ticks its delay is; back, by
/// how many ticks each has to wait (the first stay). One that runs on every tick or every
/// other cannot be moved and takes its place from the rest.
///
/// NVForever runs every quest whose delay is under a second the moment it is due, and those
/// of one delay started together (a save read, a new game), so they were due together ever
/// after: 25 to 31 on one tick, 40 to 86 ms, and 8 on the next (device log 2026-12-25). Each
/// runs as often as before, and its script is told the time since its last run by the clock.
fn apart(due: &[u32], most: usize) -> Vec<u32> {
    let still = due.iter().filter(|d| **d < 3).count();
    let room = most.saturating_sub(still).max(1);
    let mut n = 0;
    due.iter()
        .map(|&d| {
            if d < 3 {
                return 0;
            }
            let wait = (n / room) as u32;
            n += 1;
            wait.min(d - 1)
        })
        .collect()
}

/// How many may start on one tick, for quests of these delays (ticks): well over what is due
/// on a tick on average, so that none is put off again and again.
fn room(delays: impl Iterator<Item = u32>) -> usize {
    let (mut every, mut share) = (0usize, 0.0);
    for d in delays {
        match d < 3 {
            true => every += 1,
            false => share += 1.0 / d as f64,
        }
    }
    (every + (share * 1.6).ceil() as usize + 1).max(TOGETHER)
}

fn ticks_of(delay: f64) -> u32 {
    (delay / TICK - 1e-6).ceil().max(1.0) as u32
}

struct Quick {
    quest: FormId,
    delay: f64,
    /// Ticks it was made to wait since it last ran: those that waited longest go first.
    waited: u32,
}

/// The running quests whose scripts have a delay under a second, how many may start on one
/// tick, and the ticks until they are looked for again.
static QUICK: std::sync::Mutex<(Vec<Quick>, usize, u32)> = std::sync::Mutex::new((Vec::new(), TOGETHER, 0));

fn spread_quests(game: &mut Game) {
    let Ok(mut quick) = QUICK.lock() else { return };
    let (list, most, again) = &mut *quick;
    if *again == 0 {
        let data = game.data;
        let was = std::mem::take(list);
        *list = game
            .quests
            .iter()
            .filter(|(_, s)| s.running)
            .filter_map(|(q, s)| {
                let def = data.quests.get(q)?;
                def.script.filter(|s| data.scripts.contains_key(s))?;
                let delay = fnv_game::quest::effective_delay(s.delay, Some(def));
                (delay < 1.0).then(|| Quick { quest: *q, delay, waited: was.iter().find(|w| w.quest == *q).map_or(0, |w| w.waited) })
            })
            .collect();
        *most = room(list.iter().map(|q| ticks_of(q.delay)));
        *again = LOOK_AGAIN;
    }
    *again -= 1;
    let mut due: Vec<usize> = (0..list.len()).filter(|&k| game.quests.get(&list[k].quest).is_some_and(|s| s.running && s.since_run + TICK + 1e-9 >= list[k].delay)).collect();
    due.sort_by_key(|&k| std::cmp::Reverse(list[k].waited));
    let ticks: Vec<u32> = due.iter().map(|&k| ticks_of(list[k].delay)).collect();
    let waits = if due.len() > *most { apart(&ticks, *most) } else { vec![0; due.len()] };
    for (k, wait) in due.into_iter().zip(waits) {
        if wait == 0 {
            list[k].waited = 0;
        } else if let Some(s) = game.quests.get_mut(&list[k].quest) {
            list[k].waited += wait;
            s.since_run = (s.since_run - wait as f64 * TICK).max(0.0);
        }
    }
}

pub fn take_exit_game(game: &mut Game) -> bool {
    std::mem::take(&mut game.ui.exit_game) != 0
}

/// OnLoad runs synchronously. A script must see the new player pose and its own
/// changes to it must survive the return to the engine.
pub fn player_pose(game: &mut Game, pos: [f32; 3], heading: f32, cell: Option<FormId>, entered: bool) {
    if let Ok(player) = game.world.get(FormId::PLAYER_REF) {
        player.pos = pos;
        player.rot = [0.0, 0.0, heading];
        player.cell = cell;
    }
    if entered {
        crate::parked::give_back(game);
        game.player_entered(cell);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Quests as the engine counts them, by delay; back, how many run on each tick and when
    /// each runs.
    fn run(delays: &[f64], ticks: usize, spread: bool) -> (Vec<usize>, Vec<Vec<usize>>) {
        let mut since = vec![0.0f64; delays.len()];
        let mut waited = vec![0u32; delays.len()];
        let most = room(delays.iter().map(|d| ticks_of(*d)));
        let mut at = vec![Vec::new(); delays.len()];
        let mut each = Vec::new();
        for t in 0..ticks {
            if spread {
                let mut due: Vec<usize> = (0..delays.len()).filter(|&k| since[k] + TICK + 1e-9 >= delays[k]).collect();
                due.sort_by_key(|&k| std::cmp::Reverse(waited[k]));
                let d: Vec<u32> = due.iter().map(|&k| ticks_of(delays[k])).collect();
                let waits = if due.len() > most { apart(&d, most) } else { vec![0; due.len()] };
                for (k, w) in due.into_iter().zip(waits) {
                    waited[k] = if w == 0 { 0 } else { waited[k] + w };
                    since[k] = (since[k] - w as f64 * TICK).max(0.0);
                }
            }
            let mut n = 0;
            for k in 0..delays.len() {
                since[k] += TICK;
                if since[k] + 1e-9 >= delays[k] {
                    since[k] = 0.0;
                    at[k].push(t);
                    n += 1;
                }
            }
            each.push(n);
        }
        (each, at)
    }

    fn check(delays: &[f64], late: usize) -> usize {
        let (before, after) = (run(delays, 1800, false), run(delays, 1800, true));
        for (k, (b, a)) in before.1.iter().zip(&after.1).enumerate() {
            // Never two runs closer than the delay, none put off for long, and as many of
            // them within three in a hundred.
            let gap = |v: &Vec<usize>| -> Vec<usize> { v.windows(2).map(|w| w[1] - w[0]).collect() };
            let least = gap(b).into_iter().min().unwrap();
            let gaps = gap(a);
            assert!(gaps.iter().all(|g| *g >= least && *g <= least + late), "quest {k}, delay {least}: {:?}", gaps.iter().max());
            assert!(a.len() + 2 + b.len() * 3 / 100 >= b.len(), "quest {k}: {} of {}", a.len(), b.len());
        }
        *after.0[90..].iter().max().unwrap()
    }

    #[test]
    fn quests_of_one_delay_run_apart_and_as_often() {
        let mut q: Vec<f64> = (0..25).map(|k| if k % 5 == 0 { 0.25 } else { 0.5 }).collect();
        q.push(0.01);
        assert_eq!(*run(&q, 600, false).0.iter().max().unwrap(), 26);
        assert!(check(&q, 7) <= 6);
    }

    #[test]
    fn however_many_there_are_none_is_left_waiting() {
        // More than four a tick can take: 60 at a quarter of a second, 7.5 a tick.
        assert!(check(&[0.25; 60], 7) <= 13);
        // Many of odd delays, and some that run on every tick.
        let odd: Vec<f64> = (0..80).map(|k| [0.1, 0.2, 0.3, 0.45, 0.7, 0.9, 0.0333, 0.5][k % 8]).collect();
        check(&odd, 9);
    }

    #[test]
    fn one_that_runs_every_tick_stays_where_it_is() {
        assert_eq!(apart(&[1, 1, 15, 15, 15, 15, 15], 4), [0, 0, 0, 0, 1, 1, 2]);
        // Not past its own next turn.
        assert_eq!(apart(&[4; 24], 4).into_iter().max(), Some(3));
        assert!(apart(&[], 4).is_empty());
        assert_eq!(room([15u32; 20].into_iter()), TOGETHER);
        assert_eq!(room([1u32, 1, 1, 1, 1].into_iter()), 6);
    }
}
