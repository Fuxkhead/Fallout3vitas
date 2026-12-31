//! The saved game: a small text file (`ux0:data/newvitas/save.txt`) with where the player is,
//! the time of day, health, the weapon's rounds, and every placed actor whose state changed
//! (moved, hurt or dead). Written to `save.tmp` and renamed over the old file, so a save cut
//! short leaves the last good one.
//!
//! ```text
//! newvitas save 1
//! place I0001A2B3            (W<worldspace> or I<interior cell>)
//! pos x y z
//! look yaw pitch             (radians)
//! outside x y z              (where the player last was outside)
//! hour 10.25
//! health 87
//! gun 9 107                  (magazine, carried)
//! kills 3
//! found x,y x,y ...          (map markers found, by rounded position)
//! items 3 120                (Stimpaks, caps)
//! xp 350 2                   (experience, level)
//! radio RadioNewVegasTA      (the station the Pip-Boy is tuned to)
//! onair <REF> <INFO>         (each live station's line on the air: its programme goes on)
//! trader <REF> <along> <post or -> <seconds waited there>   (`caravans::Traveller`)
//! onfoot <REF> <PACK> <post or ->    (on a long walk: its package, a patrol's next post)
//! ammo E_Cell 8              (rounds for other weapons)
//! taken <REF> <REF> ...      (bodies searched)
//! actor <REF> x y z rot_z health dead(0/1)
//! body <REF> x y z <bone>,...      (how a dead one lies, `BodySave`)
//! mine <WEAP> <place> x y z nx ny nz safe(0/1)   (one the player laid, `MineSave`)
//! ```

use glam::{Mat4, Quat, Vec3};
use nvv_cooked::interiors::Place;
use std::path::Path;

const HEADER: &str = "newvitas save 1";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActorSave {
    pub form_id: u32,
    pub pos: Vec3,
    pub rot_z: f32,
    pub health: f32,
    pub dead: bool,
}

/// How a body lies: the world matrices of the bones of its ragdoll, by bone index.
#[derive(Clone, Debug, PartialEq)]
pub struct BodySave {
    pub form_id: u32,
    pub bones: Vec<(usize, Mat4)>,
}

impl BodySave {
    /// `body <REF> <x> <y> <z> <bone>,<dx>,<dy>,<dz>,<qx>,<qy>,<qz>,<qw>,<scale> ...`: places
    /// in tenths of a unit from the first bone's, turns in ten thousandths, scales in
    /// thousandths. None for a pose that is no pose.
    fn line(&self) -> Option<String> {
        let at = self.bones.first()?.1.w_axis.truncate();
        if !self.bones.iter().all(|(_, m)| m.is_finite()) || !at.is_finite() {
            return None;
        }
        let mut t = format!("body {:08X} {:.1} {:.1} {:.1}", self.form_id, at.x, at.y, at.z);
        for (b, m) in &self.bones {
            let (s, q, p) = m.to_scale_rotation_translation();
            let (d, q) = ((p - at) * 10.0, q.normalize() * 10_000.0);
            if !q.is_finite() {
                return None;
            }
            t += &format!(" {b},{:.0},{:.0},{:.0},{:.0},{:.0},{:.0},{:.0},{:.0}", d.x, d.y, d.z, q.x, q.y, q.z, q.w, s.x * 1000.0);
        }
        t.push('\n');
        Some(t)
    }

    /// Reads one ([`BodySave::line`]'s fields after `body`).
    fn read(f: &[&str]) -> Option<BodySave> {
        let form_id = u32::from_str_radix(f.first()?, 16).ok()?;
        let n = |i: usize| f.get(i).and_then(|x| x.parse::<f32>().ok()).filter(|x| x.is_finite());
        let at = Vec3::new(n(1)?, n(2)?, n(3)?);
        let mut bones = Vec::with_capacity(f.len().saturating_sub(4));
        for b in &f[4..] {
            let v: Vec<i32> = b.split(',').map(|x| x.parse().ok()).collect::<Option<_>>()?;
            let &[bone, x, y, z, qx, qy, qz, qw, s] = v.as_slice() else { return None };
            let q = Quat::from_xyzw(qx as f32, qy as f32, qz as f32, qw as f32);
            if !(0..512).contains(&bone) || q.length_squared() < 1.0 || s <= 0 {
                return None;
            }
            let p = at + Vec3::new(x as f32, y as f32, z as f32) / 10.0;
            bones.push((bone as usize, Mat4::from_scale_rotation_translation(Vec3::splat(s as f32 / 1000.0), q.normalize(), p)));
        }
        (!bones.is_empty()).then_some(BodySave { form_id, bones })
    }
}

