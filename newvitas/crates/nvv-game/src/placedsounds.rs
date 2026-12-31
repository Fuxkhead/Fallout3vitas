//! The sounds that stand in the world (`sound/placed_sounds.txt`, `nvv-actors --soun`): a
//! vault's hum, its klaxons once a script turns them on, dripping pipes, the playpen's music.

use glam::Vec3;
use std::collections::HashMap;
use std::path::Path;

/// So many loops are heard at once, the loudest first [design: they are held decoded].
const LOOPS: usize = 4;
/// One without a reach of its own is heard so far about it in the open [design].
const WIDE: f32 = 3000.0;
/// How often the ones near are looked for, seconds.
const LOOK: f32 = 0.25;
/// Beside what the player does they stay low [design: to taste].
const GAIN: f32 = 0.7;
/// One that does not loop is heard again after this and up to as much again, seconds
/// [design: the original's own times are not known].
const AGAIN: f32 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Carries {
    pub min: f32,
    pub max: f32,
    pub gain: f32,
    pub loops: bool,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Stands {
    r: u32,
    at: Vec3,
    sound: u32,
    off: bool,
}

#[derive(Default)]
pub struct PlacedSounds {
    sounds: HashMap<u32, Carries>,
    /// By cell inside (true) or world outside (false).
    places: HashMap<(bool, u32), Vec<Stands>>,
    /// A cell's room tone, and the parts of a cell with their own: middle, half sizes, turn.
    tones: HashMap<u32, u32>,
    zones: HashMap<u32, Vec<(Vec3, Vec3, f32, u32)>>,
    /// The ones heard now, and when they were chosen.
    now: Vec<usize>,
    of: Option<(bool, u32)>,
    looked: f32,
    /// When one that does not loop is next heard.
    next: HashMap<u32, f32>,
    rng: u32,
}

/// What is to be heard this frame: the reference, its sound, where, and its gain.
pub struct Heard<'a> {
    pub r: u32,
    pub sound: &'a Carries,
    pub at: Vec3,
    pub gain: f32,
}

impl PlacedSounds {
    pub fn read(cooked: &Path) -> PlacedSounds {
        Self::parse(&std::fs::read_to_string(cooked.join("sound").join("placed_sounds.txt")).unwrap_or_default())
    }

    fn parse(text: &str) -> PlacedSounds {
        let mut p = PlacedSounds { rng: 0x2545_F491, looked: f32::MIN, ..Default::default() };
        let hex = |s: &str| u32::from_str_radix(s, 16).ok();
        for l in text.lines() {
            let mut f = l.split(' ');
            let kind = f.next();
            let _ = (|| {
                match kind? {
                    "s" => {
                        let id = hex(f.next()?)?;
                        let (min, max, gain) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                        let loops = f.next()? == "1";
                        p.sounds.insert(id, Carries { min, max, gain, loops, files: f.next()?.split(',').map(|x| format!("sound/{x}")).collect() });
                    }
                    "t" => {
                        p.tones.insert(hex(f.next()?)?, hex(f.next()?)?);
                    }
                    "z" => {
                        let cell = hex(f.next()?)?;
                        let mut n = [0.0f32; 7];
                        for v in &mut n {
                            *v = f.next()?.parse().ok()?;
                        }
                        p.zones.entry(cell).or_default().push((Vec3::new(n[0], n[1], n[2]), Vec3::new(n[3], n[4], n[5]), n[6], hex(f.next()?)?));
                    }
                    "p" => {
                        let place = f.next()?;
                        let key = (place.starts_with('I'), hex(place.get(1..)?)?);
                        let r = hex(f.next()?)?;
                        let at = Vec3::new(f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?);
                        let (sound, off) = (hex(f.next()?)?, f.next() == Some("1"));
                        p.places.entry(key).or_default().push(Stands { r, at, sound, off });
                    }
                    _ => {}
                }
                Some(())
            })();
        }
        p
    }

    /// In a word, for the log: places and sounds.
    pub fn counts(&self) -> (usize, usize) {
        (self.places.values().map(Vec::len).sum(), self.sounds.len())
    }

    /// The room tone at `ear` in the cell: the smallest part's it is in, else the cell's.
    fn tone(&self, cell: u32, ear: Vec3) -> Option<u32> {
        let part = self.zones.get(&cell).and_then(|z| {
            z.iter()
                .filter(|(c, h, turn, _)| {
                    // (A reference's turn is clockwise.)
                    let d = ear - *c;
                    let (s, k) = turn.sin_cos();
                    (d.x * k - d.y * s).abs() <= h.x && (d.x * s + d.y * k).abs() <= h.y && d.z.abs() <= h.z
                })
                .min_by(|a, b| (a.1.x * a.1.y * a.1.z).total_cmp(&(b.1.x * b.1.y * b.1.z)))
        });
        match part {
            Some(z) => (z.3 != 0).then_some(z.3),
            None => self.tones.get(&cell).copied(),
        }
    }

