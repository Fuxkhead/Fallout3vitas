//! The caravan traders on their round (`nvv_game::caravans` has the why and the walking):
//! Crow, Doc Hoff, Lucky Harith and Crazy Wolfgang, each with a pack brahmin and a guard
//! behind. The roads are cooked (`nav/roads.txt`, `nvv-navpieces`).
//!
//! Near the player the game's AI walks them, from marker to marker of the road
//! ([`lay`] puts those between the posts, before the game starts). Everywhere else they are
//! taken along the road here, by the game's clock. Which of the two it is, [`Caravans::frame`]
//! decides: the AI as long as the one it walks and the marker it goes to are on its graph.

use crate::gameai::GameAi;
use fnv_game::package::{LocationKind, PackageType, TargetKind};
use fnv_game::Game;
use fnv_sim::FormId;
use glam::Vec3;
use nvv_game::caravans::{Marker, Road, Traveller, MARKER_IDS, PACE};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Nearer than this to the player the game's AI walks a trader (people are drawn to 6000).
const NEAR: f32 = 7000.0;
/// Nearer than this one walked here is moved each frame, farther every [`FAR_EVERY`] seconds.
const SEEN: f32 = 8000.0;
const FAR_EVERY: f32 = 2.0;
/// The player looks for no jump of a brahmin's this far off.
const OUT_OF_SIGHT: f32 = 6200.0;
/// Seconds between two looks at which package one walked here is on.
const CHOOSE_EVERY: f32 = 10.0;
/// Seconds one the AI was just given back stays here, so it does not go to and fro.
const SETTLE: f32 = 4.0;

/// A road with the patrol points the game has on it.
struct Way {
    road: Road,
    markers: Vec<Marker>,
}

/// One whose package takes it round a road.
struct Walker {
    id: u32,
    way: usize,
    package: FormId,
    /// Which marker its package starts at (its first point to the AI).
    start: usize,
    /// Those whose packages have them follow it.
    behind: Vec<u32>,
}

#[derive(Default)]
struct Laid {
    ways: Vec<Way>,
    walkers: Vec<Walker>,
}

static LAID: OnceLock<Laid> = OnceLock::new();

