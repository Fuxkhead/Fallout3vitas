//! The parts of the heavy guns that are not one stiff piece, for `weapon/parts.txt`: the
//! ammunition pack of a minigun or a Gatling laser and a Flamer's tank, which hang from the
//! holder's back, and what a firing clip moves (a minigun's barrels, the spot a Gatling laser's
//! shots leave from, which goes from barrel to barrel). They were cooked into the gun: the pack
//! went about with it in the hands and the barrels stood still.
//!
//! Lines, a pose being `w x y z  x y z  scale`:
//! - `hung <gun> <model> <bone>`: `model` hangs from `bone` (its spaces as `_`), in the gun
//!   model's own space;
//! - `part <gun> <model> <node> <parent's pose> <its own at rest>`: `model` (`-`: none, only a
//!   place) goes with `node`, in the gun model's space too;
//! - `turn <clip> <node> <rate> <count> <w x y z x y z>...`: `node` under its parent through
//!   `clip`, `rate` poses a second (a turn of zeros or a place of `NaN`: the model's own).
//!
//! And what the reloads and the firing of every other gun move, now and then: a magazine out and
//! in, a bolt, a slide, a launcher's tube and its rocket (`##Magazine`, `##Bolt`, `##mlLoader`,
//! `##NifRound`: the clips have them all; the guns were one stiff piece):
//! - `body <gun> <model>`: the gun without those parts, drawn with them while a clip moves them
//!   (the gun's own model is the whole of it, for the rest of the time);
//! - `part ... hidden`: one hidden as the gun lies, which a clip shows;
//! - `part ... under:<node>`: one that another moving part takes along;
//! - `move <clip> <node> <rate> <last> <k w x y z x y z>...`: as `turn`, of a clip that is known
//!   by its own name only, pose `k` of 0 to `last`, those left out lying evenly between;
//! - `show <clip> <node> <seconds> <0|1> ...`: when `node` is seen in `clip`.
//!
//! A step writes what it cooks and keeps the others' lines (the creatures' own firing clips come
//! from another step than the guns).

use crate::weapon::{write_model, Glow};
use crate::{pose_of, short_hash, Out};
use std::collections::{BTreeMap, BTreeSet};

/// Poses a second kept of a turning part: a minigun's barrels go 2,700 degrees a second.
const RATE: f32 = 40.0;
/// Where shots leave the gun, moved by the Gatling laser's firing clip.
const MUZZLE: &str = "##projectilenode";
/// The heavy guns' firing clips: `2hhattackspin.kf`, `2hhattackloop.kf`...
const CLIPS: &str = "2hhattack";

#[derive(Default)]
pub struct Parts {
    /// The nodes the firing clips turn (lower case), once looked for.
    turning: Option<BTreeSet<String>>,
    /// Those any of the people's clips of firing and reloading moves, shows or hides.
    moved: Option<BTreeSet<String>>,
    /// The guns done, by their file.
    done: BTreeSet<String>,
    /// `weapon/parts.txt` as it is, by key, once read.
    lines: Option<BTreeMap<String, String>>,
}

/// The first sequence of the clip at `path`.
fn sequence(out: &mut Out, path: &str) -> Option<fnv_nif::anim::Sequence> {
    let bytes = out.vfs.read(path)?;
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    fnv_nif::anim::sequences(&file, &dec).into_iter().next()
}

/// The weapon nodes (`##...`) `seq` has a transform track for.
fn weapon_tracks(seq: &fnv_nif::anim::Sequence) -> impl Iterator<Item = (&str, &fnv_nif::anim::TransformTrack)> {
    seq.tracks.iter().filter_map(|t| match (&t.node_name, &t.data) {
        (Some(n), fnv_nif::anim::TrackData::Transform(tt)) if n.starts_with("##") => Some((n.as_str(), tt)),
        _ => None,
    })
}

fn times(seq: &fnv_nif::anim::Sequence) -> Vec<f32> {
    times_at(seq, RATE)
}

