//! NVForever's tick on a core of its own, run while the main thread draws the world.
//!
//! The game's tick (quest and reference scripts, AI packages, effects) took 6 to 10 ms of
//! core 0's 33 ms a frame, with cores 1 to 3 mostly idle (device logs 2026-12-13). Drawing
//! the world never reads the game, so the two can run at once: the frame's systems read
//! and change the game, then the drawing starts and the tick runs beside it on this
//! thread, and the main thread waits for it before the game is touched again. The game
//! sees the same order as before (the frame's systems, a tick, the next frame's systems);
//! only the drawing moved beside it.
//!
//! One thread for the app's life (pinned to [`TICK_CORE`]), so the engine's per-thread
//! caches stay warm. The engine's deep script runs still move to a thread of their own
//! when this one's stack runs short (`Game::nested`), as on the main thread.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

/// How long the main thread waited for the last tick after its drawing, microseconds.
pub static WAITED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The core the tick runs on (a worker's: it shares the core with that rayon worker, which
/// is mostly idle while the world draws, but for the cells that come in).
const TICK_CORE: usize = 1;

/// The tick's priority, before that worker's (160, what a thread gets that asks for none) and
/// after the sound's (64 and 72). At the worker's own a tick took its turns with a cell being
/// read, 200 to 511 ms with the main thread waiting for it (device log 2026-12-24).
const PRIORITY: i32 = 96;

/// The tick thread's stack: the main thread's (the NPC AI's step, which ran there, runs
/// here too since 2026-12-15).
const TICK_STACK: usize = crate::config::MAIN_STACK_SIZE as usize;

/// The game and its menu answer for one tick, lent while the main thread waits.
struct Job {
    game: *mut fnv_game::Game<'static>,
    answer: *mut Option<crate::gamequestevents::MenuAnswer>,
    tick: bool,
    hold: bool,
    /// The NPC AI's step after the tick (its AI and the seconds to step), when one is due.
    ai: Option<(*mut crate::gameai::GameAi, f32)>,
}

/// What the AI step beside the drawing gave: its time (ms) and its lines for the log.
pub type AiDone = Option<(f32, Vec<String>)>;

/// Runs the NPC AI's step (none in a conversation: the one spoken to stands still).
fn ai_step(game: &mut fnv_game::Game<'static>, ai: Option<(*mut crate::gameai::GameAi, f32)>) -> AiDone {
    let (gai, dt) = ai?;
    if game.dialogue.is_some() {
        return None;
    }
    let t = crate::now_us();
    // SAFETY: see `Job` (the AI is lent with the game, by the same rule).
    let lines = unsafe { &mut *gai }.step(game, dt);
    Some(((crate::now_us() - t) as f32 / 1000.0, lines))
}

// SAFETY: the pointers come from `&mut` borrows held by `beside` until the tick thread's
// answer arrives (or `Wait` below waits for it while unwinding), so the game is used by
// that thread alone meanwhile; the channel orders the two threads' accesses, as the
// engine's own `Lent` does for its nested runs.
unsafe impl Send for Job {}

struct Ticker {
    jobs: Mutex<Sender<Job>>,
    done: Mutex<Receiver<(f32, AiDone)>>,
}

static TICKER: OnceLock<Option<Ticker>> = OnceLock::new();

fn ticker() -> Option<&'static Ticker> {
    TICKER
        .get_or_init(|| {
            let (jobs, jobs_rx) = channel::<Job>();
            let (done_tx, done) = channel::<(f32, AiDone)>();
            let spawned = std::thread::Builder::new().name("nv_tick".into()).stack_size(TICK_STACK).spawn(move || {
                let pinned = crate::cpu::pin_current_thread(TICK_CORE);
                crate::cpu::is_frame_thread(1);
                unsafe {
                    crate::sys::sceKernelChangeThreadPriority(0, PRIORITY);
                }
                crate::info!("Game tick: on a thread of its own (core {TICK_CORE}{}), beside the world's drawing", if pinned { "" } else { ", not pinned" });
                while let Ok(job) = jobs_rx.recv() {
                    let t = crate::now_us();
                    // SAFETY: see `Job`.
                    let (game, answer) = unsafe { (&mut *job.game, &mut *job.answer) };
                    crate::gamequestevents::frame(game, job.tick, job.hold, answer);
                    let ms = (crate::now_us() - t) as f32 / 1000.0;
                    let ai = ai_step(game, job.ai);
                    if done_tx.send((ms, ai)).is_err() {
                        break;
                    }
                }
            });
            match spawned {
                Ok(_) => Some(Ticker { jobs: Mutex::new(jobs), done: Mutex::new(done) }),
                Err(e) => {
                    crate::warn!("Game tick: no thread of its own ({e}); it runs on the main thread");
                    None
                }
            }
        })
        .as_ref()
}

/// Waits for the tick thread's answer when dropped: the game is not given back (even
/// while unwinding from a panic in the drawing) before the tick is over.
struct Wait<'t>(&'t Ticker, Option<(f32, AiDone)>, bool);

impl Wait<'_> {
    fn finish(&mut self) {
        if !self.2 {
            self.2 = true;
            self.1 = self.0.done.lock().unwrap_or_else(|p| p.into_inner()).recv().ok();
        }
    }
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Runs `draw` here while the tick `job` (from [`crate::gamelayer::GameLayer::frame`]'s
/// arguments: run the scripts, the world held for loading) runs on the tick thread, and
/// after it the NPC AI's step `ai` (`crate::gameai::GameAi::step`, its seconds); then the
/// game's HUD notices and achievements as `frame` gives them. Back: what `draw` gave, the
/// tick's time (ms) when it ran beside it, and the AI step's time and lines. With no tick
/// thread, or no game running, the tick and the step run here after the drawing.
///
/// `ai` points at an AI nothing else uses until this returns (the world's, which the
/// drawing does not touch).
pub fn beside<R>(game: &mut crate::gamelayer::GameLayer, job: Option<(bool, bool)>, ai: Option<(*mut crate::gameai::GameAi, f32)>, draw: impl FnOnce() -> R) -> (R, Option<f32>, AiDone) {
    let here = |game: &mut crate::gamelayer::GameLayer| game.game_mut().and_then(|g| ai_step(g, ai));
    let Some((tick, hold)) = job else {
        WAITED.store(0, std::sync::atomic::Ordering::Relaxed);
        let r = draw();
        return (r, None, here(game));
    };
    let lent = match (ticker(), game.tick_parts()) {
        (Some(t), Some((g, answer))) => {
            let job = Job { game: g as *mut _, answer: answer as *mut _, tick, hold, ai };
            t.jobs.lock().unwrap_or_else(|p| p.into_inner()).send(job).is_ok().then_some(t)
        }
        _ => None,
    };
    let Some(t) = lent else {
        let r = draw();
        game.frame(tick, hold);
        return (r, None, here(game));
    };
    let mut wait = Wait(t, None, false);
    let r = draw();
    let drawn = crate::now_us();
    wait.finish();
    WAITED.store((crate::now_us() - drawn) as u32, std::sync::atomic::Ordering::Relaxed);
    let done = wait.1.take();
    drop(wait);
    match done {
        Some((ms, ai)) => {
            game.after_tick();
            (r, Some(ms), ai)
        }
        // The thread is gone (a panic in the tick): the game as it was left.
        None => (r, None, None),
    }
}
