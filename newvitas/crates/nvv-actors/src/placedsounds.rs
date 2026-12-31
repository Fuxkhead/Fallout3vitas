//! Part of `nvv-actors --soun`: the sounds that stand in the world (a reference whose base is
//! a SOUN): a vault's hum and its klaxons, pipes, a television's hiss, the playpen's music.
//! None of them was heard before (the player, 2026-12-31).
//!
//! `sound/placed_sounds.txt`, a line each:
//! - `s <SOUN> <min> <max> <gain> <loops 0/1> <file,file...>`: a sound and how far it carries;
//! - `t <cell> <SOUN>`: a cell's room tone (its acoustic space's, CELL `XCAS`, ASPC `SNAM`);
//! - `z <cell> <x> <y> <z> <half x> <half y> <half z> <turn> <SOUN or 0>`: a part of a cell
//!   with a tone of its own (a placed ASPC), or none;
//! - `p <I cell or W world> <reference> <x> <y> <z> <SOUN> <starts disabled 0/1>`.
//!
//! The files are made small (mono, 22 kHz at most, twenty seconds): several are held decoded
//! at once, and a stereo room tone of half a minute is five megabytes.

use crate::Out;
use fnv_esm::{LoadOrder, Schema};
use nvv_audio::Sound;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

const RATE: u32 = 22050;
const LONGEST: f32 = 20.0;
/// A cut loop's end is faded into its start over so long, seconds.
const FADE: f32 = 0.5;

/// `s` as one channel, at most [`RATE`] a second and [`LONGEST`] long; a loop cut short has
/// its end faded into its start, so it goes round without a click.
pub fn small(s: &Sound, loops: bool) -> Sound {
    let ch = s.channels.max(1) as usize;
    let mono: Vec<i32> = s.data.chunks_exact(ch).map(|f| f.iter().map(|&v| v as i32).sum::<i32>() / ch as i32).collect();
    let by = s.rate.div_ceil(RATE).max(1) as usize;
    let mut data: Vec<i16> = mono.chunks(by).map(|c| (c.iter().sum::<i32>() / c.len() as i32) as i16).collect();
    let rate = s.rate / by as u32;
    let (most, fade) = ((LONGEST * rate as f32) as usize, (FADE * rate as f32) as usize);
    if data.len() > most + fade {
        if loops {
            for i in 0..fade {
                let t = i as f32 / fade as f32;
                data[i] = (data[i] as f32 * t + data[most + i] as f32 * (1.0 - t)) as i16;
            }
        }
        data.truncate(most);
    }
    Sound { rate, channels: 1, data }
}

/// A mono 16-bit WAV file.
fn wav(s: &Sound) -> Vec<u8> {
    let n = (s.data.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + n as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + n).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    for x in [16u32, 1 | 1 << 16, s.rate, s.rate * 2, 2 | 16 << 16] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.extend_from_slice(b"data");
    v.extend_from_slice(&n.to_le_bytes());
    v.extend(s.data.iter().flat_map(|x| x.to_le_bytes()));
    v
}

/// Writes the small files of sound `base` and its line, once; whether it has any.
fn small_files(lo: &LoadOrder, out: &mut Out, base: u32, sounds: &mut BTreeMap<u32, Option<String>>, cache: &mut HashMap<u32, Option<String>>, listing: &[String]) -> bool {
    if let Some(l) = sounds.get(&base) {
        return l.is_some();
    }
    let dir = out.dir.join("sound");
    // (One heard everywhere that does not go round is a cache: `...CACHE`.)
    // The flags, and how much quieter it is [documented: xEdit SNDD: flags at 4,
    // 0x10 Loop; static attenuation at 8].
    let sndd = fnv_world::fields::winner(lo, base).and_then(|(_, r)| r.subrecords().ok()?.iter().find(|s| (&s.sig == b"SNDD" || &s.sig == b"SNDX") && s.data.len() >= 10).map(|s| s.data.to_vec())).unwrap_or_default();
    let loops = sndd.get(4).is_some_and(|f| f & 0x10 != 0);
    let gain = sndd.get(8..10).map_or(1.0, |b| 10f32.powf(-(i16::from_le_bytes([b[0], b[1]]).max(0) as f32) / 2000.0));
    let line = crate::sound_files(lo, out, base, cache, listing).and_then(|l| {
        let mut f = l.splitn(3, ' ');
        let (_, _, files) = (f.next()?, f.next()?, f.next()?.to_string());
        // How far it carries: its first two bytes, by five and by a hundred. (Fallout
        // 3's records are of the older kind, SNDX, laid out the same so far: by it the
        // escape's klaxons are out of earshot of the birthday and the exam.)
        let (min, max) = (sndd.first().map_or(100.0, |&b| b as f32 * 5.0), sndd.get(1).map_or(2000.0, |&b| b as f32 * 100.0));
        let mut made = Vec::new();
        for file in files.split(',') {
            let (stem, ext) = file.rsplit_once('.')?;
            let Some(s) = std::fs::read(dir.join(file)).ok().and_then(|b| nvv_audio::decode(b, ext).ok()) else { continue };
            let name = format!("{stem}p.wav");
            std::fs::write(dir.join(&name), wav(&small(&s, loops))).ok()?;
            made.push(name);
        }
        (!made.is_empty() && (loops || max > 0.0)).then(|| format!("{min:.0} {max:.0} {gain:.3} {} {}", loops as u8, made.join(",")))
    });
    sounds.insert(base, line);
    sounds[&base].is_some()
}

