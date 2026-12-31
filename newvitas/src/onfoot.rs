//! Those who go somewhere far do it on foot (`nvv_game::journey` has the way and the going):
//! - whoever a package sends out of the loaded area: Dad from Vault 112 to Rivet City, the
//!   scientists to the Memorial, Leroy Walker to the Temple of the Union;
//! - the patrols whose posts lie farther apart than any loaded area: the Outcasts, the
//!   Enclave, the robots of the wasteland ([`rounds`]). The caravans have their own cooked
//!   roads (`crate::caravans`).
//!
//! The game's AI has no way to where these go, so it does not walk them: it holds them
//! rooted, and they are taken along here, step by step near the player and by the game's
//! clock elsewhere. Once there (or once their package is another) the AI has them back, and
//! ends the package as ever. Whoever no way is found for is put at the end of the trip while
//! the player looks away, as all of them were before (2026-12-10 to 12-27).

use crate::gameai::GameAi;
use fnv_game::package::{flags, LocationKind, PackageDef, PackageType};
use fnv_game::Game;
use fnv_nav::{Place, Space};
use fnv_sim::FormId;
use glam::{Vec2, Vec3};
use nvv_game::journey::{Ground, Journey};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::OnceLock;

/// Nearer than this one is walked step by step on the loaded ground (people are drawn to 6000).
const NEAR: f32 = 7000.0;
/// Nearer than this one walked by the clock is moved each frame, farther every [`FAR_EVERY`].
const SEEN: f32 = 8000.0;
const FAR_EVERY: f32 = 2.0;
/// The player looks for no jump this far off.
const OUT_OF_SIGHT: f32 = 6200.0;
/// Seconds of the game's pace between two looks at the package of one out of sight.
const CHOOSE_EVERY: f32 = 10.0;
/// Seconds between two looks at who near the player is sent off, and before one whose
/// trip came to nothing is looked at again.
const LOOK_EVERY: f32 = 1.0;
const AGAIN: f64 = 90.0;
/// Units a patrol's leg is longer than for it to be gone here.
const FAR_LEG: f32 = 8192.0;
/// A patrol farther than this from the player goes straight from post to post.
const ROUGH: f32 = 30_000.0;
/// Turning as it walks, radians a second.
const TURN: f32 = 3.5;
/// Seconds between two of one patrol who set off from the same post.
const APART: f32 = 2.2;
/// Seconds a patrol none of whose posts can be gone to is left alone.
const NO_ROUND: f64 = 600.0;

pub fn ground(s: Space) -> Ground {
    match s {
        Space::World(w) => Ground::World(w),
        Space::Interior(c) => Ground::Inside(c),
    }
}

pub fn space(g: Ground) -> Space {
    match g {
        Ground::World(w) => Space::World(w),
        Ground::Inside(c) => Space::Interior(c),
    }
}

fn drawn_in(g: Ground) -> nvv_cooked::interiors::Place {
    match g {
        Ground::World(w) => nvv_cooked::interiors::Place::Exterior(w),
        Ground::Inside(c) => nvv_cooked::interiors::Place::Interior(c),
    }
}

/// One whose patrol goes far.
struct Round {
    id: FormId,
    package: FormId,
    posts: Vec<FormId>,
    /// The how manieth of those who walk the same posts.
    rank: usize,
    /// Those whose packages have them follow it.
    behind: Vec<FormId>,
}

static ROUNDS: OnceLock<Vec<Round>> = OnceLock::new();

/// Those whom a package of any hour takes to another place from where the game's data puts
/// them, and to which places ([`unmet`]).
static SENT: OnceLock<Vec<(FormId, Vec<FormId>)>> = OnceLock::new();

/// Whoever may have been on the way since before the player's game began: each with the
/// places it may be sent to.
pub fn unmet() -> &'static [(FormId, Vec<FormId>)] {
    SENT.get().map_or(&[], Vec::as_slice)
}

/// Whether a package takes who has it to a place of its own (not to somebody).
pub fn goes(d: &PackageDef) -> bool {
    !matches!(d.ty, PackageType::Follow | PackageType::Accompany | PackageType::Dialogue | PackageType::Ambush)
}