/// Puts the roads' markers between their posts as patrol points, before the game starts
/// (`refs` is still its own), and finds who walks them. A line for the log.
pub fn lay(refs: &mut fnv_sim::RefTable, data: &fnv_game::GameData, text: &str) -> String {
    let mut laid = Laid::default();
    for (n, road) in Road::read(text).into_iter().enumerate() {
        let markers = road.markers(MARKER_IDS + ((n as u32) << 12));
        let world = FormId(road.world);
        let Some(like) = refs.get(FormId(road.first())).filter(|r| r.cell.is_some_and(|c| refs.world_of(c) == Some(world))).cloned() else { continue };
        if markers.iter().any(|m| m.post && refs.get(FormId(m.r)).is_none()) {
            continue;
        }
        // (A cell with nothing in it is not in the game's list: any other of the same
        // worldspace says as much, for it is the place that counts.)
        let cells: Vec<Option<FormId>> = markers.iter().map(|m| refs.world_cell_at(world, m.pos.to_array()).or(like.cell)).collect();
        for (k, m) in markers.iter().enumerate() {
            let next = Some(FormId(markers[(k + 1) % markers.len()].r));
            if m.post {
                if let Some(r) = refs.refs.get_mut(&FormId(m.r)) {
                    r.linked = next;
                }
            } else {
                let r = fnv_sim::refs::PlacedRef { id: FormId(m.r), edid: None, cell: cells[k], stored_in: cells[k], pos: m.pos.to_array(), rot: [0.0; 3], linked: next, enable_parent: None, extra: None, ..like.clone() };
                refs.refs.insert(r.id, r);
            }
        }
        laid.ways.push(Way { road, markers });
    }
    let people: Vec<(FormId, FormId)> = refs.refs.values().filter(|r| &r.sig == b"ACHR" || &r.sig == b"ACRE").map(|r| (r.id, r.base)).collect();
    let packages: Vec<(FormId, Vec<FormId>)> = if laid.ways.is_empty() { Vec::new() } else { people.into_iter().map(|(r, b)| (r, data.base_package_list(b, r))).collect() };
    for (r, list) in &packages {
        let on = list.iter().find_map(|p| {
            let d = data.package_defs.get(p).filter(|d| d.ty == PackageType::Patrol)?;
            let Some(LocationKind::NearReference(Some(start))) = d.location.map(|l| l.kind) else { return None };
            laid.ways.iter().enumerate().find_map(|(k, w)| Some((k, *p, w.markers.iter().position(|m| m.post && m.r == start.0)?)))
        });
        if let Some((way, package, start)) = on {
            laid.walkers.push(Walker { id: r.0, way, package, start, behind: Vec::new() });
        }
    }
    for w in &mut laid.walkers {
        for (r, list) in &packages {
            let follows = list.iter().filter_map(|p| data.package_defs.get(p)).any(|d| matches!(d.ty, PackageType::Follow | PackageType::Accompany) && matches!(d.target.map(|t| t.kind), Some(TargetKind::Reference(Some(t))) if t.0 == w.id));
            if follows {
                w.behind.push(r.0);
            }
        }
    }
    let who = |r: u32| refs.get(FormId(r)).map_or(String::new(), |p| data.name(p.base).to_string());
    let line = format!(
        "Traders: {} road(s) of {:?} units with {:?} points for the AI; {} walk them, {} behind them: {}",
        laid.ways.len(),
        laid.ways.iter().map(|w| w.road.length as u32).collect::<Vec<_>>(),
        laid.ways.iter().map(|w| w.markers.len()).collect::<Vec<_>>(),
        laid.walkers.len(),
        laid.walkers.iter().map(|w| w.behind.len()).sum::<usize>(),
        laid.walkers.iter().map(|w| format!("{} ({:08X}) and {}", who(w.id), w.id, w.behind.iter().map(|r| who(*r)).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join("; ")
    );
    let _ = LAID.set(laid);
    line
}

/// One walker as the game goes on.
#[derive(Default)]
struct On {
    t: Option<Traveller>,
    /// The game's AI has it.
    near: bool,
    /// Seconds of walking it is owed here.
    owed: f32,
    /// Seconds to the next look at its package, and whether that one is the road's.
    choose: f32,
    walks: bool,
    /// Seconds before the AI may have it back.
    settle: f32,
    /// Where those behind it are, as moved here.
    behind: HashMap<u32, Vec3>,
    /// The post last told of in the log.
    told: Option<usize>,
    /// Where it was at the start is in the log.
    said: bool,
}

/// One to draw where this module put it.
pub struct Put {
    pub r: u32,
    pub pos: Vec3,
    pub heading: f32,
    /// Units a second it goes at, for its clip (0: it stands).
    pub speed: f32,
    /// The AI has it from now on, or no longer.
    pub handed: Option<bool>,
}

/// What the frame needs of the world's side.
pub struct About<'a> {
    /// The worldspace the player is in the open of, and where.
    pub player: Option<(u32, Vec3)>,
    /// In a fight, fleeing or talked to: left to whoever has it.
    pub busy: &'a dyn Fn(u32) -> bool,
}

#[derive(Default)]
pub struct Caravans {
    on: Vec<On>,
    /// GameDaysPassed at the last frame.
    clock: Option<f32>,
    saved: Vec<(u32, Traveller)>,
}

impl Caravans {
    /// The game was loaded or begun: what its save kept.
    pub fn begin(&mut self, saved: Vec<(u32, Traveller)>) {
        *self = Caravans { saved, ..Caravans::default() };
    }

    /// For the save: how far each is along its road.
    pub fn keep(&self) -> Vec<(u32, Traveller)> {
        let Some(l) = LAID.get() else { return self.saved.clone() };
        if self.on.is_empty() {
            return self.saved.clone();
        }
        l.walkers.iter().zip(&self.on).filter_map(|(w, o)| Some((w.id, o.t?))).collect()
    }

    /// Whether `r` is one of a caravan's: walked by the game's AI whatever its aggression (a
    /// guard's is that of anyone who carries a gun for a living).
    pub fn of(r: u32) -> bool {
        LAID.get().is_some_and(|l| l.walkers.iter().any(|w| w.id == r || w.behind.contains(&r)))
    }

    /// Whether `r` is moved here now, not by the AI.
    pub fn has(&self, r: u32) -> bool {
        LAID.get().is_some_and(|l| l.walkers.iter().zip(&self.on).any(|(w, o)| !o.near && o.t.is_some() && (w.id == r || w.behind.contains(&r))))
    }

    /// The caravans go on: those the AI does not walk are moved here by the time gone by.
    pub fn frame(&mut self, g: &mut Game<'static>, gai: &mut GameAi, about: &About, dt: f32) -> (Vec<Put>, Vec<String>) {
        let (mut put, mut lines) = (Vec::new(), Vec::new());
        let Some(l) = LAID.get().filter(|l| !l.walkers.is_empty()) else { return (put, lines) };
        let Some(now) = g.world.calendar().ok().map(|c| c.days_passed) else { return (put, lines) };
        // Seconds at the game's own pace: hours waited, slept and travelled count as walked.
        // Another game than the one before (a new one, an earlier save): nothing of it holds.
        if self.clock.is_some_and(|was| now < was - 1e-4) {
            self.on.clear();
        }
        let secs = self.clock.filter(|was| now > *was).map_or(0.0, |was| ((now - was) as f64 * 86_400.0 / g.time_scale()) as f32);
        self.clock = Some(now);
        if self.on.len() != l.walkers.len() {
            self.on = l.walkers.iter().map(|_| On::default()).collect();
        }
        let mut kept: Vec<fnv_ai::progress::Progress> = Vec::new();
        for (w, o) in l.walkers.iter().zip(self.on.iter_mut()) {
            let id = FormId(w.id);
            let way = &l.ways[w.way];
            let world = |g: &Game<'static>, r: FormId| -> Option<Vec3> {
                let (cell, pos) = match g.world.peek(r) {
                    Some(s) => (s.cell, s.pos),
                    None => g.world.placed.get(r).map(|p| (p.cell, p.pos))?,
                };
                (g.world.placed.world_of(cell?)?.0 == way.road.world).then_some(Vec3::from(pos))
            };
            let here = world(g, id);
            if !std::mem::replace(&mut o.said, true) {
                let how = match here {
                    _ if g.is_dead(id) => "is dead".to_string(),
                    _ if !g.present(id) => "is not in the world now".to_string(),
                    Some(p) => format!("is on the round, at ({:.0}, {:.0})", p.x, p.y),
                    None => format!("is elsewhere (cell {:?})", g.world.peek(id).and_then(|s| s.cell)),
                };
                lines.push(format!("Traders: {} {how}", g.data.name(id)));
            }
            if g.is_dead(id) || !g.present(id) || g.is_teammate(id) {
                continue;
            }
            let Some(mut pos) = here else { continue };
            // Put somewhere else by the game (a script's MoveTo, another save).
            if !o.near && o.t.is_some_and(|t| way.road.at(t.along).0.distance(pos) > 4000.0) {
                o.t = None;
            }
            if o.t.is_none() {
                let saved = self.saved.iter().find(|s| s.0 == w.id).map(|s| s.1).filter(|t| t.post.is_none_or(|k| k < way.road.stops.len())).filter(|t| way.road.at(t.along).0.distance(pos) < 4000.0);
                o.t = Some(saved.unwrap_or_else(|| Traveller::found(&way.road, pos)));
                // The next settlement was out of its reach before the roads were known.
                g.unblock_packages_of(id);
            }
            let t = o.t.as_mut().expect("just set");
            let walked = gai.ai.agents.contains_key(&id);
            if let Some((feet, _)) = gai.feet(w.id).filter(|_| walked) {
                pos = Vec3::from(feet);
            }
            let away = about.player.filter(|p| p.0 == way.road.world).map(|p| p.1.truncate().distance(pos.truncate()));
            o.settle -= dt;
            // In a fight, or talking: where it is, by whoever moves it.
            if (about.busy)(w.id) || g.awareness.state(id).in_combat() {
                t.walked(&way.road, pos, 0.0);
                o.near = true;
                continue;
            }
            // The AI's while it and the marker it goes to are on the AI's graph.
            let next = t.next(&way.road, &way.markers);
            let on_graph = gai.reaches(way.road.world, pos) && gai.reaches(way.road.world, way.markers[next].pos);
            // Hours went by (a wait, a sleep, a trip): it went on meanwhile, as everyone does.
            let near = on_graph && secs < 90.0 && if o.near { walked } else { away.is_some_and(|d| d < NEAR) && o.settle <= 0.0 };
            if o.near && near {
                t.walked(&way.road, pos, secs);
                let next = t.next(&way.road, &way.markers);
                kept.push(progress(w, way, next));
                continue;
            }
            if o.near {
                // Given back: on from where it stands.
                o.near = false;
                o.settle = SETTLE;
                o.owed = 0.0;
                o.choose = 0.0;
                t.walked(&way.road, pos, 0.0);
                for r in std::iter::once(w.id).chain(w.behind.iter().copied()) {
                    if let Some((feet, _)) = gai.feet(r) {
                        o.behind.insert(r, Vec3::from(feet));
                    }
                    gai.drop_actor(r);
                }
                g.unblock_packages_of(id);
                if away.is_some_and(|d| d < NEAR) {
                    lines.push(format!("Traders: {} goes on out of the loaded streets ({:.0} from the player)", g.data.name(id), away.unwrap_or(0.0)));
                }
            }
            // Walked here.
            let seen = away.is_some_and(|d| d < SEEN);
            o.owed += secs;
            if near || seen || o.owed >= FAR_EVERY {
                let all = std::mem::take(&mut o.owed);
                let step = (all / 64.0).max(120.0);
                let (was, mut left) = (t.along, all);
                while left > 0.0 {
                    let some = left.min(step);
                    left -= some;
                    o.choose -= some;
                    if o.choose <= 0.0 {
                        o.choose = CHOOSE_EVERY;
                        let p = g.update_package(id);
                        o.walks = p == Some(w.package);
                        // The other packages have it wait at a post while another trader is
                        // there: it is there already.
                        if !o.walks {
                            g.package_goal_met(id);
                        }
                    }
                    if o.walks && t.go(&way.road, some, PACE) {
                        let (at, heading) = way.road.at(t.along);
                        place(g, id, way.road.world, at, heading);
                    }
                }
                if t.post != o.told {
                    o.told = t.post;
                    if let Some(k) = t.post {
                        let stop = FormId(way.road.stops[k].r);
                        lines.push(format!("Traders: {} is at {}", g.data.name(id), g.world.placed.get(stop).and_then(|r| r.edid.clone()).unwrap_or_else(|| stop.to_string())));
                    }
                }
                let (at, heading) = way.road.at(t.along);
                let gone = way.road.onward(was, t.along).min(way.road.onward(t.along, was));
                let speed = if all > 0.0 { (gone / all).min(PACE) } else { 0.0 };
                put.push(Put { r: w.id, pos: at, heading, speed, handed: near.then_some(true) });
                for (n, &r) in w.behind.iter().enumerate() {
                    let f = FormId(r);
                    if g.is_dead(f) || !g.present(f) || g.is_teammate(f) || (about.busy)(r) {
                        continue;
                    }
                    let Some(stands) = o.behind.get(&r).copied().or_else(|| world(g, f)) else { continue };
                    let side = if n % 2 == 0 { 70.0 } else { -70.0 };
                    let (back, turn) = way.road.at(t.along - 190.0 - 150.0 * n as f32);
                    let want = back + Vec3::new(turn.cos(), -turn.sin(), 0.0) * side;
                    // Out of sight it is there; seen, it walks there.
                    let far = |p: Vec3| about.player.is_none_or(|(pw, me)| pw != way.road.world || me.truncate().distance(p.truncate()) > OUT_OF_SIGHT);
                    let way_to = want - stands;
                    let most = PACE * 1.35 * all;
                    let (to, going) = if far(stands) && far(want) || way_to.length() <= most { (want, way_to.length() > 1.0) } else { (stands + way_to * (most / way_to.length()), true) };
                    let heading = if going && way_to.truncate().length() > 8.0 && !far(stands) { way_to.x.atan2(way_to.y) } else { turn };
                    if to != stands {
                        place(g, f, way.road.world, to, heading);
                    }
                    o.behind.insert(r, to);
                    let moved = if all > 0.0 { (to.distance(stands) / all).min(PACE * 1.35) } else { 0.0 };
                    put.push(Put { r, pos: to, heading, speed: moved, handed: near.then_some(true) });
                }
            }
            if near {
                o.near = true;
                o.behind.clear();
                let next = t.next(&way.road, &way.markers);
                kept.push(progress(w, way, next));
                lines.push(format!("Traders: {} comes by, {:.0} from the player", g.data.name(id), away.unwrap_or(0.0)));
            } else {
                // Taken up by something else meanwhile (a new area's list).
                for r in std::iter::once(w.id).chain(w.behind.iter().copied()) {
                    if gai.ai.agents.contains_key(&FormId(r)) && !(about.busy)(r) {
                        gai.drop_actor(r);
                    }
                }
            }
        }
        // Which marker each goes to, for a walk the AI begins afresh (a new area, after a
        // fight): the nearest otherwise, which may be behind it or on another leg.
        gai.ai.restore(kept);
        for p in put.iter().filter(|p| p.handed == Some(true)) {
            gai.drop_actor(p.r);
            gai.add_actor(g, p.r);
        }
        (put, lines)
    }
}

fn progress(w: &Walker, way: &Way, next: usize) -> fnv_ai::progress::Progress {
    let n = way.markers.len();
    fnv_ai::progress::Progress { actor: FormId(w.id), package: w.package, patrol_point: Some((next + n - w.start) % n), sandbox: None }
}

fn place(g: &mut Game<'static>, r: FormId, world: u32, at: Vec3, heading: f32) {
    // (Over a cell with nothing in it, which the game does not list: still in the last one.)
    let cell = g.world.placed.world_cell_at(FormId(world), at.to_array()).or_else(|| g.world.peek(r).and_then(|s| s.cell));
    if cell.is_some() {
        let _ = g.set_actor_place(r, cell, at.to_array(), heading);
    }
}
