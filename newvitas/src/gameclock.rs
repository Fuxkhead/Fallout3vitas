//! The game's clock against the picture's: the game (its scripts, timers, quests, triggers)
//! advances in ticks of a thirtieth of a second (`GameConfig::frame_seconds`), and ran one
//! for each picture drawn. With the pictures no longer held to 30 a second the whole game
//! would have run fast: a tick now waits until its time has passed.

/// The tick's length, seconds.
pub const TICK: f64 = 1.0 / 30.0;
/// A tick this share early is due: the display's pictures come a little before or after
/// their time, and at 30 a second each has its tick, as before.
const EARLY: f64 = 0.9;
/// The most time carried over, in ticks. Slower than 30 a second the game goes on at one
/// tick a picture, as before: made up for, a slow stretch would cost more ticks and be slower.
const CARRY: f64 = 0.5;

#[derive(Clone, Copy, Debug, Default)]
pub struct GameClock {
    owed: f64,
}

impl GameClock {
    /// A picture is drawn `dt` seconds after the last: whether the game ticks with it.
    pub fn due(&mut self, dt: f32) -> bool {
        self.owed += f64::from(dt).max(0.0);
        if self.owed < TICK * EARLY {
            return false;
        }
        self.owed = (self.owed - TICK).min(TICK * CARRY);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ticks in `n` pictures `dt` milliseconds apart in turn.
    fn ticks(n: usize, dt: &[f32]) -> usize {
        let mut c = GameClock::default();
        (0..n).filter(|i| c.due(dt[i % dt.len()] / 1000.0)).count()
    }

    #[test]
    fn at_thirty_a_second_every_picture_has_its_tick() {
        assert_eq!(ticks(3000, &[33.367]), 3000);
        // The display's own unevenness.
        assert!(ticks(3000, &[31.0, 35.8, 33.4, 32.9, 33.8]) >= 2999);
        assert!(ticks(3000, &[28.0, 38.8]) >= 2999);
    }

    #[test]
    fn faster_than_that_the_game_keeps_its_speed() {
        // A minute at 60, at 45 (60 and 30 in turn), with no cap at 80 and at 200.
        assert!((1798..=1800).contains(&ticks(3596, &[16.683])), "{}", ticks(3596, &[16.683]));
        for (n, dt) in [(2700, vec![16.683f32, 16.683, 33.367]), (4800, vec![12.5]), (12000, vec![5.0])] {
            let real: f32 = (0..n).map(|i| dt[i % dt.len()]).sum::<f32>() / 1000.0;
            let t = ticks(n, &dt) as f32 / 30.0;
            assert!((t - real).abs() < 0.1, "{t} s of game in {real} s");
        }
    }

    #[test]
    fn slower_than_that_one_a_picture() {
        assert_eq!(ticks(200, &[50.0]), 200);
        assert_eq!(ticks(200, &[100.0]), 200);
        // One long picture is not followed by a burst: at 60 a second it is every second one.
        let mut c = GameClock::default();
        c.due(0.1);
        let after = (0..20).filter(|_| c.due(0.016_683)).count();
        assert!(after <= 11, "{after}");
    }
}
