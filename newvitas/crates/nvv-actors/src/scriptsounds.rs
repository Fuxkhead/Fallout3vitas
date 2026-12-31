//! `nvv-actors --soun`: the sounds scripts play (`PlaySound`, `PlaySound3D`; NVForever
//! `Game::sound_requests`). Every SOUN a script names (a SCRO reference of any record that
//! carries a script: SCPT, the result scripts of quests, dialogue lines, packages,
//! terminals) has its files cooked into `sound/` (`crate::sound_files`: the file, or up to
//! six of its folder's) and is listed in `sound/script_sounds.txt`:
//! `<SOUN> <min> <max> <file,file...>` (the attenuation distances, game units). Those of the
//! items' being picked up and dropped are among them (`crate::loose::item_sounds`), and
//! those that are a conversation's lines (Dogmeat has no voice, only barks).

use crate::Out;
use fnv_esm::LoadOrder;
use std::collections::{BTreeSet, HashMap};

/// The Geiger counter's bursts, weakest first [NVForever radiation.md §5].
pub const GEIGER: [&str; 3] = ["UIPipBoyRadiationA", "UIPipBoyRadiationB", "UIPipBoyRadiationC"];

/// Other sounds New Vitas plays itself: the Mysterious Stranger's theme as he comes in
/// V.A.T.S. [NVForever vats-mode.md §18.2]; the player's getting on and off furniture
/// (the sounds the clips' text keys name, `actors/player_furniture.txt`); the death's
/// sting (MUSDeath, `fx\mus\mus_death.wav`, the SOUN the default objects' death music
/// falls back to: NVForever default-objects.md, the DOBJ's file is not shipped).
pub const OWN: [&str; 14] = [
    "MUSDeath",
    "MUSMysteriousStrangerA01",
    "MUSMysteriousStrangerA02",
    "NPCHumanBedEnter",
    "NPCHumanBedExit",
    "NPCHumanSleepEnter",
    "NPCHumanSleepExit",
    "NPCHumanSitChairDown",
    "NPCHumanSitChairUp",
    "NPCDocMStandUp",
    "NPCHumanSitStoolDown",
    "NPCHumanSitStoolUp",
    "NPCHumanFloorDown",
    "NPCHumanFloorUp",
];

/// Whether a sound is a song (`MUSLicensed...`, `MUSNV...`).
fn song(lo: &LoadOrder, soun: u32) -> bool {
    fnv_world::fields::winner(lo, soun).and_then(|(_, r)| r.subrecords().ok()?.iter().find(|s| &s.sig == b"EDID").map(|s| s.data.get(..3).is_some_and(|b| b.eq_ignore_ascii_case(b"MUS")))).unwrap_or(false)
}

pub fn cook(lo: &LoadOrder, schema: &fnv_esm::Schema, out: &mut Out) -> String {
    let mut named: BTreeSet<u32> = BTreeSet::new();
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs {
            let Ok(subs) = r.subrecords() else { continue };
            for s in subs.iter().filter(|s| &s.sig == b"SCRO" && s.data.len() >= 4) {
                let local = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if let Some(g) = lo.to_global(pi, local) {
                    if lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN") {
                        named.insert(g);
                    }
                }
            }
        }
    }
    // The holotapes that play a sound (NOTE type Sound: SNAM names a SOUN; a Voice note's
    // SNAM is its speaker, left out by the type test below).
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"NOTE") {
            let Ok(subs) = r.subrecords() else { continue };
            for s in subs.iter().filter(|s| &s.sig == b"SNAM" && s.data.len() >= 4) {
                let local = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if let Some(g) = lo.to_global(pi, local) {
                    if lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN") {
                        named.insert(g);
                    }
                }
            }
        }
    }
    // The lines said by a sound instead of a voice: a response's TRDT names it (bytes 16 to
    // 19) [documented: xEdit INFO, "Sound"]. Not the radio's songs, which it plays itself.
    let mut lines = 0;
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"INFO") {
            let Ok(subs) = r.subrecords() else { continue };
            for s in subs.iter().filter(|s| &s.sig == b"TRDT" && s.data.len() >= 20) {
                let local = u32::from_le_bytes([s.data[16], s.data[17], s.data[18], s.data[19]]);
                let Some(g) = (local != 0).then(|| lo.to_global(pi, local)).flatten() else { continue };
                if lo.winner(g).is_some_and(|(_, w)| &w.header.sig == b"SOUN") && !song(lo, g) {
                    lines += 1;
                    named.insert(g);
                }
            }
        }
    }
    // The Geiger counter's three bursts (NVForever radiation.md §5): played by New Vitas
    // itself while the player takes radiation, not by a script.
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"SOUN") {
            let Ok(subs) = r.subrecords() else { continue };
            let edid = subs.iter().find(|s| &s.sig == b"EDID").map(|s| String::from_utf8_lossy(s.data.split(|b| *b == 0).next().unwrap_or(&[])).to_string());
            if edid.is_some_and(|e| GEIGER.iter().chain(OWN.iter()).any(|g| g.eq_ignore_ascii_case(&e))) {
                if let Some(g) = lo.to_global(pi, r.header.form_id) {
                    named.insert(g);
                }
            }
        }
    }
    // The items' being taken up and put down (`actors/items.txt` names them).
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| nvv_cooked::loose::ITEM_SIGS.contains(&r.header.sig)) {
            if let Some(g) = lo.to_global(pi, r.header.form_id) {
                let (up, down) = crate::loose::item_sounds(lo, g);
                named.extend([up, down].into_iter().filter(|s| *s != 0));
            }
        }
    }
    let listing = out.vfs.list("sound\\");
    let mut cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut text = String::new();
    let mut missing = 0;
    for &s in &named {
        match crate::sound_files(lo, out, s, &mut cache, &listing) {
            Some(line) => text.push_str(&format!("{s:08X} {line}\n")),
            None => missing += 1,
        }
    }
    let dir = out.dir.join("sound");
    std::fs::create_dir_all(&dir).expect("sound folder");
    std::fs::write(dir.join("script_sounds.txt"), &text).expect("script_sounds.txt");
    println!("{}", crate::calls::cook(lo, schema, out, &listing, &mut cache));
    let ix = fnv_world::index::WorldIndex::build(lo, schema);
    println!("{}", crate::placedsounds::cook(lo, schema, &ix, out, &mut cache, &listing));
    format!("script sounds: {} SOUN named by scripts, {} cooked, {missing} without a file; {lines} lines of conversation are said by a sound", named.len(), text.lines().count())
}
