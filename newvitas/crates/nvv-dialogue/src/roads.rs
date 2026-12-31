//! The roads of the long walks (`nvv_game::caravans`): every Patrol package that goes round
//! posts too far apart for the Vita's loaded area (Fallout 3's caravan traders, the Outcasts'
//! and the Enclave's patrols of the wasteland), with the way along the ground from post to
//! post found here over the whole navmesh.

use fnv_esm::{LoadOrder, Schema};
use fnv_nav::{NavGraph, PathParams, Place, Space};
use fnv_world::fields::{winner, Fields};
use glam::Vec3;
use nvv_game::caravans::{Road, Stop, LONG_LEG, SAMPLE};
use std::collections::BTreeSet;

/// PKDT's type of a Patrol package.
const PATROL: u8 = 13;
/// How far from the ground a post may stand (Arefu's is on none).
const OFF_GROUND: f32 = 1024.0;

/// The longest round the AI's points are close enough together on.
const LONGEST: f32 = 700_000.0;

struct Post {
    r: u32,
    pos: [f32; 3],
    space: Space,
    wait: f32,
    next: Option<u32>,
}

fn post(lo: &LoadOrder, schema: &Schema, ix: &fnv_world::WorldIndex, r: u32) -> Option<Post> {
    let (pi, rec) = winner(lo, r)?;
    let f = Fields::new(rec, pi, schema).ok()?;
    let pos = fnv_world::placed::placement(lo, schema, r)?.position;
    let cell = ix.cells.get(&ix.refs.get(&r)?.cell)?;
    let space = match cell.world {
        Some(w) => Space::World(w),
        None => Space::Interior(cell.form_id),
    };
    let wait = f.get(b"XPRD").and_then(|v| v.as_f64()).map_or(0.0, |x| x as f32);
    Some(Post { r, pos, space, wait, next: f.formid(b"XLKR", lo).filter(|&l| l != 0) })
}

/// The first posts of the Patrol packages that start near a reference and start over at
/// their end.
fn starts(lo: &LoadOrder, plugins: &[fnv_esm::Plugin]) -> BTreeSet<u32> {
    let mut packages = BTreeSet::new();
    for (pi, p) in plugins.iter().enumerate() {
        fnv_esm::raw::visit_records(&p.nodes, &mut |r, _| {
            if &r.header.sig == b"PACK" {
                packages.extend(lo.to_global(pi, r.header.form_id));
            }
        });
    }
    let u32_at = |d: &[u8], at: usize| d.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    packages
        .into_iter()
        .filter_map(|f| {
            let (pi, r) = winner(lo, f)?;
            let subs = r.subrecords().ok()?;
            let sub = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).map(|s| &s.data[..]);
            if sub(b"PKDT")?.get(4) != Some(&PATROL) || sub(b"PKPT")?.first() != Some(&1) {
                return None;
            }
            let at = sub(b"PLDT")?;
            if u32_at(at, 0)? != 0 {
                return None;
            }
            lo.to_global(pi, u32_at(at, 4)?).filter(|&r| r != 0)
        })
        .collect()
}

/// The way over the ground from `a` to `b`, a point every `SAMPLE` units: `a`'s place first,
/// `b`'s not in it.
fn way(nav: &NavGraph, space: Space, a: [f32; 3], b: [f32; 3]) -> Result<Vec<Vec3>, String> {
    let on = |p: [f32; 3]| nav.nearest(space, p, OFF_GROUND).map(|(_, p)| p).ok_or_else(|| format!("no ground at ({:.0}, {:.0}, {:.0})", p[0], p[1], p[2]));
    let (from, to) = (on(a)?, on(b)?);
    // Through no door, round water where there is a way round it.
    let params = PathParams { doors: false, water_cost: 50.0, radius: 40.0, max_expanded: 4_000_000, ..PathParams::default() };
    let path = nav.find_path(Place { space, pos: from }, Place { space, pos: to }, &params).map_err(|e| format!("{e:?}"))?;
    let mut out: Vec<Vec3> = Vec::new();
    for leg in &path.legs {
        let corners: Vec<Vec3> = leg.points.iter().copied().map(Vec3::from).collect();
        // Which of the triangles it crosses it is on: over a bridge, not on the ground under it.
        let mut on = 0;
        for w in corners.windows(2) {
            let n = (w[0].distance(w[1]) / SAMPLE).ceil().max(1.0) as usize;
            for i in 0..n {
                let p = w[0].lerp(w[1], i as f32 / n as f32);
                let (p, k) = stand(nav, space, &leg.corridor, on, p);
                on = k;
                if out.last().is_none_or(|q| q.truncate().distance(p.truncate()) > 24.0) {
                    out.push(p);
                }
            }
        }
    }
    if out.is_empty() {
        return Err("a way of no length".into());
    }
    Ok(out)
}

