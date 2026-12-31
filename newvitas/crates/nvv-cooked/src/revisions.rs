//! Whether the cooked files are of an older cooker than the game they are played with. A new
//! VPK over old files starts, and what it newly wants is silently missing; the log said so,
//! and nobody reads the log (the player, 2026-12-31).
//!
//! The cooker writes [`FILE`] in the cooked folder, a line `<step> <revision>` for each step
//! it finishes. [`WANTED`] holds what this version wants: raise a step's number whenever what
//! it writes changes. Files cooked before there was such a list are told by what they lack
//! ([`Wanted::proof`]); of a step that leaves no such mark nothing is claimed.

use std::collections::BTreeMap;
use std::path::Path;

pub const FILE: &str = "cook-versions.txt";

pub struct Wanted {
    pub step: &'static str,
    pub revision: u32,
    /// A file only this revision or a newer one writes ("": none tells).
    pub proof: &'static str,
    /// What is missing without it, for the player.
    pub gives: &'static str,
}

const fn w(step: &'static str, revision: u32, proof: &'static str, gives: &'static str) -> Wanted {
    Wanted { step, revision, proof, gives }
}

/// In the order they are cooked.
pub const WANTED: [Wanted; 13] = [
    w("lamps", 5, "effects/glows.txt", "indoor water, glows and light beams, birds"),
    w("actors", 2, "", "vault suits"),
    w("objects", 2, "actors/barriers.txt", "force field walls"),
    w("weapons", 3, "weapon/parts.txt", "heavy weapon packs, Liberty Prime's bombs"),
    w("loose", 2, "", "dropped vault suits"),
    w("terminal", 1, "actors/terminal.txt", "terminal screens"),
    w("opening", 1, "actors/own_furniture.txt", "push-ups and people at their work"),
    w("creatureattacks", 2, "actors/creature_attacks.txt", "creature attacks"),
    w("soun", 2, "sound/placed_sounds.txt", "vault and world sounds"),
    w("creator", 2, "", "your vault suit"),
    w("navpieces", 2, "nav/roads.txt", "travelling traders"),
    w("menu", 2, "ui/genes/set.dds", "the Gene Projector"),
    w("films", 3, "video/films.txt", "the films, sharper and all at 24 frames a second"),
];

/// The steps and revisions written in a cooked folder.
pub fn read(cooked: &Path) -> BTreeMap<String, u32> {
    std::fs::read_to_string(cooked.join(FILE)).unwrap_or_default().lines().filter_map(|l| l.split_once(' ').and_then(|(s, r)| Some((s.to_string(), r.trim().parse().ok()?)))).collect()
}

/// What `step` writes now.
pub fn current(step: &str) -> u32 {
    WANTED.iter().find(|w| w.step == step).map_or(1, |w| w.revision)
}

/// The cooker finished `step`.
pub fn finished(cooked: &Path, step: &str) -> std::io::Result<()> {
    let mut all = read(cooked);
    all.insert(step.to_string(), current(step));
    std::fs::write(cooked.join(FILE), all.iter().map(|(s, r)| format!("{s} {r}\n")).collect::<String>())
}

/// What is known of a wanted step: Some(true) old, Some(false) as wanted, None not told.
pub fn old(cooked: &Path, w: &Wanted, written: &BTreeMap<String, u32>) -> Option<bool> {
    match written.get(w.step) {
        Some(&r) => Some(r < w.revision),
        None if w.proof.is_empty() => None,
        None => Some(!cooked.join(w.proof).is_file()),
    }
}

/// The steps known to be old, for the game's notice.
pub fn outdated(cooked: &Path) -> Vec<&'static Wanted> {
    let written = read(cooked);
    WANTED.iter().filter(|w| old(cooked, w, &written) == Some(true)).collect()
}

/// The notice (None: the files are not known to be old).
pub fn notice(cooked: &Path) -> Option<String> {
    let old = outdated(cooked);
    if old.is_empty() {
        return None;
    }
    let mut gives: Vec<&str> = old.iter().take(4).map(|w| w.gives).collect();
    if old.len() > 4 {
        gives.push("more");
    }
    Some(format!("The game files on this Vita were made by an older cooker. Parts of the game will not work: {}.\n \nOn your PC, run this version's cooker, then copy the cooked folder to the Vita.", gives.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_are_told_and_new_ones_are_not() {
        let d = std::env::temp_dir().join(format!("nvv_revisions_{}", std::process::id()));
        for w in WANTED.iter().filter(|w| !w.proof.is_empty() && w.step != "soun") {
            let f = d.join(w.proof);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        // Cooked before the list: the sounds are missing, and of the suits nothing is said.
        assert_eq!(outdated(&d).iter().map(|w| w.step).collect::<Vec<_>>(), ["soun"]);
        assert!(notice(&d).unwrap().contains("vault and world sounds."));
        finished(&d, "soun").unwrap();
        finished(&d, "actors").unwrap();
        finished(&d, "menu").unwrap();
        assert!(notice(&d).is_none());
        assert_eq!(read(&d)["menu"], 2);
        // Stamped by an older cooker.
        std::fs::write(d.join(FILE), "actors 1\nsoun 2\n").unwrap();
        assert_eq!(outdated(&d).iter().map(|w| w.step).collect::<Vec<_>>(), ["actors"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
