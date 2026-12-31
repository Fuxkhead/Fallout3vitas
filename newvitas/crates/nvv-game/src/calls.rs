//! What the creatures near are heard to do as they move: their clips call for it, their
//! records say with what sound (`sound/creature_calls.txt`, `nvv-actors --soun`). A dog
//! pants as it stands, its paws are heard, a mole rat snuffles.

use nvv_render::actors::ClipCalls;
use std::collections::HashMap;
use std::path::Path;

/// A type is heard at most so often from one creature, seconds [NVForever audio.md §14.1].
const APART: f32 = 0.2;
/// Whose body a creature has is asked of the game again after so long, seconds.
const ASK_AGAIN: f32 = 10.0;
/// The feet's types (left, right, and the back ones).
const FEET: u32 = 4;
/// The feet are lighter than the voice [design: to taste].
const FEET_GAIN: f32 = 0.6;

/// So many are started a second at most, and so many at once: a swarm of ants has forty feet
/// [design: to taste]. The feet leave the last two of them to the voices.
const A_SECOND: f32 = 14.0;
const AT_ONCE: f32 = 5.0;
const FEET_LEAVE: f32 = 2.0;

/// A sound as the records have it.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub min: f32,
    pub max: f32,
    pub gain: f32,
    pub files: Vec<String>,
    /// It goes round for as long as what called for it plays (a heart monitor).
    pub loops: bool,
}

#[derive(Default)]
pub struct Calls {
    sounds: HashMap<u32, Heard>,
    /// By list: (type, chance of 100, sound).
    lists: HashMap<u32, Vec<(u32, u32, u32)>>,
    /// The list of a creature base.
    of: HashMap<u32, u32>,
    /// The list of a creature in the world, and when it was asked.
    who: HashMap<u32, (Option<u32>, f32)>,
    /// When a creature was last heard with a type or sound.
    last: HashMap<(u32, u32), f32>,
    /// How many may be started now, and as of when.
    left: f32,
    left_at: f32,
    rng: u32,
}

impl Calls {
    /// Reads the file, and what the clips call for by their number ([`clip_key`]).
    pub fn read(cooked: &Path) -> (Calls, HashMap<u64, ClipCalls>) {
        Self::parse(&std::fs::read_to_string(cooked.join("sound").join("creature_calls.txt")).unwrap_or_default())
    }

