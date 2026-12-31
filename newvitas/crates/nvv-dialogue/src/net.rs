//! The net of ways over each worldspace (`nvv_game::roadnet` has the why and the file): a
//! place on the walkable ground of every half cell, each with the way a walker goes to the
//! places about it, found here over the whole navmesh.

use fnv_nav::{NavGraph, PathParams, Place, Space};
use glam::Vec3;
use nvv_game::roadnet::{Net, Way};
use std::collections::{BTreeMap, HashMap};

/// Units between two places of the net, about.
const STEP: f32 = 2048.0;
/// Units between two points of a way.
const SAMPLE: f32 = 256.0;
/// A world of fewer places than this (a town on its own) is walked by the AI's own graph.
const FEWEST: usize = 4;

/// The walkable ground's number of `t` and the flag for wet ground.
const WATER: u16 = 1 << 9;

fn params(most: usize) -> PathParams {
    PathParams { doors: false, water_cost: 20.0, radius: 40.0, max_expanded: most, ..PathParams::default() }
}

/// The way from `a` to `b`: its points without the two, how long it is, and what it costs
/// (a wade counts more).
fn way(nav: &NavGraph, space: Space, a: Vec3, b: Vec3, most: usize) -> Option<(Vec<Vec3>, f32, f32)> {
    let at = |p: Vec3| Place { space, pos: p.to_array() };
    let path = nav.find_path(at(a), at(b), &params(most)).ok()?;
    let mut out: Vec<Vec3> = Vec::new();
    let (mut wet, mut all) = (0usize, 0usize);
    for leg in &path.legs {
        wet += leg.corridor.iter().filter(|&&t| nav.tris[t as usize].flags & WATER != 0).count();
        all += leg.corridor.len();
        let mut on = 0;
        for w in leg.points.windows(2) {
            let (p, q) = (Vec3::from(w[0]), Vec3::from(w[1]));
            let n = (p.distance(q) / SAMPLE).ceil().max(1.0) as usize;
            for i in 1..=n {
                let r = p.lerp(q, i as f32 / n as f32);
                // On the ground of the triangles it crosses, in their order: over a bridge,
                // not on the ground under it.
                if let Some(k) = (on..leg.corridor.len()).find(|&k| nav.contains_xy(leg.corridor[k], r.x, r.y)) {
                    on = k;
                    out.push(Vec3::new(r.x, r.y, nav.height_on(leg.corridor[k], r.x, r.y)));
                } else {
                    out.push(r);
                }
            }
        }
    }
    let _ = out.pop();
    out.dedup_by(|x, y| x.distance(*y) < 24.0);
    out.retain(|p| p.distance(a) > 16.0 && p.distance(b) > 16.0);
    Some((out, path.length, path.length * (1.0 + 4.0 * wet as f32 / all.max(1) as f32)))
}

/// Runs `f` over `jobs` on every core.
fn on_all<J: Sync, R: Send>(jobs: &[J], f: impl Fn(&J) -> R + Sync) -> Vec<R> {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get()).min(16);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let hands: Vec<_> = (0..n)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(j) = jobs.get(k) else { return mine };
                        mine.push((k, f(j)));
                    }
                })
            })
            .collect();
        hands.into_iter().flat_map(|h| h.join().expect("a way's thread")).collect()
    });
    out.sort_by_key(|r| r.0);
    out.into_iter().map(|r| r.1).collect()
}

fn root(p: &mut [usize], mut k: usize) -> usize {
    while p[k] != k {
        p[k] = p[p[k]];
        k = p[k];
    }
    k
}

/// Farther apart than this two grounds are not one's next to the other. A step up or down
/// counts [`LEVEL`] times over.
const GAP: f32 = 3000.0;
const LEVEL: f32 = 6.0;

