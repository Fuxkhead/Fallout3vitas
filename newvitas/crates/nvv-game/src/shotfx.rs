//! What is seen of a shot besides its flash: the streak of a bullet in the air, the mark it
//! leaves where it strikes, the spike that stays in the wall.
//!
//! A bullet strikes at once in the rules; its projectile's streak (Fallout 3's
//! `762mmProjectile.nif`: 244 units long and 4 across, turned about its length to the view)
//! flies from the muzzle to where it struck at the projectile's own speed, gone on arrival
//! [NVForever combat-rules.md §15]. A mark is one of the four in its texture's 2 x 2 grid,
//! laid square on the surface [NVForever impact-decals.md §2].

use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;

/// The most streaks in the air, marks on the walls and things stuck in them at once: the
/// oldest goes first [design].
pub const STREAKS: usize = 32;
pub const MARKS: usize = 40;
pub const STUCK: usize = 16;
/// How long a mark is seen, its last seconds fading, and a spike stays [design].
pub const MARK_TIME: f32 = 30.0;
const MARK_FADE: f32 = 4.0;
pub const STUCK_TIME: f32 = 120.0;

/// A bullet's streak on its way.
#[derive(Clone, Debug)]
pub struct Streak {
    pub model: String,
    from: Vec3,
    dir: Vec3,
    reach: f32,
    speed: f32,
    /// How far the model goes behind its origin, units.
    tail: f32,
    gone: f32,
    /// It has been where it goes (seen there once at least).
    there: bool,
}

impl Streak {
    pub fn new(model: String, from: Vec3, to: Vec3, speed: f32, back: f32) -> Option<Streak> {
        let way = to - from;
        let reach = way.length();
        (reach > 40.0 && reach.is_finite()).then(|| Streak { model, from, dir: way / reach, reach, speed: speed.max(1000.0), tail: (-back).max(1.0), gone: 0.0, there: false })
    }

    /// On by `dt` seconds; false once it has been seen where it struck.
    pub fn step(&mut self, dt: f32) -> bool {
        if dt <= 0.0 {
            return true;
        }
        if self.there {
            return false;
        }
        self.gone = (self.gone + self.speed * dt).min(self.reach);
        self.there = self.gone >= self.reach;
        true
    }

    /// Its model as it is drawn: along the flight, its flat side to `eye`. Near the muzzle it
    /// is as long as the way it has come (whole, it ran back through the gun).
    pub fn matrix(&self, eye: Vec3) -> Mat4 {
        let at = self.from + self.dir * self.gone;
        let long = (self.gone / self.tail).clamp(0.02, 1.0);
        let to_eye = eye - at;
        let up = (to_eye - self.dir * to_eye.dot(self.dir)).normalize_or(self.dir.any_orthonormal_vector());
        let right = self.dir.cross(up);
        Mat4::from_cols(right.extend(0.0), (self.dir * long).extend(0.0), up.extend(0.0), at.extend(1.0))
    }
}

/// A mark on a surface.
#[derive(Clone, Debug)]
pub struct Mark {
    pub place: Place,
    pub at: Vec3,
    /// From its middle to the middles of its right side and its top.
    pub half: [Vec3; 2],
    pub texture: String,
    /// Which of the texture's four it is: (u0, v0, u1, v1).
    pub uv: [f32; 4],
    pub color: [f32; 3],
    age: f32,
}

impl Mark {
    /// One of `mark`'s four at `at` on the surface facing `normal`, by the rolls (0 to 1) of
    /// its size, its turn and which.
    pub fn new(place: Place, at: Vec3, normal: Vec3, mark: &nvv_cooked::blastfx::Mark, rolls: [f32; 3]) -> Mark {
        let n = normal.normalize_or(Vec3::Z);
        let half = (mark.size[0] + (mark.size[1] - mark.size[0]) * rolls[0]).clamp(2.0, 400.0) * 0.5;
        let a = n.any_orthonormal_vector();
        let (s, c) = (rolls[1] * std::f32::consts::TAU).sin_cos();
        let side = a * c + n.cross(a) * s;
        let q = ((rolls[2] * 4.0) as usize).min(3);
        let (u, v) = ((q % 2) as f32 * 0.5, (q / 2) as f32 * 0.5);
        // A hair inside its quarter: the others' edges do not bleed in.
        const IN: f32 = 0.004;
        Mark { place, at, half: [side * half, n.cross(side) * half], texture: mark.texture.clone(), uv: [u + IN, v + IN, u + 0.5 - IN, v + 0.5 - IN], color: mark.color, age: 0.0 }
    }

    /// How much of it shows; none once its time is over.
    pub fn shown(&self) -> f32 {
        ((MARK_TIME - self.age) / MARK_FADE).clamp(0.0, 1.0)
    }
}

/// What a stuck thing is stuck in.
#[derive(Clone, Debug)]
pub enum Hold {
    Wall(Mat4),
    /// The fallen body of actor `0`: under its bone `1`.
    Body(usize, usize, Mat4),
}