/// A mine (or a charge) the player laid that still lies there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MineSave {
    pub weapon: u32,
    pub place: Place,
    pub pos: Vec3,
    /// The way up of the surface it lies on.
    pub normal: Vec3,
    /// Disarmed and not picked up yet.
    pub safe: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SaveGame {
    pub place: Place,
    pub pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub outside: Vec3,
    pub hour: f32,
    pub health: f32,
    pub mag: u32,
    pub reserve: u32,
    pub kills: u32,
    pub found: Vec<(i32, i32)>,
    /// Stimpaks and caps (None in a save from before items).
    pub items: Option<(u32, u32)>,
    /// Experience and level (None in a save from before them).
    pub xp: Option<(u32, u32)>,
    pub radio: Option<String>,
    /// Each live station's line on the air (its reference, the line): the programme goes
    /// on from it after a load. Before, a load started every station afresh at RadioHello,
    /// and Galaxy News Radio, cut off between its songs, kept its count of songs played
    /// and never played music again (2026-12-10).
    pub on_air: Vec<(u32, u32)>,
    /// How far along its road each caravan trader is.
    pub traders: Vec<(u32, crate::caravans::Traveller)>,
    /// Who is on a long walk, on which package, and to which post of a patrol.
    pub on_foot: Vec<(u32, u32, Option<usize>)>,
    /// The radios of the world that were switched (the game's count of their activations is
    /// odd); None in a save from before them.
    pub radios: Option<Vec<u32>>,
    /// The active quest (its name), if one.
    pub active_quest: Option<String>,
    /// The quests in the order they came onto the Pip-Boy's list (none in a save from
    /// before 2026-12-28).
    pub quest_order: Vec<u32>,
    /// The player's own map marker: on a world map (its root worldspace, the map's own
    /// terms) or in a room.
    pub own_marker: Option<(Place, Vec3)>,
    /// The parts of each place the player has been near (the local map).
    pub explored: crate::explored::Explored,
    /// The weapon held and the weapons carried with their magazines (None in a save from
    /// before weapons could be picked up).
    pub weapons: Option<(u32, Vec<(u32, u32)>)>,
    /// Bobby pins, skill points unspent and the skills' values (None in older saves).
    pub pins: Option<u32>,
    pub skills: Option<(u32, Vec<u32>)>,
    /// Quick-select hotkey slots (`D-Pad UP` wheel): 8 optional item FormIDs.
    pub hotkeys: [Option<u32>; 8],
    pub ammo: Vec<(String, u32)>,
    pub taken: Vec<u32>,
    pub actors: Vec<ActorSave>,
    /// How the dead lie (none in a save from before 1224t: they are laid anew).
    pub bodies: Vec<BodySave>,
    /// The player's mines lying about.
    pub mines: Vec<MineSave>,
}

fn place_text(p: Place) -> String {
    match p {
        Place::Exterior(w) => format!("W{w:08X}"),
        Place::Interior(c) => format!("I{c:08X}"),
    }
}

fn place_of(s: &str) -> Option<Place> {
    let v = u32::from_str_radix(s.get(1..)?, 16).ok()?;
    match s.as_bytes().first()? {
        b'W' => Some(Place::Exterior(v)),
        b'I' => Some(Place::Interior(v)),
        _ => None,
    }
}

