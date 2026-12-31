//! Phase 4: NPCs and creatures driven by NVForever. Its AI (`fnv_ai`: packages chosen by
//! the game, then carried out: travel, sandbox, patrols, sitting, eating, sleeping, hellos)
//! walks the actors of the loaded area over NVForever's navmeshes. The whole nav graph does
//! not fit in the Vita's memory (77 MiB on the PC), so the PC cuts it into pieces
//! (`nvv-navpieces`: `cooked/nav/nvf.idx` and `nvf.bin`, one piece per exterior cell and
//! one per interior) and the graph of the loaded area (the 5 x 5 cells around the player,
//! or the interior) is assembled from them on each change of area, with the places behind
//! its doors: the interiors whose doors open into the 5 x 5 cells, or the cells (3 x 3)
//! around where an interior's doors lead. Their actors walk too, at NVForever's low
//! process level (`fnv_ai::process`: their package taken up now and then, doors as if
//! open), and every frame once their walk leads into the loaded area: Sunny Smiles goes
//! out of the Prospector Saloon to meet the player behind it, and comes round the corner
//! (she stood in the saloon for good: nothing walked an actor outside the loaded area,
//! 2026-11-30).

use fnv_nav::{NavGraph, NavMeshRecord, Place, Space};
use fnv_sim::FormId;
use fnv_game::package::{LocationKind, PackageType};
use nvv_game::journey::{self, Ground, Journey, Leg};
use glam::Vec3;
use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How far apart actors put at the end of a trip stand (`GameAi::area`'s far-off trips), game units.
const ARRIVAL_ROOM: f32 = 72.0;

type Key = (u32, i32, i32, u32);
type Piece = Vec<(NavMeshRecord, Option<u32>, Option<Space>)>;
type Doors = (Vec<(u32, u32, [f32; 3], f32, Space)>, Vec<(u32, [f32; 3])>, Vec<(u32, fnv_nav::graph::DoorLock)>, Vec<u32>);
type Index = (Vec<(Key, u64, u32)>, Doors);

/// The loaded area: the 5 x 5 exterior cells around a cell of a world, or an interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Ext(u32, i32, i32),
    Int(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NavRequest {
    area: Area,
    route: BTreeSet<Key>,
}

#[cfg(test)]
mod streaming_tests {
    use super::*;

    /// On foot into the next square its paths wait for the streets, but not for ever; into a
    /// building, or somewhere else altogether, they do not.
    #[test]
    fn paths_wait_for_the_streets_on_foot() {
        let mut ai = idle();
        let (here, next) = (Area::Ext(1, 0, 0), Area::Ext(1, 2, 0));
        assert!(!ai.after_the_streets(next, 0.0, true), "nothing in use yet");
        ai.area = Some(here);
        assert!(!ai.after_the_streets(here, 0.0, true));
        assert!(ai.after_the_streets(next, 0.0, false) && !ai.after_the_streets(next, 0.5, false));
        assert!(ai.after_the_streets(next, 2.0, true) && !ai.after_the_streets(next, 4.1, true));
        assert!(!ai.after_the_streets(Area::Int(9), 0.0, true) && !ai.after_the_streets(Area::Ext(2, 2, 0), 0.0, true));
        // Under way already: left to finish.
        ai.ready = Some((NavRequest { area: next, route: BTreeSet::new() }, (NavGraph::default(), 0, 0.0)));
        assert!(!ai.after_the_streets(next, 1.0, true));
    }

    fn idle() -> GameAi {
        GameAi {
            pieces: std::sync::Arc::new(Pieces {
                bin: PathBuf::new(), index: HashMap::new(), teleports: HashMap::new(),
                positions: HashMap::new(), locks: Vec::new(), disabled: Vec::new(), locked_in_place: Default::default(),
            }),
            area: None, pending: None, ready: None, nav: NavGraph::default(),
            route: BTreeSet::new(), wanted_route: BTreeSet::new(),
            linked: BTreeSet::new(), level_check: 0.0, long_walk_tried: Default::default(), stalls: Default::default(), stall_check: 0.0,
            ai: fnv_ai::Ai::new(fnv_ai::AiConfig::default()), cannot_walk: Default::default(), player_at: None, held: Default::default(),
            admit_queue: Vec::new(), admit_arriving: false, widths: Default::default(), placed: None, doors_seen: None, doors_check: 0.0, admit_added: 0, admit_arrived: 0,
            on_foot: Default::default(), leaving: Vec::new(), no_way: Default::default(), put_by_script: Default::default(), ways: None,
        }
    }

    #[test]
    fn cell_changes_keep_the_inflight_worker() {
        let mut ai = idle();
        let (tx, rx) = std::sync::mpsc::channel();
        let first = Area::Ext(1, 0, 0);
        ai.pending = Some((NavRequest { area: first, route: BTreeSet::new() }, rx));
        for x in 1..20 {
            assert!(!ai.want(Area::Ext(1, x, 0)));
            assert_eq!(ai.pending.as_ref().unwrap().0.area, first);
        }
        // The requested result becomes usable without launching a duplicate worker.
        tx.send((NavGraph::default(), 0, 0.0)).unwrap();
        assert!(ai.want(first));
        assert!(ai.pending.is_none());
        assert!(ai.want(first));
        assert!(ai.pending.is_none());
    }

    #[test]
    fn returning_to_loaded_area_discards_the_old_result() {
        let mut ai = idle();
        let home = Area::Int(1);
        ai.area = Some(home);
        let (tx, rx) = std::sync::mpsc::channel();
        ai.pending = Some((NavRequest { area: Area::Int(2), route: BTreeSet::new() }, rx));
        tx.send((NavGraph::default(), 0, 0.0)).unwrap();
        assert!(!ai.want(home));
        assert!(ai.ready.is_none());
        assert!(ai.pending.is_none());
        assert_eq!(ai.area, Some(home));
    }

    #[test]
    fn stale_ready_graph_cannot_be_entered() {
        let mut ai = idle();
        ai.ready = Some((NavRequest { area: Area::Int(2), route: BTreeSet::new() }, (NavGraph::default(), 0, 0.0)));
        let (_tx, rx) = std::sync::mpsc::channel();
        ai.pending = Some((NavRequest { area: Area::Int(3), route: BTreeSet::new() }, rx));
        assert!(!ai.want(Area::Int(3)));
        assert!(ai.ready.is_none());
        assert_eq!(ai.pending.as_ref().unwrap().0.area, Area::Int(3));
    }
}

/// Cells loaded around the player's: uGridsToLoad 5 (two on each side).
const GRID_REACH: i32 = 2;
/// Extra pieces for short Travel packages that leave the loaded area.
const ROUTE_PIECES: usize = 16;
const ROUTE_REACH: i32 = 6;

/// The cooked pieces and door facts, shared with the thread that assembles an area.
struct Pieces {
    bin: PathBuf,
    index: HashMap<Key, (u64, u32)>,
    teleports: HashMap<u32, (u32, [f32; 3], f32, Space)>,
    positions: HashMap<u32, [f32; 3]>,
    locks: Vec<(u32, fnv_nav::graph::DoorLock)>,
    disabled: Vec<u32>,
    /// Every placed door that opens in place and has a lock: found once, by the first area's
    /// thread (all the game's placed references are gone over).
    locked_in_place: std::sync::OnceLock<Vec<fnv_nav::doors::InPlaceDoor>>,
}

/// What the game's placed doors are read from.
type Placed = (&'static fnv_sim::RefTable, &'static fnv_sim::FormStore, &'static fnv_game::GameData);

/// Door `r` as it stands, if it opens in place (no load door) and its size is known.
fn door_in_place((refs, forms, data): Placed, r: u32) -> Option<fnv_nav::doors::InPlaceDoor> {
    let p = refs.get(FormId(r))?;
    if p.teleport().is_some() || forms.sig(p.base).as_ref() != Some(b"DOOR") {
        return None;
    }
    let b = data.object_bounds.get(&p.base)?.map(f32::from);
    let cell = p.cell?;
    Some(fnv_nav::doors::InPlaceDoor {
        door: r,
        space: refs.world_of(cell).map_or(Space::Interior(cell.0), |w| Space::World(w.0)),
        position: p.pos,
        rotation: placed_rotation(p.rot),
        scale: p.scale.filter(|s| *s > 0.0).unwrap_or(1.0),
        bounds: ([b[0], b[1], b[2]], [b[3], b[4], b[5]]),
    })
}

fn doors_with_locks(placed: Placed) -> Vec<fnv_nav::doors::InPlaceDoor> {
    placed.0.refs.values().filter(|p| p.lock.is_some()).filter_map(|p| door_in_place(placed, p.id.0)).collect()
}

/// A placement's angles as the game turns them (x, then y, then z, each clockwise), rows the
/// model's axes in the world (`fnv_world::transform::ref_rotation`).
fn placed_rotation(a: [f32; 3]) -> [f32; 9] {
    let ((sx, cx), (sy, cy), (sz, cz)) = ((-a[0]).sin_cos(), (-a[1]).sin_cos(), (-a[2]).sin_cos());
    [
        cy * cz, -cy * sz, sy,
        cx * sz + sx * sy * cz, cx * cz - sx * sy * sz, -sx * cy,
        sx * sz - cx * sy * cz, sx * cz + cx * sy * sz, cx * cy,
    ]
}

/// The most interiors taken in behind an area's doors (memory on the Vita) [design].
const LINKED_INTERIORS: usize = 16;

fn cell_of(p: [f32; 3]) -> (i32, i32) {
    ((p[0] / 4096.0).floor() as i32, (p[1] / 4096.0).floor() as i32)
}

impl Pieces {
    /// The places behind an area's doors, as piece keys: for the 5 x 5 cells, the
    /// interiors whose doors open into them; for an interior, the cells (3 x 3) around
    /// where its doors lead outside and the interiors they lead into. A door's partner
    /// says where the door itself stands (it leads into the door's own place).
    fn linked(&self, area: Area) -> BTreeSet<Key> {
        let mut out = BTreeSet::new();
        let own = |d: &u32| self.teleports.get(d).map(|t| t.3);
        match area {
            Area::Ext(w, x, y) => {
                for (to, pos, _, space) in self.teleports.values() {
                    let (cx, cy) = cell_of(*pos);
                    if *space != Space::World(w) || (cx - x).abs() > GRID_REACH || (cy - y).abs() > GRID_REACH {
                        continue;
                    }
                    // This door leads out here: it stands in the interior its partner leads into.
                    if let Some(Space::Interior(c)) = own(to) {
                        out.insert((0, 0, 0, c));
                    }
                }
                while out.len() > LINKED_INTERIORS {
                    let last = *out.iter().next_back().unwrap();
                    out.remove(&last);
                }
            }
            Area::Int(c) => {
                for (to, pos, _, space) in self.teleports.values() {
                    // A door of this interior: its partner leads in here. Where it leads:
                    if own(to) != Some(Space::Interior(c)) {
                        continue;
                    }
                    match space {
                        Space::World(w) => {
                            let (cx, cy) = cell_of(*pos);
                            for dy in -1..=1 {
                                for dx in -1..=1 {
                                    out.insert((*w, cx + dx, cy + dy, 0));
                                }
                            }
                        }
                        Space::Interior(o) if *o != c => {
                            out.insert((0, 0, 0, *o));
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    /// The pieces of an area and of the places behind its doors, read from `nvf.bin`.
    fn read(&self, request: &NavRequest) -> Vec<Piece> {
        let area = request.area;
        let mut keys: Vec<Key> = match area {
            Area::Int(c) => vec![(0, 0, 0, c)],
            Area::Ext(w, x, y) => (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (w, x + dx, y + dy, 0))).collect(),
        };
        for k in self.linked(area) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys.extend(request.route.iter().copied());
        let Ok(mut f) = std::fs::File::open(&self.bin) else { return Vec::new() };
        let mut out = Vec::new();
        for k in keys {
            let Some(&(off, len)) = self.index.get(&k) else { continue };
            let mut buf = vec![0u8; len as usize];
            if f.seek(SeekFrom::Start(off)).is_err() || f.read_exact(&mut buf).is_err() {
                continue;
            }
            if let Ok(p) = fnv_snap::from_slice::<Piece>(&buf) {
                out.push(p);
            }
        }
        out
    }

    /// The way from a place to another far off: through the doors between, over the cooked
    /// net (`nav/net.bin`) of the worlds on the way, straight through rooms (whose ground the
    /// Vita has only while the player is in them).
    fn way(&self, from: Place, to: Place, world: &mut Option<nvv_game::roadnet::World>) -> Option<Journey> {
        use crate::onfoot::ground;
        /// A walk in the open this short needs no net.
        const SHORT: f32 = 2500.0;
        let shut: std::collections::HashSet<u32> = self.locks.iter().map(|l| l.0).chain(self.disabled.iter().copied()).collect();
        let doors: Vec<journey::Door> = self
            .teleports
            .iter()
            .filter_map(|(&r, &(other, out, heading, to))| {
                // Where a door stands is what its other side leads to.
                let of = self.teleports.get(&other)?;
                // (And one stands in front of it where one comes out of that side.)
                Some(journey::Door { r, ground: ground(of.3), at: Vec3::from(of.1), to: ground(to), out: Vec3::from(out), heading, shut: shut.contains(&r) || shut.contains(&other) })
            })
            .collect();
        let hops = journey::through(&doors, (ground(from.space), Vec3::from(from.pos)), (ground(to.space), Vec3::from(to.pos)));
        let Some(hops) = hops else {
            crate::info!("On foot: no doors lead from {:?} to {:?}", from.space, to.space);
            return None;
        };
        let mut net = std::fs::File::open(self.bin.with_file_name("net.bin")).ok().map(|f| std::io::BufReader::with_capacity(16 * 1024, f));
        let mut legs = Vec::new();
        let (mut at, mut here) = (Vec3::from(from.pos), ground(from.space));
        for door in hops.iter().map(|d| Some(*d)).chain([None]) {
            let end = door.map_or(Vec3::from(to.pos), |d| d.at);
            let points = match here {
                Ground::World(w) if at.distance(end) > SHORT => {
                    let net = net.as_mut()?;
                    if world.as_ref().is_none_or(|k| k.id != w) {
                        *world = nvv_game::roadnet::World::read(net, w).ok().flatten();
                    }
                    let way = world.as_ref().and_then(|k| nvv_game::roadnet::route(net, k, at, end).ok().flatten());
                    if way.is_none() {
                        crate::info!("On foot: the ways of {w:08X} do not join ({:.0}, {:.0}, {:.0}) and ({:.0}, {:.0}, {:.0})", at.x, at.y, at.z, end.x, end.y, end.z);
                    }
                    way?
                }
                _ => vec![at, end],
            };
            legs.push(Leg { ground: here, points, door });
            if let Some(d) = door {
                (at, here) = (d.out, d.to);
            }
        }
        Journey::new(legs)
    }

    /// The nav graph of an area: its pieces assembled, doors joined and placed, locks.
    fn assemble(&self, request: &NavRequest) -> (NavGraph, usize) {
        let pieces = self.read(request);
        let input: Vec<(&NavMeshRecord, Option<u32>, Option<Space>)> = pieces.iter().flatten().map(|(r, c, s)| (r, *c, *s)).collect();
        let mut nav = NavGraph::assemble(&input);
        nav.join_doors(&input, |d| self.teleports.get(&d).copied());
        nav.place_doors(|d| self.positions.get(&d).copied());
        for &(d, l) in &self.locks {
            nav.door_locks.insert(d, l);
        }
        nav.disabled_doors = self.disabled.iter().copied().collect();
        (nav, pieces.len())
    }
}

/// How many of a new area's actors are given to the AI in the frame it is entered, the
/// rest a few each frame after (`ADMIT_PER_FRAME`).
const ADMIT_FIRST: usize = 4;
/// Microseconds of it after which the next waits for the next frame.
const ADMIT_US: u64 = 8_000;
/// How many join each frame after that. Each one's walk is planned as it joins, so this
/// is the knob that keeps a new area off the frame budget.
pub const ADMIT_PER_FRAME: usize = 3;

/// Seconds for a crossing's streets to be asked for, and the most a graph waits for them.
const STREETS_START: f32 = 0.4;
const STREETS_MOST: f32 = 4.0;

pub struct GameAi {
    pieces: std::sync::Arc<Pieces>,
    pub area: Option<Area>,
    /// An area being assembled on its thread (it took 0.1-1.5 s on the Vita's main thread,
    /// 2026-11-28): the graph, its piece count and the milliseconds it took.
    pending: Option<(NavRequest, std::sync::mpsc::Receiver<(NavGraph, usize, f32)>)>,
    /// An assembled graph waiting to go in use.
    ready: Option<(NavRequest, (NavGraph, usize, f32))>,
    nav: NavGraph,
    route: BTreeSet<Key>,
    wanted_route: BTreeSet<Key>,
    /// The places behind the area's doors (piece keys, [`Pieces::linked`]).
    linked: BTreeSet<Key>,
    /// Seconds to the next look at who is where (process levels).
    level_check: f32,
    /// Actors already put where their long walk was going (or tried) since the area was
    /// entered: tried once each, not at every look (a path found every half second).
    long_walk_tried: std::collections::HashSet<FormId>,
    /// Those a quest waits for who get nowhere on their walk (`help_stalled`), and the
    /// seconds since the last look.
    stalls: nvv_game::stall::Stalls,
    stall_check: f32,
    pub ai: fnv_ai::Ai,
    /// Actors with no walk or run clip (the ravens, the turrets, the spore plants, Mr.
    /// House): handed to the AI rooted, so no package, sandbox or push moves them; their
    /// scripts still run [NVForever actor-behaviour.md: the ravens slid about their sandbox
    /// in the idle pose; the owner saw them sit still in the game, `Ai::root`].
    pub cannot_walk: std::collections::HashSet<u32>,
    /// Where the player stands, when on their feet: nobody walks into them or stays in them.
    pub player_at: Option<[f32; 3]>,
    /// Actors held where they are while New Vitas plays a clip that moves them (getting
    /// off furniture): their feet and heading, put back after each AI step.
    pub held: std::collections::HashMap<u32, ([f32; 3], f32)>,
    /// Actors of the new area still to be given to the AI, a few each frame (`admit`).
    /// Admitting a whole area at once planned every walker's path in one frame: 425 paths
    /// and 1.6 seconds of it, the worst stall in the log (device log 2026-12-17).
    admit_queue: Vec<FormId>,
    /// Whether the player walked in (the queued ones are put at their package's place).
    admit_arriving: bool,
    /// How wide each creature is (its radius), told as it is drawn; a person's otherwise.
    pub widths: std::collections::HashMap<u32, f32>,
    /// The game's placed references, once told ([`GameAi::placed_in`]).
    placed: Option<Placed>,
    /// The world's lock and presence serials the graph's doors were last brought in line
    /// with, and the seconds since the last look at who is there.
    doors_seen: Option<(u64, u64)>,
    doors_check: f32,
    /// What the area's admission has done so far, for its line in the log.
    admit_added: usize,
    admit_arrived: usize,
    /// Those `crate::onfoot` takes along: held rooted by the AI, never put at the end of
    /// their trip here.
    pub on_foot: std::collections::HashSet<FormId>,
    /// Those left behind on a trip (package, where to), for `crate::onfoot` to walk there.
    pub leaving: Vec<(FormId, FormId, Place)>,
    /// Those no way was found for: put at the end of their trip once the player is gone.
    pub no_way: std::collections::HashSet<FormId>,
    /// Whom scripts have put somewhere (MoveTo) since the world side last asked
    /// ([`GameAi::script_moves`]).
    put_by_script: BTreeSet<FormId>,
    /// The thread that finds the ways, once one is asked for.
    ways: Option<std::sync::mpsc::Sender<WayAsked>>,
}

/// A way asked of the thread that finds them: from where to where, and who waits for it.
type WayAsked = (Place, Place, std::sync::mpsc::Sender<Option<Journey>>);

impl GameAi {
    /// Reads the pieces' index and the door facts (100 KiB); None without them.
    pub fn load(cooked: &Path) -> Option<GameAi> {
        let dir = cooked.join("nav");
        let bytes = std::fs::read(dir.join("nvf.idx")).ok()?;
        let (entries, (tele, pos, locks, disabled)): Index = fnv_snap::from_slice(&bytes).ok()?;
        let pieces = Pieces {
            bin: dir.join("nvf.bin"),
            index: entries.into_iter().map(|(k, o, n)| (k, (o, n))).collect(),
            teleports: tele.into_iter().map(|(d, to, a, h, s)| (d, (to, a, h, s))).collect(),
            positions: pos.into_iter().collect(),
            locks,
            disabled,
            locked_in_place: Default::default(),
        };
        Some(GameAi { pieces: std::sync::Arc::new(pieces), area: None, pending: None, ready: None, nav: NavGraph::default(), route: BTreeSet::new(), wanted_route: BTreeSet::new(), linked: BTreeSet::new(), level_check: 0.0, long_walk_tried: Default::default(), stalls: Default::default(), stall_check: 0.0, ai: fnv_ai::Ai::new(fnv_ai::AiConfig::default()), cannot_walk: Default::default(), player_at: None, held: Default::default(), admit_queue: Vec::new(), admit_arriving: false, widths: Default::default(), placed: None, doors_seen: None, doors_check: 0.0, admit_added: 0, admit_arrived: 0, on_foot: Default::default(), put_by_script: BTreeSet::new(), leaving: Vec::new(), no_way: Default::default(), ways: None })
    }

    /// Where package `p` sends `a` that it is not yet (`None`: nowhere, or already there): a
    /// Travel or an Escort somewhere else, or any whose place is on another ground.
    pub fn sent_to(g: &fnv_game::Game<'static>, a: FormId, p: FormId) -> Option<Place> {
        let def = g.package_def(&p)?;
        let dest = match def.location.map(|l| l.kind) {
            Some(LocationKind::NearReference(r)) => r,
            Some(LocationKind::NearLinked) => g.world.placed.get(a).and_then(|r| r.linked),
            _ => None,
        }?;
        // Not to an actor (a follower's package keeps it by someone).
        if dest == FormId::PLAYER_REF || g.world.placed.get(dest).is_some_and(|p| g.data.actors.contains_key(&p.base)) {
            return None;
        }
        let to = fnv_ai::goal::place_of_ref(g, dest)?;
        let at = fnv_ai::goal::place_of_ref(g, a);
        if at.is_some_and(|at| at.space == to.space && Vec3::from(at.pos).distance(Vec3::from(to.pos)) < 256.0) {
            return None;
        }
        (matches!(def.ty, PackageType::Travel | PackageType::Escort) || at.is_none_or(|at| at.space != to.space)).then_some(to)
    }

    /// Puts `a` at `to` while nobody looks, and where that is. Not on top of someone already
    /// standing there: the package's place is a marker, often one another actor's package
    /// names too, and the original's walker stops short of it, inside the location's radius.
    /// Doctor Li's trip to the Citadel (MQ06LiToCitadelBailey) ends at the Bailey marker Elder
    /// Lyons is moved to: put on it, she stood inside him, his body in front of hers, and could
    /// not be talked to (2026-12-11).
    pub fn put_there(g: &mut fnv_game::Game<'static>, a: FormId, to: Place, heading: f32) -> [f32; 3] {
        let cell = match to.space {
            Space::Interior(c) => Some(FormId(c)),
            Space::World(w) => g.world.placed.world_cell_at(FormId(w), to.pos),
        };
        let pos = to.pos;
        let space_of = |c: Option<FormId>| c.map(|c| g.world.placed.world_of(c).unwrap_or(c));
        let here_space = space_of(cell);
        let others: Vec<[f32; 3]> = g
            .extra
            .keys()
            .filter(|&&o| o != a && g.present(o) && !g.is_dead(o))
            .filter_map(|&o| g.world.peek(o).filter(|st| space_of(st.cell) == here_space).map(|st| st.pos))
            .collect();
        let crowded = |p: [f32; 3]| others.iter().any(|o| (o[0] - p[0]).hypot(o[1] - p[1]) < ARRIVAL_ROOM && (o[2] - p[2]).abs() < 128.0);
        let mut at = pos;
        if crowded(pos) {
            // Towards the player first (open ground the player stands on), then round.
            let player = g.world.peek(FormId::PLAYER_REF).filter(|st| space_of(st.cell) == here_space).map(|st| st.pos);
            let first = player.map_or(0.0, |p| (p[1] - pos[1]).atan2(p[0] - pos[0]));
            let step = ARRIVAL_ROOM * 1.25;
            if let Some(p) = (0..8).map(|k| first + k as f32 * std::f32::consts::FRAC_PI_4).map(|h| [pos[0] + step * h.cos(), pos[1] + step * h.sin(), pos[2]]).find(|p| !crowded(*p)) {
                at = p;
            }
        }
        let _ = g.set_actor_place(a, cell, at, heading);
        at
    }

    /// Whether a place is on the graph the AI walks on now.
    pub fn on_graph(&self, p: Place) -> bool {
        match p.space {
            Space::World(w) => self.reaches(w, Vec3::from(p.pos)),
            Space::Interior(c) => self.area == Some(Area::Int(c)) || self.linked.contains(&(0, 0, 0, c)),
        }
    }

    /// Whether the graph is made to reach `to` for `actor`'s trip (`plan_travel`).
    pub fn will_reach(&self, actor: FormId, to: Place) -> bool {
        let (Some(Area::Ext(w, cx, cy)), Some(a)) = (self.area, self.ai.agents.get(&actor)) else { return false };
        let ((tx, ty), (fx, fy)) = (cell_of(to.pos), cell_of(a.walker.feet));
        let far = (tx - cx).abs().max((ty - cy).abs()).max((tx - fx).abs()).max((ty - fy).abs());
        to.space == Space::World(w) && a.walker.space == to.space && far <= ROUTE_REACH && self.wanted_route.len() < ROUTE_PIECES && self.pieces.index.contains_key(&(w, tx, ty, 0))
    }

    /// Where the AI has an actor now.
    pub fn place_here(&self, id: FormId) -> Option<Place> {
        self.ai.agents.get(&id).map(|a| Place { space: a.walker.space, pos: a.walker.feet })
    }

    /// The way from a place to another far off, over the cooked net and through the doors
    /// between, once the thread that looks for them has it (None: there is none).
    pub fn way_between(&mut self, from: Place, to: Place) -> std::sync::mpsc::Receiver<Option<Journey>> {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.ways.is_none() {
            let (ask, asked) = std::sync::mpsc::channel::<WayAsked>();
            let pieces = self.pieces.clone();
            let spawned = std::thread::Builder::new().name("nv_ways".into()).stack_size(512 * 1024).spawn(move || {
                crate::cpu::beside();
                // The world last walked over is kept for the next who asks, and let go once
                // nobody has for a while.
                let mut world: Option<nvv_game::roadnet::World> = None;
                loop {
                    match asked.recv_timeout(std::time::Duration::from_secs(if world.is_some() { 90 } else { 86_400 })) {
                        Ok((from, to, tell)) => drop(tell.send(pieces.way(from, to, &mut world))),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => world = None,
                        Err(_) => break,
                    }
                }
            });
            if spawned.is_ok() {
                self.ways = Some(ask);
            }
        }
        // (No thread: who asked hears that there is no way.)
        if let Some(ask) = &self.ways {
            if ask.send((from, to, tx)).is_err() {
                self.ways = None;
            }
        }
        rx
    }

    /// The way over the loaded ground from a place to another on it, corner by corner.
    pub fn ground_way(&self, space: Space, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
        let at = |p: Vec3| Place { space, pos: p.to_array() };
        let params = fnv_nav::PathParams { doors: false, radius: 40.0, max_expanded: 12_000, ..Default::default() };
        let path = self.nav.find_path(at(from), at(to), &params).ok().filter(|p| p.goal_snap < 200.0)?;
        Some(path.legs.iter().flat_map(|l| l.points.iter().copied().map(Vec3::from)).collect())
    }

    /// The loaded ground at `p`, or up to `off` above or below it.
    pub fn ground_at(&self, space: Space, p: Vec3, off: f32) -> Option<Vec3> {
        let t = self.nav.locate(space, p.to_array(), off)?;
        Some(Vec3::new(p.x, p.y, self.nav.height_on(t, p.x, p.y)))
    }

    /// The loaded ground nearest to `p`.
    pub fn nearest_ground(&self, space: Space, p: Vec3, off: f32) -> Option<Vec3> {
        self.nav.nearest(space, p.to_array(), off).map(|(_, p)| Vec3::from(p))
    }

    /// One held rooted is at `feet` now, `moving` on its way there (`crate::onfoot`).
    pub fn stand_at(&mut self, id: FormId, space: Space, feet: [f32; 3], heading: f32, moving: bool) {
        let Some(a) = self.ai.agents.get_mut(&id) else { return };
        let w = &mut a.walker;
        (w.space, w.feet, w.heading, w.tri, w.moving) = (space, feet, heading, fnv_nav::graph::NONE, moving);
        a.activity = if moving { fnv_ai::Activity::Travelling } else { fnv_ai::Activity::There };
    }

    /// One no longer taken along: the AI has it back, its package begun afresh from where it
    /// stands.
    pub fn unroot(&mut self, g: &mut fnv_game::Game<'static>, id: FormId) {
        match self.ai.agents.get_mut(&id) {
            Some(a) => {
                a.rooted = self.cannot_walk.contains(&id.0);
                let _ = self.put_back(g, id);
            }
            None => drop(g.unblock_packages_of(id)),
        }
    }

    pub fn pieces(&self) -> usize {
        self.pieces.index.len()
    }

    /// The places behind `area`'s doors (for whoever lists the actors to walk).
    pub fn linked_for(&self, area: Area) -> BTreeSet<(u32, i32, i32, u32)> {
        self.pieces.linked(area)
    }

    /// Whether an actor drawn in `place` at `pos` stands in one of `linked`.
    pub fn in_linked(linked: &BTreeSet<(u32, i32, i32, u32)>, place: nvv_cooked::interiors::Place, pos: [f32; 3]) -> bool {
        use nvv_cooked::interiors::Place;
        match place {
            Place::Interior(c) => linked.contains(&(0, 0, 0, c)),
            Place::Exterior(w) => {
                let (x, y) = cell_of(pos);
                linked.contains(&(w, x, y, 0))
            }
        }
    }

    /// Where the AI has an actor now: an interior, or a worldspace.
    pub fn place_of(&self, r: u32) -> Option<nvv_cooked::interiors::Place> {
        use nvv_cooked::interiors::Place;
        match self.ai.agents.get(&FormId(r))?.walker.space {
            Space::Interior(c) => Some(Place::Interior(c)),
            Space::World(w) => Some(Place::Exterior(w)),
        }
    }

    /// Each walker's process level by where it is (`fnv_ai::process`): high in the loaded
    /// area, every frame when its walk leads into it, else the low process (now and then)
    /// [after NVForever's engine, residents.rs `process_levels`]. Lines for the log (only
    /// the first few changes).
    fn levels(&mut self, g: &mut fnv_game::Game<'static>) -> Vec<String> {
        let Some(loaded) = self.ai.loaded().cloned() else { return Vec::new() };
        let mut out = Vec::new();
        let ids: Vec<FormId> = self.ai.agents.keys().copied().collect();
        for id in ids {
            let Some(a) = self.ai.agents.get(&id) else { continue };
            let high = loaded.holds(a.walker.space, a.walker.feet);
            let coming = !high
                && a.activity == fnv_ai::Activity::Travelling
                && a.walker.follower.as_ref().is_some_and(|f| f.path.legs.iter().skip(f.leg).any(|l| l.points.iter().any(|p| loaded.holds(l.space, *p))));
            let level = if high {
                fnv_ai::ProcessLevel::High
            } else if coming {
                fnv_ai::ProcessLevel::Coming
            } else {
                fnv_ai::ProcessLevel::MidHigh
            };
            let changed = self.ai.set_level(g, id, level);
            // A long walk into the loaded area from far off, out of sight: it is there
            // already, as the original's low process would have walked it long before
            // (Roy Phillips set off from Warrington Station only once the player reached
            // Tenpenny's gate, his argument at the gate a package of his from the start,
            // and arrived 85 s later; 2026-12-07).
            if changed && matches!(level, fnv_ai::ProcessLevel::Coming) && self.long_walk_tried.insert(id) {
                let far = self.ai.agents.get(&id).is_some_and(|a| {
                    a.walker.follower.as_ref().and_then(|f| f.destination()).is_some_and(|d| d.space != a.walker.space || {
                        let (dx, dy) = (d.pos[0] - a.walker.feet[0], d.pos[1] - a.walker.feet[1]);
                        (dx * dx + dy * dy).sqrt() > 3000.0
                    })
                });
                // Not the escape's last guards before Amata's goodbye: they come in after it.
                let held = crate::gameact::escape_guards_held(g).contains(&id);
                if far && !held && self.ai.arrive(g, &self.nav, id, &|_| true).is_some() {
                    out.push(format!("NPC AI: {} was on a long walk here out of sight: put where it was going", g.data.name(id)));
                    continue;
                }
            }
            if changed && out.len() < 4 {
                let what = match level {
                    fnv_ai::ProcessLevel::High => "is in the loaded area",
                    fnv_ai::ProcessLevel::Coming => "is on its way into the loaded area",
                    _ => "walks behind a door (low process)",
                };
                out.push(format!("NPC AI: {} {what}", g.data.name(id)));
            }
        }
        out
    }

    /// Whether `area`'s graph is being assembled, or is and waits to go in use.
    fn building(&self, area: Area) -> bool {
        self.pending.as_ref().map(|p| p.0.area).or(self.ready.as_ref().map(|r| r.0.area)) == Some(area)
    }

    /// Whether `area`'s graph is better asked for later, `waited` seconds since it was first
    /// due and with streets coming in (`busy`): on foot from one square to the next, where the
    /// graph in use still reaches two squares ahead. The two at once cost 6 to 12 ticks of 30
    /// to 200 ms at a crossing, streets alone none to three, a graph alone none, and the graph
    /// took 3 s beside them against 0.3 to 0.9 (device log 2026-12-25).
    pub fn after_the_streets(&self, area: Area, waited: f32, busy: bool) -> bool {
        let on_foot = matches!((self.area, area), (Some(Area::Ext(a, ..)), Area::Ext(b, ..)) if a == b) && self.area != Some(area);
        on_foot && !self.building(area) && (waited < STREETS_START || (busy && waited < STREETS_MOST))
    }

    /// The player is in `area`: its graph is assembled on a thread of its own when it is
    /// not the one in use or on its way. Returns whether one is ready to put in use
    /// ([`GameAi::enter`]).
    pub fn want(&mut self, area: Area) -> bool {
        // Drain the current worker before starting another. Dropping its receiver
        // does not stop it: rapid cell changes used to build several graphs at once.
        self.take_ready();
        let route = if self.area == Some(area) { &self.wanted_route } else { &BTreeSet::new() };
        if self.ready.as_ref().is_some_and(|r| r.0.area != area || &r.0.route != route) {
            self.ready = None;
        }
        if self.area == Some(area) && &self.route == route {
            self.ready = None;
            return false;
        }
        if self.pending.is_none() && self.ready.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let pieces = self.pieces.clone();
            let request = NavRequest { area, route: route.clone() };
            let worker_request = request.clone();
            let placed = self.placed;
            let spawned = std::thread::Builder::new().name("nv_navarea".into()).stack_size(512 * 1024).spawn(move || {
                crate::cpu::beside();
                let t = crate::now_us();
                if let Some(p) = placed {
                    pieces.locked_in_place.get_or_init(|| doors_with_locks(p));
                }
                let (nav, n) = pieces.assemble(&worker_request);
                let _ = tx.send((nav, n, (crate::now_us() - t) as f32 / 1000.0));
            });
            if spawned.is_ok() {
                self.pending = Some((request, rx));
            } else if self.area == Some(area) {
                self.wanted_route.clone_from(&self.route);
            }
        }
        self.ready.is_some()
    }

    /// Whether the pending area's graph has arrived (kept for [`GameAi::enter`]).
    fn take_ready(&mut self) -> bool {
        if self.ready.is_some() {
            return true;
        }
        let Some((_, rx)) = &self.pending else { return false };
        match rx.try_recv() {
            Ok(r) => {
                let (request, _) = self.pending.take().unwrap();
                self.ready = Some((request, r));
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.pending = None;
                false
            }
        }
    }

    /// Whoever a script has put somewhere goes on from there. Nothing asked the game for
    /// these: one who walked near the player stayed where it was, and its old place was
    /// written over the script's on the next change of area. The gate of Paradise Falls
    /// sends Sammy back to the pen as the player goes through it, and he stood outside the
    /// gate for good; the loading screen holds the walkers still, so the change of area always
    /// came first (played through here, 2026-12-28).
    fn hear_scripts(&mut self, g: &mut fnv_game::Game<'static>) {
        for (id, ours) in self.ai.moved_by_scripts(g) {
            if ours {
                self.held.remove(&id.0);
            }
            if id != FormId::PLAYER_REF {
                self.put_by_script.insert(id);
            }
        }
    }

    /// Whom scripts have put somewhere since this was last asked, and where they are now.
    pub fn script_moves(&mut self, g: &mut fnv_game::Game<'static>) -> Vec<(u32, Place, f32)> {
        self.hear_scripts(g);
        let mut out = Vec::new();
        for id in std::mem::take(&mut self.put_by_script) {
            let at = match self.ai.agents.get(&id) {
                Some(a) => Some((Place { space: a.walker.space, pos: a.walker.feet }, a.walker.heading)),
                None => fnv_ai::goal::place_of_ref(g, id).map(|p| (p, g.world.peek(id).map_or(0.0, |s| s.rot[2]))),
            };
            if let Some((p, heading)) = at {
                out.push((id.0, p, heading));
            }
        }
        out
    }

    /// A script's StartConversation from what is nobody (an intercom, a voice behind a
    /// door) begins at once. The engine has whoever speaks from afar walk up to the player
    /// first, and these never came: Karen Schenzy did not answer the knock on her door in
    /// Arefu (Blood Ties, played through here 2026-12-28). A line for the log.
    pub fn voices_speak(g: &mut fnv_game::Game<'static>) -> Option<String> {
        if g.walk_up_greets.is_empty() || g.dialogue.is_some() || g.in_menu() {
            return None;
        }
        let who = g.walk_up_greets.keys().copied().find(|&r| g.world.placed.get(r).is_some_and(|p| !g.data.actors.contains_key(&p.base) && !matches!(&p.sig, b"ACHR" | b"ACRE")))?;
        let line = g.walk_up_arrived(who);
        Some(format!("Talk: {} ({:08X}) speaks to the player from where it is{}", g.data.name(who), who.0, if line.is_none() { ", with nothing to say" } else { "" }))
    }

    /// Those the player has never met whom a package sends far off, and who begin or end that
    /// trip here: they are there already, and where. The original's people set off as the
    /// game begins, hours before the player comes by. Met at home and sent on foot from
    /// there, Red, held by the mutants in Germantown since before the player heard of her,
    /// walked out through Big Town as the player came to it, took the way home for being so
    /// near it, and was home and safe (MS01 stage 80, MS01RedToBigTown) before she had been
    /// rescued: the quest could no longer be done (played through here, 2026-12-28). And
    /// whoever goes to Germantown first finds her there.
    fn there_before(&self, g: &mut fnv_game::Game<'static>, loaded: &fnv_ai::LoadedArea) -> Vec<(FormId, Place)> {
        let key = |p: &Place| match p.space {
            Space::Interior(c) => (0, 0, 0, c),
            Space::World(w) => {
                let (x, y) = cell_of(p.pos);
                (w, x, y, 0)
            }
        };
        let about = |p: &Place| loaded.holds(p.space, p.pos) || self.linked.contains(&key(p));
        let mut out = Vec::new();
        for (id, to) in crate::onfoot::unmet() {
            let id = *id;
            if self.ai.agents.contains_key(&id) || self.on_foot.contains(&id) || g.extra.get(&id).is_some_and(|e| e.current_package.is_some()) {
                continue;
            }
            // Where the data puts it, not where a script did.
            let Some(from) = fnv_ai::goal::place_of_ref(g, id) else { continue };
            if g.world.placed.get(id).is_none_or(|p| p.pos != from.pos) {
                continue;
            }
            if !about(&from) && !to.iter().any(|&t| fnv_ai::goal::place_of_ref(g, t).is_some_and(|p| about(&p))) {
                continue;
            }
            if !g.present(id) || g.is_dead(id) {
                continue;
            }
            let Some(p) = g.update_package(id) else { continue };
            if !g.package_def(&p).is_some_and(|d| d.schedule.hour < 0 && crate::onfoot::goes(d)) {
                continue;
            }
            let Some(to) = GameAi::sent_to(g, id, p).filter(|to| to.space != from.space) else { continue };
            // A door away it goes there by itself.
            let own = match from.space {
                Space::Interior(c) => Area::Int(c),
                Space::World(w) => {
                    let (x, y) = cell_of(from.pos);
                    Area::Ext(w, x, y)
                }
            };
            if self.pieces.linked(own).contains(&key(&to)) {
                continue;
            }
            crate::info!("NPC AI: {} was sent off before the player ever came by ({}): there already", g.data.name(id), g.data.name(p));
            out.push((id, to));
        }
        out
    }

    /// The graph assembled for the player's area goes in use, and the AI is given the
    /// actors there that NVForever has present and alive (`actors`: reference, where New
    /// Vitas has it). An actor already walking keeps on from where it is; one gone from the
    /// area is let go. A line for the log.
    ///
    /// `arriving`: the player came by a load door or a fast travel: the actors new to the
    /// AI near the destination are put where their package's walk ends, as the original
    /// shows them (`Ai::arrive`, NVForever fnv-ai arrive.rs: Sunny already behind the
    /// saloon, Boone at his post).
    pub fn enter(&mut self, g: &mut fnv_game::Game<'static>, actors: &[(u32, [f32; 3], bool)], arriving: bool) -> Option<String> {
        let t = crate::now_us();
        let (NavRequest { area, route }, (nav, pieces, ms_nav)) = self.ready.take()?;
        let tris = nav.tris.len();
        self.nav = nav;
        self.area = Some(area);
        self.long_walk_tried.clear();
        self.stalls.clear();
        self.wanted_route = route.clone();
        self.route = route;
        let (space, cells) = match area {
            Area::Int(c) => (Space::Interior(c), Default::default()),
            Area::Ext(w, x, y) => (Space::World(w), (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (x + dx, y + dy))).collect()),
        };
        let loaded = fnv_ai::LoadedArea { space, cells };
        self.linked = self.pieces.linked(area);
        self.hear_scripts(g);
        let shut = self.doors_in_line(g, true);
        // Where `enter`'s time goes: 972 ms of it on entering Megaton, with the admit queue
        // already holding the pathfinding back to a few actors a frame (2026-12-19).
        let t_graph = crate::now_us();
        // (Not those who left before the player ever came: `there_before`.)
        let early = self.there_before(g, &loaded);
        // Who walks here: those in the area and behind its doors, present and alive.
        let here: Vec<u32> = actors
            .iter()
            .filter(|(r, p, behind)| {
                let id = FormId(*r);
                (*behind || loaded.holds(space, *p)) && g.present(id) && !g.is_dead(id) && !early.iter().any(|e| e.0 == id)
            })
            .map(|(r, ..)| *r)
            .collect();
        let gone: Vec<FormId> = self.ai.agents.keys().filter(|a| !here.contains(&a.0)).copied().collect();
        let t_who = crate::now_us();
        // Those left behind on a trip to somewhere else (a Travel package to a place out of
        // the area) get there while the player is away, as the original's low process takes
        // them: Mister Burke, off to Tenpenny Tower once the player takes his job, stood in
        // Moriarty's for good, his walk out of Megaton beyond the AI's graph (2026-12-07).
        // An Escort to a place out of the graph is the same trip: Fallout 3's Dad, off to
        // Rivet City after Vault 112 (MQ05DadToRivetCityStage10ESCORT, or the Travel
        // MQ05DadToRivetCityStage10 when the player won't come), was set aside next to the
        // vault and wandered there for good (device log 2026-12-10).
        // Any other package whose place is in another cell or worldspace than the actor's is
        // a trip too: the scientists' sandboxes inside Project Purity's rotunda (MQ05 stage
        // 27, MQ05DadSandboxPPurityPostMutants) lie two doors from the steps where they
        // waited, out of the AI's graph, so Dad was set aside to wander outside and MQ05
        // could not go on (device log 2026-12-10).
        // They go there on foot (`crate::onfoot`), unless no way was found for them.
        let send_to = GameAi::sent_to;
        let mut sent = early;
        for &a in &gone {
            if self.on_foot.contains(&a) || g.is_dead(a) || !g.present(a) || g.awareness.state(a).in_combat() {
                continue;
            }
            // A package set aside because its place was out of the AI's graph
            // (`Game::block_package`) is chosen again first: Mister Burke's walk to Tenpenny
            // Tower (MS11MisterBurkeTravelTenpenny, MS11 stage 40) could not be planned from
            // Moriarty's, so he took the next package of his list, his bar stool, and was
            // never sent (device log 2026-12-07: still in the saloon 8 hours on).
            let blocked_trip = g.extra.get(&a).is_some_and(|e| e.package_blocked.keys().any(|&p| send_to(&*g, a, p).is_some()));
            if blocked_trip {
                let _ = g.unblock_packages_of(a);
            }
            let Some(package) = g.extra.get(&a).and_then(|e| e.current_package.filter(|_| !e.package_goal_met)) else { continue };
            let Some(to) = send_to(g, a, package) else { continue };
            if self.no_way.remove(&a) {
                sent.push((a, to));
            } else {
                self.leaving.push((a, package, to));
            }
        }
        // Actors far off (not walking for the AI) whose trip ends in this area, the player
        // having come ahead of them: there already, as the original's low process would
        // have walked them. Dad, left at Vault 112 by an older build or a save loaded far
        // from him, never reached the Science Lab where MQ05 waits for him (device log
        // 2026-12-10) [design: the low process's walk is not simulated across the map].
        let gr: &fnv_game::Game<'static> = g;
        let far: Vec<(FormId, bool)> = gr
            .extra
            .iter()
            .filter(|(id, _)| !here.contains(&id.0) && !self.on_foot.contains(*id) && !self.ai.agents.contains_key(*id) && !sent.iter().any(|s| s.0 == **id))
            .filter_map(|(&id, e)| {
                let current = e.current_package.filter(|_| !e.package_goal_met).and_then(|p| send_to(gr, id, p)).is_some_and(|to| loaded.holds(to.space, to.pos));
                let blocked = !current && e.package_blocked.keys().any(|&p| send_to(gr, id, p).is_some_and(|to| loaded.holds(to.space, to.pos)));
                (current || blocked).then_some((id, blocked))
            })
            .collect();
        let mut far_sent = 0;
        for (a, blocked) in far {
            if g.is_dead(a) || !g.present(a) || g.awareness.state(a).in_combat() {
                continue;
            }
            if blocked {
                let _ = g.unblock_packages_of(a);
            }
            let Some(package) = g.extra.get(&a).and_then(|e| e.current_package.filter(|_| !e.package_goal_met)) else { continue };
            let Some(to) = send_to(g, a, package).filter(|to| loaded.holds(to.space, to.pos)) else { continue };
            sent.push((a, to));
            far_sent += 1;
        }
        if far_sent > 0 {
            crate::info!("NPC AI: {far_sent} actor(s) on a trip here from far off put where they were going");
        }
        for (a, to) in sent {
            let heading = g.world.peek(a).map_or(0.0, |st| st.rot[2]);
            let at = GameAi::put_there(g, a, to, heading);
            crate::info!("NPC AI: {} reaches the end of its trip ({:08X}) while out of sight{}", g.data.name(a), a.0, if at != to.pos { ", beside who stands there" } else { "" });
        }
        let t_trips = crate::now_us();
        for a in &gone {
            self.ai.agents.remove(a);
        }
        self.ai.set_loaded(Some(loaded));
        // Those already walking get their new graph now; the rest join a few each frame
        // (`admit`). Admitting a whole area at once planned every walker's path in the one
        // frame: 425 paths and 1.6 seconds of it on entering Megaton, the worst stall in
        // the log (device log 2026-12-17).
        self.admit_queue.clear();
        self.admit_arriving = arriving;
        self.admit_added = 0;
        self.admit_arrived = 0;
        for &r in &here {
            let id = FormId(r);
            // The graph changed under it: on from where it stands.
            if !self.put_back(g, id) {
                self.admit_queue.push(id);
            }
        }
        // Whoever is nearest the player first.
        if let Some(at) = g.world.peek(FormId::PLAYER_REF).map(|p| p.pos) {
            let far: std::collections::HashMap<u32, f32> = actors.iter().map(|(r, p, behind)| (*r, (p[0] - at[0]).hypot(p[1] - at[1]) + if *behind { 1.0e6 } else { 0.0 })).collect();
            self.admit_queue.sort_by(|a, b| far.get(&a.0).copied().unwrap_or(f32::MAX).total_cmp(&far.get(&b.0).copied().unwrap_or(f32::MAX)));
        }
        let t_back = crate::now_us();
        // The first few at once, so whoever stands in front of the player walks straight
        // away; the rest over the frames after (`admit`, from the frame loop).
        self.admit(g, ADMIT_FIRST);
        let t_admit = crate::now_us();
        let (added, arrived, waiting) = (self.admit_added, self.admit_arrived, self.admit_queue.len());
        let _ = self.levels(g);
        let t_levels = crate::now_us();
        self.level_check = 0.5;
        Some(format!(
            "NPC AI: area {area:?}: {pieces} navmesh pieces ({} behind its doors, {} for travel), {tris} triangles, {} doors, {shut} more locked where they stand (assembled on a thread in {ms_nav:.0} ms); {} actors walk ({added} new, {arrived} already at their package's place, {waiting} joining over the next frames, {} let go), in {:.0} ms on the main thread",
            self.linked.len(),
            self.route.len(),
            self.nav.stats.doors,
            self.ai.agents.len(),
            gone.len(),
            (crate::now_us() - t) as f32 / 1000.0
        ) + &{
            let ms = |a: u64, b: u64| b.saturating_sub(a) as f32 / 1000.0;
            format!(
                " [the graph {:.0}, who walks here {:.0}, their trips {:.0}, putting them back {:.0}, the first few {:.0}, levels {:.0} ms]",
                ms(t, t_graph),
                ms(t_graph, t_who),
                ms(t_who, t_trips),
                ms(t_trips, t_back),
                ms(t_back, t_admit),
                ms(t_admit, t_levels)
            )
        })
    }

    /// Gives the next few of a new area's actors to the AI (`enter` queues them). Each
    /// one's walk is planned as it joins, so admitting an area's worth at once was 1.6
    /// seconds of pathfinding in a single frame; a few a frame costs nothing anyone can
    /// see, the actors furthest off simply set out a fraction of a second later.
    pub fn admit(&mut self, g: &mut fnv_game::Game<'static>, budget: usize) -> Option<String> {
        if self.admit_queue.is_empty() {
            return None;
        }
        let Some(area) = self.area else {
            self.admit_queue.clear();
            return None;
        };
        let space = match area {
            Area::Int(c) => Space::Interior(c),
            Area::Ext(w, ..) => Space::World(w),
        };
        // One at a time, and no more in this frame once some milliseconds went: four together
        // held it 959 ms on fast travelling to Megaton (each put where its package has it by
        // then, 150 to 250 ms; device log 2026-12-24).
        let began = crate::now_us();
        for _ in 0..budget {
            if self.admit_queue.is_empty() || crate::now_us() - began > ADMIT_US {
                break;
            }
            let id = self.admit_queue.remove(0);
            self.admit_one(g, id, space, area);
        }
        self.admit_queue.is_empty().then(|| {
            format!(
                "NPC AI: the area's actors all walk now ({} new, {} already at their package's place)",
                self.admit_added, self.admit_arrived
            )
        })
    }

    fn admit_one(&mut self, g: &mut fnv_game::Game<'static>, id: FormId, space: Space, area: Area) {
        // Dead, gone or already walking since the area was entered.
        if self.ai.agents.contains_key(&id) || !g.present(id) || g.is_dead(id) || self.ai.add(g, id).is_err() {
            return;
        }
        self.admit_added += 1;
        if self.cannot_walk.contains(&id.0) || self.on_foot.contains(&id) {
            self.ai.root(g, id);
            return;
        }
        // Already where their package has them, on a trip of the player's.
        if self.admit_arriving {
            let linked = self.linked.clone();
            let loaded = fnv_ai::LoadedArea { space, cells: match area {
                Area::Int(_) => Default::default(),
                Area::Ext(_, x, y) => (-GRID_REACH..=GRID_REACH).flat_map(|dx| (-GRID_REACH..=GRID_REACH).map(move |dy| (x + dx, y + dy))).collect(),
            } };
            let near = |p: fnv_nav::Place| {
                loaded.holds(p.space, p.pos) || match p.space {
                    Space::Interior(c) => linked.contains(&(0, 0, 0, c)),
                    Space::World(w) => {
                        let (x, y) = cell_of(p.pos);
                        linked.contains(&(w, x, y, 0))
                    }
                }
            };
            if self.ai.arrive(g, &self.nav, id, &near).is_some() {
                self.admit_arrived += 1;
            }
        }
    }

    /// Brings the graph's doors in line with the game's, as NVForever's engine does each
    /// frame (`residents.rs`, `switch_navmeshes`): which load doors are in the world (a
    /// script's Enable, an enable parent's), which are locked now, and the locked ones that
    /// open in place, which close the way to whoever has no key. How many of those there are.
    ///
    /// `fresh`: a new graph, whose doors are as the plugins place them. Nothing did this, so
    /// a door a quest unlocked stayed shut to every walk, one it took away was walked
    /// through, nobody's own locked door was open to them, and a locked door inside a place
    /// was no door at all: Roy Phillips, sent home from Tenpenny Tower's gate, went through
    /// the tower's lobby and its back door, the shortest way to Warrington Station but for
    /// the locked MS12AccessDoorRef behind it (owner and device log 2026-12-25).
    fn doors_in_line(&mut self, g: &mut fnv_game::Game<'static>, fresh: bool) -> usize {
        const LOOK: f32 = 0.25;
        let seen = (g.world.lock_serial(), g.world.presence_serial());
        let (locks, there) = match self.doors_seen.filter(|_| !fresh) {
            Some(was) => (was.0 != seen.0, was.1 != seen.1 && self.doors_check >= LOOK),
            None => (true, true),
        };
        if !locks && !there {
            return 0;
        }
        let was = self.doors_seen;
        self.doors_check = 0.0;
        if fresh {
            let doors = self.locked_in_place(g);
            self.nav.set_in_place_doors(doors, |_| None);
            // The authored locks of the whole world came with the pieces: this graph's only.
            let here = self.nav.door_refs();
            self.nav.door_locks.retain(|d, _| here.binary_search(d).is_ok());
        }
        let mut again: Vec<FormId> = Vec::new();
        if there {
            let states: Vec<(u32, bool)> = self.nav.door_refs().into_iter().filter(|&d| g.world.is_enabled(FormId(d)).is_ok()).map(|d| (d, g.present(FormId(d)))).collect();
            let changes = self.nav.sync_door_presence(states);
            if !fresh && !changes.is_empty() {
                again.extend(g.unblock_packages());
                again.extend(self.ai.agents.iter().filter(|(_, a)| a.walker.follower.as_ref().is_some_and(|f| f.through_doors(&changes.gone))).map(|(id, _)| *id));
            }
        }
        if fresh {
            // Set here first, so that the engine's own look below finds nothing changed and
            // sends nobody to choose again (`enter` puts them all on the new graph).
            let states: Vec<_> = self
                .nav
                .door_refs()
                .into_iter()
                .map(|d| {
                    let there = g.world.is_enabled(FormId(d)).is_err() || g.present(FormId(d));
                    (d, g.world.lock_of(FormId(d)).filter(|l| l.locked && there).map(|l| fnv_nav::graph::DoorLock { level: l.level, key: l.key.map(|k| k.0) }))
                })
                .collect();
            self.nav.sync_door_locks(states);
        }
        // The engine looks at the locks when their serial has moved, and keeps which doors
        // are locked for whose own they are: a graph of new doors moves it (asking for the
        // lock of nothing does, and changes nothing).
        if was.is_some_and(|w| w.0 == seen.0) || was.is_none() {
            let _ = g.world.lock(FormId(0), None);
        }
        again.extend(self.ai.apply_door_locks(g, &mut self.nav).unwrap_or_default());
        // A load door whose lock is its other side's has that side's owner too, which the
        // engine does not ask: Rivet City's shopkeepers could not go home by the deck door
        // of their own faction (its owner is on RCDoorToUpperDeckRef). Left open, as before.
        let theirs: Vec<u32> = self
            .nav
            .door_locks
            .keys()
            .copied()
            .filter(|&d| {
                let from = g.world.lock_source(FormId(d));
                let owned = |r: FormId| g.ownership(r).is_some_and(|o| !o.from_cell);
                from != FormId(d) && owned(from) && !owned(FormId(d))
            })
            .collect();
        for d in theirs {
            self.nav.door_locks.remove(&d);
        }
        self.doors_seen = Some((g.world.lock_serial(), if there { g.world.presence_serial() } else { was.map_or(0, |w| w.1) }));
        again.sort();
        again.dedup();
        again.retain(|a| self.ai.agents.contains_key(a));
        if !fresh && !again.is_empty() {
            crate::info!("NPC AI: doors changed (locked, unlocked, put in or taken away): {} choose their way again", again.len());
        }
        for id in again.into_iter().filter(|_| !fresh) {
            self.put_back(g, id);
        }
        self.nav.in_place.len()
    }

    /// Nobody stands inside anybody else (`nvv_game::apart`): those of the loaded area who
    /// stand or walk, but on furniture, are moved apart, along the navmesh only.
    fn keep_apart(&mut self, g: &fnv_game::Game<'static>, dt: f32) {
        use glam::Vec2;
        use nvv_game::apart::{separate, Body, PERSON};
        let Some(loaded) = self.ai.loaded().cloned() else { return };
        let bodies: Vec<Body> = self
            .ai
            .agents
            .iter()
            .filter(|(id, a)| a.using.is_none() && loaded.holds(a.walker.space, a.walker.feet) && g.present(**id) && !g.is_dead(**id))
            .map(|(id, a)| {
                let w = &a.walker;
                Body {
                    id: id.0,
                    at: Vec2::new(w.feet[0], w.feet[1]),
                    height: w.feet[2],
                    radius: self.widths.get(&id.0).copied().unwrap_or(PERSON),
                    movable: (!a.rooted || self.on_foot.contains(id)) && !self.held.contains_key(&id.0),
                    going: (a.activity == fnv_ai::Activity::Travelling && w.moving).then(|| Vec2::new(w.heading.sin(), w.heading.cos())),
                }
            })
            // The player, whom nobody moves: an NPC in the way of a door steps out of them.
            .chain(self.player_at.map(|p| Body { id: 0x14, at: Vec2::new(p[0], p[1]), height: p[2], radius: PERSON, movable: false, going: None }))
            .collect();
        for (b, (m, stands)) in bodies.iter().zip(separate(&bodies, dt)) {
            let Some(a) = self.ai.agents.get_mut(&FormId(b.id)) else { continue };
            // At the end of its way and against one who stands there: arrived, beside him.
            if stands && b.going.is_some() {
                if let Some(f) = a.walker.follower.as_mut() {
                    let last = f.path.legs.len().checked_sub(1).filter(|&l| f.leg == l && f.path.legs[l].door.is_none());
                    if let Some(leg) = last.map(|l| &f.path.legs[l]) {
                        let end = leg.points.last().map_or(b.at, |p| Vec2::new(p[0], p[1]));
                        if end.distance(b.at) < 2.0 * b.radius + 16.0 {
                            f.next = leg.points.len();
                        }
                    }
                }
            }
            if m == Vec2::ZERO {
                continue;
            }
            let to = [b.at.x + m.x, b.at.y + m.y, b.height];
            // Only onto the navmesh: a wall or a ledge keeps it where it is.
            if let Some(tri) = self.nav.locate(a.walker.space, to, 64.0) {
                a.walker.feet = [to[0], to[1], self.nav.height_on(tri, to[0], to[1])];
                a.walker.tri = tri;
            }
        }
    }

    /// `actor` goes on from where it stands, its way planned afresh; false when the AI does
    /// not walk it. Its walk is written into the world first: `relocate` starts from the
    /// world's place, which the AI does not write every step (the NPCs jumped back a few
    /// steps at each new area, 2026-11-28).
    fn put_back(&mut self, g: &mut fnv_game::Game<'static>, id: FormId) -> bool {
        // Not over where a script has just put it.
        if g.teleported.contains(&id) {
            self.hear_scripts(g);
            return self.ai.agents.contains_key(&id);
        }
        let Some(a) = self.ai.agents.get(&id) else { return false };
        let (feet, heading) = (a.walker.feet, a.walker.heading);
        // In the place it walks in (the actors behind the area's doors walk too: all of them
        // were put in the new area's cell, Easy Pete in the saloon at his porch's
        // coordinates, device log 2026-11-30).
        let cell = match a.walker.space {
            Space::Interior(c) => Some(FormId(c)),
            Space::World(w) => g.world.placed.world_cell_at(FormId(w), feet).or_else(|| g.world.peek(id).and_then(|s| s.cell)),
        };
        let _ = g.set_actor_place(id, cell, feet, heading);
        self.ai.relocate(g, id);
        true
    }

    /// The doors that open in place and are locked now, of the places the graph covers.
    fn locked_in_place(&self, g: &fnv_game::Game<'static>) -> Vec<fnv_nav::doors::InPlaceDoor> {
        let placed: Placed = (g.world.placed, g.world.forms, g.data);
        let all = self.pieces.locked_in_place.get_or_init(|| doors_with_locks(placed));
        // And those a script locked that were placed without a lock.
        let late = g.world.changed().filter(|(id, s)| s.lock.is_some_and(|l| l.locked) && placed.0.get(*id).is_some_and(|p| p.lock.is_none())).filter_map(|(id, _)| door_in_place(placed, id.0));
        all.iter()
            .cloned()
            .chain(late)
            .filter(|d| match d.space {
                Space::Interior(c) => self.area == Some(Area::Int(c)) || self.linked.contains(&(0, 0, 0, c)),
                Space::World(_) => true,
            })
            .filter(|d| g.world.lock_of(FormId(d.door)).is_some_and(|l| l.locked))
            .collect()
    }

    /// The game whose places these are: its doors are read on the areas' own thread.
    pub fn placed_in(&mut self, g: &fnv_game::Game<'static>) {
        self.placed.get_or_insert((g.world.placed, g.world.forms, g.data));
    }

    /// Extend the graph towards fixed travel markers just outside the loaded grid.
    /// A missing piece would otherwise make the rules block the package for an hour.
    fn plan_travel(&mut self, g: &fnv_game::Game<'static>) {
        let Some(Area::Ext(world, cx, cy)) = self.area else { return };
        if self.wanted_route.len() == ROUTE_PIECES {
            return;
        }
        let space = Space::World(world);
        let in_grid = |x: i32, y: i32| (x - cx).abs() <= GRID_REACH && (y - cy).abs() <= GRID_REACH;
        for (&id, actor) in &self.ai.agents {
            let Some(extra) = g.extra.get(&id) else { continue };
            if actor.walker.space != space || actor.rooted {
                continue;
            }
            let (fx, fy) = cell_of(actor.walker.feet);
            // Include packages left blocked by an older save with the smaller graph.
            let current = extra.current_package.filter(|_| !extra.package_goal_met);
            for package in current.iter().chain(extra.package_blocked.keys()) {
                let Some(def) = g.package_def(package).filter(|d| matches!(d.ty, PackageType::Travel | PackageType::Escort)) else { continue };
                let dest = match def.location.map(|l| l.kind) {
                    Some(LocationKind::NearReference(r)) => r,
                    Some(LocationKind::NearLinked) => g.world.placed.get(id).and_then(|r| r.linked),
                    _ => None,
                };
                let Some(to) = dest.and_then(|r| fnv_ai::goal::place_of_ref(g, r)).filter(|p| p.space == space) else { continue };
                let (tx, ty) = cell_of(to.pos);
                let goal = (world, tx, ty, 0);
                if in_grid(tx, ty) || self.wanted_route.contains(&goal) || !self.pieces.index.contains_key(&goal) {
                    continue;
                }
                if (tx - cx).abs().max((ty - cy).abs()) > ROUTE_REACH || (tx - fx).abs().max((ty - fy).abs()) > ROUTE_REACH {
                    continue;
                }
                let mut added = Vec::new();
                for x in (fx.min(tx) - 1)..=(fx.max(tx) + 1) {
                    for y in (fy.min(ty) - 1)..=(fy.max(ty) + 1) {
                        let k = (world, x, y, 0);
                        if !in_grid(x, y) && self.pieces.index.contains_key(&k) && !self.wanted_route.contains(&k) {
                            added.push(k);
                        }
                    }
                }
                if self.wanted_route.len() + added.len() <= ROUTE_PIECES {
                    self.wanted_route.extend(added);
                }
            }
        }
    }

    /// One update of the AI (its packages carried out, the walks taken a step).
    pub fn step(&mut self, g: &mut fnv_game::Game<'static>, dt: f32) -> Vec<String> {
        let Some(area) = self.area else { return Vec::new() };
        self.hear_scripts(g);
        self.plan_travel(g);
        if self.wanted_route != self.route && self.pending.is_none() && self.ready.is_none() {
            self.want(area);
        }
        if self.wanted_route != self.route {
            // Let the worker finish before asking the AI to run a package outside the graph.
            return Vec::new();
        }
        self.doors_check += dt;
        self.doors_in_line(g, false);
        self.level_check -= dt;
        let lines = if self.level_check <= 0.0 {
            self.level_check = 0.5;
            self.levels(g)
        } else {
            Vec::new()
        };
        // Actors talking with each other stand where they are until the talk is over, as the
        // original keeps them (NVForever's engine: the residents hold a conversation's
        // actors in place, unless a script started it with allowMovement). Colonel Autumn's
        // MQ05AutumnInterrogateDad (Once Per Day) was over once the talk began: he took
        // his base Wander and walked about the rotunda, through its shut bulkhead, while
        // he and Dad talked (2026-12-11).
        let talking: Vec<(FormId, [f32; 3], f32)> = self
            .ai
            .agents
            .iter()
            .filter(|(id, _)| !self.held.contains_key(&id.0) && g.in_actor_conversation(**id) && !g.conversation_moves(**id))
            .map(|(id, a)| (*id, a.walker.feet, a.walker.heading))
            .collect();
        self.ai.update(g, &self.nav, dt);
        for (id, feet, heading) in talking {
            if let Some(a) = self.ai.agents.get_mut(&id) {
                a.walker.feet = feet;
                a.walker.heading = heading;
                a.walker.moving = false;
            }
        }
        for (r, (feet, heading)) in &self.held {
            if let Some(a) = self.ai.agents.get_mut(&FormId(*r)) {
                a.walker.feet = *feet;
                a.walker.heading = *heading;
            }
        }
        self.keep_apart(g, dt);
        self.stall_check += dt;
        if self.stall_check >= 0.5 {
            let waited = std::mem::take(&mut self.stall_check);
            self.help_stalled(g, waited);
        }
        // The furniture each actor's package has it on, told to the game (GetSitting,
        // IsCurrentFurnitureRef): Doc Mitchell in his chair for the opening's psych test
        // (VCG01DocMitchellChairTriggerSCRIPT). NVForever's engine does this as it seats
        // the body (nvf_play::furniture::set_use) [design: seated at once, no clips].
        let seats: Vec<(FormId, Option<FormId>)> = self.ai.agents.iter().map(|(id, a)| (*id, a.using)).collect();
        for (id, using) in seats {
            // New Vitas tells the game the getting on and off (GetSitting 2 and 4).
            if self.held.contains_key(&id.0) || (using.is_some() && g.furniture_use(id).is_some_and(|u| Some(u.reference) == using)) {
                continue;
            }
            if g.furniture_use(id).map(|u| u.reference) != using {
                g.set_furniture_use(id, using.map(|f| fnv_game::game::FurnitureUse { reference: f, marker_id: 0, state: 3 }));
            }
        }
        // What a Dialogue package does, and why a package is set aside, in the log: a
        // force greet that never came left the player locked in the Citadel courtyard
        // with nothing to say why (MQ06, Doctor Li, 2026-12-11).
        for e in &self.ai.events {
            use fnv_ai::AiEvent as E;
            let talks = self.ai.agents.get(&e.actor).is_some_and(|a| a.talk.is_some());
            let what = match &e.event {
                E::Talk { package, target, line, away, .. } => format!("talks to {:08X} ({:08X}, line {:08X}, {away:.0} away)", target.0, package.0, line.0),
                E::TalkUnseen { package, target, away } => format!("would talk to {:08X} ({:08X}, {away:.0} away) but something solid is between them", target.0, package.0),
                E::NoTalk { package, why } => format!("does not talk ({:08X}): {why}", package.0),
                E::TalkOver { package } => format!("is done talking ({:08X})", package.0),
                E::Unreachable { package, why } => format!("sets {:08X} aside: {why}", package.0),
                E::NotCarriedOut { package, why } => format!("does not carry out {:08X}: {why}", package.0),
                E::Approach { package, target, away, .. } => format!("goes up to {:08X} to talk ({:08X}, {} away)", target.0, package.0, away.map_or("?".into(), |d| format!("{d:.0}"))),
                E::LeadsPlayer { package, away, .. } => format!("walks the player into its trigger ({:08X}, {away:.0} away)", package.0),
                E::Arrived { package, .. } if talks => format!("is at its Dialogue package's wait place ({:08X})", package.0),
                _ => continue,
            };
            crate::info!("NPC AI: {} {what}", g.data.name(e.actor));
        }
        self.ai.events.clear();
        lines
    }

    /// Whether something waits for `actor` to end the walk of `package`: the package has an
    /// end script, or the actor's own script an OnPackageDone block.
    fn end_waited_for(g: &fnv_game::Game<'static>, actor: FormId, package: FormId) -> bool {
        g.package_def(&package).is_some_and(|d| matches!(d.ty, fnv_game::package::PackageType::Travel))
            && g.extra.get(&actor).is_some_and(|e| e.current_package == Some(package) && !e.package_goal_met)
            && (g.data.packages.get(&package).is_some_and(|u| u[1].is_some())
                || g.ref_script(actor).and_then(|s| g.data.script(s)).is_some_and(|u| u.has_block(fnv_game::game::event::ON_PACKAGE_DONE)))
    }

    /// Those whose walk's end something waits for and who have got nowhere on it for a
    /// while are put where it goes, its end run as if they had walked there.
    fn help_stalled(&mut self, g: &mut fnv_game::Game<'static>, dt: f32) {
        let mut stuck = Vec::new();
        for (&id, a) in &self.ai.agents {
            let package = g.extra.get(&id).and_then(|e| e.current_package);
            let walks = a.activity == fnv_ai::Activity::Travelling && !a.rooted && a.talk.is_none() && !self.held.contains_key(&id.0) && !g.in_actor_conversation(id) && !g.awareness.state(id).in_combat();
            match package {
                Some(p) if walks && Self::end_waited_for(g, id, p) => {
                    if self.stalls.look(id.0, p.0, a.walker.feet, dt) {
                        stuck.push((id, p, a.walker.feet));
                    }
                }
                _ => self.stalls.leave(id.0),
            }
        }
        for (id, p, feet) in stuck {
            let to = self.ai.arrive(g, &self.nav, id, &|_| true).map(|a| a.to.pos);
            let at = |p: [f32; 3]| format!("({:.0}, {:.0}, {:.0})", p[0], p[1], p[2]);
            match to {
                Some(to) => crate::info!("NPC AI: {} got nowhere for {:.0} s at {} on a walk its quest waits for ({:08X}): put where it goes, {}", g.data.name(id), nvv_game::stall::PATIENCE, at(feet), p.0, at(to)),
                None => crate::info!("NPC AI: {} gets nowhere at {} on a walk its quest waits for ({:08X}) and could not be put there", g.data.name(id), at(feet), p.0),
            }
        }
    }

    /// Whether the ground at `pos` of `world` is on the graph the AI walks on now.
    pub fn reaches(&self, world: u32, pos: glam::Vec3) -> bool {
        let (x, y) = cell_of(pos.to_array());
        let key = (world, x, y, 0);
        matches!(self.area, Some(Area::Ext(w, cx, cy)) if w == world && (x - cx).abs() <= GRID_REACH && (y - cy).abs() <= GRID_REACH) || self.linked.contains(&key) || self.route.contains(&key)
    }

    /// Where the AI has an actor: its feet and heading (the records' z rotation).
    pub fn feet(&self, r: u32) -> Option<([f32; 3], f32)> {
        self.ai.agents.get(&FormId(r)).map(|a| (a.walker.feet, a.walker.heading))
    }

    /// The actor stands at `feet` facing `heading` (got off furniture): its walk goes on
    /// from there.
    pub fn release_at(&mut self, r: u32, feet: [f32; 3], heading: f32) {
        self.held.remove(&r);
        if let Some(a) = self.ai.agents.get_mut(&FormId(r)) {
            a.walker.feet = feet;
            a.walker.heading = heading;
        }
    }

    /// New Vitas took the actor over (a fight): it goes on from where New Vitas leaves it.
    pub fn hand_back(&mut self, g: &mut fnv_game::Game<'static>, r: u32, feet: [f32; 3], heading: f32) {
        let id = FormId(r);
        if g.teleported.contains(&id) {
            // (A script has it somewhere else since: told next frame, `script_moves`.)
            self.hear_scripts(g);
            return;
        }
        let cell = g.world.peek(id).and_then(|s| s.cell);
        let _ = g.set_actor_place(id, cell, feet, heading);
        if self.ai.agents.contains_key(&id) {
            self.ai.relocate(g, id);
        }
    }

    /// An actor that appeared while the area is up (the game created it): it walks as the
    /// others do from now on. False when there is no area yet (the next area entry takes it).
    pub fn add_actor(&mut self, g: &mut fnv_game::Game<'static>, r: u32) -> bool {
        let id = FormId(r);
        if self.area.is_none() || self.ai.agents.contains_key(&id) {
            return false;
        }
        if self.ai.add(g, id).is_err() {
            return false;
        }
        if self.cannot_walk.contains(&r) {
            self.ai.root(g, id);
        }
        true
    }

    /// The actor died or was disabled: the AI lets it go.
    pub fn drop_actor(&mut self, r: u32) {
        self.ai.agents.remove(&FormId(r));
    }
}