/// Where the walkable grounds of a world that no path joins come nearest to each other:
/// (a triangle of the one, of the other), the nearest first.
fn gaps(nav: &NavGraph, world: u32) -> Vec<(u32, u32)> {
    const CELL: f32 = 750.0;
    let of = |c: [f32; 3]| ((c[0] / CELL).floor() as i32, (c[1] / CELL).floor() as i32);
    let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    let mut count: HashMap<u32, usize> = HashMap::new();
    let here: Vec<u32> = (0..nav.tris.len() as u32).filter(|&t| nav.space_of_tri(t) == Some(Space::World(world)) && nav.usable(t)).collect();
    for &t in &here {
        cells.entry(of(nav.centre(t))).or_default().push(t);
        *count.entry(nav.area[t as usize]).or_default() += 1;
    }
    let most = count.values().max().copied().unwrap_or(0);
    // From the small to the large: every pair has a smaller one.
    let small: Vec<u32> = here.iter().copied().filter(|&t| count[&nav.area[t as usize]] < most).collect();
    let near = on_all(&small, |&t| {
        let (c, mine) = (nav.centre(t), nav.area[t as usize]);
        let (x, y) = of(c);
        let mut best: HashMap<u32, (f32, u32)> = HashMap::new();
        let r = (GAP / CELL).ceil() as i32;
        for o in (-r..=r).flat_map(|dx| (-r..=r).map(move |dy| (x + dx, y + dy))).filter_map(|k| cells.get(&k)).flatten() {
            let area = nav.area[*o as usize];
            if area == mine {
                continue;
            }
            let d = nav.centre(*o);
            let far = (d[0] - c[0]).hypot(d[1] - c[1]) + LEVEL * (d[2] - c[2]).abs();
            let e = best.entry(area).or_insert((f32::MAX, 0));
            if far < e.0 && far < GAP {
                *e = (far, *o);
            }
        }
        best.into_iter().filter(|b| b.1 .0 < GAP).collect::<Vec<_>>()
    });
    let mut pairs: BTreeMap<(u32, u32), (f32, u32, u32)> = BTreeMap::new();
    for (&t, near) in small.iter().zip(near) {
        let mine = nav.area[t as usize];
        for (area, (far, o)) in near {
            let (key, a, b) = if mine < area { ((mine, area), t, o) } else { ((area, mine), o, t) };
            let e = pairs.entry(key).or_insert((f32::MAX, 0, 0));
            if far < e.0 {
                *e = (far, a, b);
            }
        }
    }
    let mut out: Vec<(f32, u32, u32)> = pairs.into_values().collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out.into_iter().map(|p| (p.1, p.2)).collect()
}