fn times_at(seq: &fnv_nif::anim::Sequence, rate: f32) -> Vec<f32> {
    let len = (seq.stop_time - seq.start_time).max(0.0);
    let n = ((len * rate).round() as usize).max(1) + 1;
    (0..n).map(|k| seq.start_time + (k as f32 / rate).min(len)).collect()
}

/// Whether a track moves its node anywhere, or turns it.
fn moves(tt: &fnv_nif::anim::TransformTrack, times: &[f32]) -> bool {
    let p: Vec<[f32; 3]> = times.iter().filter_map(|&t| tt.translation.sample(t)).collect();
    turns(tt, times) || p.iter().any(|a| (0..3).map(|k| (a[k] - p[0][k]).powi(2)).sum::<f32>() > 0.09)
}

/// The weapon nodes `seq` shows and hides, with the seconds in it.
fn shown_tracks(seq: &fnv_nif::anim::Sequence) -> Vec<(String, Vec<(f32, bool)>)> {
    let len = (seq.stop_time - seq.start_time).max(0.0);
    seq.tracks
        .iter()
        .filter_map(|t| {
            let (n, b) = (t.node_name.as_ref().filter(|n| n.starts_with("##"))?, t.bools.as_ref()?);
            let mut keys: Vec<(f32, bool)> = b.keys.iter().map(|&(t, on)| ((t - seq.start_time).clamp(0.0, len), on)).collect();
            if keys.is_empty() {
                keys.push((0.0, b.value?));
            }
            keys.dedup_by(|b, a| a.1 == b.1);
            Some((n.to_ascii_lowercase(), keys))
        })
        .collect()
}

