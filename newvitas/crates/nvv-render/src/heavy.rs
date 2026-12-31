//! The heavy guns' packs and moving parts (`weapon/parts.txt`, made by `nvv-actors`): a
//! minigun's ammunition pack, a Gatling laser's and a Flamer's tank on the holder's back, the
//! minigun's barrels turning as its firing clip turns them, and the spot a Gatling laser's shots
//! leave from going from barrel to barrel. Without the file the guns are drawn as they were.

use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

/// Where a gun's shots leave it.
const MUZZLE: &str = "##projectilenode";
/// A creature's own firing clip that says nothing of the gun's parts goes by one this near its
/// length (the super mutants' `2hhattackspin.kf` is as long as the people's, mark for mark).
const LIKE: f32 = 0.1;

/// A pose: turn, place, size.
type Pose = (Quat, Vec3, f32);

#[derive(Clone, Debug)]
pub struct Part {
    /// Its model, in the gun model's own space; None for a place alone.
    pub model: Option<String>,
    node: String,
    parent: Mat4,
    rest: Pose,
    /// From the gun's space into the node's own as it lies at rest.
    back: Mat4,
    /// Not seen but in a clip that shows it (a rocket on its way in).
    hidden: bool,
    /// The part that takes it along.
    under: Option<String>,
    /// Those that do, from the nearest up.
    over: Vec<Part>,
}

struct Turn {
    node: String,
    rate: f32,
    /// The last pose's number, and the poses said by theirs; any between lie evenly.
    last: f32,
    poses: Vec<(f32, Option<Quat>, Option<Vec3>)>,
}

impl Turn {
    fn len(&self) -> f32 {
        self.last.max(1.0) / self.rate
    }

    /// The node under its parent at `t`, `rest` where the clip does not say.
    fn at(&self, t: f32, rest: Pose) -> Mat4 {
        let x = (t.max(0.0) * self.rate).min(self.last);
        let next = self.poses.partition_point(|p| p.0 <= x).clamp(1, self.poses.len().max(2) - 1).min(self.poses.len() - 1);
        let (a, b) = (self.poses[next.saturating_sub(1)], self.poses[next]);
        let k = ((x - a.0) / (b.0 - a.0).max(1e-3)).clamp(0.0, 1.0);
        let q = a.1.zip(b.1).map_or(rest.0, |(a, b)| a.slerp(b, k));
        let p = a.2.zip(b.2).map_or(rest.1, |(a, b)| a.lerp(b, k));
        Mat4::from_scale_rotation_translation(Vec3::splat(rest.2), q, p)
    }
}

#[derive(Default)]
pub struct Heavy {
    hung: HashMap<String, Vec<(String, String)>>,
    parts: HashMap<String, Vec<Part>>,
    turns: HashMap<String, Vec<Turn>>,
    /// The guns that are whole but while a clip moves their parts: what is left of them then.
    bodies: HashMap<String, String>,
    /// As `turns`, for the clips that move those (known by their names only).
    moves: HashMap<String, Vec<Turn>>,
    /// When a clip shows a node, and when it hides it.
    shows: HashMap<String, Vec<(String, Vec<(f32, bool)>)>>,
}

/// `cooked`'s, read once: the world's actors and the player's two rigs share it.
pub fn of(cooked: &Path) -> Rc<Heavy> {
    thread_local!(static READ: std::cell::RefCell<Option<Rc<Heavy>>> = const { std::cell::RefCell::new(None) });
    READ.with(|r| r.borrow_mut().get_or_insert_with(|| Rc::new(std::fs::read_to_string(cooked.join("weapon").join("parts.txt")).map(|t| Heavy::parse(&t)).unwrap_or_default())).clone())
}

/// A flash's place `local` turned about the barrel (the model's own y [observed: the muzzle
/// flash models reach 70 units along it, 28 to each side]).
pub fn rolled(local: Mat4, roll: f32) -> Mat4 {
    local * Mat4::from_rotation_y(roll)
}