    fn parse(text: &str) -> (Calls, HashMap<u64, ClipCalls>) {
        let mut c = Calls { rng: 0x9E37_79B9, ..Default::default() };
        let mut clips = HashMap::new();
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        for l in text.lines() {
            let mut f = l.split(' ');
            let kind = f.next();
            let line = (|| match kind? {
                "s" => {
                    let (id, min, max, gain) = (hex(f.next()?)?, f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                    c.sounds.insert(id, Heard { min, max, gain, files: f.next()?.split(',').map(|x| format!("sound/{x}")).collect(), loops: f.next() == Some("loop") });
                    Some(())
                }
                "l" => {
                    let id = hex(f.next()?)?;
                    let list = f
                        .by_ref()
                        .filter_map(|x| {
                            let mut p = x.split(':');
                            Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?, hex(p.next()?)?))
                        })
                        .collect();
                    c.lists.insert(id, list);
                    Some(())
                }
                "c" => {
                    c.of.insert(hex(f.next()?)?, hex(f.next()?)?);
                    Some(())
                }
                "k" => {
                    let (clip, len) = (u64::from_str_radix(f.next()?, 16).ok()?, f.next()?.parse::<f32>().ok()?);
                    let at = f
                        .by_ref()
                        .filter_map(|x| {
                            let (t, w) = x.split_once(':')?;
                            Some((t.parse().ok()?, match w.strip_prefix('x') {
                                Some(id) => hex(id)?,
                                None => w.parse().ok()?,
                            }))
                        })
                        .collect();
                    clips.insert(clip, ClipCalls { len, at });
                    Some(())
                }
                _ => None,
            })();
            let _ = line;
        }
        (c, clips)
    }

    pub fn is_empty(&self) -> bool {
        self.sounds.is_empty()
    }

    /// In a word, for the log.
    pub fn counts(&self) -> (usize, usize) {
        (self.of.len(), self.sounds.len())
    }

    /// Another game was loaded: the creatures may be others.
    pub fn clear(&mut self) {
        self.who.clear();
        self.last.clear();
    }

    /// The sound of creature `r` whose clip calls for `what` at `now`: None when its record
    /// has none, its chance goes against it, or it was heard only just now. `body` tells the
    /// base it goes by.
    pub fn heard(&mut self, r: u32, what: u32, now: f32, body: impl FnOnce(u32) -> Option<u32>) -> Option<(u32, Heard)> {
        if self.last.get(&(r, what)).is_some_and(|&t| now >= t && now - t < APART) {
            return None;
        }
        if now != self.left_at {
            let gone = now - self.left_at;
            self.left = if gone > 0.0 { (self.left + gone * A_SECOND).min(AT_ONCE) } else { AT_ONCE };
            self.left_at = now;
        }
        if self.left < if what < FEET { 1.0 + FEET_LEAVE } else { 1.0 } {
            return None;
        }
        let soun = if what >= 32 {
            what
        } else {
            let known = self.who.get(&r).filter(|w| now >= w.1 && now - w.1 < ASK_AGAIN).map(|w| w.0);
            let list = match known {
                Some(l) => l,
                None => {
                    let l = body(r).and_then(|b| self.of.get(&b).copied());
                    self.who.insert(r, (l, now));
                    l
                }
            }?;
            let all: Vec<(u32, u32)> = self.lists.get(&list)?.iter().filter(|s| s.0 == what).map(|s| (s.1, s.2)).collect();
            let (chance, soun) = *all.get(self.random(all.len().max(1)))?;
            if self.random(100) as u32 >= chance {
                return None;
            }
            soun
        };
        let mut h = self.sounds.get(&soun)?.clone();
        if what < FEET {
            h.gain *= FEET_GAIN;
        }
        if self.last.len() > 512 {
            self.last.retain(|_, t| now >= *t && now - *t < APART);
        }
        self.last.insert((r, what), now);
        self.left -= 1.0;
        Some((soun, h))
    }

    fn random(&mut self, n: usize) -> usize {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as usize % n.max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOG: &str = "s 0A005001 100 2000 0.500 a.wav,b.wav\ns 0A005002 100 1500 1.000 c.wav\nl 0A03E632 0:100:0A005002 4:0:0A005001 5:100:0A005001\nc 0A06A772 0A03E632\nk a9c5f4f3cc940b9a 4.000 0.50:4 1.25:x0A005001\nrubbish\n";

    #[test]
    fn a_dogs_clips_and_its_sounds() {
        let (mut c, clips) = Calls::parse(DOG);
        assert_eq!(c.counts(), (1, 2));
        assert_eq!(clips[&0xa9c5_f4f3_cc94_0b9a], ClipCalls { len: 4.0, at: vec![(0.5, 4), (1.25, 0x0A00_5001)] });
        let body = |_| Some(0x0A06_A772);
        // Its paw, softer; not again within a moment; again after.
        let (s, h) = c.heard(1, 0, 10.0, body).unwrap();
        assert_eq!((s, h.gain, h.files), (0x0A00_5002, 0.6, vec!["sound/c.wav".to_string()]));
        assert!(c.heard(1, 0, 10.1, body).is_none());
        assert!(c.heard(2, 0, 10.1, body).is_some(), "another dog's own");
        assert!(c.heard(1, 0, 10.3, |_| panic!("asked again so soon")).is_some());
        // A chance of none never comes; a sound named outright needs no list.
        assert!((0..50).all(|k| c.heard(1, 4, 20.0 + k as f32, body).is_none()));
        assert_eq!(c.heard(9, 0x0A00_5001, 30.0, |_| None).unwrap().1.gain, 0.5);
        // A pack at once: three pairs of paws, two voices, and more a moment later.
        let feet = (100..110).filter(|&r| c.heard(r, 0, 35.0, body).is_some()).count();
        let voices = (100..110).filter(|&r| c.heard(r, 5, 35.0, body).is_some()).count();
        assert_eq!((feet, voices), (3, 2));
        assert!(c.heard(120, 0, 35.3, body).is_some());
        // One the records say nothing of is silent.
        assert!(c.heard(5, 0, 40.0, |_| Some(1)).is_none());
    }
}
