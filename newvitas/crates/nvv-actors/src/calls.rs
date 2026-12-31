//! Part of `nvv-actors --soun`: what a creature is heard to do as it moves (a dog's panting
//! and its paws, a mole rat's snuffle), which its clips call for.
//!
//! A creature's record lists its sounds by type (CREA `CSDT`, its own or the ones of the
//! creature it inherits them from), and its clips' text keys name the types as they play:
//! `Enum: Left`, `Enum: BackRight`, `Enum: Idle`, `Enum: Auxiliary3`..., or a sound outright:
//! `Sound: NPCDogBark` [NVForever audio.md §14.1; `fnv_actor::anim_sounds`]. Attack, hit and
//! death are left out: the fight plays those itself (`actors/sounds.txt`).
//!
//! `sound/creature_calls.txt`, a line each:
//! - `s <SOUN> <min> <max> <gain> <file,file...>`: a sound and how far it is heard;
//! - `l <list> <type>:<chance>:<SOUN> ...`: a creature's sounds;
//! - `c <CREA> <list>`: a creature base and its list;
//! - `k <clip> <length> <time>:<type or SOUN> ...`: what a cooked clip (its file name without
//!   `.nvk`) calls for. A type is under 32; a SOUN is a form ID, written after an `x`.

use crate::Out;
use fnv_actor::anim_sounds::{creature_key_type, creature_sound, creature_sounds, parse, KeySound};
use fnv_esm::{LoadOrder, Schema};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

/// The types the fight plays.
const FIGHTS: [u32; 3] = [creature_sound::ATTACK, creature_sound::HIT, creature_sound::DEATH];

/// How loud a sound is by its record: its static attenuation, hundredths of a decibel
/// [documented: xEdit SNDD, bytes 8 and 9].
fn gain(lo: &LoadOrder, soun: u32) -> f32 {
    let cdb = fnv_world::fields::winner(lo, soun)
        .and_then(|(_, r)| r.subrecords().ok()?.iter().find(|s| (&s.sig == b"SNDD" || &s.sig == b"SNDX") && s.data.len() >= 10).map(|s| i16::from_le_bytes([s.data[8], s.data[9]])))
        .unwrap_or(0);
    10f32.powf(-(cdb.max(0) as f32) / 2000.0)
}

/// Whether a sound goes round by its record [documented: xEdit SNDD flags, 0x10 Loop].
fn loops(lo: &LoadOrder, soun: u32) -> bool {
    fnv_world::fields::winner(lo, soun).and_then(|(_, r)| r.subrecords().ok()?.iter().find(|s| (&s.sig == b"SNDD" || &s.sig == b"SNDX") && s.data.len() >= 8).map(|s| s.data[4] & 0x10 != 0)).unwrap_or(false)
}

/// What a clip's keys call for: a type of the creature's own sounds, or a sound by name.
fn called(key: &str, by_name: &HashMap<String, u32>) -> Option<u32> {
    if let Some(t) = creature_key_type(key) {
        return (!FIGHTS.contains(&t)).then_some(t);
    }
    match parse(key)? {
        KeySound::Sound(name) => by_name.get(&name.to_ascii_lowercase()).copied(),
        _ => None,
    }
}

