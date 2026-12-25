//! What stands behind walls, looked for beside the main thread (`nvv_render::occlusion`):
//! one thread draws the walls chosen into a small depth picture and tests the loaded cells'
//! lumps against it; another, now and then, chooses the walls.
//!
//! The frame never waits for either and does no work for them but take their answers. An
//! answer comes some frames after it was asked for, so it is asked for where the eye will be
//! by then, and made to hold for one up to [`DRIFT`] units from there that has turned since. (Build 1224w asked for the very frame's own answer: at 12 to 30 ms a look it
//! was late in every frame of a walk, hid 0%, held each frame 2 to 9 ms waiting, and put the
//! chosen walls together on the main thread, 25 to 50 ms five times a second. Device log
//! 2026-12-24.)
//!
//! And only where the GPU is what holds the frames back: elsewhere leaving triangles out
//! gains nothing and the looks take the other cores' time from the game.

use crate::cpu;
use glam::{Mat4, Vec3};
use nvv_render::cooked::HiddenSet;
use nvv_render::occlusion::{steady, CellShade, Picture, CHOSEN, H, W};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

type Cells = Vec<((i32, i32), Arc<CellShade>)>;
type Walls = Vec<[Vec3; 3]>;

struct Look {
    wide: Mat4,
    eye: Vec3,
    place: u32,
    walls: Arc<Walls>,
    cells: Cells,
}

struct Seen {
    wide: Mat4,
    eye: Vec3,
    place: u32,
    set: HiddenSet,
    ms: f32,
}

struct Choice {
    viewproj: Mat4,
    eye: Vec3,
    place: u32,
    reach: f32,
    cells: Cells,
}

/// Triangles in view under which nothing is looked for: the GPU has room to draw them.
const LEAST_TRIANGLES: usize = 140_000;
/// How far the eye may be from where an answer was asked for.
pub const DRIFT: f32 = 20.0;
/// How far ahead it is asked for: seconds, about from asking to using it, and units at most.
const AHEAD: f32 = 0.08;
const AHEAD_MOST: f32 = 48.0;
/// The look's picture is this much wider than the view, so that what comes in at its edge as
/// the eye turns was in the picture already.
const WIDER: f32 = 0.8;
/// A new look is worth it when the eye has moved or turned this much since the last (units;
/// the cosine of the angle), and new walls when it has moved or turned this much more.
const LOOK_MOVED: f32 = 6.0;
const LOOK_TURNED: f32 = 0.9998;
const CHOOSE_MOVED: f32 = 96.0;
const CHOOSE_TURNED: f32 = 0.98;
/// Seconds between two choices of the walls at least, and how many choices count together.
const CHOOSE_EVERY: f32 = 0.5;
const CHOICES: usize = 4;
/// Microseconds the last frame waited in the buffer swap (the GPU not done with the frame
/// before, or the display).
pub static SWAP_WAIT_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the GPU is what makes the frames late, told from each frame's length and its wait
/// for the GPU: the work of the main thread alone would have been in time.
#[derive(Default)]
struct Behind {
    share: f32,
    /// The triangles in view (hidden ones too) when it was: as long as there are about as
    /// many, it would be again.
    at: usize,
    since: f32,
}

impl Behind {
    fn frame(&mut self, ms: f32, waited_ms: f32, in_view: usize, dt: f32) -> bool {
        let late = ms > 35.0 && waited_ms > 4.0 && ms - waited_ms < 33.0;
        self.share += ((late as u32 as f32) - self.share) * 0.06;
        self.since += dt;
        if self.share > 0.25 && in_view > LEAST_TRIANGLES {
            self.at = if self.at == 0 { in_view } else { self.at.min(in_view) };
            self.since = 0.0;
        }
        // Well under what it was behind with, for a while: over.
        if self.at > 0 && in_view as f32 > self.at as f32 * 0.8 {
            self.since = self.since.min(2.0);
        } else if self.since > 4.0 {
            self.at = 0;
        }
        self.at > 0
    }
}

