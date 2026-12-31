//! nvv-texpak: packs the cooked textures (`cooked/textures/xx/<hash>.dds`) into
//! `cooked/textures/textures.000`, `.001`, ... and `textures.idx` (`nvv_cooked::texpak`), so
//! the Vita reads a cell's textures from a few open files instead of opening each one.
//! Also packs `actors/{models,anims,parts}` into `cooked/packs/`.
//! Existing pack entries are merged with any new/updated loose files; packed loose hash
//! files are deleted once verified unless `--keep-loose` is passed.
//! What a pack before cannot give back (its index and its parts no longer one another's) is
//! left out; it is looked for in the cooked lists, and the steps that make it again are named.
//!
//! Usage: nvv-texpak [--keep-loose] <cooked dir>

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// The steps that make models, in the cook's own order.
const STEPS: [&str; 21] = [
    "actors", "weapons", "scopes", "firstperson", "arms", "pipboy", "loot", "furniture", "loose", "opening", "objects", "lockpick", "terminal", "spawns", "gore", "destruct", "idles", "creatureattacks",
    "weatherfx", "creator", "addons",
];

/// The cook step that writes the list at `rel` (under the cooked folder, `/` between names).
fn step_of(rel: &str) -> Option<&'static str> {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    Some(match (rel.split('/').next().unwrap_or(""), file) {
        ("weapon", _) => "weapons",
        ("scopes", _) => "scopes",
        ("sky", _) => "weatherfx",
        ("actors", "actors.txt" | "walk.txt" | "outfits.txt" | "poses.txt" | "faces.txt" | "gore_map.txt") => "actors",
        ("actors", "arms.txt") => "arms",
        ("actors", "firstperson.txt" | "player.txt" | "player_locomotion.txt") => "firstperson",
        ("actors", "pipboy.txt") => "pipboy",
        ("actors", "loot.txt" | "containers.txt" | "terminals.txt" | "activators.txt" | "triggers.txt" | "vendors.txt") => "loot",
        ("actors", "furniture.txt") => "furniture",
        ("actors", "loose.txt" | "items.txt") => "loose",
        ("actors", "opening_camera.txt" | "opening.txt" | "sit.txt" | "swaps.txt" | "player_furniture.txt") => "opening",
        ("actors", "objects.txt" | "script_toggled.txt") => "objects",
        ("actors", "lockpick.txt") => "lockpick",
        ("actors", "terminal.txt") => "terminal",
        ("actors", "props.txt" | "spawns.txt") => "spawns",
        ("actors", "gore_pieces.txt" | "decals.txt") => "gore",
        ("actors", "destroyed.txt") => "destruct",
        ("actors", "idles.txt") => "idles",
        ("actors", "creature_attacks.txt") => "creatureattacks",
        ("actors", "addons.txt") => "addons",
        ("actors", "creator.txt") => "creator",
        _ => return None,
    })
}

/// Which of `lost` the bytes of a list name: as sixteen hex digits, or as the number itself.
fn named_in(b: &[u8], lost: &HashSet<u64>, found: &mut BTreeSet<u64>) {
    let mut run = 0;
    let mut key = 0u64;
    for k in 0..=b.len() {
        let digit = b.get(k).and_then(|c| (*c as char).to_digit(16).filter(|_| !c.is_ascii_uppercase()));
        match digit {
            Some(d) => {
                key = key << 4 | d as u64;
                run += 1;
            }
            None => {
                if run == 16 && lost.contains(&key) {
                    found.insert(key);
                }
                run = 0;
            }
        }
        if let Some(w) = b.get(k..k + 8) {
            let n = u64::from_le_bytes(w.try_into().expect("eight bytes"));
            if lost.contains(&n) {
                found.insert(n);
            }
        }
    }
}