/// The net of every worldspace of `nav`, and a line for each.
pub fn find(nav: &NavGraph) -> (Vec<Net>, Vec<String>) {
    // The walkable triangle nearest the middle of each square, for every ground that is
    // not joined to another there.
    let mut squares: BTreeMap<(u32, u32, i32, i32), (f32, u32)> = BTreeMap::new();
    for t in 0..nav.tris.len() as u32 {
        let (Some(Space::World(w)), true) = (nav.space_of_tri(t), nav.usable(t)) else { continue };
        let c = nav.centre(t);
        let (x, y) = ((c[0] / STEP).floor(), (c[1] / STEP).floor());
        let mut off = (c[0] - (x + 0.5) * STEP).hypot(c[1] - (y + 0.5) * STEP);
        if nav.tris[t as usize].flags & WATER != 0 {
            off += STEP;
        }
        let e = squares.entry((w, nav.area[t as usize], x as i32, y as i32)).or_insert((off, t));
        if off < e.0 {
            *e = (off, t);
        }
    }
    let mut worlds: BTreeMap<u32, Vec<((u32, i32, i32), Vec3)>> = BTreeMap::new();
    for ((w, area, x, y), (_, t)) in squares {
        worlds.entry(w).or_default().push(((area, x, y), Vec3::from(nav.centre(t)).round()));
    }
    let (mut nets, mut lines) = (Vec::new(), Vec::new());
    for (world, nodes) in worlds {
        if nodes.len() < FEWEST {
            continue;
        }
        let space = Space::World(world);
        let place: HashMap<(u32, i32, i32), usize> = nodes.iter().enumerate().map(|(k, n)| (n.0, k)).collect();
        // To the squares about it.
        let mut jobs: Vec<(usize, usize)> = Vec::new();
        for (k, ((area, x, y), _)) in nodes.iter().enumerate() {
            for (dx, dy) in [(1, 0), (0, 1), (1, 1), (1, -1)] {
                if let Some(&o) = place.get(&(*area, x + dx, y + dy)) {
                    jobs.push((k, o));
                }
            }
        }
        let found = on_all(&jobs, |&(a, b)| {
            let (p, q) = (nodes[a].1, nodes[b].1);
            way(nav, space, p, q, 3000).filter(|w| w.1 < p.distance(q) * 2.5 + 500.0)
        });
        let mut group: Vec<usize> = (0..nodes.len()).collect();
        let mut ways: Vec<Way> = Vec::new();
        for (&(from, to), w) in jobs.iter().zip(found) {
            let Some((points, _, length)) = w else { continue };
            let (a, b) = (root(&mut group, from), root(&mut group, to));
            group[a] = b;
            ways.push(Way { from, to, length, points });
        }
        // Ground joined some longer way round (over a bridge, up a ramp): group by group to
        // the nearest place of another on the same ground, until all are.
        let near = ways.len();
        for _ in 0..8 {
            let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for k in 0..nodes.len() {
                groups.entry(root(&mut group, k)).or_default().push(k);
            }
            let mut by_ground: BTreeMap<u32, Vec<&Vec<usize>>> = BTreeMap::new();
            for g in groups.values() {
                by_ground.entry(nodes[g[0]].0 .0).or_default().push(g);
            }
            let mut jobs: Vec<(usize, usize)> = Vec::new();
            for (ground, gs) in by_ground.iter().filter(|g| g.1.len() > 1) {
                let most = gs.iter().map(|g| g.len()).max().unwrap_or(0);
                for g in gs.iter().filter(|g| g.len() < most || g[0] != gs.iter().find(|h| h.len() == most).map_or(usize::MAX, |h| h[0])) {
                    let mine = root(&mut group, g[0]);
                    let mut near: Vec<(f32, usize, usize)> = Vec::new();
                    for (o, n) in nodes.iter().enumerate().filter(|(_, n)| n.0 .0 == *ground) {
                        if root(&mut group, o) == mine {
                            continue;
                        }
                        if let Some(&k) = g.iter().min_by(|&&a, &&b| nodes[a].1.distance(n.1).total_cmp(&nodes[b].1.distance(n.1))) {
                            near.push((nodes[k].1.distance(n.1), k, o));
                        }
                    }
                    near.sort_by(|a, b| a.0.total_cmp(&b.0));
                    jobs.extend(near.iter().take(3).map(|n| (n.1, n.2)));
                }
            }
            if jobs.is_empty() {
                break;
            }
            let found = on_all(&jobs, |&(a, b)| way(nav, space, nodes[a].1, nodes[b].1, 60_000));
            let mut some = false;
            for (&(from, to), w) in jobs.iter().zip(found) {
                let (Some((points, _, length)), (a, b)) = (w, (root(&mut group, from), root(&mut group, to))) else { continue };
                if a != b {
                    group[a] = b;
                    ways.push(Way { from, to, length, points });
                    some = true;
                }
            }
            if !some {
                break;
            }
        }
        // Grounds that no path joins (a ship behind a bridge that swings, a roof one drops
        // from): each to the nearest other ground, if that is near and about level with it.
        // Never two ways, so nobody walks through one to anywhere else.
        let walked = ways.len();
        for (a, b) in gaps(nav, world) {
            let node = |t: u32| {
                let c = Vec3::from(nav.centre(t));
                let mine = nodes.iter().enumerate().filter(|(_, n)| n.0 .0 == nav.area[t as usize]);
                mine.map(|(k, n)| (n.1.distance(c), k)).min_by(|x, y| x.0.total_cmp(&y.0)).map(|n| n.1)
            };
            let (Some(from), Some(to)) = (node(a), node(b)) else { continue };
            let (x, y) = (root(&mut group, from), root(&mut group, to));
            if x == y {
                continue;
            }
            let (p, q) = (Vec3::from(nav.centre(a)), Vec3::from(nav.centre(b)));
            let to_edge = |k: usize, e: Vec3| if nodes[k].1.distance(e) < 32.0 { Some((Vec::new(), 0.0, 0.0)) } else { way(nav, space, nodes[k].1, e, 60_000) };
            let (Some((mut points, _, long)), Some((mut rest, _, more))) = (to_edge(from, p), to_edge(to, q)) else { continue };
            let n = (p.distance(q) / SAMPLE).ceil().max(1.0) as usize;
            points.extend((0..=n).map(|i| p.lerp(q, i as f32 / n as f32)));
            rest.reverse();
            points.extend(rest);
            group[x] = y;
            ways.push(Way { from, to, length: long + more + p.distance(q) * 4.0, points });
        }
        let gapped = ways.len() - walked;
        let mut sizes: BTreeMap<usize, usize> = BTreeMap::new();
        for k in 0..nodes.len() {
            *sizes.entry(root(&mut group, k)).or_default() += 1;
        }
        let biggest = sizes.values().max().copied().unwrap_or(0);
        lines.push(format!("ways over {world:08X}: {} places, {} ways between them ({} the long way round, {gapped} over a gap), {biggest} places joined", nodes.len(), ways.len(), walked - near));
        nets.push(Net { world, nodes: nodes.into_iter().map(|n| n.1).collect(), ways });
    }
    (nets, lines)
}