pub struct Hide {
    look: Sender<Look>,
    seen: Receiver<Seen>,
    choose: Sender<Choice>,
    chosen: Receiver<(u32, Arc<Walls>, f32)>,
    looking: bool,
    looked: Option<(Vec3, Vec3)>,
    last: Option<(Mat4, Vec3, HiddenSet)>,
    choosing: bool,
    chose: Option<(Vec3, Vec3)>,
    since_choice: f32,
    skew: u32,
    walls: Arc<Walls>,
    new_walls: bool,
    /// Counts the places: an answer of another is dropped.
    place: u32,
    /// Triangles in view last frame, hidden ones too.
    in_view: usize,
    behind: Behind,
    on: bool,
    eye: Vec3,
    /// The eye's way over the last frames (units a second).
    speed: Vec3,
    /// The frame's view, inverted.
    inv: Mat4,
    pub count: Count,
}

/// For the log, since the last report.
#[derive(Default, Clone, Copy)]
pub struct Count {
    pub frames: u32,
    pub used: u32,
    pub looks: u32,
    pub look_ms: f32,
    pub choices: u32,
    pub choose_ms: f32,
    pub in_view: usize,
    pub hidden: usize,
}

fn thread(name: &str, core: usize, run: impl FnOnce() + Send + 'static) -> bool {
    // At the workers' own priority: under it, a worker that went on for long could hold off
    // one of these with the allocator's lock in its hand, and with it every other thread.
    let spawned = std::thread::Builder::new().name(name.into()).stack_size(256 * 1024).spawn(move || {
        cpu::pin_current_thread(core);
        run();
    });
    if let Err(e) = &spawned {
        crate::warn!("Behind walls: no thread for it ({e}); everything is drawn");
    }
    spawned.is_ok()
}

impl Hide {
    /// None when the threads cannot be made: everything is drawn.
    pub fn new(core3: bool) -> Option<Hide> {
        let (look, looks) = channel::<Look>();
        let (seen_tx, seen) = channel();
        let (choose, choices) = channel::<Choice>();
        let (chosen_tx, chosen) = channel();
        let ok = thread("nv_hide", 2, move || {
            let mut p = Picture::new(W, H);
            while let Ok(l) = looks.recv() {
                let t = crate::now_us();
                let hidden = p.look(&l.wide, &l.walls, l.cells.iter().map(|c| &*c.1), DRIFT);
                let set = HiddenSet::new(l.cells.into_iter().zip(hidden).map(|((g, s), h)| (g, s, h)));
                if seen_tx.send(Seen { wide: l.wide, eye: l.eye, place: l.place, set, ms: (crate::now_us() - t) as f32 / 1000.0 }).is_err() {
                    break;
                }
            }
        }) && thread("nv_walls", if core3 { 3 } else { 1 }, move || {
            let mut p = Picture::new(W, H);
            let mut kept: VecDeque<Walls> = VecDeque::new();
            let mut place = 0;
            while let Ok(c) = choices.recv() {
                let t = crate::now_us();
                if c.place != place {
                    place = c.place;
                    kept.clear();
                }
                kept.push_front(p.choose(&c.viewproj, c.eye, c.reach, c.cells.iter().map(|c| &*c.1), CHOSEN));
                kept.truncate(CHOICES);
                let walls = Arc::new(joined(&kept));
                drop(c);
                if chosen_tx.send((place, walls, (crate::now_us() - t) as f32 / 1000.0)).is_err() {
                    break;
                }
            }
        });
        ok.then(|| Hide {
            look,
            seen,
            choose,
            chosen,
            looking: false,
            looked: None,
            last: None,
            choosing: false,
            chose: None,
            since_choice: f32::MAX,
            skew: 0,
            walls: Arc::default(),
            new_walls: false,
            place: 1,
            in_view: 0,
            behind: Behind::default(),
            on: false,
            eye: Vec3::ZERO,
            speed: Vec3::ZERO,
            inv: Mat4::IDENTITY,
            count: Count::default(),
        })
    }