pub fn cook(lo: &LoadOrder, schema: &Schema, ix: &fnv_world::index::WorldIndex, out: &mut Out, cache: &mut HashMap<u32, Option<String>>, listing: &[String]) -> String {
    let mut sounds: BTreeMap<u32, Option<String>> = BTreeMap::new();
    let dir = out.dir.join("sound");
    let _ = std::fs::create_dir_all(&dir);
    let mut tones = String::new();
    let (mut n_tones, mut n_zones) = (0, 0);
    let id_of = |id: u32, sig: &[u8; 4]| {
        let (pi, r) = fnv_world::fields::winner(lo, id)?;
        let b = r.subrecords().ok()?.iter().find(|s| &s.sig == sig && s.data.len() >= 4).map(|s| u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]))?;
        (b != 0).then(|| lo.to_global(pi, b)).flatten()
    };
    let mut inside: Vec<u32> = ix.cells.iter().filter(|(_, c)| c.world.is_none()).map(|(&c, _)| c).collect();
    inside.sort_unstable();
    for cell in inside {
        let Some(tone) = id_of(cell, b"XCAS").and_then(|a| id_of(a, b"SNAM")) else { continue };
        if small_files(lo, out, tone, &mut sounds, cache, listing) {
            let _ = writeln!(tones, "t {cell:08X} {tone:08X}");
            n_tones += 1;
        }
    }
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort_unstable();
    let (mut placed, mut n, mut silent) = (String::new(), 0, 0);
    for (r, cell) in refs {
        // (Its base's kind first: reading a placement whole is slow, and most are statics.)
        let Some((pi, rec)) = fnv_world::fields::winner(lo, r) else { continue };
        let base = rec.subrecords().ok().and_then(|s| s.iter().find(|s| &s.sig == b"NAME" && s.data.len() >= 4).map(|s| u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]])));
        let Some(base) = base.and_then(|b| lo.to_global(pi, b)) else { continue };
        if lo.winner(base).is_some_and(|(_, w)| &w.header.sig == b"ASPC") {
            // Its box is its XPRM, half as far each way [documented: xEdit REFR XPRM].
            let half = rec.subrecords().ok().and_then(|s| s.iter().find(|s| &s.sig == b"XPRM" && s.data.len() >= 12).map(|s| [0, 4, 8].map(|o| f32::from_le_bytes([s.data[o], s.data[o + 1], s.data[o + 2], s.data[o + 3]]))));
            if let (Some([hx, hy, hz]), Some(p), true) = (half, fnv_world::placed::placement(lo, schema, r), ix.cells.get(&cell).is_some_and(|c| c.world.is_none())) {
                let tone = id_of(base, b"SNAM").filter(|&t| small_files(lo, out, t, &mut sounds, cache, listing)).unwrap_or(0);
                let [x, y, z] = p.position;
                let _ = writeln!(tones, "z {cell:08X} {x:.0} {y:.0} {z:.0} {hx:.0} {hy:.0} {hz:.0} {:.3} {tone:08X}", p.rotation[2]);
                n_zones += 1;
            }
            continue;
        }
        if !lo.winner(base).is_some_and(|(_, w)| &w.header.sig == b"SOUN") {
            continue;
        }
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            continue;
        }
        let Some(c) = ix.cells.get(&cell) else { continue };
        if !small_files(lo, out, base, &mut sounds, cache, listing) {
            silent += 1;
            continue;
        }
        let place = c.world.map_or(format!("I{cell:08X}"), |w| format!("W{w:08X}"));
        let [x, y, z] = p.position;
        let off = p.flags & 0x800 != 0;
        let _ = writeln!(placed, "p {place} {r:08X} {x:.0} {y:.0} {z:.0} {base:08X} {}", off as u8);
        n += 1;
    }
    let mut text = String::new();
    let mut made = 0;
    for (s, l) in sounds.iter().filter_map(|(s, l)| Some((s, l.as_ref()?))) {
        let _ = writeln!(text, "s {s:08X} {l}");
        made += 1;
    }
    text += &tones;
    text += &placed;
    std::fs::write(dir.join("placed_sounds.txt"), &text).expect("placed_sounds.txt");
    format!("sounds that stand in the world: {n} places, {n_tones} rooms and {n_zones} parts of rooms with a tone, {made} sounds ({silent} places without a file)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_stereo_loop_is_made_small_and_still_plays() {
        let n = 44100 * 30;
        let data: Vec<i16> = (0..n).flat_map(|i| [((i as f32 * 0.01).sin() * 8000.0) as i16; 2]).collect();
        let s = small(&Sound { rate: 44100, channels: 2, data }, true);
        assert_eq!((s.rate, s.channels, s.data.len()), (22050, 1, 441000));
        // The start goes on from the end.
        assert!((s.data[0] as i32 - s.data[440999] as i32).abs() < 400);
        let back = nvv_audio::decode(wav(&s), "wav").unwrap();
        assert_eq!((back.rate, back.channels, back.data.len()), (22050, 1, 441000));
        // A short one is kept whole, at its own rate.
        let t = small(&Sound { rate: 22050, channels: 1, data: vec![5; 100] }, false);
        assert_eq!((t.rate, t.data.len()), (22050, 100));
    }
}