impl SaveGame {
    pub fn to_text(&self) -> String {
        let v = |p: Vec3| format!("{:.1} {:.1} {:.1}", p.x, p.y, p.z);
        let mut t = format!(
            "{HEADER}\nplace {}\npos {}\nlook {:.4} {:.4}\noutside {}\nhour {:.3}\nhealth {:.1}\ngun {} {}\nkills {}\n",
            place_text(self.place),
            v(self.pos),
            self.yaw,
            self.pitch,
            v(self.outside),
            self.hour,
            self.health,
            self.mag,
            self.reserve,
            self.kills
        );
        if !self.found.is_empty() {
            t += "found";
            for (x, y) in &self.found {
                t += &format!(" {x},{y}");
            }
            t += "\n";
        }
        if let Some((s, c)) = self.items {
            t += &format!("items {s} {c}\n");
        }
        if let Some((x, l)) = self.xp {
            t += &format!("xp {x} {l}\n");
        }
        if let Some(r) = &self.radio {
            t += &format!("radio {r}\n");
        }
        for (r, i) in &self.on_air {
            t += &format!("onair {r:08X} {i:08X}\n");
        }
        for (r, w) in self.traders.iter().filter(|w| w.1.along.is_finite() && w.1.waited.is_finite()) {
            t += &format!("trader {r:08X} {:.0} {} {:.0}\n", w.along, w.post.map_or("-".to_string(), |k| k.to_string()), w.waited);
        }
        for (r, p, post) in &self.on_foot {
            t += &format!("onfoot {r:08X} {p:08X} {}\n", post.map_or("-".to_string(), |k| k.to_string()));
        }
        if let Some(l) = &self.radios {
            t += "radios";
            for r in l {
                t += &format!(" {r:08X}");
            }
            t += "\n";
        }
        if let Some(q) = self.active_quest.as_deref().filter(|q| !q.trim().is_empty()) {
            t += &format!("active {}\n", q.trim());
        }
        for chunk in self.quest_order.chunks(16) {
            t += "questorder";
            for q in chunk {
                t += &format!(" {q:08X}");
            }
            t += "\n";
        }
        if let Some((p, at)) = self.own_marker.filter(|m| m.1.is_finite()) {
            t += &format!("marker {} {}\n", place_text(p), v(at));
        }
        for l in self.explored.lines(place_text) {
            t += &format!("seen {l}\n");
        }
        if let Some(p) = self.pins {
            t += &format!("pins {p}\n");
        }
        if let Some((points, values)) = &self.skills {
            t += &format!("skills {points}");
            for v in values {
                t += &format!(" {v}");
            }
            t += "\n";
        }
        if let Some((held, carried)) = &self.weapons {
            t += &format!("weapons {held:08X}");
            for (id, mag) in carried {
                t += &format!(" {id:08X}:{mag}");
            }
            t += "\n";
        }
        if self.hotkeys.iter().any(Option::is_some) {
            t += "hotkeys";
            for slot in &self.hotkeys {
                match slot {
                    Some(id) => t += &format!(" {id:08X}"),
                    None => t += " 0",
                }
            }
            t += "\n";
        }
        for (k, n) in &self.ammo {
            t += &format!("ammo {k} {n}\n");
        }
        for chunk in self.taken.chunks(16) {
            t += "taken";
            for r in chunk {
                t += &format!(" {r:08X}");
            }
            t += "\n";
        }
        for a in &self.actors {
            t += &format!("actor {:08X} {} {:.4} {:.1} {}\n", a.form_id, v(a.pos), a.rot_z, a.health, a.dead as u8);
        }
        for b in &self.bodies {
            t += b.line().as_deref().unwrap_or_default();
        }
        for m in self.mines.iter().filter(|m| m.pos.is_finite() && m.normal.is_finite()) {
            t += &format!("mine {:08X} {} {} {:.3} {:.3} {:.3} {}\n", m.weapon, place_text(m.place), v(m.pos), m.normal.x, m.normal.y, m.normal.z, m.safe as u8);
        }
        t
    }