/// Finds the far patrols before the game starts, once the caravans are laid. A line for the log.
pub fn rounds(refs: &fnv_sim::RefTable, data: &fnv_game::GameData) -> String {
    let mut out: Vec<Round> = Vec::new();
    let mut people: Vec<(FormId, FormId)> = refs.refs.values().filter(|r| &r.sig == b"ACHR" || &r.sig == b"ACRE").map(|r| (r.id, r.base)).collect();
    people.sort_unstable_by_key(|p| p.0);
    let space_of = |r: FormId| refs.get(r).and_then(|p| p.cell).map(|c| refs.world_of(c).unwrap_or(c));
    const DISABLED: u32 = 0x800;
    let sent: Vec<(FormId, Vec<FormId>)> = people
        .iter()
        .filter(|(r, _)| refs.get(*r).is_some_and(|p| p.flags & DISABLED == 0))
        .filter_map(|&(r, base)| {
            let own = space_of(r)?;
            let mut to: Vec<FormId> = data
                .base_package_list(base, r)
                .into_iter()
                .filter_map(|p| data.package_defs.get(&p).filter(|d| goes(d) && d.schedule.hour < 0)?.location)
                .filter_map(|l| match l.kind {
                    LocationKind::NearReference(Some(s)) => Some(s),
                    LocationKind::NearLinked => refs.get(r)?.linked,
                    _ => None,
                })
                .filter(|&s| space_of(s).is_some_and(|s| s != own))
                .collect();
            to.sort_unstable();
            to.dedup();
            to.shrink_to_fit();
            (!to.is_empty()).then_some((r, to))
        })
        .collect();
    let on_a_trip = sent.len();
    let _ = SENT.set(sent);
    for (r, base) in people {
        if crate::caravans::Caravans::of(r.0) {
            continue;
        }
        let far = data.base_package_list(base, r).into_iter().find_map(|p| {
            let d = data.package_defs.get(&p).filter(|d| d.ty == PackageType::Patrol && d.patrol_repeatable != Some(false))?;
            let first = match d.location?.kind {
                LocationKind::NearReference(Some(s)) => s,
                LocationKind::NearLinked => refs.get(r)?.linked?,
                _ => return None,
            };
            let mut posts = vec![first];
            while let Some(n) = refs.get(posts[posts.len() - 1]).and_then(|p| p.linked) {
                // (Round to the first one, or a chain that ends there; one that comes back
                // to a later post is left to the AI.)
                if posts.contains(&n) {
                    if n != first {
                        return None;
                    }
                    break;
                }
                if posts.len() >= 128 {
                    break;
                }
                posts.push(n);
            }
            let at = |k: usize| refs.get(posts[k % posts.len()]).map(|p| (p.cell.and_then(|c| refs.world_of(c)), Vec3::from(p.pos)));
            let legs = (0..posts.len()).filter_map(|k| Some((at(k)?, at(k + 1)?)));
            let longest = legs.map(|(a, b)| if a.0 == b.0 && a.0.is_some() { a.1.distance(b.1) } else { 0.0 }).fold(0.0, f32::max);
            (posts.len() > 1 && longest > FAR_LEG).then_some((p, posts))
        });
        if let Some((package, posts)) = far {
            let rank = out.iter().filter(|o| o.posts.iter().any(|p| posts.contains(p))).count();
            out.push(Round { id: r, package, posts, rank, behind: Vec::new() });
        }
    }
    for p in refs.refs.values().filter(|r| &r.sig == b"ACHR" || &r.sig == b"ACRE") {
        for d in data.base_package_list(p.base, p.id).iter().filter_map(|k| data.package_defs.get(k)).filter(|d| matches!(d.ty, PackageType::Follow | PackageType::Accompany)) {
            if let Some(o) = led_ref(d).and_then(|l| out.iter_mut().find(|o| o.id == l)).filter(|o| !o.behind.contains(&p.id)) {
                o.behind.push(p.id);
            }
        }
    }
    let line = format!(
        "On foot: {on_a_trip} may be sent to another place from the start; {} go round far patrols: {}",
        out.len(),
        out.iter().take(48).map(|o| format!("{} ({:08X}, {} posts, {} behind)", refs.get(o.id).map_or("?".to_string(), |p| data.name(p.base).to_string()), o.id.0, o.posts.len(), o.behind.len())).collect::<Vec<_>>().join(", ")
    );
    let _ = ROUNDS.set(out);
    line
}

/// Why one walks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Why {
    /// Its package's place, and how near counts as there.
    Trip { radius: f32 },
    /// Which of [`ROUNDS`], and the post it goes to.
    Round { which: usize, post: usize },
}

struct Walk {
    id: FormId,
    package: FormId,
    why: Why,
    to: Place,
    /// The way being found, and found.
    plan: Option<Receiver<Option<Journey>>>,
    j: Option<Journey>,
    /// Posts passed over since the last one it could go to.
    passed: usize,
    /// Walked step by step, held rooted by the AI.
    near: bool,
    /// In a talk, and for how long.
    busy: f32,
    /// Its walk was broken off for a fight.
    fought: bool,
    owed: f32,
    choose: f32,
    /// Seconds before the AI may have it back, and to wait at its post.
    settle: f32,
    wait: f32,
    /// Where it was put last, how far off the line it is and which way it faces.
    set: Vec3,
    off: Vec2,
    heading: f32,
    pace: f32,
    /// The stretch no way over the loaded ground was found for.
    straight: Option<(usize, usize)>,
    /// Going straight, for nobody is near enough to see (a patrol's leg far off).
    rough: bool,
    /// It waits for whom it leads.
    leads: bool,
    /// Seconds it has waited for the ground about it.
    held: f32,
    /// Seconds before the log is told of it again.
    said: f32,
    behind: HashMap<u32, Vec3>,
}

/// One to draw where this module put it.
pub struct Put {
    pub r: u32,
    pub place: nvv_cooked::interiors::Place,
    pub pos: Vec3,
    pub heading: f32,
    /// Units a second it goes at, for its clip (0: it stands).
    pub speed: f32,
    /// The AI has it from now on.
    pub handed: bool,
}

/// What the frame needs of the world's side.
pub struct About<'a> {
    /// Where the player is.
    pub place: Place,
    /// Talked to.
    pub busy: &'a dyn Fn(u32) -> bool,
    /// In a fight or fleeing: left to whoever has it.
    pub fights: &'a dyn Fn(u32) -> bool,
}

#[derive(Default)]
pub struct OnFoot {
    walks: Vec<Walk>,
    clock: Option<f32>,
    look: f32,
    /// Whom not to look at again before when (`Game::time`).
    tried: HashMap<FormId, f64>,
    /// The next of [`ROUNDS`] to look at, and the seconds to it.
    round: usize,
    round_in: f32,
    /// Seconds left in which hours have just gone by.
    jumped: f32,
    /// A saved game's: who was on the way, on which package, to which post.
    saved: Vec<(u32, u32, Option<usize>)>,
    /// GameDaysPassed's line for the log is out.
    told: bool,
}

