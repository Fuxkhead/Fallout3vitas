//! A gun's muzzle flash: one for each shot.
//!
//! It was shown for as long as its projectile says after a shot; a minigun or a Gatling laser
//! fires again before that is over, so theirs stayed on for as long as the trigger was held.

/// A gun with less than this between shots shows each flash for a single frame, with a dark one
/// after it: at 30 frames a second a minigun fires in two of every three.
const FAST: f32 = 0.07;

#[derive(Clone, Copy, Debug, Default)]
pub struct Flash {
    left: f32,
    fast: bool,
    /// A fast gun's shot not shown yet.
    owed: bool,
    lit: bool,
    /// How far this flash is rolled about the barrel (radians), so that no two in a row look
    /// the same.
    pub roll: f32,
}

impl Flash {
    /// A shot leaves; its flash is `secs` long, the gun's next comes in `every` when it fires
    /// on by itself.
    pub fn shot(&mut self, secs: f32, every: Option<f32>) {
        self.fast = every.is_some_and(|e| e < FAST);
        self.owed = self.fast;
        self.left = match every {
            // Out before the next one.
            Some(e) => secs.min(e * 0.5),
            None => secs,
        }
        .max(0.001);
        self.roll = (self.roll + 2.4) % std::f32::consts::TAU;
    }

    /// Whether it is lit in the frame drawn now, `dt` after the last.
    pub fn frame(&mut self, dt: f32) -> bool {
        self.lit = if self.fast { self.owed && !self.lit } else { self.left > 0.0 };
        if self.lit {
            self.owed = false;
        }
        self.left = (self.left - dt).max(0.0);
        self.lit
    }

    /// Over, and nothing owed.
    pub fn done(&self) -> bool {
        self.left <= 0.0 && !self.owed && !self.lit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `secs` of shots `every` apart at `fps`: the frames lit.
    fn run(every: f32, fps: f32, secs: f32) -> Vec<bool> {
        let (mut f, mut next) = (Flash::default(), 0.0);
        (0..(secs * fps) as usize)
            .map(|k| {
                if k as f32 / fps >= next - 1e-4 {
                    next += every;
                    f.shot(0.1, Some(every));
                }
                f.frame(1.0 / fps)
            })
            .collect()
    }
    fn flashes(v: &[bool]) -> usize {
        v.iter().zip(std::iter::once(&false).chain(v)).filter(|(now, before)| **now && !**before).count()
    }

    #[test]
    fn a_minigun_flickers_and_is_never_left_on() {
        for (every, fps) in [(0.05, 30.0), (0.033, 30.0), (0.05, 60.0), (0.05, 22.0)] {
            let v = run(every, fps, 2.0);
            assert!(!v.windows(2).any(|w| w[0] && w[1]), "lit twice running: {every} at {fps}");
            // One for each shot, or every other frame where there are not frames enough.
            let want = (2.0 / every).min(fps);
            assert!(flashes(&v) as f32 > want * 0.85, "{} of {want} at {fps}", flashes(&v));
        }
    }

    #[test]
    fn a_rifles_goes_out_before_the_next() {
        let v = run(0.125, 30.0, 2.0);
        assert_eq!(flashes(&v), 16);
        assert!(v.iter().filter(|l| **l).count() >= 16);
    }

    #[test]
    fn a_single_shot_shows_its_whole_flash() {
        let mut f = Flash::default();
        f.shot(0.1, None);
        let lit = (0..10).filter(|_| f.frame(1.0 / 30.0)).count();
        assert!((3..=4).contains(&lit), "{lit}");
        assert!(f.done());
    }
}