    /// None when the text is not a save of this version or misses where the player is.
    pub fn parse(text: &str) -> Option<SaveGame> {
        let mut lines = text.lines();
        if lines.next()?.trim() != HEADER {
            return None;
        }
        let (mut place, mut pos) = (None, None);
        let mut s = SaveGame { place: Place::Exterior(0), pos: Vec3::ZERO, yaw: 0.0, pitch: 0.0, outside: Vec3::ZERO, hour: 10.0, health: 100.0, mag: 0, reserve: 0, kills: 0, found: Vec::new(), items: None, xp: None, radio: None, on_air: Vec::new(), traders: Vec::new(), on_foot: Vec::new(), radios: None, active_quest: None, quest_order: Vec::new(), own_marker: None, explored: Default::default(), weapons: None, pins: None, skills: None, hotkeys: [None; 8], ammo: Vec::new(), taken: Vec::new(), actors: Vec::new(), bodies: Vec::new(), mines: Vec::new() };
        let mut outside = None;
        for l in lines {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f.get(i).and_then(|x| x.parse::<f32>().ok());
            let v3 = |i: usize| Some(Vec3::new(n(i)?, n(i + 1)?, n(i + 2)?));
            match f.first().copied() {
                Some("place") => place = f.get(1).and_then(|p| place_of(p)),
                Some("pos") => pos = v3(1),
                Some("look") => {
                    s.yaw = n(1).unwrap_or(0.0);
                    s.pitch = n(2).unwrap_or(0.0);
                }
                Some("outside") => outside = v3(1),
                Some("hour") => s.hour = n(1).unwrap_or(10.0).rem_euclid(24.0),
                Some("health") => s.health = n(1).unwrap_or(100.0),
                Some("gun") => {
                    s.mag = f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0);
                    s.reserve = f.get(2).and_then(|x| x.parse().ok()).unwrap_or(0);
                }
                Some("found") => {
                    s.found = f[1..].iter().filter_map(|k| {
                        let (x, y) = k.split_once(',')?;
                        Some((x.parse().ok()?, y.parse().ok()?))
                    }).collect();
                }
                Some("items") => s.items = Some((f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0), f.get(2).and_then(|x| x.parse().ok()).unwrap_or(0))),
                Some("xp") => s.xp = Some((f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0), f.get(2).and_then(|x| x.parse().ok()).unwrap_or(1))),
                Some("radio") => s.radio = f.get(1).map(|x| x.to_string()),
                Some("onair") => {
                    if let (Some(r), Some(i)) = (f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()), f.get(2).and_then(|x| u32::from_str_radix(x, 16).ok())) {
                        s.on_air.push((r, i));
                    }
                }
                Some("trader") => {
                    if let (Some(r), Some(along), Some(waited)) = (f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()), n(2), n(4)) {
                        s.traders.push((r, crate::caravans::Traveller { along, post: f.get(3).and_then(|x| x.parse().ok()), waited }));
                    }
                }
                Some("onfoot") => {
                    if let (Some(r), Some(p)) = (f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()), f.get(2).and_then(|x| u32::from_str_radix(x, 16).ok())) {
                        s.on_foot.push((r, p, f.get(3).and_then(|x| x.parse().ok())));
                    }
                }
                Some("radios") => s.radios = Some(f[1..].iter().filter_map(|x| u32::from_str_radix(x, 16).ok()).collect()),
                Some("questorder") => s.quest_order.extend(f[1..].iter().filter_map(|x| u32::from_str_radix(x, 16).ok())),
                Some("marker") => s.own_marker = f.get(1).and_then(|p| place_of(p)).zip(v3(2)),
                Some("seen") => {
                    if let (Some(p), Some(row)) = (f.get(1).and_then(|p| place_of(p)), f.get(2)) {
                        s.explored.read(p, row, &f[3..]);
                    }
                }
                Some("active") => s.active_quest = Some(f[1..].join(" ")).filter(|q| !q.is_empty()),
                Some("pins") => s.pins = f.get(1).and_then(|x| x.parse().ok()),
                Some("skills") => {
                    let v: Vec<u32> = f[1..].iter().filter_map(|x| x.parse().ok()).collect();
                    if let Some((p, rest)) = v.split_first() {
                        s.skills = Some((*p, rest.to_vec()));
                    }
                }
                Some("weapons") => {
                    if let Some(held) = f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()) {
                        let carried = f[2..]
                            .iter()
                            .filter_map(|x| {
                                let (id, mag) = x.split_once(':')?;
                                Some((u32::from_str_radix(id, 16).ok()?, mag.parse().ok()?))
                            })
                            .collect();
                        s.weapons = Some((held, carried));
                    }
                }
                Some("ammo") => {
                    if let (Some(k), Some(n)) = (f.get(1), f.get(2).and_then(|x| x.parse().ok())) {
                        s.ammo.push((k.to_string(), n));
                    }
                }
                Some("hotkeys") => {
                    for (slot, raw) in s.hotkeys.iter_mut().zip(f[1..].iter()) {
                        *slot = u32::from_str_radix(raw, 16).ok().filter(|&v| v != 0);
                    }
                }
                Some("taken") => s.taken.extend(f[1..].iter().filter_map(|x| u32::from_str_radix(x, 16).ok())),
                Some("kills") => s.kills = f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0),
                Some("actor") => {
                    let (Some(id), Some(p), Some(rot), Some(h)) = (f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()), v3(2), n(5), n(6)) else { continue };
                    s.actors.push(ActorSave { form_id: id, pos: p, rot_z: rot, health: h, dead: f.get(7) == Some(&"1") });
                }
                Some("body") => s.bodies.extend(BodySave::read(&f[1..])),
                Some("mine") => {
                    let (Some(weapon), Some(place), Some(pos), Some(normal)) = (f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok()), f.get(2).and_then(|p| place_of(p)), v3(3), v3(6)) else { continue };
                    s.mines.push(MineSave { weapon, place, pos, normal, safe: f.get(9) == Some(&"1") });
                }
                _ => {}
            }
        }
        s.place = place?;
        s.pos = pos?;
        s.outside = outside.unwrap_or(s.pos);
        Some(s)
    }

    /// Reads `file`; None when it is missing or not a save.
    pub fn read(file: &Path) -> Option<SaveGame> {
        SaveGame::parse(&std::fs::read_to_string(file).ok()?)
    }

    /// Writes `text` to `file` through a temporary file beside it.
    pub fn write_text(file: &Path, text: &str) -> std::io::Result<()> {
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        // Some file systems refuse to rename over an existing file.
        let _ = std::fs::remove_file(file);
        std::fs::rename(&tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SaveGame {
        SaveGame {
            place: Place::Interior(0x0010_4E5C),
            pos: Vec3::new(3177.0, 2268.5, 14468.0),
            yaw: 1.25,
            pitch: -0.1,
            outside: Vec3::new(-71678.0, 522.0, 8273.0),
            hour: 21.5,
            health: 63.0,
            mag: 4,
            reserve: 107,
            kills: 2,
            found: vec![(-70992, 2560), (66007, -21924)],
            items: Some((3, 120)),
            xp: Some((350, 2)),
            radio: Some("RadioNewVegasTA".into()),
            on_air: vec![(0x0010_0001, 0x0020_0002)],
            on_foot: vec![(0x0A01_7A8D, 0x0001_BC5C, None), (0x0A06_C5D6, 0x0005_5130, Some(7))],
            traders: vec![(0x0A06_3C05, crate::caravans::Traveller { along: 412_345.0, post: None, waited: 0.0 }), (0x0A06_3C06, crate::caravans::Traveller { along: 9.0, post: Some(3), waited: 61.0 })],
            radios: Some(vec![0x0A00_1234, 0x0A00_5678]),
            active_quest: Some("Ain't That a Kick in the Head".into()),
            quest_order: vec![0x0A01_4E85, 0x0A01_4E84],
            own_marker: Some((Place::Interior(0x0A00_1234), Vec3::new(10.0, -20.5, 3.0))),
            explored: {
                let mut e = crate::explored::Explored::default();
                e.read(Place::Interior(0x0A00_1234), "-3", &["-4:2", "5:5"]);
                e
            },
            weapons: Some((0x000E_3778, vec![(0x000E_3778, 9), (0x0008_F21A, 7)])),
            pins: Some(7),
            skills: Some((12, vec![15, 15, 15, 15, 40, 15, 15, 15, 15, 15, 15, 15, 15])),
            hotkeys: [Some(0x000E_3778), None, Some(0x0001_5169), None, None, None, None, Some(0x0008_F21A)],
            ammo: vec![("E_Cell".into(), 8)],
            taken: vec![0x0010_A0B1],
            actors: vec![
                ActorSave { form_id: 0x0010_A0B1, pos: Vec3::new(-70000.0, 1000.0, 8300.0), rot_z: 3.1, health: 0.0, dead: true },
                ActorSave { form_id: 0x0010_A0B2, pos: Vec3::new(-70100.0, 1100.0, 8310.0), rot_z: 0.5, health: 12.0, dead: false },
            ],
            bodies: Vec::new(),
            mines: Vec::new(),
        }
    }

    #[test]
    fn a_save_reads_back() {
        let s = sample();
        let back = SaveGame::parse(&s.to_text()).expect("parses");
        assert_eq!(back, s);
    }

    /// A body lies after a load as it lay when saved: before, only where it stood was kept
    /// and it was tipped over from its standing pose (device, 2026-12-24).
    #[test]
    fn a_body_lies_as_it_lay_when_saved() {
        let mut s = sample();
        let bone = |b: usize, a: f32, at: Vec3, k: f32| (b, Mat4::from_scale_rotation_translation(Vec3::splat(k), Quat::from_euler(glam::EulerRot::XYZ, a, 1.3 - a, a * 2.0), at));
        let lies = vec![bone(0, 0.4, Vec3::new(-70012.3, 1004.1, 8291.7), 1.0), bone(4, -1.9, Vec3::new(-69980.0, 1031.5, 8288.2), 0.97), bone(37, 2.6, Vec3::new(-70055.5, 960.0, 8290.0), 1.12)];
        s.bodies = vec![BodySave { form_id: 0x0010_A0B1, bones: lies.clone() }];
        let text = s.to_text();
        assert!(text.lines().find(|l| l.starts_with("body ")).unwrap().len() < 200);
        let back = SaveGame::parse(&text).expect("parses");
        assert_eq!((back.bodies.len(), back.bodies[0].form_id), (1, 0x0010_A0B1));
        for ((a, m), (b, n)) in lies.iter().zip(&back.bodies[0].bones) {
            assert_eq!(a, b);
            // A point a hand's length out on the bone, within a tenth of a unit or two.
            for p in [Vec3::ZERO, Vec3::X * 20.0, Vec3::Y * 20.0] {
                assert!(m.transform_point3(p).distance(n.transform_point3(p)) < 0.15, "bone {a}");
            }
        }
        // Broken ones are left out, the rest of the save kept.
        s.bodies = vec![BodySave { form_id: 1, bones: vec![(0, Mat4::from_translation(Vec3::splat(f32::NAN)))] }, BodySave { form_id: 2, bones: Vec::new() }];
        let back = SaveGame::parse(&(s.to_text() + "body 0010A0B1 1 2 3 4,5\nbody\nbody zz 1 2 3\n")).unwrap();
        assert!(back.bodies.is_empty());
        assert_eq!(back.actors, s.actors);
    }

    #[test]
    fn other_text_is_not_a_save() {
        assert!(SaveGame::parse("hello\nplace W000DA726\n").is_none());
        assert!(SaveGame::parse("newvitas save 1\nhour 3\n").is_none(), "no place or position");
    }

    #[test]
    fn writes_through_a_temporary_file() {
        let dir = std::env::temp_dir().join(format!("nvv-save-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("save.txt");
        SaveGame::write_text(&f, "old").unwrap();
        SaveGame::write_text(&f, &sample().to_text()).unwrap();
        assert_eq!(SaveGame::read(&f), Some(sample()));
        assert!(!dir.join("save.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_players_mines_come_back_where_they_lay() {
        let mut s = sample();
        let a = MineSave { weapon: 0x0000_433C, place: Place::Exterior(0x0A07_EA1F), pos: Vec3::new(20840.5, -35140.0, 12392.2), normal: Vec3::new(0.0, 0.6, 0.8), safe: false };
        let b = MineSave { safe: true, place: Place::Interior(0x0A00_1234), ..a };
        s.mines = vec![a, b];
        let back = SaveGame::parse(&s.to_text()).unwrap();
        assert_eq!(back.mines, vec![a, b]);
        // A save from before has none.
        assert!(SaveGame::parse(&sample().to_text()).unwrap().mines.is_empty());
    }
}