/// What an actor's package asks for.
fn def(g: &Game<'static>, p: FormId) -> Option<&'static PackageDef> {
    g.package_def(&p)
}

fn there(g: &Game<'static>, r: FormId) -> Option<Place> {
    fnv_ai::goal::place_of_ref(g, r)
}

fn at_post(g: &Game<'static>, r: &Round, k: usize) -> Option<Place> {
    there(g, *r.posts.get(k)?).filter(|p| matches!(p.space, Space::World(_)))
}

impl OnFoot {
    /// The game was loaded or begun: what its save kept.
    pub fn begin(&mut self, saved: Vec<(u32, u32, Option<usize>)>) {
        *self = OnFoot { saved, ..OnFoot::default() };
    }

    /// For the save: who is on the way, on which package, and to which post.
    pub fn keep(&self) -> Vec<(u32, u32, Option<usize>)> {
        let post = |w: &Walk| match w.why {
            Why::Round { post, .. } => Some(post),
            Why::Trip { .. } => None,
        };
        self.walks.iter().map(|w| (w.id.0, w.package.0, post(w))).chain(self.saved.iter().copied()).collect()
    }

    /// Whether `r` is one of a far patrol: given to the AI whatever its aggression.
    pub fn of(r: u32) -> bool {
        ROUNDS.get().is_some_and(|l| l.iter().any(|w| w.id.0 == r))
    }

    /// Whether `r` is taken along here now by the clock, not on the loaded ground.
    pub fn has(&self, r: u32) -> bool {
        self.walks.iter().any(|w| !w.near && w.j.is_some() && (w.id.0 == r || w.behind.contains_key(&r)))
    }

    /// Whether `r` walks here, near or far.
    pub fn walks(&self, r: u32) -> bool {
        self.walks.iter().any(|w| w.id.0 == r)
    }

    #[allow(dead_code)]
    pub fn tell(&self, id: FormId) -> String {
        self.walks.iter().find(|w| w.id == id).and_then(|w| Some((w, w.j.as_ref()?))).map_or("no walk".into(), |(w, j)| format!("off {:?} heading {:.2} set {:?} leg {} from {} gone {:.0} about {:?}", w.off, w.heading, w.set, j.leg, j.from, j.gone, &j.legs[j.leg].points[j.from.saturating_sub(2)..(j.from + 4).min(j.legs[j.leg].points.len())]))
    }

    fn start(&mut self, g: &mut Game<'static>, gai: &mut GameAi, id: FormId, package: FormId, to: Place, why: Why) -> Option<String> {
        if self.walks.iter().any(|w| w.id == id) {
            return None;
        }
        let from = gai.place_here(id).or_else(|| there(g, id))?;
        let run = def(g, package).is_some_and(|d| d.has(flags::ALWAYS_RUN));
        let own = gai.ai.calm_speeds(id);
        let heading = g.world.peek(id).map_or(0.0, |s| s.rot[2]);
        let rank = match why {
            Why::Round { which, .. } => ROUNDS.get().and_then(|r| r.get(which)).map_or(0, |r| r.rank),
            Why::Trip { .. } => 0,
        };
        self.walks.push(Walk {
            id,
            package,
            why,
            to,
            plan: Some(gai.way_between(from, to)),
            j: None,
            passed: 0,
            near: gai.ai.agents.contains_key(&id),
            busy: 0.0,
            fought: false,
            owed: 0.0,
            choose: CHOOSE_EVERY,
            settle: 0.0,
            wait: rank as f32 * APART,
            set: Vec3::from(from.pos),
            off: Vec2::ZERO,
            heading,
            pace: if run { own.run } else { own.walk },
            straight: None,
            rough: false,
            leads: false,
            held: 0.0,
            said: 0.0,
            behind: HashMap::new(),
        });
        // Those who go with it, out of the player's sight as it is.
        let with: Vec<FormId> = match why {
            _ if gai.ai.agents.contains_key(&id) => Vec::new(),
            Why::Round { which, .. } => ROUNDS.get().and_then(|r| r.get(which)).map_or(Vec::new(), |r| r.behind.clone()),
            Why::Trip { .. } => Self::led_by(g, id).into_iter().map(FormId).collect(),
        };
        let trip = matches!(why, Why::Trip { .. });
        for f in with {
            if g.is_dead(f) || !g.present(f) || gai.ai.agents.contains_key(&f) || !g.update_package(f).and_then(|p| def(g, p)).is_some_and(|d| led_ref(d) == Some(id)) {
                continue;
            }
            let Some(p) = there(g, f).filter(|p| p.space == from.space && (!trip || Vec3::from(p.pos).distance(Vec3::from(from.pos)) < 6000.0)) else { continue };
            self.walks.last_mut().expect("just put").behind.insert(f.0, Vec3::from(p.pos));
        }
        gai.on_foot.insert(id);
        // Held where it is until the way is found: the AI would set the package aside.
        gai.ai.root(g, id);
        let whither = match why {
            Why::Trip { .. } => format!("on {}", g.data.name(package)),
            Why::Round { post, .. } => format!("to post {} of its round", post + 1),
        };
        Some(format!("On foot: {} ({:08X}) sets off {whither}, to ({:.0}, {:.0}) in {:?}", g.data.name(id), id.0, to.pos[0], to.pos[1], to.space))
    }

    /// Who is sent farther than the AI's graph reaches, of those it has.
    fn look_near(&mut self, g: &mut Game<'static>, gai: &mut GameAi, about: &About, lines: &mut Vec<String>) {
        let ids: Vec<FormId> = gai.ai.agents.iter().filter(|(_, a)| !a.rooted && a.talk.is_none()).map(|(id, _)| *id).collect();
        for id in ids {
            if self.walks(id.0) || Self::of(id.0) || self.tried.get(&id).is_some_and(|t| g.time < *t) || gai.held.contains_key(&id.0) || (about.fights)(id.0) || g.awareness.state(id).in_combat() {
                continue;
            }
            let Some(e) = g.extra.get(&id) else { continue };
            let current = e.current_package.filter(|_| !e.package_goal_met);
            let blocked: Vec<FormId> = e.package_blocked.keys().copied().collect();
            // (Whoever follows or goes up to somebody is not on a trip.)
            let goes = |g: &Game<'static>, p: FormId| def(g, p).is_some_and(|d| !matches!(d.ty, PackageType::Follow | PackageType::Accompany | PackageType::Dialogue | PackageType::Ambush | PackageType::FleeNotCombat));
            let far = |g: &Game<'static>, gai: &GameAi, p: FormId, tried: bool| GameAi::sent_to(g, id, p).filter(|_| goes(g, p)).filter(|to| !gai.on_graph(*to) && (tried || !gai.will_reach(id, *to)));
            let sent = match current.and_then(|p| far(g, gai, p, false).map(|to| (p, to))) {
                Some(s) => Some(s),
                None if blocked.iter().any(|&p| far(g, gai, p, true).is_some()) => {
                    // Set aside because its place was out of the AI's graph: chosen again.
                    self.tried.insert(id, g.time + AGAIN);
                    let _ = g.unblock_packages_of(id);
                    let p = g.extra.get(&id).and_then(|e| e.current_package.filter(|_| !e.package_goal_met));
                    p.and_then(|p| far(g, gai, p, true).map(|to| (p, to)))
                }
                None => None,
            };
            let Some((p, to)) = sent else { continue };
            if g.in_actor_conversation(id) || g.is_dead(id) || !g.present(id) || crate::gameact::escape_guards_held(g).contains(&id) {
                continue;
            }
            self.tried.insert(id, g.time + AGAIN);
            let radius = def(g, p).and_then(|d| d.location).map_or(0.0, |l| l.radius as f32);
            lines.extend(self.start(g, gai, id, p, to, Why::Trip { radius }));
        }
    }

    /// The next of the far patrols, if it is to walk and does not.
    fn look_round(&mut self, g: &mut Game<'static>, gai: &mut GameAi, about: &About, lines: &mut Vec<String>) {
        let Some(all) = ROUNDS.get().filter(|r| !r.is_empty()) else { return };
        let which = self.round % all.len();
        self.round = (which + 1) % all.len();
        let r = &all[which];
        if self.walks(r.id.0) || self.tried.get(&r.id).is_some_and(|t| g.time < *t) || !g.present(r.id) || g.is_dead(r.id) || (gai.ai.agents.contains_key(&r.id) && ((about.fights)(r.id.0) || g.awareness.state(r.id).in_combat())) {
            return;
        }
        let Some(from) = gai.place_here(r.id).or_else(|| there(g, r.id)) else { return };
        g.unblock_packages_of(r.id);
        if g.update_package(r.id) != Some(r.package) {
            return;
        }
        // To the post it was on the way to, else on from the one nearest to it.
        let kept = self.saved.iter().position(|s| s.0 == r.id.0 && s.1 == r.package.0).map(|k| self.saved.remove(k)).and_then(|s| s.2).filter(|&k| k < r.posts.len());
        let far = |k: usize| at_post(g, r, k).filter(|p| p.space == from.space).map_or(f32::MAX, |p| Vec3::from(p.pos).distance(Vec3::from(from.pos)));
        let post = kept.unwrap_or_else(|| {
            let near = (0..r.posts.len()).min_by(|&a, &b| far(a).total_cmp(&far(b))).unwrap_or(0);
            if far(near) < 600.0 { (near + 1) % r.posts.len() } else { near }
        });
        let Some(to) = at_post(g, r, post) else {
            self.tried.insert(r.id, g.time + NO_ROUND);
            return;
        };
        lines.extend(self.start(g, gai, r.id, r.package, to, Why::Round { which, post }));
    }

    /// Everyone on foot goes on by the time gone by.
    pub fn frame(&mut self, g: &mut Game<'static>, gai: &mut GameAi, about: &About, dt: f32) -> (Vec<Put>, Vec<String>) {
        let (mut put, mut lines) = (Vec::new(), Vec::new());
        let Some(now) = g.world.calendar().ok().map(|c| c.days_passed) else { return (put, lines) };
        // Another game than the one before: nothing of it holds.
        if self.clock.is_some_and(|was| now < was - 1e-4) {
            for w in std::mem::take(&mut self.walks) {
                gai.on_foot.remove(&w.id);
            }
            self.tried.clear();
        }
        // Seconds at the game's own pace: hours waited, slept and travelled count as walked.
        let secs = self.clock.filter(|was| now > *was).map_or(0.0, |was| ((now - was) as f64 * 86_400.0 / g.time_scale()) as f32);
        self.clock = Some(now);
        self.jumped = if secs > 90.0 { 20.0 } else { self.jumped - dt };
        if !self.told {
            self.told = true;
            if !self.saved.is_empty() {
                lines.push(format!("On foot: the save has {} on the way", self.saved.len()));
            }
        }
        // A saved game's trips, taken up again.
        for (r, p, post) in std::mem::take(&mut self.saved) {
            let (id, p) = (FormId(r), FormId(p));
            if post.is_some() {
                // (A patrol's: as its turn comes.)
                self.saved.push((r, p.0, post));
                continue;
            }
            if g.is_dead(id) || !g.present(id) || g.update_package(id) != Some(p) {
                continue;
            }
            let Some(to) = GameAi::sent_to(g, id, p) else { continue };
            let radius = def(g, p).and_then(|d| d.location).map_or(0.0, |l| l.radius as f32);
            lines.extend(self.start(g, gai, id, p, to, Why::Trip { radius }));
        }
        // Those the player left behind on a trip.
        for (id, p, to) in std::mem::take(&mut gai.leaving) {
            let radius = def(g, p).and_then(|d| d.location).map_or(0.0, |l| l.radius as f32);
            lines.extend(self.start(g, gai, id, p, to, Why::Trip { radius }));
        }
        self.look -= dt;
        if self.look <= 0.0 {
            self.look = LOOK_EVERY;
            self.look_near(g, gai, about, &mut lines);
        }
        self.round_in -= dt;
        if self.round_in <= 0.0 {
            self.round_in = (CHOOSE_EVERY / ROUNDS.get().map_or(1, |r| r.len().max(1)) as f32).clamp(0.2, 2.0);
            self.look_round(g, gai, about, &mut lines);
        }
        let mut k = 0;
        while k < self.walks.len() {
            let jumped = self.jumped > 0.0;
            if Self::one(&mut self.walks[k], g, gai, about, dt, secs, jumped, &mut put, &mut lines) {
                k += 1;
                continue;
            }
            let w = self.walks.remove(k);
            if w.fought {
                // On again once it is over: to the same post, or as soon as it is looked at.
                self.tried.remove(&w.id);
                if let Why::Round { post, .. } = w.why {
                    self.saved.push((w.id.0, w.package.0, Some(post)));
                }
            }
            if w.passed > 0 || gai.no_way.contains(&w.id) {
                self.tried.insert(w.id, g.time + NO_ROUND);
            }
            gai.on_foot.remove(&w.id);
            gai.unroot(g, w.id);
        }
        (put, lines)
    }

    /// One of them; false when its walk is over.
    #[allow(clippy::too_many_arguments)]
    fn one(w: &mut Walk, g: &mut Game<'static>, gai: &mut GameAi, about: &About, dt: f32, secs: f32, jumped: bool, put: &mut Vec<Put>, lines: &mut Vec<String>) -> bool {
        let id = w.id;
        if g.is_dead(id) || !g.present(id) {
            lines.push(format!("On foot: {} goes no farther ({})", g.data.name(id), if g.is_dead(id) { "dead" } else { "not in the world now" }));
            return false;
        }
        // Sent elsewhere meanwhile (a quest went on), or there already as the game sees it.
        let now = g.extra.get(&id).and_then(|e| e.current_package.filter(|_| !e.package_goal_met));
        if now != Some(w.package) {
            // Another walk: to the same place (Dad's packages to Rivet City with the player,
            // without and after them), or to another one.
            let to = now.filter(|_| matches!(w.why, Why::Trip { .. })).and_then(|p| Some((p, GameAi::sent_to(g, id, p)?)));
            lines.push(format!("On foot: {} is sent {} ({})", g.data.name(id), if to.is_some() { "on" } else { "elsewhere" }, now.map_or("nothing to do there".to_string(), |p| g.data.name(p).to_string())));
            let Some((p, to)) = to else { return false };
            let d = def(g, p);
            w.package = p;
            w.why = Why::Trip { radius: d.and_then(|d| d.location).map_or(0.0, |l| l.radius as f32) };
            let own = gai.ai.calm_speeds(id);
            w.pace = if d.is_some_and(|d| d.has(flags::ALWAYS_RUN)) { own.run } else { own.walk };
            w.leads = false;
            let same = w.to.space == to.space && Vec3::from(w.to.pos).distance(Vec3::from(to.pos)) < 300.0;
            w.to = to;
            if !same {
                let from = gai.place_here(id).or_else(|| there(g, id));
                let Some(from) = from else { return false };
                w.plan = Some(gai.way_between(from, to));
            }
        }
        let walked = gai.ai.agents.contains_key(&id);
        if walked {
            // (Every new area gives it to the AI afresh.)
            gai.ai.agents.get_mut(&id).expect("listed").rooted = true;
        }
        if let Some(rx) = &w.plan {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(Some(j)) => {
                    let first = w.j.is_none() && !w.rough;
                    if first && matches!(w.why, Why::Trip { .. }) {
                        lines.push(format!("On foot: {} has {:.0} units to go, through {} doors ({:.0} minutes)", g.data.name(id), j.left(), j.legs.len() - 1, j.left() / w.pace.max(1.0) / 60.0));
                    }
                    w.plan = None;
                    w.rough = false;
                    w.passed = 0;
                    w.j = Some(j);
                    let here = gai.place_here(id).or_else(|| there(g, id));
                    if let (Some(j), Some(p)) = (w.j.as_mut(), here) {
                        if ground(p.space) == j.ground() {
                            j.from_here(Vec3::from(p.pos));
                            w.set = Vec3::from(p.pos);
                        }
                    }
                }
                _ => {
                    w.plan = None;
                    match w.why {
                        Why::Round { which, post } => {
                            // On to the post after it.
                            let r = &ROUNDS.get().expect("walked").as_slice()[which];
                            w.passed += 1;
                            if w.passed >= r.posts.len() {
                                lines.push(format!("On foot: {} finds no way to any post of its round", g.data.name(id)));
                                return false;
                            }
                            return Self::to_post(w, g, gai, about, (post + 1) % r.posts.len());
                        }
                        Why::Trip { .. } => {
                            lines.push(format!("On foot: no way found for {} to ({:.0}, {:.0}) in {:?}: put there once out of sight", g.data.name(id), w.to.pos[0], w.to.pos[1], w.to.space));
                            if walked {
                                gai.no_way.insert(id);
                            } else {
                                Self::arrive(w, g, gai, put);
                            }
                            return false;
                        }
                    }
                }
            }
        }
        let Some(j) = w.j.as_mut() else { return false };
        // Where it is.
        let feet = match gai.place_here(id).filter(|_| walked) {
            Some(p) => p,
            None => match there(g, id) {
                Some(p) => p,
                None => return false,
            },
        };
        let pos = Vec3::from(feet.pos);
        let same = about.place.space == feet.space;
        let away = same.then(|| Vec3::from(about.place.pos).truncate().distance(pos.truncate()));
        // Moved somewhere else by the game (a script's MoveTo).
        if ground(feet.space) != j.ground() || w.set.distance(pos) > 2000.0 {
            w.set = pos;
            w.plan = Some(gai.way_between(feet, w.to));
            return true;
        }
        // Come nearer to the player on a straight line: on by a real way.
        if w.rough && away.is_some_and(|d| d < ROUGH * 0.6) {
            w.rough = false;
            w.plan = Some(gai.way_between(feet, w.to));
            return true;
        }
        // In a fight near the player it is the AI's and the fight's, and goes on afterwards.
        // (Out of the player's sight nobody fights.)
        let fights = (about.fights)(id.0) || g.awareness.state(id).in_combat();
        if walked && w.near && fights {
            lines.push(format!("On foot: {} stops for a fight, {:.0} units to go", g.data.name(id), j.left()));
            w.fought = true;
            return false;
        }
        // Talking: it stands where it is.
        if (about.busy)(id.0) || g.in_actor_conversation(id) {
            w.busy += dt.max(1e-3);
            w.near |= walked;
            return true;
        }
        if w.busy > 0.0 {
            w.busy = 0.0;
            j.from_here(pos);
            (w.set, w.off, w.straight) = (pos, Vec2::ZERO, None);
        }
        // Hours went by and the player is where its trip ends (a fast travel there, a wait
        // there): it is too, as one who went along.
        let trip = matches!(w.why, Why::Trip { .. });
        let by_its_end = gai.on_graph(w.to) || j.open_end().is_some_and(|(at, p)| at == ground(about.place.space) && Vec3::from(about.place.pos).truncate().distance(p.truncate()) < 12_000.0);
        if trip && jumped && by_its_end && !w.near {
            lines.push(format!("On foot: {} got there in the hours gone by", g.data.name(id)));
            Self::arrive(w, g, gai, put);
            return false;
        }
        w.settle -= dt;
        w.said -= dt;
        let on = same && gai.on_graph(feet);
        let inside = matches!(feet.space, Space::Interior(_));
        let near = on && secs < 90.0 && if w.near { walked || away.is_some_and(|d| d < NEAR) } else { w.settle <= 0.0 && (inside || away.is_some_and(|d| d < NEAR)) };
        if near {
            if !w.near || !walked {
                // Come into the player's sight.
                w.near = true;
                w.off = Vec2::ZERO;
                w.set = pos;
                w.straight = None;
                // Out of a wall: by the clock it went straight through the rooms.
                let mut pos = pos;
                if j.unlooked().is_some() && gai.ground_at(feet.space, pos, 90.0).is_none() {
                    if let Some(p) = gai.nearest_ground(feet.space, pos, 700.0) {
                        pos = p;
                        j.from_here(p);
                        w.set = p;
                        place(g, id, j.ground(), p, w.heading);
                    }
                }
                for r in std::iter::once(id.0).chain(w.behind.drain().map(|b| b.0)) {
                    gai.drop_actor(r);
                    gai.add_actor(g, r);
                }
                gai.ai.root(g, id);
                w.heading = gai.feet(id.0).map_or(w.heading, |f| f.1);
                if let Some(d) = away.filter(|_| w.said <= 0.0) {
                    w.said = 60.0;
                    lines.push(format!("On foot: {} comes by, {d:.0} from the player, {:.0} units to go", g.data.name(id), j.left()));
                }
                put.push(Put { r: id.0, place: drawn_in(j.ground()), pos, heading: w.heading, speed: 0.0, handed: true });
            }
            let pos = w.set.distance(pos).lt(&1000.0).then(|| gai.place_here(id)).flatten().map_or(pos, |p| Vec3::from(p.pos));
            return Self::step(w, g, gai, about, dt, pos, lines);
        }
        // The player has just come in, and the ground is not there yet to walk on: it waits
        // for it, but not for ever.
        if !on && secs < 90.0 && away.is_some_and(|d| d < NEAR) && j.unlooked().is_some() && w.held < 6.0 {
            w.held += dt;
            w.owed = 0.0;
            return true;
        }
        w.held = 0.0;
        if w.near {
            // Out of the player's sight, or of the loaded ground: on by the clock.
            w.near = false;
            w.settle = 4.0;
            (w.owed, w.choose) = (0.0, CHOOSE_EVERY);
            j.from_here(pos);
            for r in Self::led_by(g, id) {
                if let Some((f, _)) = gai.feet(r) {
                    w.behind.insert(r, Vec3::from(f));
                    gai.drop_actor(r);
                }
            }
            gai.drop_actor(id.0);
        }
        if walked {
            // Taken up by something else meanwhile.
            gai.drop_actor(id.0);
        }
        // One who leads the player waits for them behind a door, as long as they are about.
        let leads_player = def(g, w.package).is_some_and(|d| d.ty == PackageType::Escort && led_ref(d) == Some(FormId::PLAYER_REF));
        if leads_player && secs < 90.0 && gai.on_graph(feet) {
            w.owed = 0.0;
            return true;
        }
        let j = w.j.as_mut().expect("on the way");
        let seen = away.is_some_and(|d| d < SEEN);
        w.owed += secs;
        if !seen && w.owed < FAR_EVERY {
            return true;
        }
        let all = std::mem::take(&mut w.owed);
        w.choose -= all;
        if w.choose <= 0.0 {
            w.choose = CHOOSE_EVERY;
            if g.update_package(id) != Some(w.package) {
                return true;
            }
        }
        let paused = w.wait.min(all);
        w.wait -= paused;
        let was = j.left();
        let over = j.go(all - paused, w.pace);
        let (at, heading) = j.at();
        let speed = if all > 0.0 { ((was - j.left()) / all).clamp(0.0, w.pace) } else { 0.0 };
        let now = j.ground();
        (w.set, w.heading) = (at, heading);
        if over.is_some() {
            if trip {
                lines.push(format!("On foot: {} is there, out of sight ({:.0}, {:.0})", g.data.name(id), w.to.pos[0], w.to.pos[1]));
                Self::arrive(w, g, gai, put);
                return false;
            }
            place(g, id, now, at, heading);
            put.push(Put { r: id.0, place: drawn_in(now), pos: at, heading, speed: 0.0, handed: false });
            return Self::next_post(w, g, gai, about, over.unwrap_or(0.0));
        }
        place(g, id, now, at, heading);
        put.push(Put { r: id.0, place: drawn_in(now), pos: at, heading, speed, handed: false });
        // Those who follow it, a little behind.
        let back = at - Vec3::new(heading.sin(), heading.cos(), 0.0) * 150.0;
        let side = Vec3::new(heading.cos(), -heading.sin(), 0.0);
        for (n, (&r, stood)) in w.behind.iter_mut().enumerate() {
            let f = FormId(r);
            if g.is_dead(f) || !g.present(f) || (about.busy)(r) {
                continue;
            }
            let want = back + side * if n % 2 == 0 { 70.0 } else { -70.0 } - Vec3::new(heading.sin(), heading.cos(), 0.0) * 130.0 * (n / 2) as f32;
            let far = |p: Vec3| !same || Vec3::from(about.place.pos).truncate().distance(p.truncate()) > OUT_OF_SIGHT;
            let way = want - *stood;
            let most = w.pace * 1.35 * all;
            let to = if far(*stood) && far(want) || way.length() <= most { want } else { *stood + way * (most / way.length()) };
            let speed = if all > 0.0 { (to.distance(*stood) / all).min(w.pace * 1.35) } else { 0.0 };
            let turned = if speed > 5.0 && !far(*stood) { way.x.atan2(way.y) } else { heading };
            *stood = to;
            place(g, f, now, to, turned);
            put.push(Put { r, place: drawn_in(now), pos: to, heading: turned, speed, handed: false });
        }
        true
    }

    /// A frame's step near the player, on the loaded ground.
    fn step(w: &mut Walk, g: &mut Game<'static>, gai: &mut GameAi, about: &About, dt: f32, feet: Vec3, lines: &mut Vec<String>) -> bool {
        let id = w.id;
        let j = w.j.as_mut().expect("on the way");
        let here = space(j.ground());
        // Pushed aside since the last frame (`GameAi::keep_apart`): it goes round, and comes
        // back to its line bit by bit.
        let pushed = (feet - w.set).truncate();
        if pushed.length() > 200.0 {
            j.from_here(feet);
            w.off = Vec2::ZERO;
        } else {
            w.off += pushed;
            let long = w.off.length();
            w.off *= if long > 1.0 { ((long - 45.0 * dt) / long).max(0.0) } else { 0.0 };
            if long > 260.0 {
                j.from_here(feet);
                w.off = Vec2::ZERO;
            }
        }
        // A stretch nobody has looked at: over the loaded ground.
        if w.straight != Some((j.leg, j.from)) {
            if let Some((a, b)) = j.unlooked() {
                match gai.ground_way(here, a, b) {
                    Some(way) => j.looked(&way),
                    None => w.straight = Some((j.leg, j.from)),
                }
            }
        }
        // Whom it leads is too far behind: it stands and looks for them.
        let d = def(g, w.package);
        let led = d.filter(|d| d.ty == PackageType::Escort).and_then(|d| Some((led_ref(d)?, d.escort_distance.filter(|x| *x > 0).map_or(fnv_ai::goal::STANDARD_ESCORT_DISTANCE, |x| x as f32))));
        let mut look_at = None;
        if let Some((who, distance)) = led.filter(|l| g.present(l.0) && !g.is_dead(l.0)) {
            let at = if who == FormId::PLAYER_REF { Some(about.place) } else { there(g, who) };
            let far = at.map(|p| if p.space == here { Vec3::from(p.pos).truncate().distance(feet.truncate()) } else { f32::MAX });
            let slack = if w.leads { fnv_ai::errand::ESCORT_SLACK } else { 0.0 };
            let was = std::mem::replace(&mut w.leads, far.is_some_and(|f| f > distance - slack));
            if w.leads {
                look_at = at.filter(|p| p.space == here).map(|p| Vec3::from(p.pos));
            }
            if w.leads != was && (w.leads || w.said <= 0.0) && std::mem::replace(&mut w.said, 20.0) <= 0.0 {
                lines.push(format!("On foot: {} {}", g.data.name(id), if w.leads { "waits for whom it leads" } else { "goes on" }));
            }
        }
        let waits = w.wait > 0.0 || w.leads;
        w.wait = (w.wait - dt).max(0.0);
        let ahead = j.ahead(110.0);
        let to = look_at.unwrap_or(ahead) - feet;
        let turn = if to.truncate().length() > 6.0 && (look_at.is_some() || !waits) { fnv_nav::follow::heading_delta(w.heading, to.x.atan2(to.y)) } else { 0.0 };
        w.heading += turn.clamp(-TURN * dt, TURN * dt);
        // Turned well away from its way it turns first.
        let share = if turn.abs() > 1.2 { 0.0 } else { 1.0 - turn.abs() * 0.5 };
        let go = if waits { 0.0 } else { w.pace * share * dt };
        let over = j.step(go);
        let at_end = j.left_here() < 0.5;
        // At a door: through it.
        if at_end && !j.last_leg() {
            let door = j.legs[j.leg].door;
            j.through_the_door();
            let _ = over;
            let (at, now) = (j.at().0, j.ground());
            w.heading = door.map_or(w.heading, |d| d.heading);
            (w.set, w.off, w.straight) = (at, Vec2::ZERO, None);
            place(g, id, now, at, w.heading);
            lines.push(format!("On foot: {} goes through the door to {:?}, {:.0} units to go", g.data.name(id), now, j.left()));
            if gai.on_graph(Place { space: space(now), pos: at.to_array() }) {
                gai.stand_at(id, space(now), at.to_array(), w.heading, false);
            } else {
                // Beyond the loaded ground: the clock's from the next frame on.
                w.near = false;
                w.owed = 0.0;
                gai.drop_actor(id.0);
            }
            return true;
        }
        let (line, _) = j.at();
        // On the ground it walks on, from one step to the next: the way's own height is that
        // of its points only, and there may be another floor under them (Rivet City's bridge,
        // which has no ground of its own: over it as the way goes).
        let ground_near = |p: Vec3| gai.ground_at(here, Vec3::new(p.x, p.y, feet.z), 90.0).filter(|q| (q.z - line.z).abs() < 320.0).or_else(|| gai.ground_at(here, p, 60.0));
        let p = line + w.off.extend(0.0);
        let at = ground_near(p).or_else(|| {
            w.off = Vec2::ZERO;
            ground_near(line)
        });
        // Up and down bit by bit.
        let mut at = at.unwrap_or(line);
        at.z = feet.z + (at.z - feet.z).clamp(-450.0 * dt, 450.0 * dt);
        w.set = at;
        gai.stand_at(id, here, at.to_array(), w.heading, go > 0.0);
        place(g, id, ground(here), at, w.heading);
        // There: the AI ends the walk as its own.
        let near_enough = match w.why {
            Why::Trip { radius } => j.last_leg() && j.left_here() <= (radius * 0.7).max(1.0),
            Why::Round { .. } => at_end,
        };
        if !near_enough {
            return true;
        }
        match w.why {
            Why::Trip { .. } => {
                lines.push(format!("On foot: {} is there, at ({:.0}, {:.0})", g.data.name(id), at.x, at.y));
                false
            }
            Why::Round { .. } => Self::next_post(w, g, gai, about, 0.0),
        }
    }

    /// At a post: it waits as long as that asks for and goes on to the next.
    fn next_post(w: &mut Walk, g: &mut Game<'static>, gai: &mut GameAi, about: &About, over: f32) -> bool {
        let Why::Round { which, post } = w.why else { return false };
        let Some(r) = ROUNDS.get().and_then(|r| r.get(which)) else { return false };
        let idle = g.world.placed.get(r.posts[post]).and_then(|p| p.patrol_idle()).unwrap_or(0.0).clamp(0.0, 600.0);
        w.wait = (idle - over).max(0.0);
        Self::to_post(w, g, gai, about, (post + 1) % r.posts.len())
    }

    fn to_post(w: &mut Walk, g: &Game<'static>, gai: &mut GameAi, about: &About, post: usize) -> bool {
        let Why::Round { which, .. } = w.why else { return false };
        let Some(r) = ROUNDS.get().and_then(|r| r.get(which)) else { return false };
        let (Some(to), Some(from)) = (at_post(g, r, post), gai.place_here(w.id).or_else(|| there(g, w.id))) else { return false };
        w.why = Why::Round { which, post };
        w.to = to;
        w.j = None;
        // Far from the player nobody sees which way it goes.
        let me = Vec3::from(about.place.pos).truncate();
        let far = |p: Place| p.space != about.place.space || Vec3::from(p.pos).truncate().distance(me) > ROUGH;
        w.rough = from.space == to.space && far(from) && far(to);
        if w.rough {
            w.j = Journey::new(vec![nvv_game::journey::Leg { ground: ground(to.space), points: vec![Vec3::from(from.pos), Vec3::from(to.pos)], door: None }]);
        } else {
            w.plan = Some(gai.way_between(from, to));
        }
        true
    }

    /// At its trip's end while nobody looks: beside whoever stands there already.
    fn arrive(w: &Walk, g: &mut Game<'static>, gai: &mut GameAi, put: &mut Vec<Put>) {
        gai.drop_actor(w.id.0);
        let at = GameAi::put_there(g, w.id, w.to, w.heading);
        put.push(Put { r: w.id.0, place: drawn_in(ground(w.to.space)), pos: Vec3::from(at), heading: w.heading, speed: 0.0, handed: true });
        for (n, &r) in w.behind.keys().enumerate() {
            let f = FormId(r);
            if g.is_dead(f) || !g.present(f) {
                continue;
            }
            let at = GameAi::put_there(g, f, Place { space: w.to.space, pos: at }, w.heading);
            put.push(Put { r, place: drawn_in(ground(w.to.space)), pos: Vec3::from(at), heading: w.heading, speed: 0.0, handed: n < 8 });
        }
        if gai.on_graph(w.to) {
            for r in std::iter::once(w.id.0).chain(w.behind.keys().copied()) {
                gai.add_actor(g, r);
            }
        }
    }

    /// Whose packages have them follow `id` now.
    fn led_by(g: &Game<'static>, id: FormId) -> Vec<u32> {
        g.extra
            .iter()
            .filter(|(r, e)| {
                **r != id
                    && e.current_package.and_then(|p| def(g, p)).is_some_and(|d| {
                        matches!(d.ty, PackageType::Follow | PackageType::Accompany) && led_ref(d) == Some(id)
                    })
            })
            .map(|(r, _)| r.0)
            .take(8)
            .collect()
    }
}

/// Whom a package is about, when that is a reference.
fn led_ref(d: &PackageDef) -> Option<FormId> {
    match d.target?.kind {
        fnv_game::package::TargetKind::Reference(r) => r,
        _ => None,
    }
}

fn place(g: &mut Game<'static>, r: FormId, now: Ground, at: Vec3, heading: f32) {
    let cell = match now {
        Ground::Inside(c) => Some(FormId(c)),
        // (Over a cell with nothing in it, which the game does not list: still in the last one.)
        Ground::World(w) => g.world.placed.world_cell_at(FormId(w), at.to_array()).or_else(|| g.world.peek(r).and_then(|s| s.cell).filter(|c| g.world.placed.world_of(*c) == Some(FormId(w)))),
    };
    if cell.is_some() {
        let _ = g.set_actor_place(r, cell, at.to_array(), heading);
    }
}