/// `p` on the first of the corridor's triangles from the one `from` on that holds it (else the
/// nearest of the next few), in whole units and well inside it: a corner of the way is on the
/// very edge, and the AI finds no ground for a goal a hair outside it.
fn stand(nav: &NavGraph, space: Space, corridor: &[u32], from: usize, p: Vec3) -> (Vec3, usize) {
    let off = |t: u32| -> f32 {
        let c = nav.corners(t).map(|c| Vec3::from(c).truncate());
        let q = p.truncate();
        (0..3).map(|k| { let (a, b) = (c[k], c[(k + 1) % 3]); let w = b - a; a + w * ((q - a).dot(w) / w.length_squared().max(1e-6)).clamp(0.0, 1.0) }).map(|x| x.distance(q)).fold(f32::MAX, f32::min)
    };
    let k = (from..corridor.len()).find(|&k| nav.contains_xy(corridor[k], p.x, p.y)).unwrap_or_else(|| {
        (from..(from + 40).min(corridor.len())).min_by(|&a, &b| off(corridor[a]).total_cmp(&off(corridor[b]))).unwrap_or(from.min(corridor.len().saturating_sub(1)))
    });
    let Some(&t) = corridor.get(k) else { return (p, from) };
    let mid = Vec3::from(nav.centre(t));
    let at = |share: f32| {
        let q = p.truncate().lerp(mid.truncate(), share).round();
        Vec3::new(q.x, q.y, nav.height_on(t, q.x, q.y).round())
    };
    // (Solid: the ground is still under it a little way to every side.)
    let solid = |q: Vec3, r: f32| [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)].iter().all(|(x, y)| nav.locate(space, [q.x + x, q.y + y, q.z], 64.0).is_some());
    let shares = [0.0, 0.05, 0.1, 0.2, 0.35, 0.5, 0.75, 1.0];
    let best = [12.0, 4.0, 0.0].iter().find_map(|&r| shares.iter().map(|&s| at(s)).find(|&q| solid(q, r)));
    (best.unwrap_or_else(|| at(1.0)), k)
}

/// Every long walk's road, and what to say of each.
pub fn find(lo: &LoadOrder, schema: &Schema, ix: &fnv_world::WorldIndex, nav: &NavGraph, plugins: &[fnv_esm::Plugin]) -> (Vec<Road>, Vec<String>) {
    let (mut roads, mut lines) = (Vec::new(), Vec::new());
    for start in starts(lo, plugins) {
        let mut posts: Vec<Post> = Vec::new();
        let mut at = Some(start);
        let mut back = None;
        while let Some(r) = at {
            if let Some(k) = posts.iter().position(|p| p.r == r) {
                back = Some(k);
                break;
            }
            let Some(p) = post(lo, schema, ix, r).filter(|_| posts.len() < 128) else { break };
            at = p.next;
            posts.push(p);
        }
        // Round to the first post: a chain that ends starts over there.
        if posts.len() < 2 || back.is_some_and(|k| k != 0) {
            continue;
        }
        let Space::World(world) = posts[0].space else { continue };
        // The same round begun at another of its posts (the four traders' and one more).
        if roads.iter().any(|r: &Road| r.stops.iter().any(|s| posts.iter().any(|p| p.r == s.r))) {
            continue;
        }
        let far = |a: &Post, b: &Post| Vec3::from(a.pos).distance(Vec3::from(b.pos));
        let longest = (0..posts.len()).map(|k| far(&posts[k], &posts[(k + 1) % posts.len()])).fold(0.0, f32::max);
        if longest < LONG_LEG || posts.iter().any(|p| p.space != posts[0].space) {
            continue;
        }
        let (mut points, mut stops) = (Vec::new(), Vec::new());
        let mut why = None;
        for k in 0..posts.len() {
            stops.push(Stop { r: posts[k].r, point: points.len(), wait: posts[k].wait });
            match way(nav, posts[0].space, posts[k].pos, posts[(k + 1) % posts.len()].pos) {
                Ok(p) => points.extend(p),
                Err(e) => {
                    why = Some(format!("no way from {:08X} to {:08X}: {e}", posts[k].r, posts[(k + 1) % posts.len()].r));
                    break;
                }
            }
        }
        let mut road = why.is_none().then(|| Road::new(world, stops, points)).flatten();
        // The AI takes so many points and no more: on a road longer than this two of them are
        // farther apart than the Vita's loaded area is sure to hold (the Outcasts' patrols).
        if road.as_ref().is_some_and(|r| r.length > LONGEST) {
            why = Some(format!("{:.0} units round, the AI follows {LONGEST:.0}", road.take().map_or(0.0, |r| r.length)));
        }
        lines.push(match &road {
            Some(r) => format!("road from {start:08X}: {} posts, {:.0} units round, {} points ({:.0} minutes of walking and waiting)", r.stops.len(), r.length, r.points.len(), (r.length / nvv_game::caravans::PACE + r.stops.iter().map(|s| s.wait).sum::<f32>()) / 60.0),
            None => format!("road from {start:08X}: not made ({})", why.unwrap_or_else(|| "two posts in one place".into())),
        });
        roads.extend(road);
    }
    (roads, lines)
}