    /// The frame's camera is set: what has been found since is taken, and the next look
    /// begins, where the GPU is behind. `viewproj` as the frame is drawn with, `dir` the way
    /// it looks, `reach` how far walls are drawn, `dt` the last frame's length (seconds).
    pub fn begin(&mut self, viewproj: &Mat4, eye: Vec3, dir: Vec3, reach: f32, cells: impl Fn() -> Cells, dt: f32) {
        let moved = (eye - self.eye) / dt.clamp(0.005, 0.2);
        // A jump (a door, a load) is no speed.
        self.speed = if moved.length() < 1500.0 { self.speed.lerp(moved, 0.5) } else { Vec3::ZERO };
        self.eye = eye;
        self.since_choice += dt;
        while let Ok((place, walls, ms)) = self.chosen.try_recv() {
            self.choosing = false;
            self.count.choices += 1;
            self.count.choose_ms += ms;
            if place == self.place {
                self.walls = walls;
                self.new_walls = true;
            }
        }
        while let Ok(s) = self.seen.try_recv() {
            self.looking = false;
            self.count.looks += 1;
            self.count.look_ms += s.ms;
            if s.place == self.place {
                self.last = Some((s.wide, s.eye, s.set));
            }
        }
        let waited = SWAP_WAIT_US.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
        self.on = self.behind.frame(dt * 1000.0, waited, self.in_view, dt);
        if !self.on {
            self.last = None;
            self.looked = None;
            return;
        }
        self.count.frames += 1;
        self.inv = viewproj.inverse();
        let dir = dir.normalize_or(Vec3::Y);
        let changed = |was: &Option<(Vec3, Vec3)>, moved: f32, turned: f32| was.is_none_or(|(e, d)| e.distance(eye) > moved || d.dot(dir) < turned);
        if !self.choosing && self.since_choice >= CHOOSE_EVERY && (changed(&self.chose, CHOOSE_MOVED, CHOOSE_TURNED) || self.skew % CHOICES as u32 != 0) {
            self.since_choice = 0.0;
            self.choosing = true;
            self.chose = Some((eye, dir));
            self.skew = self.skew.wrapping_add(1);
            // Each a little askew of the one before, and a little wider than the view: what
            // falls between the samples of one is seen by another.
            let k = self.skew;
            let (x, y) = ((k * 2 % 5) as f32 / 5.0 - 0.4, (k * 3 % 5) as f32 / 5.0 - 0.4);
            let wide = Mat4::from_scale(Vec3::new(WIDER, WIDER, 1.0));
            let askew = Mat4::from_translation(Vec3::new(x * 2.0 / W as f32, y * 2.0 / H as f32, 0.0));
            let _ = self.choose.send(Choice { viewproj: askew * wide * *viewproj, eye, place: self.place, reach, cells: cells() });
        }
        // One at a time: a look that took longer than its frame is not piled upon.
        if !self.looking && !self.walls.is_empty() && (self.new_walls || self.last.is_none() || changed(&self.looked, LOOK_MOVED, LOOK_TURNED)) {
            self.new_walls = false;
            self.looked = Some((eye, dir));
            // The view from where the eye will be.
            let ahead = (self.speed * AHEAD).clamp_length_max(AHEAD_MOST);
            let wide = Mat4::from_scale(Vec3::new(WIDER, WIDER, 1.0)) * *viewproj * Mat4::from_translation(-ahead);
            self.looking = self.look.send(Look { wide, eye: eye + ahead, place: self.place, walls: self.walls.clone(), cells: cells() }).is_ok();
        }
    }

    /// What the frame leaves out: the last answer, while the eye is near enough to where it
    /// was asked for.
    pub fn answer(&mut self) -> Option<&HiddenSet> {
        let (wide, at, set) = self.last.as_mut().filter(|_| self.on)?;
        if at.distance(self.eye) > DRIFT {
            return None;
        }
        set.steady = steady(&self.inv, self.eye, wide, *at);
        self.count.used += 1;
        Some(set)
    }

    /// What the frame's loaded cells came to: triangles in view, and of them left out.
    pub fn drawn(&mut self, in_view: usize, hidden: usize) {
        self.in_view = in_view;
        if self.on {
            self.count.in_view += in_view;
            self.count.hidden += hidden;
        }
    }

    /// Another place: the walls chosen are of the one left.
    pub fn forget(&mut self) {
        self.place = self.place.wrapping_add(1);
        self.walls = Arc::default();
        self.last = None;
        self.looked = None;
        self.chose = None;
        self.skew = 0;
        self.since_choice = f32::MAX;
        self.behind = Behind::default();
    }
}

/// The walls of the last choices, the newest first, each once.
fn joined(choices: &VecDeque<Walls>) -> Walls {
    let mut seen = std::collections::HashSet::new();
    let key = |w: &[Vec3; 3]| w.map(|p| p.to_array().map(|v| (v * 2.0).round() as i32));
    let mut out = Vec::with_capacity(CHOSEN);
    for w in choices.iter().flatten() {
        if out.len() >= CHOSEN {
            break;
        }
        if seen.insert(key(w)) {
            out.push(*w);
        }
    }
    out
}