/// Which of `poses` are to be kept: the others lie on the way from one kept to the next, within
/// a hundredth of a turn's quaternion and a twentieth of a unit.
fn needed(poses: &[[f32; 7]]) -> Vec<usize> {
    let mut kept = vec![0];
    let mut from = 0;
    while from + 1 < poses.len() {
        let on_the_way = |to: usize| {
            let (a, b) = (poses[from], poses[to]);
            let s = if (0..4).map(|k| a[k] * b[k]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
            (from + 1..to).all(|m| {
                let (k, p) = ((m - from) as f32 / (to - from) as f32, poses[m]);
                let t = if (0..4).map(|j| a[j] * p[j]).sum::<f32>() < 0.0 { -1.0 } else { 1.0 };
                (0..4).all(|j| (a[j] + (b[j] * s - a[j]) * k - p[j] * t).abs() < 0.01) && (4..7).all(|j| p[j].is_nan() || (a[j] + (b[j] - a[j]) * k - p[j]).abs() < 0.05)
            })
        };
        let mut to = from + 1;
        while to + 1 < poses.len() && on_the_way(to + 1) {
            to += 1;
        }
        kept.push(to);
        from = to;
    }
    kept
}

/// A clip of handling a gun: fired, reloaded, cleared of a jam.
fn handles(file: &str) -> bool {
    file.ends_with(".kf") && ["reload", "attack", "jam"].iter().any(|k| file.contains(k))
}

/// Whether a track turns its node by more than a few degrees.
fn turns(tt: &fnv_nif::anim::TransformTrack, times: &[f32]) -> bool {
    let q: Vec<[f32; 4]> = times.iter().filter_map(|&t| tt.rotation_at(t)).collect();
    q.iter().any(|a| (0..4).map(|k| a[k] * q[0][k]).sum::<f32>().abs() < 0.9985)
}

impl Out {
    /// The nodes the people's heavy firing clips turn, first and third person.
    fn turning_nodes(&mut self) -> BTreeSet<String> {
        if let Some(t) = &self.parts.turning {
            return t.clone();
        }
        let mut found = BTreeSet::new();
        for folder in ["meshes\\characters\\_male\\", "meshes\\characters\\_1stperson\\"] {
            for path in self.vfs.list(folder).into_iter().filter(|p| p[folder.len()..].starts_with(CLIPS) && p.ends_with(".kf")) {
                let Some(seq) = sequence(self, &path) else { continue };
                let at = times(&seq);
                found.extend(weapon_tracks(&seq).filter(|(_, tt)| turns(tt, &at)).map(|(n, _)| n.to_ascii_lowercase()));
            }
        }
        eprintln!("heavy guns: the firing clips turn {found:?}");
        self.parts.turning = Some(found.clone());
        found
    }

    /// The nodes the people's clips of handling guns move, show or hide.
    fn moved_nodes(&mut self) -> BTreeSet<String> {
        if let Some(t) = &self.parts.moved {
            return t.clone();
        }
        let mut found = BTreeSet::new();
        let mut clips = 0;
        for folder in ["meshes\\characters\\_male\\", "meshes\\characters\\_1stperson\\"] {
            for path in self.vfs.list(folder).into_iter().filter(|p| handles(&p[folder.len()..])) {
                let Some(seq) = sequence(self, &path) else { continue };
                clips += 1;
                let at = times_at(&seq, 20.0);
                found.extend(weapon_tracks(&seq).filter(|(_, tt)| moves(tt, &at)).map(|(n, _)| n.to_ascii_lowercase()));
                found.extend(shown_tracks(&seq).into_iter().map(|s| s.0));
            }
        }
        found.retain(|n| n != MUZZLE);
        eprintln!("guns: {clips} clips of firing and reloading move {found:?}");
        self.parts.moved = Some(found.clone());
        found
    }

    /// Notes how the clip cooked as `name` from `path` moves the parts of the gun held.
    pub(crate) fn note_turns(&mut self, name: &str, path: &str, seq: &fnv_nif::anim::Sequence) {
        let file = path.rsplit('\\').next().unwrap_or(path).to_string();
        if handles(&file) {
            let known = self.moved_nodes();
            let spun = if file.starts_with(CLIPS) { self.turning_nodes() } else { BTreeSet::new() };
            let coarse = times_at(seq, 20.0);
            let mut lines: Vec<(String, String)> = Vec::new();
            for (n, tt) in weapon_tracks(seq).map(|(n, tt)| (n.to_ascii_lowercase(), tt)) {
                // (What a heavy gun's firing turns is its `turn` line's.)
                if n == MUZZLE || spun.contains(&n) || !known.contains(&n) || !moves(tt, &coarse) {
                    continue;
                }
                let poses: Vec<[f32; 7]> = coarse
                    .iter()
                    .map(|&t| {
                        let (q, p) = (tt.rotation_at(t).unwrap_or([0.0; 4]), tt.translation.sample(t).unwrap_or([f32::NAN; 3]));
                        [q[0], q[1], q[2], q[3], p[0], p[1], p[2]]
                    })
                    .collect();
                let mut line = format!("move {name} {n} 20 {}", poses.len() - 1);
                for k in needed(&poses) {
                    let p = poses[k];
                    line += &format!(" {k} {:.3} {:.3} {:.3} {:.3} {:.2} {:.2} {:.2}", p[0], p[1], p[2], p[3], p[4], p[5], p[6]);
                }
                lines.push((format!("move {name} {n}"), line));
            }
            for (n, keys) in shown_tracks(seq) {
                let when: String = keys.iter().map(|(t, on)| format!(" {t:.3} {}", *on as u8)).collect();
                lines.push((format!("show {name} {n}"), format!("show {name} {n}{when}")));
            }
            self.keep_parts(&[], lines);
        }
        if !file.starts_with(CLIPS) {
            return;
        }
        let known = self.turning_nodes();
        let at = times(seq);
        let lines: Vec<(String, String)> = weapon_tracks(seq)
            .map(|(n, tt)| (n.to_ascii_lowercase(), tt))
            .filter(|(n, _)| n == MUZZLE || known.contains(n))
            .map(|(n, tt)| {
                let mut line = format!("turn {name} {n} {RATE} {}", at.len());
                for &t in &at {
                    // Without a turn or a place of its own in the clip: the model's.
                    let (q, p) = (tt.rotation_at(t).unwrap_or([0.0; 4]), tt.translation.sample(t).unwrap_or([f32::NAN; 3]));
                    line += &format!(" {:.4} {:.4} {:.4} {:.4} {:.2} {:.2} {:.2}", q[0], q[1], q[2], q[3], p[0], p[1], p[2]);
                }
                (format!("turn {name} {n}"), line)
            })
            .collect();
        self.keep_parts(&[], lines);
    }

    /// The heavy gun at `path` (`bytes`) cooked in its parts; None: it is one piece.
    pub(crate) fn heavy_gun(&mut self, path: &str, bytes: &[u8]) -> Option<String> {
        if !path.contains("\\2handhandle\\") {
            return None;
        }
        let gun = format!("{}.nvm", short_hash(&format!("weapon|{path}")));
        if self.parts.done.contains(&gun) {
            return Some(gun);
        }
        let mut known = self.turning_nodes();
        known.extend(self.moved_nodes());
        let mut split = nvv_mesh::split(bytes, &self.schema, &|n| known.contains(&n.to_ascii_lowercase())).ok()?;
        // A clip that moves the gun as a whole (`##MinigunGun`, all of it but what hangs on the
        // back) leaves nothing to be the gun: it was then cooked in one piece, its pack in the
        // hands and its barrels still (13 of 14 heavy guns, device log 2026-12-27). That node
        // is the gun, and what else moves of it does so in it.
        while let Some(all) = whole_gun(&split) {
            known.remove(&all);
            split = nvv_mesh::split(bytes, &self.schema, &|n| known.contains(&n.to_ascii_lowercase())).ok()?;
        }
        let place = nvv_mesh::node_places(bytes, &self.schema, "##ProjectileNode");
        eprintln!(
            "heavy gun {path}: hung {:?}, moving {:?}, nodes {:?}",
            split.hung.iter().map(|(b, m)| format!("{b}: {} triangles", m.triangle_count())).collect::<Vec<_>>(),
            split.moving.iter().map(|m| format!("{}: {} triangles", m.node, m.model.triangle_count())).collect::<Vec<_>>(),
            split.nodes
        );
        if (split.hung.is_empty() && split.moving.is_empty() && place.is_none()) || split.gun.parts.is_empty() {
            return None;
        }
        let mut lines = Vec::new();
        for (k, (bone, mut m)) in split.hung.into_iter().enumerate() {
            let name = write_model(self, &mut m, Glow::None, false, path, &format!("|hung{k}")).0;
            lines.push((format!("hung {gun} {k}"), format!("hung {gun} {name} {}", bone.replace(' ', "_"))));
        }
        self.write_moving(path, &gun, split.moving, &mut lines);
        if let Some((parent, rest)) = place {
            lines.push((format!("part {gun} {MUZZLE}"), format!("part {gun} - {MUZZLE} {} {}", pose_text(&parent), pose_text(&rest))));
        }
        let mut body = split.gun;
        let name = write_model(self, &mut body, Glow::None, false, path, "").0;
        self.keep_parts(&[format!("hung {gun} "), format!("part {gun} ")], lines);
        self.parts.done.insert(name.clone());
        Some(name)
    }

    /// The parts of a gun as models of their own.
    fn write_moving(&mut self, path: &str, gun: &str, moving: Vec<nvv_mesh::Moving>, lines: &mut Vec<(String, String)>) {
        for mut m in moving {
            let node = m.node.to_ascii_lowercase();
            let name = if m.model.parts.is_empty() { "-".into() } else { write_model(self, &mut m.model, Glow::None, false, path, &format!("|{node}")).0 };
            let under = m.under.map_or(String::new(), |u| format!(" under:{}", u.to_ascii_lowercase()));
            lines.push((format!("part {gun} {node}"), format!("part {gun} {name} {node} {} {}{}{under}", pose_text(&m.parent), pose_text(&m.rest), if m.hidden { " hidden" } else { "" })));
        }
    }

    /// Any other gun at `path` (`bytes`), cooked whole as `gun`: the parts its reload or its
    /// firing moves, and the rest of it, beside that.
    pub(crate) fn jointed_gun(&mut self, path: &str, bytes: &[u8], gun: &str) {
        if !self.parts.done.insert(gun.to_string()) {
            return;
        }
        let known = self.moved_nodes();
        if known.is_empty() {
            return;
        }
        let Ok(split) = nvv_mesh::split(bytes, &self.schema, &|n| known.contains(&n.to_ascii_lowercase())) else { return };
        let gone = [format!("body {gun} "), format!("part {gun} "), format!("hung {gun} ")];
        // Nothing of it moves; or everything does (a gun of one shape under a moving node).
        if split.moving.is_empty() || split.gun.parts.is_empty() {
            self.keep_parts(&gone, Vec::new());
            return;
        }
        eprintln!("gun {path}: moving {:?}", split.moving.iter().map(|m| format!("{}{}: {} triangles", m.node, if m.hidden { " (hidden)" } else { "" }, m.model.triangle_count())).collect::<Vec<_>>());
        let mut lines = Vec::new();
        self.write_moving(path, gun, split.moving, &mut lines);
        // What hangs from the holder stays where the whole gun has it.
        let mut body = split.gun;
        body.parts.extend(split.hung.into_iter().flat_map(|h| h.1.parts));
        let name = write_model(self, &mut body, Glow::None, false, path, "|body").0;
        lines.push((format!("body {gun} "), format!("body {gun} {name}")));
        self.keep_parts(&gone, lines);
    }

    /// Puts `lines` (by key) into `weapon/parts.txt`, those whose key begins as one of `gone`
    /// taken out first.
    fn keep_parts(&mut self, gone: &[String], lines: Vec<(String, String)>) {
        if lines.is_empty() && gone.is_empty() {
            return;
        }
        let dir = self.dir.join("weapon");
        let path = dir.join("parts.txt");
        // Read once: read again for every gun and clip, a file held for a moment by something
        // else (a virus scanner has each one just written) was taken for an empty one.
        let all = self.parts.lines.get_or_insert_with(|| match std::fs::read_to_string(&path) {
            Ok(t) => t.lines().enumerate().filter_map(|(n, l)| Some((key_of(l, n)?, l.to_string()))).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => panic!("weapon/parts.txt cannot be read: {e}"),
        });
        let before = all.clone();
        all.retain(|k, _| !gone.iter().any(|g| k.starts_with(g.as_str())));
        all.extend(lines);
        if *all != before {
            std::fs::create_dir_all(&dir).expect("weapon folder");
            std::fs::write(&path, all.values().map(|l| format!("{l}\n")).collect::<String>()).expect("weapon/parts.txt");
        }
    }

    /// For the cook's log: how many guns have a pack for the back, and parts that move.
    pub(crate) fn told_parts(&self) -> String {
        let of = |what: &str| -> usize {
            let guns: BTreeSet<&str> = self.parts.lines.iter().flatten().filter_map(|(k, _)| k.strip_prefix(what)?.split(' ').next()).collect();
            guns.len()
        };
        format!("heavy guns: {} with an ammunition pack for the back; {} guns with parts that move", of("hung "), of("part "))
    }
}

/// The node (lower case) all of a gun is under, when nothing is left of it without what moves:
/// the outermost of those with the most to it.
fn whole_gun(split: &nvv_mesh::Split) -> Option<String> {
    if !split.gun.parts.is_empty() {
        return None;
    }
    split.moving.iter().filter(|m| m.under.is_none()).max_by_key(|m| m.model.triangle_count()).map(|m| m.node.to_ascii_lowercase())
}

fn pose_text(t: &fnv_nif::scene::Transform) -> String {
    let p = pose_of(t);
    format!("{:.5} {:.5} {:.5} {:.5} {:.3} {:.3} {:.3} {:.4}", p.q[0], p.q[1], p.q[2], p.q[3], p.t[0], p.t[1], p.t[2], p.s)
}

/// A line's key in the file: what it is and what it is of (a gun's hung parts in their order).
fn key_of(line: &str, n: usize) -> Option<String> {
    let f: Vec<&str> = line.splitn(5, ' ').collect();
    match f[..] {
        ["hung", gun, ..] => Some(format!("hung {gun} {n:04}")),
        ["part", gun, _, node, ..] => Some(format!("part {gun} {node}")),
        [what @ ("turn" | "move" | "show"), clip, node, ..] => Some(format!("{what} {clip} {node}")),
        ["body", gun, ..] => Some(format!("body {gun} ")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_poses_that_matter_are_kept() {
        let at = |x: f32| [1.0, 0.0, 0.0, 0.0, x, 0.0, 0.0];
        // Still, then out, then still again.
        let poses: Vec<_> = (0..10).map(|_| at(0.0)).chain((1..=10).map(|k| at(k as f32 * 4.0))).chain((0..10).map(|_| at(40.0))).collect();
        assert_eq!(needed(&poses), [0, 9, 19, 29]);
        assert_eq!((needed(&poses[..1]), needed(&poses[..2])), (vec![0], vec![0, 1]));
        // A place that is not said stays unsaid.
        let mut p = vec![[1.0, 0.0, 0.0, 0.0, f32::NAN, f32::NAN, f32::NAN]; 5];
        p[2][1] = 0.5;
        assert_eq!(needed(&p), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_clip_that_moves_the_whole_gun_leaves_it_a_gun() {
        let model = |n: usize| nvv_mesh::Model { parts: (0..n).map(|_| nvv_mesh::Part { indices: vec![0; 3], ..Default::default() }).collect(), ..Default::default() };
        let moving = |node: &str, n: usize, under: Option<&str>| nvv_mesh::Moving { node: node.into(), parent: fnv_nif::scene::Transform::IDENTITY, rest: fnv_nif::scene::Transform::IDENTITY, hidden: false, under: under.map(Into::into), model: model(n) };
        let mut s = nvv_mesh::Split { moving: vec![moving("##MinigunBarrel", 9, Some("##MinigunGun")), moving("##Ammo", 1, None), moving("##MinigunGun", 5, None)], ..Default::default() };
        assert_eq!(whole_gun(&s).as_deref(), Some("##minigungun"));
        s.gun = model(1);
        assert_eq!(whole_gun(&s), None);
        assert_eq!(whole_gun(&nvv_mesh::Split::default()), None);
    }

    #[test]
    fn a_line_is_known_by_what_it_is_of() {
        assert_eq!(key_of("part a.nvm b.nvm ##minigunbarrel 1 0 0 0", 3).as_deref(), Some("part a.nvm ##minigunbarrel"));
        assert_eq!(key_of("turn c.nvk ##minigunbarrel 40 101 1 0", 4).as_deref(), Some("turn c.nvk ##minigunbarrel"));
        assert_eq!(key_of("hung a.nvm b.nvm Bip01_Spine2", 5).as_deref(), Some("hung a.nvm 0005"));
        assert_eq!(key_of("move c.nvk ##magazine 20 51 1 0", 6).as_deref(), Some("move c.nvk ##magazine"));
        assert_eq!(key_of("show c.nvk ##nifround 0.000 1", 7).as_deref(), Some("show c.nvk ##nifround"));
        assert_eq!(key_of("body a.nvm b.nvm", 8).as_deref(), Some("body a.nvm "));
        assert_eq!(key_of("", 6), None);
    }
}