    /// What is heard at `ear` in `place` (`true`: a cell inside) at `now` seconds; `on` tells
    /// whether a reference is turned on, given whether it starts turned off.
    pub fn frame(&mut self, place: (bool, u32), ear: Vec3, now: f32, on: impl Fn(u32, bool) -> bool) -> Vec<Heard<'_>> {
        let tone = place.0.then(|| self.tone(place.1, ear)).flatten();
        let sounds = &self.sounds;
        let mut out = Vec::new();
        if let Some((t, c)) = tone.and_then(|t| Some((t, sounds.get(&t)?))) {
            // (Its key is no reference's: the plugin numbers end far below F0.)
            out.push(Heard { r: t | 0xF000_0000, sound: c, at: ear, gain: c.gain * GAIN });
        }
        let Some(all) = self.places.get(&place) else {
            self.now.clear();
            self.of = None;
            return out;
        };
        let loud = |s: &Stands| {
            let c = sounds.get(&s.sound)?;
            let d = s.at.distance(ear);
            if c.max <= 0.0 {
                // Heard all over the room it is in; outside, about it.
                return (place.0 || d < WIDE).then_some(c.gain);
            }
            (d < c.max).then(|| c.gain * (1.0 - ((d - c.min) / (c.max - c.min).max(1.0)).clamp(0.0, 1.0)))
        };
        if self.of != Some(place) || now < self.looked || now - self.looked >= LOOK {
            (self.of, self.looked) = (Some(place), now);
            let mut near: Vec<(usize, f32)> = all.iter().enumerate().filter_map(|(i, s)| Some((i, loud(s)?))).filter(|&(i, l)| l > 0.01 && on(all[i].r, all[i].off)).collect();
            near.sort_by(|a, b| b.1.total_cmp(&a.1));
            // Two of one sound are one, the nearer.
            let mut had = std::collections::HashSet::new();
            near.retain(|&(i, _)| had.insert(all[i].sound));
            let mut loops = 0;
            near.retain(|&(i, _)| !sounds[&all[i].sound].loops || { loops += 1; loops <= LOOPS });
            self.now = near.into_iter().map(|n| n.0).collect();
        }
        for &i in &self.now {
            let s = &all[i];
            let c = &sounds[&s.sound];
            if !c.loops {
                self.rng ^= self.rng << 13;
                self.rng ^= self.rng >> 17;
                self.rng ^= self.rng << 5;
                let wait = AGAIN * (1.0 + (self.rng % 1000) as f32 / 1000.0);
                match self.next.get(&s.r) {
                    Some(&t) if now < t && t - now < AGAIN * 2.0 + 1.0 => continue,
                    // First near it: not all at once as a place is entered.
                    None => {
                        self.next.insert(s.r, now + wait * 0.3);
                        continue;
                    }
                    _ => self.next.insert(s.r, now + wait),
                };
            }
            out.push(Heard { r: s.r, sound: c, at: if c.max <= 0.0 { ear } else { s.at }, gain: c.gain * GAIN });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vaults_hum_is_heard_and_its_klaxon_once_turned_on() {
        let t = "s 00000001 100 1000 0.500 1 a.wav\ns 00000002 100 3000 1.000 1 b.wav\ns 00000003 100 1000 1.000 0 c.wav,d.wav\n\
                 p I00000010 000000A1 0 0 0 00000001 0\np I00000010 000000A2 500 0 0 00000001 0\np I00000010 000000A3 0 0 0 00000002 1\np I00000010 000000A4 0 0 0 00000003 0\np W0000003C 000000A5 0 0 0 00000001 0\n";
        let mut p = PlacedSounds::parse(t);
        assert_eq!(p.counts(), (5, 3));
        let here = (true, 0x10);
        let h: Vec<u32> = p.frame(here, Vec3::ZERO, 1.0, |_, off| !off).iter().map(|h| h.r).collect();
        assert_eq!(h, vec![0xA1]);
        let h: Vec<u32> = p.frame(here, Vec3::ZERO, 1.5, |_, _| true).iter().map(|h| h.r).collect();
        assert_eq!(h, vec![0xA3, 0xA1]);
        // The one that does not loop, now and then.
        let n = (0..600).filter(|k| p.frame(here, Vec3::ZERO, 2.0 + *k as f32 * 0.1, |_, off| !off).iter().any(|h| h.r == 0xA4)).count();
        assert!((3..=9).contains(&n), "{n}");
        assert!(p.frame(here, Vec3::new(5000.0, 0.0, 0.0), 100.0, |_, _| true).is_empty());
        assert!(p.frame((true, 0x11), Vec3::ZERO, 100.3, |_, _| true).is_empty());
        // A room's tone, and a part of it without one, turned a quarter.
        let mut p = PlacedSounds::parse("s 0A000007 0 0 0.300 1 h.wav\nt 00000011 0A000007\nz 00000011 100 0 0 10 50 50 1.571 00000000\n");
        let mut at = |x: f32| p.frame((true, 0x11), Vec3::new(x, 0.0, 0.0), 1.0, |_, _| true).iter().map(|h| (h.r, h.at.x)).collect::<Vec<_>>();
        assert_eq!((at(0.0), at(60.0)), (vec![(0xFA00_0007, 0.0)], vec![]));
    }
}
