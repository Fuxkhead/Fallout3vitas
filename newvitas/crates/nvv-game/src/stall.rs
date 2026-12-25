//! People a quest waits for who stop getting anywhere. Some stages are set only when a
//! certain person ends a walk (`fnvtool quest sweep` over the Fallout 3 load order lists
//! some twenty: Dad and Mr. Brotch in Vault 101, Paladin Vargas and Sarah Lyons on the way
//! to Galaxy News Radio, Colonel Autumn leaving, Sierra Petrovita's tour): caught on a
//! rail or a doorpost, they hold the quest up for good.

/// Moved less than this (game units) counts as not getting anywhere.
const GAIN: f32 = 40.0;
/// How long somebody may stand still on such a walk before they are put where it goes,
/// seconds [design: longer than any door, talk or turn on the way takes].
pub const PATIENCE: f32 = 20.0;

/// The walk last seen of each actor: its package, where it last got on, and for how long it
/// has not since.
#[derive(Default)]
pub struct Stalls {
    by: std::collections::HashMap<u32, (u32, [f32; 3], f32)>,
}

impl Stalls {
    /// `actor` is `dt` seconds further on its walk for `package`, at `feet`: true once it
    /// has got nowhere for [`PATIENCE`] (and again as long after that).
    pub fn look(&mut self, actor: u32, package: u32, feet: [f32; 3], dt: f32) -> bool {
        let e = self.by.entry(actor).or_insert((package, feet, 0.0));
        let gone = glam::Vec3::from(e.1).distance(glam::Vec3::from(feet)) >= GAIN;
        if e.0 != package || gone {
            *e = (package, feet, 0.0);
            return false;
        }
        e.2 += dt;
        if e.2 < PATIENCE {
            return false;
        }
        e.2 = 0.0;
        true
    }

    /// `actor` is not on such a walk now (it is there, talks, fights).
    pub fn leave(&mut self, actor: u32) {
        self.by.remove(&actor);
    }

    pub fn clear(&mut self) {
        self.by.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_somebody_who_gets_nowhere_is_helped_on() {
        let mut s = Stalls::default();
        // Walking on, however slowly: never.
        for k in 0..400 {
            assert!(!s.look(1, 7, [k as f32 * 10.0, 0.0, 0.0], 0.5));
        }
        // Walking on the spot against a rail: after twenty seconds.
        let mut waited = 0.0;
        while !s.look(1, 7, [5000.0 + (waited as i32 % 2) as f32 * 6.0, 0.0, 0.0], 0.5) {
            waited += 0.5;
            assert!(waited < 60.0);
        }
        assert!((PATIENCE - 1.0..=PATIENCE + 1.0).contains(&waited), "{waited}");
        // Another walk, or one left off for a talk, starts the count again.
        for _ in 0..30 {
            assert!(!s.look(2, 7, [0.0; 3], 0.5));
        }
        assert!(!s.look(2, 8, [0.0; 3], 15.0));
        assert!(!s.look(2, 8, [0.0; 3], 10.0));
        s.leave(2);
        assert!(!s.look(2, 8, [0.0; 3], 15.0));
    }
}
