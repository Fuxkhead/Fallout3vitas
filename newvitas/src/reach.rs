//! Keeps a frame's triangles within what the GPU has memory for.
//!
//! The Vita's GPU sorts a frame's triangles into the screen's tiles before it shades any, and
//! keeps them, with those of the frame before that it is still shading, in 16 MiB. At some
//! 413 thousand triangles outside Rivet City that was full; the GPU shades what it has then
//! and goes on, and in the middle of that it read address 0 and the game was gone (its
//! registers in the dump of 2026-12-25: out of memory, a render cut short). So what is drawn
//! is weighed, and when it comes near that, small and middling things are drawn less far,
//! by as much as it takes and no further than they looked right at before.
//!
//! A triangle that is drawn from its front alone weighs about half: 47% of them faced away in
//! 24 views of a town built of the game's own pieces, and what faces away is not kept.

/// What a one-sided triangle weighs against one drawn from both sides.
const FRONT: f32 = 0.55;
/// Weighed triangles over which the reach comes in, and under which it goes out again.
const MOST: f32 = 330_000.0;
const EASY: f32 = 270_000.0;
/// The least share of its reach a thing keeps.
const LEAST: f32 = 0.7;
/// The share it comes in by in a frame, and goes out by (slower: nobody sees it).
const IN: f32 = 0.04;
const OUT: f32 = 0.004;

pub struct Reach {
    now: f32,
    /// The least it was, and the most a frame weighed, since [`Self::told`].
    least: f32,
    most: f32,
}

impl Default for Reach {
    fn default() -> Reach {
        Reach { now: 1.0, least: 1.0, most: 0.0 }
    }
}

/// What `triangles` weigh, `fronts` of them drawn from the front alone.
pub fn weight(triangles: u64, fronts: u64) -> f32 {
    triangles.saturating_sub(fronts) as f32 + fronts.min(triangles) as f32 * FRONT
}

impl Reach {
    /// The share of their distance small and middling things are drawn to.
    pub fn share(&self) -> f32 {
        self.now
    }

    /// The frame drawn weighed `w`.
    pub fn drawn(&mut self, w: f32) {
        if w > MOST {
            self.now = (self.now - IN).max(LEAST);
        } else if w < EASY {
            self.now = (self.now + OUT).min(1.0);
        }
        self.least = self.least.min(self.now);
        self.most = self.most.max(w);
    }

    /// The least share and the heaviest frame since the last call.
    pub fn told(&mut self) -> (f32, f32) {
        let r = (self.least, self.most);
        (self.least, self.most) = (self.now, 0.0);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_that_crashed_is_light_from_its_fronts_and_heavy_from_both_sides() {
        assert!(weight(413_000, 396_000) < EASY);
        assert!(weight(413_000, 0) > MOST);
        assert_eq!(weight(100, 200), 55.0);
    }

    #[test]
    fn it_comes_in_quickly_and_settles() {
        // A view whose small things are 40% of 450,000 triangles, by the square of their reach.
        let mut r = Reach::default();
        let mut seen = Vec::new();
        for _ in 0..600 {
            r.drawn(270_000.0 + 180_000.0 * r.share() * r.share());
            seen.push(r.share());
        }
        assert!(seen[8] < 0.75, "{:?}", &seen[..10]);
        // Within the band it stands still: nothing comes and goes.
        let last = &seen[300..];
        assert!(last.iter().all(|s| (s - last[0]).abs() < 1e-6), "{:?}", &last[..8]);
        // Away from it: all of it again within ten seconds.
        for _ in 0..300 {
            r.drawn(100_000.0);
        }
        assert_eq!(r.share(), 1.0);
        assert!(r.told().0 < 0.75 && r.told().0 == 1.0);
        // Never under the least.
        for _ in 0..100 {
            r.drawn(9.0e5);
        }
        assert_eq!(r.share(), LEAST);
    }
}