/// The lists of a cooked folder: everything but what they are lists of.
fn lists(cooked: &Path) -> Vec<PathBuf> {
    const NOT: [&str; 17] = ["_work", "textures", "packs", "cells", "lod", "mid", "interiors", "collision", "voices", "lips", "music", "video", "sound", "models", "anims", "parts", "nav"];
    let mut out = Vec::new();
    let mut stack = vec![cooked.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().to_ascii_lowercase());
            if p.is_dir() {
                if !NOT.contains(&name.as_str()) {
                    stack.push(p);
                }
            } else if ![".snap", ".dds", ".ogg", ".mp3", ".wav", ".tex", ".fnt"].iter().any(|x| name.ends_with(x)) && name != "cook-log.txt" {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Says what of `lost` the game would miss, and which steps make it again.
fn tell_missing(cooked: &Path, lost: &HashSet<u64>) {
    let mut by_step: BTreeMap<&str, usize> = BTreeMap::new();
    let mut other: Vec<String> = Vec::new();
    let mut all: BTreeSet<u64> = BTreeSet::new();
    for p in lists(cooked) {
        let Ok(b) = std::fs::read(&p) else { continue };
        let mut found = BTreeSet::new();
        named_in(&b, lost, &mut found);
        if !found.is_empty() {
            let rel = p.strip_prefix(cooked).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            match step_of(&rel) {
                Some(step) => *by_step.entry(step).or_default() += found.len(),
                None => other.push(format!("{rel} ({} files)", found.len())),
            }
            all.append(&mut found);
        }
    }
    println!("The packs of an earlier cook were damaged: {} of their files could not be read and were left out.", lost.len());
    if all.is_empty() {
        println!("Nothing in the cooked lists uses them any more: NOTHING IS MISSING.");
        return;
    }
    println!("{} of them are still used. Run these commands, one after the other:", all.len());
    for s in STEPS.iter().filter(|s| by_step.contains_key(*s)) {
        println!("    Fallout3vitas-cooker.exe --only {s}");
    }
    println!("    Fallout3vitas-cooker.exe --only texpak");
    for o in &other {
        println!("  and named in {o}: send this cook-log.txt");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let keep_loose = args.iter().any(|a| a == "--keep-loose");
    let Some(dir) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: nvv-texpak [--keep-loose] <cooked dir>");
        std::process::exit(2);
    };
    let cooked = std::path::Path::new(dir);
    let clean_loose = !keep_loose;
    let t = std::time::Instant::now();
    match nvv_cooked::texpak::write_clean(cooked, clean_loose) {
        Ok(m) => {
            println!(
                "textures: {} files, {:.1} MiB in {} parts of up to 32 MiB ({} written, {} loose cleaned), in {:.1} s",
                m.textures,
                m.bytes as f64 / 1048576.0,
                m.parts,
                m.written,
                m.cleaned,
                t.elapsed().as_secs_f32()
            );
            if !m.lost.is_empty() {
                println!("  {} textures of the pack before could not be read and were left out: send this cook-log.txt", m.lost.len());
            }
        }
        Err(e) => {
            eprintln!("nvv-texpak: {e}");
            std::process::exit(1);
        }
    }
    let mut lost: HashSet<u64> = HashSet::new();
    // The actor folders of thousands of small files (`nvv_cooked::texpak::read_actor_file`).
    for sub in nvv_cooked::texpak::ACTOR_FOLDERS {
        let t = std::time::Instant::now();
        let src = cooked.join(nvv_cooked::actors::ACTOR_DIR).join(sub);
        let out = cooked.join(nvv_cooked::texpak::PACK_DIR);
        match nvv_cooked::texpak::write_folder_clean(&src, &out, sub, clean_loose) {
            Ok(m) => {
                println!(
                    "actors/{sub}: {} files, {:.1} MiB in {} parts ({} written, {} loose cleaned), in {:.1} s",
                    m.textures,
                    m.bytes as f64 / 1048576.0,
                    m.parts,
                    m.written,
                    m.cleaned,
                    t.elapsed().as_secs_f32()
                );
                lost.extend(m.lost);
            }
            Err(e) => {
                eprintln!("nvv-texpak: actors/{sub}: {e}");
                std::process::exit(1);
            }
        }
    }
    if !lost.is_empty() {
        tell_missing(cooked, &lost);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_file_is_found_in_the_lists_that_name_it() {
        let lost: HashSet<u64> = [0xe2e4b8df0540fb7b, 0x0006c6bf3697a4d0, 0x1122334455667788].into();
        let mut f = BTreeSet::new();
        named_in(b"fp_model e2e4b8df0540fb7b.nvm 1 2\nx 0006c6bf3697a4d", &lost, &mut f);
        assert_eq!(f.iter().copied().collect::<Vec<_>>(), [0xe2e4b8df0540fb7b]);
        // At the very end, and as a number; longer runs of digits are something else.
        named_in(b"ab0006c6bf3697a4d0 ", &lost, &mut f);
        assert_eq!(f.len(), 1);
        named_in(b"0006c6bf3697a4d0", &lost, &mut f);
        named_in(&[&b"xyz"[..], &0x1122334455667788u64.to_le_bytes()].concat(), &lost, &mut f);
        assert_eq!(f.len(), 3);
        for l in ["actors/items.txt", "actors/creator.txt", "sky/weather_fx.txt", "scopes/list.txt", "actors/props.txt"] {
            assert!(STEPS.contains(&step_of(l).unwrap()));
        }
        assert_eq!((step_of("weapon/0000432B.txt"), step_of("actors/arms.txt"), step_of("other/x.txt")), (Some("weapons"), Some("arms"), None));
    }
}