pub fn cook(lo: &LoadOrder, schema: &Schema, out: &mut Out, listing: &[String], cache: &mut HashMap<u32, Option<String>>) -> String {
    // The creatures' lists, and the sounds by name.
    let (mut lists, mut of): (BTreeMap<u32, String>, BTreeMap<u32, u32>) = Default::default();
    let mut sounds: BTreeSet<u32> = BTreeSet::new();
    let mut by_name: HashMap<String, u32> = HashMap::new();
    // (In order: of two sounds of one name the later plugin's is meant.)
    let mut ids: Vec<u32> = lo.index.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let Some((_, rec)) = lo.winner(id) else { continue };
        match &rec.header.sig {
            b"SOUN" => {
                let name = fnv_world::fields::winner(lo, id).and_then(|(_, r)| r.subrecords().ok()?.iter().find(|s| &s.sig == b"EDID").map(|s| String::from_utf8_lossy(s.data.split(|b| *b == 0).next().unwrap_or(&[])).to_ascii_lowercase()));
                by_name.extend(name.map(|n| (n, id)));
            }
            b"CREA" => {
                let (list, from) = creature_sounds(lo, schema, id);
                let list: Vec<_> = list.into_iter().filter(|s| s.kind <= creature_sound::AUXILIARY_1 + 7 && !FIGHTS.contains(&s.kind)).collect();
                if list.is_empty() {
                    continue;
                }
                sounds.extend(list.iter().map(|s| s.sound));
                lists.entry(from).or_insert_with(|| list.iter().map(|s| format!(" {}:{}:{:08X}", s.kind, s.chance, s.sound)).collect());
                of.insert(id, from);
            }
            _ => {}
        }
    }
    // The creatures' clips: every `.kf` below a creature's folder.
    // And the people's idles, for the sounds they name: the birth's heart monitor, gene
    // projector and Dad's hands are called for by nothing else (the player, 2026-12-31).
    let person = |p: &str| p.contains("\\characters\\") && p.contains("\\idleanims\\");
    let kfs: Vec<String> = out.vfs.list("meshes\\").into_iter().filter(|p| p.ends_with(".kf") && (p.contains("\\creatures\\") || person(p))).collect();
    // A folder with more than one skeleton has its clips once for each (`Out::clip`).
    let mut rigs: HashMap<String, Vec<u64>> = HashMap::new();
    let mut keys = String::new();
    let (mut clips, mut calls, mut people) = (0, 0, 0);
    for kf in &kfs {
        let Some(bytes) = out.vfs.read(kf) else { continue };
        let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)) else { continue };
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
        let Some(seq) = fnv_nif::anim::sequences(&file, &dec).into_iter().next() else { continue };
        let len = (seq.stop_time - seq.start_time).max(0.0);
        let mut line = String::new();
        for (t, key) in &seq.text_keys {
            let Some(what) = called(key, &by_name) else { continue };
            if what < 32 && person(kf) {
                continue;
            }
            let t = (t - seq.start_time).clamp(0.0, len);
            if what >= 32 {
                sounds.insert(what);
                let _ = write!(line, " {t:.2}:x{what:08X}");
            } else {
                let _ = write!(line, " {t:.2}:{what}");
            }
            calls += 1;
        }
        if line.is_empty() {
            continue;
        }
        clips += 1;
        let _ = writeln!(keys, "k {} {len:.3}{line}", crate::short_hash(kf));
        if person(kf) {
            people += 1;
            if kf.contains("cg00") {
                println!("  the birth: {} calls for{line}", kf.rsplit('\\').next().unwrap_or(kf));
            }
            continue;
        }
        let folder = kf.split("\\creatures\\").nth(1).and_then(|r| r.split('\\').next()).map(|c| format!("{}\\creatures\\{c}\\", kf.split("\\creatures\\").next().unwrap_or("meshes"))).unwrap_or_default();
        if !rigs.contains_key(&folder) {
            let nifs: Vec<String> = out.vfs.list(&format!("{folder}skeleton")).into_iter().filter(|p| p.ends_with(".nif") && !p[folder.len()..].contains('\\')).collect();
            let found = if nifs.len() < 2 { Vec::new() } else { nifs.iter().filter_map(|n| out.vfs.read(n)).filter_map(|b| crate::skeleton(&b, &out.schema).ok()).map(|sk| crate::rig_fingerprint(&sk)).collect() };
            rigs.insert(folder.clone(), found);
        }
        for rig in &rigs[&folder] {
            let _ = writeln!(keys, "k {} {len:.3}{line}", crate::short_hash(&format!("{kf}|{rig:016x}")));
        }
    }
    let mut text = String::new();
    let mut missing = 0;
    for s in &sounds {
        // (`<min> <max> <files>`.)
        match crate::sound_files(lo, out, *s, cache, listing) {
            Some(l) => {
                let mut f = l.splitn(3, ' ');
                let (min, max, files) = (f.next().unwrap_or("100"), f.next().unwrap_or("2000"), f.next().unwrap_or(""));
                let _ = writeln!(text, "s {s:08X} {min} {max} {:.3} {files}{}", gain(lo, *s), if loops(lo, *s) { " loop" } else { "" });
            }
            None => missing += 1,
        }
    }
    for (id, l) in &lists {
        let _ = writeln!(text, "l {id:08X}{l}");
    }
    for (c, l) in &of {
        let _ = writeln!(text, "c {c:08X} {l:08X}");
    }
    text += &keys;
    std::fs::write(out.dir.join("sound").join("creature_calls.txt"), &text).expect("creature_calls.txt");
    format!("creature sounds: {} creatures by {} lists, {clips} of {} clips ({people} of people's idles) call for {calls} sounds, {} sounds ({missing} without a file)", of.len(), lists.len(), kfs.len(), sounds.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clips_keys_call_for_types_or_sounds_but_not_the_fights() {
        let names: HashMap<String, u32> = [("npcdogbark".to_string(), 0x0A05_1234)].into();
        let c = |k: &str| called(k, &names);
        assert_eq!((c("Enum: Idle"), c("Enum: Left"), c("enum: Auxiliary 3")), (Some(creature_sound::IDLE), Some(creature_sound::LEFT_FOOT), Some(creature_sound::AUXILIARY_1 + 2)));
        assert_eq!((c("Sound: NPCDogBark Bip01 Head"), c("sound: Unknown")), (Some(0x0A05_1234), None));
        assert_eq!((c("Enum: Attack"), c("Enum: Hit"), c("start"), c("Blend: 9")), (None, None, None, None));
    }
}
