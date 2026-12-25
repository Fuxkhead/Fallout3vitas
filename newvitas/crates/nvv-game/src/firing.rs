//! Where an actor's firing clip is at, shot by shot.
//!
//! A gun that fires on (a minigun, a Flamer) has a clip that spins it up to its `Fire` mark,
//! goes round between that and its `Loop` mark while the trigger is held, and winds down after
//! it [the marks and their times: the super mutants' `2hhattackspin.kf`, Fire 0.967, Loop
//! 1.633, its end 2.500]; others are one short round (`2hhattackloop.kf`, 0.2 s). Shown from
//! its start at every shot, a minigun's clip never got past its first twentieth of a second.
//! A gun that fires once plays its clip through, unless it fires again before.

/// The clip as the game marks it: its length, and the times its firing goes round between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FireClip {
    pub len: f32,
    pub round: Option<(f32, f32)>,
}

impl FireClip {
    /// `round` only where it makes sense within `len`.
    pub fn new(len: f32, round: Option<(f32, f32)>) -> FireClip {
        FireClip { len, round: round.filter(|(from, to)| *from >= 0.0 && to - from > 0.01 && *to <= len + 0.01) }
    }
}

/// The trigger lets go this long after a shot that no other follows, besides the gun's own
/// time between shots.
const HELD_ON: f32 = 0.12;

#[derive(Clone, Copy, Debug, Default)]
pub struct Firing {
    /// The time into the clip, while it shows.
    at: Option<f32>,
    /// The time since the last shot as of the step before.
    since: Option<f32>,
}

impl Firing {
    /// `dt` seconds on. `since` the last shot (0 for one just fired, a large number for none);
    /// `every` the seconds between shots of a gun that fires on, None for one that fires once;
    /// `next` the seconds to a shot that starts a new burst, for the spin before it. The time
    /// to show the clip at, or None: it is held out, not fired.
    pub fn step(&mut self, clip: FireClip, since: f32, every: Option<f32>, next: Option<f32>, dt: f32) -> Option<f32> {
        let fired = match self.since {
            Some(before) => since < before,
            None => since < 0.1,
        };
        self.since = Some(since);
        let last = (clip.len - 0.001).max(0.0);
        self.at = match (every, clip.round) {
            // Once, from its start.
            (None, _) => match self.at {
                _ if fired => Some(0.0),
                Some(t) if t + dt < clip.len => Some(t + dt),
                _ => None,
            },
            (Some(every), round) => {
                let held = since <= every + HELD_ON;
                match (self.at, round) {
                    // Going round, or on its way down when the next burst comes.
                    (Some(t), Some((from, to))) => {
                        let on = t + dt;
                        if held && (fired && (on < from || on > to)) {
                            Some(from)
                        } else if held && on >= to {
                            Some(from + (on - from) % (to - from))
                        } else {
                            (on < clip.len).then_some(on)
                        }
                    }
                    (None, Some((from, _))) if held => Some(from),
                    // Spinning up to it.
                    (None, Some((from, _))) => next.filter(|n| *n > 0.0 && *n <= from).map(|n| from - n),
                    // All of it goes round.
                    (at, None) => held.then(|| (at.map_or(0.0, |t| t + dt)) % clip.len.max(0.05)),
                }
            }
        };
        self.at.map(|t| t.min(last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPIN: FireClip = FireClip { len: 2.5, round: Some((0.967, 1.633)) };
    const DT: f32 = 1.0 / 30.0;

    /// Shots at `times`, `every` apart in a burst, for `secs`: the clip's time each frame.
    fn play(clip: FireClip, times: &[f32], every: Option<f32>, secs: f32) -> Vec<Option<f32>> {
        let mut f = Firing::default();
        (0..(secs / DT) as usize)
            .map(|k| {
                let now = k as f32 * DT;
                let last = times.iter().copied().filter(|t| *t <= now + 1e-4).fold(f32::NEG_INFINITY, f32::max);
                let next = times.iter().copied().filter(|t| *t > now + 1e-4).fold(f32::INFINITY, f32::min) - now;
                f.step(clip, (now - last).min(1.0e6), every, next.is_finite().then_some(next), DT)
            })
            .collect()
    }

    /// A minigun: it spins up before its first shot, goes round while it fires, and winds
    /// down to its end after the last.
    #[test]
    fn a_minigun_spins_up_goes_round_and_winds_down() {
        let shots: Vec<f32> = (0..40).map(|k| 2.0 + k as f32 * 0.05).collect();
        let t = play(SPIN, &shots, Some(0.05), 6.0);
        let at = |s: f32| t[(s / DT).round() as usize];
        assert_eq!(at(0.5), None, "held out, not spinning yet");
        assert!((at(1.5).unwrap() - 0.467).abs() < 0.05, "spinning up");
        for s in [2.1, 2.7, 3.3, 3.9] {
            assert!((0.967..1.634).contains(&at(s).unwrap()), "going round at {s}");
        }
        assert!(t.windows(2).filter(|w| matches!(w, [Some(a), Some(b)] if b < a)).count() >= 2, "round more than once");
        // The last shot at 3.95: out of the round within its 0.67 s, still 0.87 s after that.
        assert!(at(4.9).unwrap() > 1.633, "winding down");
        assert_eq!(at(5.8), None, "still again");
    }

    /// It never starts over at each shot, the fault this is for.
    #[test]
    fn a_short_round_goes_on_from_shot_to_shot() {
        let shots: Vec<f32> = (0..20).map(|k| 0.5 + k as f32 * 0.1).collect();
        let t = play(FireClip::new(0.2, None), &shots, Some(0.1), 3.0);
        let seen = t.iter().flatten().fold(0.0f32, |a, b| a.max(*b));
        assert!(seen > 0.15, "its end is seen, not its first tenth alone ({seen})");
        assert_eq!(*t.last().unwrap(), None);
        assert_eq!(t[3], None);
    }

    /// A launcher's shot is shown to its end, and a second one starts it again.
    #[test]
    fn a_single_shot_plays_through() {
        let t = play(FireClip::new(1.0, None), &[0.5, 3.0], None, 5.0);
        let at = |s: f32| t[(s / DT).round() as usize];
        assert!(at(0.2).is_none() && at(1.3).unwrap() > 0.7 && at(1.6).is_none());
        assert!(at(3.2).unwrap() < 0.3 && at(4.5).is_none());
    }

    #[test]
    fn marks_that_make_no_sense_are_left_out() {
        assert_eq!(FireClip::new(0.3, Some((0.2, 0.1))).round, None);
        assert_eq!(FireClip::new(0.3, Some((0.1, 0.9))).round, None);
        assert!(FireClip::new(0.312, Some((0.121, 0.204))).round.is_some());
    }
}