impl Heavy {
    pub fn parse(text: &str) -> Heavy {
        let mut h = Heavy::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split_ascii_whitespace().collect();
            let num = |k: usize| f.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let turn = |k: usize| Quat::from_xyzw(num(k + 1), num(k + 2), num(k + 3), num(k)).normalize();
            let pose = |k: usize| (turn(k), Vec3::new(num(k + 4), num(k + 5), num(k + 6)), num(k + 7));
            let matrix = |(q, p, s): Pose| Mat4::from_scale_rotation_translation(Vec3::splat(s), q, p);
            match f.first() {
                Some(&"hung") if f.len() == 4 => h.hung.entry(f[1].into()).or_default().push((f[2].into(), f[3].into())),
                Some(&"body") if f.len() == 3 => {
                    h.bodies.insert(f[1].into(), f[2].into());
                }
                Some(&"show") if f.len() > 4 => {
                    let keys = (3..f.len()).step_by(2).filter(|k| k + 1 < f.len()).map(|k| (num(k), f[k + 1] == "1")).collect();
                    h.shows.entry(f[1].into()).or_default().push((f[2].into(), keys));
                }
                Some(&"part") if f.len() >= 20 => {
                    let (parent, rest) = (matrix(pose(4)), pose(12));
                    let back = (parent * matrix(rest)).inverse();
                    if back.is_finite() {
                        h.parts.entry(f[1].into()).or_default().push(Part { model: (f[2] != "-").then(|| f[2].into()), node: f[3].into(), parent, rest, back, hidden: f[20..].contains(&"hidden"), under: f[20..].iter().find_map(|w| w.strip_prefix("under:")).map(str::to_string), over: Vec::new() });
                    }
                }
                Some(&("turn" | "move")) if f.len() > 5 && num(3) > 0.0 => {
                    // A `move` says each pose's number before it, a `turn` says them all.
                    let numbered = f[0] == "move";
                    let wide = if numbered { 8 } else { 7 };
                    let poses: Vec<_> = (5..f.len())
                        .step_by(wide)
                        .filter(|k| k + wide <= f.len())
                        .enumerate()
                        .map(|(n, k)| {
                            let (n, k) = if numbered { (num(k), k + 1) } else { (n as f32, k) };
                            let place = Vec3::new(num(k + 4), num(k + 5), num(k + 6));
                            (n, (0..4).any(|j| num(k + j) != 0.0).then(|| turn(k)), place.is_finite().then_some(place))
                        })
                        .collect();
                    let last = if numbered { num(4) } else { num(4) - 1.0 };
                    let whole = poses.last().is_some_and(|p| p.0 == last) && poses[0].0 == 0.0 && poses.windows(2).all(|w| w[0].0 < w[1].0);
                    if whole {
                        let of = if numbered { &mut h.moves } else { &mut h.turns };
                        of.entry(f[1].into()).or_default().push(Turn { node: f[2].into(), rate: num(3), last, poses });
                    }
                }
                _ => {}
            }
        }
        for v in h.parts.values_mut() {
            let all = v.clone();
            for p in v {
                let mut up = p.under.clone();
                while let Some(o) = up.and_then(|u| all.iter().find(|o| o.node == u)).filter(|_| p.over.len() < 4) {
                    p.over.push(o.clone());
                    up = o.under.clone();
                }
            }
        }
        h
    }

    /// For the log: guns with a pack, moving parts, clips that move them.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.hung.len(), self.parts.values().flatten().filter(|p| p.model.is_some()).count(), self.turns.len())
    }

    /// What hangs from the holder's own bones with `gun` (its model file): each model and its
    /// bone.
    pub fn hung(&self, gun: &str) -> &[(String, String)] {
        self.hung.get(gun).map_or(&[], |v| v)
    }

    /// The parts of `gun` a clip moves.
    pub fn moving(&self, gun: &str) -> impl Iterator<Item = &Part> {
        self.parts.get(gun).into_iter().flatten().filter(|p| p.model.is_some())
    }

    /// Guns whose parts move now and then, and the clips that move them, for the log.
    pub fn jointed(&self) -> (usize, usize) {
        (self.bodies.len(), self.moves.len())
    }

    /// How `gun` is drawn with `clip` shown: None as it is, with its `moving` parts beside it
    /// if it has any apart; or the model of what is left of it when they are taken off, and
    /// whether they are off now.
    pub fn body(&self, gun: &str, clip: Option<&str>) -> Option<(&str, bool)> {
        let body = self.bodies.get(gun)?;
        let of = |node: &str| {
            clip.is_some_and(|c| {
                self.moves.get(c).is_some_and(|v| v.iter().any(|t| t.node == node)) || self.shows.get(c).is_some_and(|v| v.iter().any(|s| s.0 == node))
            })
        };
        Some((body, self.moving(gun).any(|p| of(&p.node) || p.over.iter().any(|o| of(&o.node)))))
    }

    /// The parts of `gun` that `clip` moves, shows or hides, for the log.
    pub fn told(&self, gun: &str, clip: &str) -> Vec<&str> {
        let says = |n: &str| self.moves.get(clip).is_some_and(|v| v.iter().any(|t| t.node == n)) || self.shows.get(clip).is_some_and(|v| v.iter().any(|s| s.0 == n));
        self.parts.get(gun).into_iter().flatten().filter(|p| says(&p.node)).map(|p| p.node.as_str()).collect()
    }

    /// Whether `part` is seen with `clip` shown at `t` seconds.
    pub fn seen(&self, part: &Part, clip: Option<(&str, f32, Option<f32>)>) -> bool {
        let Some((name, t, _)) = clip else { return !part.hidden };
        let said = |node: &str| {
            let keys = &self.shows.get(name)?.iter().find(|s| s.0 == node)?.1;
            keys.iter().rev().find(|k| k.0 <= t + 1e-3).or(keys.first()).map(|k| k.1)
        };
        said(&part.node).unwrap_or(!part.hidden) && part.over.iter().all(|o| said(&o.node) != Some(false))
    }

    /// Every model `gun` is drawn with besides its own.
    pub fn models(&self, gun: &str) -> Vec<String> {
        self.bodies.get(gun).into_iter().cloned().chain(self.hung(gun).iter().map(|h| h.0.clone())).chain(self.moving(gun).filter_map(|p| p.model.clone())).collect()
    }

    /// How far `part` is moved from where it rests, in its gun's space, with `clip` shown at
    /// `t` seconds (`len` its length, where it is known).
    pub fn place(&self, part: &Part, clip: Option<(&str, f32, Option<f32>)>) -> Mat4 {
        let Some((name, t, len)) = clip else { return Mat4::IDENTITY };
        let of = |v: &Vec<Turn>| v.iter().position(|t| t.node == part.node);
        let own = self.moves.get(name).and_then(|v| of(v).map(|k| &v[k]));
        let turn = match self.turns.get(name) {
            _ if own.is_some() => own,
            Some(v) => of(v).map(|k| &v[k]),
            None => len.and_then(|len| {
                let near = |t: &Turn| (t.len() - len).abs();
                self.turns.values().filter_map(|v| of(v).map(|k| &v[k])).filter(|t| near(t) < LIKE).min_by(|a, b| near(a).total_cmp(&near(b)))
            }),
        };
        let own = turn.map_or(Mat4::IDENTITY, |turn| part.parent * turn.at(t, part.rest) * part.back);
        part.over.first().map_or(own, |o| self.place(o, clip) * own)
    }

    /// [`Heavy::place`] of where `gun`'s shots leave it.
    pub fn muzzle(&self, gun: &str, clip: Option<(&str, f32, Option<f32>)>) -> Mat4 {
        self.parts.get(gun).and_then(|v| v.iter().find(|p| p.node == MUZZLE)).map_or(Mat4::IDENTITY, |p| self.place(p, clip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A barrel 30 along the gun's x and 10 down, its clip two quarter turns about x in a
    /// second; the shots' place moved 5 down by the other clip.
    fn text() -> String {
        let (s, c) = (45f32.to_radians().sin(), 45f32.to_radians().cos());
        let mut t = String::from("hung gun.nvm pack.nvm Bip01_Spine2\n");
        t += "part gun.nvm barrel.nvm ##minigunbarrel 1 0 0 0 2 0 0 1 1 0 0 0 30 -10 0 1\n";
        t += "part gun.nvm - ##projectilenode 1 0 0 0 0 0 0 1 1 0 0 0 70 0 0 1\n";
        t += &format!("turn spin.nvk ##minigunbarrel 2 3 1 0 0 0 30 -10 0 {c} {s} 0 0 30 -10 0 0 1 0 0 30 -10 0\n");
        t += "turn loop.nvk ##projectilenode 10 3 0 0 0 0 70 0 0 0 0 0 0 70 -5 0 0 0 0 0 70 0 0\n";
        t += "turn bad.nvk ##minigunbarrel 2 3 1 0 0 0 30 -10 0\n";
        t
    }

    #[test]
    fn a_barrel_turns_about_its_own_middle() {
        let h = Heavy::parse(&text());
        assert_eq!(h.counts(), (1, 1, 2));
        assert_eq!(h.hung("gun.nvm"), [("pack.nvm".to_string(), "Bip01_Spine2".to_string())]);
        assert_eq!(h.models("gun.nvm"), ["pack.nvm", "barrel.nvm"]);
        let barrel = h.moving("gun.nvm").next().unwrap();
        let near = |a: Vec3, b: Vec3| assert!(a.distance(b) < 1e-3, "{a} for {b}");
        // Its middle is at (32, -10, 0) in the gun; a spot 3 over it.
        let (middle, over) = (Vec3::new(40.0, -10.0, 0.0), Vec3::new(40.0, -10.0, 3.0));
        for clip in [None, Some(("other.nvk", 0.5, None)), Some(("spin.nvk", 0.0, None))] {
            near(h.place(barrel, clip).transform_point3(over), over);
        }
        let m = h.place(barrel, Some(("spin.nvk", 0.5, None)));
        near(m.transform_point3(middle), middle);
        near(m.transform_point3(over), Vec3::new(40.0, -13.0, 0.0));
        // Half way between two poses, and past its end.
        near(h.place(barrel, Some(("spin.nvk", 0.25, None))).transform_point3(over), Vec3::new(40.0, -10.0 - 3.0 * 0.5f32.sqrt(), 3.0 * 0.5f32.sqrt()));
        near(h.place(barrel, Some(("spin.nvk", 9.0, None))).transform_point3(over), Vec3::new(40.0, -10.0, -3.0));
        // A creature's clip nobody noted, as long as the people's.
        near(h.place(barrel, Some(("mutant.nvk", 0.5, Some(1.02)))).transform_point3(over), Vec3::new(40.0, -13.0, 0.0));
        near(h.place(barrel, Some(("mutant.nvk", 0.5, Some(0.2)))).transform_point3(over), over);
    }

    #[test]
    fn shots_go_from_barrel_to_barrel() {
        let h = Heavy::parse(&text());
        let at = |t| h.muzzle("gun.nvm", Some(("loop.nvk", t, None))).transform_point3(Vec3::new(70.0, 0.0, 0.0));
        assert!(at(0.0).distance(Vec3::new(70.0, 0.0, 0.0)) < 1e-3 && at(0.1).distance(Vec3::new(70.0, -5.0, 0.0)) < 1e-3);
        assert_eq!(h.muzzle("rifle.nvm", Some(("loop.nvk", 0.1, None))), Mat4::IDENTITY);
    }

    /// A rifle whose reload takes its magazine out: whole until then, and one round shown only
    /// while the clip has it.
    #[test]
    fn a_magazine_comes_off_while_it_is_reloaded() {
        let mut t = String::from("body rifle.nvm rest.nvm\n");
        t += "part rifle.nvm mag.nvm ##magazine 1 0 0 0 2 0 0 1 1 0 0 0 10 0 -4 1\n";
        t += "part rifle.nvm round.nvm ##nifround 1 0 0 0 0 0 0 1 1 0 0 0 5 0 0 1 hidden\n";
        t += "move reload.nvk ##magazine 20 40 0 1 0 0 0 10 0 -4 10 1 0 0 0 10 0 -44 40 1 0 0 0 10 0 -4\n";
        t += "show reload.nvk ##nifround 0.000 0 0.400 1 0.800 0\n";
        let h = Heavy::parse(&t);
        assert_eq!((h.jointed(), h.counts().1), ((1, 1), 2));
        assert_eq!(h.models("rifle.nvm"), ["rest.nvm", "mag.nvm", "round.nvm"]);
        assert_eq!(h.body("rifle.nvm", Some("aim.nvk")), Some(("rest.nvm", false)));
        assert_eq!(h.body("rifle.nvm", Some("reload.nvk")), Some(("rest.nvm", true)));
        assert_eq!(h.body("pistol.nvm", Some("reload.nvk")), None);
        let (mag, round) = { let mut p = h.moving("rifle.nvm"); (p.next().unwrap(), p.next().unwrap()) };
        let at = |k: f32| Some(("reload.nvk", k, None));
        let down = h.place(mag, at(0.5)).transform_point3(Vec3::new(12.0, 0.0, -4.0));
        assert!(down.distance(Vec3::new(12.0, 0.0, -44.0)) < 1e-3, "{down}");
        // Between two poses far apart, and past the last.
        let z = |k: f32| h.place(mag, at(k)).transform_point3(Vec3::ZERO).z;
        assert!((z(0.25) + 20.0).abs() < 1e-3 && (z(1.25) + 20.0).abs() < 1e-3 && z(7.0).abs() < 1e-3 && z(0.0).abs() < 1e-3);
        // A clip as long as it that is not it: the magazine stays in.
        assert_eq!(h.place(mag, Some(("idle.nvk", 0.5, Some(2.0)))), Mat4::IDENTITY);
        assert!(h.seen(mag, at(0.5)) && h.seen(mag, None) && !h.seen(round, None));
        assert!(!h.seen(round, at(0.1)) && h.seen(round, at(0.5)) && !h.seen(round, at(0.9)));
    }

    /// A launcher whose tube swings open: the rocket in it goes with it, and its own way in on
    /// top of that.
    #[test]
    fn a_rocket_goes_with_the_tube_it_is_in() {
        let mut t = String::from("body ml.nvm rest.nvm\n");
        t += "part ml.nvm rocket.nvm ##nifround 1 0 0 0 10 0 0 1 1 0 0 0 20 0 0 1 under:##mlbarrel\n";
        t += "part ml.nvm - ##mlbarrel 1 0 0 0 0 0 0 1 1 0 0 0 10 0 0 1\n";
        t += "move open.nvk ##mlbarrel 20 20 0 1 0 0 0 10 0 0 20 1 0 0 0 10 0 -8\n";
        t += "move both.nvk ##mlbarrel 20 20 0 1 0 0 0 10 0 -8 20 1 0 0 0 10 0 -8\nmove both.nvk ##nifround 20 20 0 1 0 0 0 -30 0 0 20 1 0 0 0 20 0 0\n";
        t += "show gone.nvk ##mlbarrel 0 0 0.5 1\n";
        let h = Heavy::parse(&t);
        let rocket = h.moving("ml.nvm").next().unwrap();
        assert_eq!(h.models("ml.nvm"), ["rest.nvm", "rocket.nvm"]);
        let at = |c, k: f32| h.place(rocket, Some((c, k, None))).transform_point3(Vec3::new(30.0, 0.0, 0.0));
        assert!(at("open.nvk", 1.0).distance(Vec3::new(30.0, 0.0, -8.0)) < 1e-3);
        assert!(at("both.nvk", 0.0).distance(Vec3::new(-20.0, 0.0, -8.0)) < 1e-3);
        assert_eq!(h.body("ml.nvm", Some("open.nvk")), Some(("rest.nvm", true)));
        assert!(!h.seen(rocket, Some(("gone.nvk", 0.1, None))) && h.seen(rocket, Some(("gone.nvk", 0.6, None))));
    }
}