/// A spike that stayed where it struck.
#[derive(Clone, Debug)]
pub struct Stuck {
    pub place: Place,
    pub model: String,
    pub hold: Hold,
    age: f32,
}

#[derive(Default)]
pub struct ShotFx {
    pub streaks: Vec<Streak>,
    pub marks: Vec<Mark>,
    pub stuck: Vec<Stuck>,
}

fn keep<T>(list: &mut Vec<T>, one: T, most: usize) {
    if list.len() >= most {
        list.remove(0);
    }
    list.push(one);
}

impl ShotFx {
    pub fn streak(&mut self, s: Streak) {
        keep(&mut self.streaks, s, STREAKS);
    }

    /// A mark; one laid on another of its own kind takes its place (an automatic weapon held
    /// on one spot would use them all up on it).
    pub fn mark(&mut self, m: Mark) {
        let near = m.half[0].length() * 0.35;
        self.marks.retain(|o| o.place != m.place || o.texture != m.texture || o.at.distance(m.at) > near);
        keep(&mut self.marks, m, MARKS);
    }

    pub fn stick(&mut self, place: Place, model: String, hold: Hold) {
        keep(&mut self.stuck, Stuck { place, model, hold, age: 0.0 }, STUCK);
    }

    pub fn step(&mut self, dt: f32) {
        self.streaks.retain_mut(|s| s.step(dt));
        self.marks.retain_mut(|m| {
            m.age += dt;
            m.age < MARK_TIME
        });
        self.stuck.retain_mut(|s| {
            s.age += dt;
            s.age < STUCK_TIME
        });
    }
}

/// Which way an impact's model stands ([`nvv_cooked::blastfx::Impact::way`]) for a shot along
/// `dir` that struck a surface facing `normal`.
pub fn stands(way: u8, dir: Vec3, normal: Vec3) -> Vec3 {
    let (d, n) = (dir.normalize_or(-normal), normal.normalize_or(Vec3::Z));
    match way {
        1 => d,
        2 => (d - n * 2.0 * d.dot(n)).normalize_or(n),
        _ => n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_streak_flies_from_the_muzzle_to_the_hit_and_is_gone() {
        let mut s = Streak::new("m".into(), Vec3::new(10.0, 0.0, 100.0), Vec3::new(1010.0, 0.0, 100.0), 10000.0, -220.0).unwrap();
        // The first frame: only as long as it has come, its back at the muzzle.
        assert!(s.step(1.0 / 60.0));
        let m = s.matrix(Vec3::new(0.0, 0.0, 118.0));
        assert!((m.transform_point3(Vec3::new(0.0, -220.0, 0.0)).x - 10.0).abs() < 0.5);
        assert!((m.w_axis.x - 176.6).abs() < 1.0);
        let mut frames = 1;
        while s.step(1.0 / 60.0) {
            frames += 1;
            assert!(s.matrix(Vec3::ZERO).w_axis.x <= 1010.01);
        }
        assert_eq!(frames, 6);
        // One from near by is seen once all the same.
        let mut s = Streak::new("m".into(), Vec3::ZERO, Vec3::X * 60.0, 10000.0, -220.0).unwrap();
        assert!(s.step(0.1) && !s.step(0.1));
        assert!(Streak::new("m".into(), Vec3::ZERO, Vec3::X, 10000.0, -220.0).is_none());
    }

    #[test]
    fn a_mark_lies_square_on_its_surface_and_fades() {
        let kind = nvv_cooked::blastfx::Mark { texture: "t".into(), size: [10.0, 20.0], color: [1.0; 3] };
        let n = Vec3::new(0.6, 0.0, 0.8);
        let m = Mark::new(Place::Interior(1), Vec3::ONE, n, &kind, [0.5, 0.3, 0.99]);
        assert!((m.half[0].length() - 7.5).abs() < 1e-4 && m.half[0].dot(m.half[1]).abs() < 1e-3);
        // It faces out of the surface.
        assert!((m.half[0].cross(m.half[1]).normalize() - n).length() < 1e-3);
        assert!(m.uv[0] > 0.5 && m.uv[1] > 0.5 && m.uv[2] < 1.0);
        let mut fx = ShotFx::default();
        for _ in 0..3 {
            fx.mark(m.clone());
        }
        assert_eq!(fx.marks.len(), 1, "one on the same spot");
        fx.step(MARK_TIME - 1.0);
        assert!(fx.marks[0].shown() < 0.3);
        fx.step(2.0);
        assert!(fx.marks.is_empty());
    }

    #[test]
    fn an_impact_stands_as_its_record_says() {
        let (d, n) = (Vec3::new(1.0, 0.0, -1.0).normalize(), Vec3::Z);
        assert_eq!(stands(0, d, n), n);
        assert!((stands(1, d, n) - d).length() < 1e-5);
        assert!((stands(2, d, n) - Vec3::new(1.0, 0.0, 1.0).normalize()).length() < 1e-5);
    }
}
