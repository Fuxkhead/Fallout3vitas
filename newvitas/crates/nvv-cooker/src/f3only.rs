//! Fallout 3 only (`--f3-only`, the F3 profile): Tale of Two Wastelands' Capital Wasteland
//! without the Mojave. Every cook step reads the game's plugins, so this writes filtered
//! copies of them in a folder of its own (`_work/f3data`), with the Data folder's archives
//! and loose folders linked beside them, and the cook reads that folder as the game's.
//!
//! Left out of the copies:
//!
//! - New Vegas's worldspaces (the Mojave, Freeside, the Strip, the add-ons' worlds): their
//!   records and every cell, reference, NPC and object in them, except one a Fallout 3
//!   plugin puts something of its own in: `FFEncounterWorld`, where Fallout 3 keeps the
//!   people and markers of its random encounters. New Vegas's own file still has it, so it
//!   bears a New Vegas number, and it went with the rest: the encounters' stages were set
//!   and nobody came (`MoveTo failed: unknown reference 0A0458C3`, the same in 25 device
//!   logs, found with `fnvtool script sweep`, 2026-12-24);
//! - New Vegas's interior cells, with all they hold, except those a Fallout 3 or TTW plugin
//!   puts something of its own in (TTW uses such a cell);
//! - the New Vegas gear Tale of Two Wastelands adds to Fallout 3's leveled lists, containers
//!   and NPCs' inventories. Fallout 3's own version of each (as Fallout3.esm and its add-ons
//!   write it) is set against TTW's: an entry for the same thing stays; a New Vegas item in
//!   a Fallout 3 item's place (the same level and count) is TTW's stand-in for it (TTW plays
//!   Fallout 3's 10mm pistol with New Vegas's) and stays; a New Vegas item added beside
//!   them goes, but for what a workbench, campfire or reloading bench makes something of
//!   (cases, hulls, tubing, plants: `Scan::parts`): the recipes are played with, and without
//!   them their parts were hardly to be found (owner 2026-12-27).
//!
//! - the start of New Vegas's own scripted quests: a quest a New Vegas plugin makes that
//!   starts with the game and runs a script no longer starts by itself (513 quests ran in
//!   the F3 game against 361 in New Vegas's, every one's script run in turn; device logs
//!   2026-12-14). Those TTW changes keep what TTW gives them; those without a script
//!   (dialogue only) and New Vegas's systems ([`KEEP_QUESTS`]) start as before.
//!
//! Base records (weapons, armour, races, NPCs' templates) all stay: Fallout 3 in TTW is
//! built on New Vegas's. Every other record is copied byte for byte; the groups' sizes are
//! worked out again. The game's files are only read.

use crate::logic::{fields, u32_at, COMPRESSED};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Fallout 3's plugins as TTW installs them: their own lists say what Fallout 3 hands out.
const FO3_PLUGINS: [&str; 6] = ["fallout3.esm", "anchorage.esm", "thepitt.esm", "brokensteel.esm", "pointlookout.esm", "zeta.esm"];

/// The Mojave's worldspace (WastelandNV): its record stays, empty, as the cook's main world
/// (its sky and water are cooked from it); its cells go with the rest.
const MAIN_WORLD: u32 = 0x000D_A726;

/// Bumped when what the copies leave out changes, so a cook made before makes them again.
const FILTER_VERSION: &str = "f3only 9";

/// New Vegas quests that still start with the game in Fallout 3 only, by a part of their
/// editor name (lower case): the systems both games play with (Hardcore, the companions'
/// wheel, perks, challenges, achievements, music, karma and crime).
const KEEP_QUESTS: [&str; 13] = ["hardcore", "follower", "companion", "perk", "challenge", "achievement", "music", "generic", "karma", "crime", "doctor", "ttw", "tutorial"];

/// Where a New Vegas quest's "start game enabled" flag is in `d` (its DATA's first byte),
/// when it is set, the quest runs a script and is not one of [`KEEP_QUESTS`].
fn nv_quest_start_flag(d: &[u8], off: usize, size: usize) -> Option<(usize, String)> {
    let f = fields(d, off, size);
    let name = f.iter().find(|(s, _)| s == b"EDID").map(|(_, v)| String::from_utf8_lossy(v.split(|&b| b == 0).next().unwrap_or(&[])).to_ascii_lowercase()).unwrap_or_default();
    if name.starts_with("hc") || KEEP_QUESTS.iter().any(|k| name.contains(k)) {
        return None;
    }
    if !f.iter().any(|(s, v)| s == b"SCRI" && v.len() >= 4 && u32_at(v, 0) != 0) {
        return None;
    }
    let (_, data) = f.iter().find(|(s, v)| s == b"DATA" && !v.is_empty())?;
    if data[0] & 1 == 0 {
        return None;
    }
    Some((data.as_ptr() as usize - d.as_ptr() as usize, name))
}

/// Records whose item entries are filtered (leveled lists and those carrying items).
const LISTS: [&[u8; 4]; 6] = [b"LVLI", b"LVLN", b"LVLC", b"CONT", b"NPC_", b"CREA"];

/// Placed references (a cell holding one of a Fallout 3 or TTW plugin's own is kept).
const PLACED: [&[u8; 4]; 7] = [b"REFR", b"ACHR", b"ACRE", b"PGRE", b"PMIS", b"PBEA", b"PFLA"];

struct Plugin {
    name: String,
    data: Vec<u8>,
    index: u32,
    map: Vec<u32>,
}

impl Plugin {
    fn glob(&self, fid: u32) -> u32 {
        let top = (fid >> 24) as usize;
        let idx = self.map.get(top).copied().unwrap_or(self.index);
        (idx << 24) | (fid & 0x00FF_FFFF)
    }
}

/// An item entry of a list or inventory: the item, and its level (0 in an inventory). A
/// stand-in lines up with the entry it replaces by level and by class (an item for an
/// item, an actor for an actor): TTW changes counts, and swaps a sub-list for a weapon.
#[derive(Clone, Copy, PartialEq)]
struct Entry {
    item: u32,
    level: i32,
}

fn entries(pl: &Plugin, off: usize, size: usize, sig: &[u8; 4]) -> Vec<Entry> {
    let mut out = Vec::new();
    for (s, v) in fields(&pl.data, off, size) {
        if &s == b"LVLO" && v.len() >= 10 && sig.starts_with(b"LVL") {
            let level = i16::from_le_bytes([v[0], v[1]]) as i32;
            out.push(Entry { item: pl.glob(u32_at(v, 4)), level });
        } else if &s == b"CNTO" && v.len() >= 8 && !sig.starts_with(b"LVL") {
            out.push(Entry { item: pl.glob(u32_at(v, 0)), level: 0 });
        }
    }
    out
}

/// Which of `now`'s entries stay, set against Fallout 3's own `fo3`: the same item;
/// anything not New Vegas's; a New Vegas item Fallout 3 has under the same editor ID
/// (`shared`: TTW plays Fallout 3's flamer with New Vegas's `WeapFlamer`, and evens out the
/// list's levels as it does); a New Vegas item standing where a Fallout 3 item stood (the
/// same level and class, `kind`). What is left is New Vegas's own, added beside them.
fn keep_entries(now: &[Entry], fo3: &[Entry], is_nv: &dyn Fn(u32) -> bool, kind: &dyn Fn(u32) -> [u8; 4], shared: &dyn Fn(u32) -> bool, worn: &dyn Fn(u32) -> bool) -> Vec<bool> {
    let mut left: Vec<Entry> = fo3.to_vec();
    let mut keep = vec![false; now.len()];
    for (k, e) in now.iter().enumerate() {
        if let Some(p) = left.iter().position(|x| x.item == e.item) {
            left.remove(p);
            keep[k] = true;
        } else if !is_nv(e.item) || shared(e.item) || worn(e.item) {
            keep[k] = true;
        }
    }
    for (k, e) in now.iter().enumerate() {
        if keep[k] {
            continue;
        }
        if let Some(p) = left.iter().position(|x| x.level == e.level && !is_nv(x.item) && kind(x.item) == kind(e.item)) {
            left.remove(p);
            keep[k] = true;
        }
    }
    keep
}

#[derive(Default)]
struct Scan {
    /// New Vegas's worldspaces that are left out.
    nv_worlds: HashSet<u32>,
    /// Those kept for what Fallout 3 has in them, and how much of its own that is.
    kept_worlds: Vec<(u32, usize)>,
    /// Every New Vegas world's things a Fallout 3 plugin placed there, counted.
    fo3_in_world: HashMap<u32, usize>,
    /// Each reference placed in a New Vegas world, or in a New Vegas interior: which.
    placed_in: HashMap<u32, u32>,
    /// What each of Fallout 3's own scripts, lines, packages and stages names (SCRO).
    names: HashMap<u32, Vec<u32>>,
    /// New Vegas's interior cells left out.
    drop_cells: HashSet<u32>,
    /// Fallout 3's own entries of each list or inventory (its last Fallout 3 plugin's).
    fo3_lists: HashMap<u32, Vec<Entry>>,
    /// Editor IDs, for the report.
    edid: HashMap<u32, String>,
    /// Every form's kind of record.
    sig_of: HashMap<u32, [u8; 4]>,
    /// The editor IDs of Fallout 3's own items and lists (in its plugins).
    fo3_edids: HashSet<String>,
    /// Every leveled list's entries, from every plugin, for `clothing`.
    list_items: HashMap<u32, Vec<u32>>,
    /// Everything a person can be wearing: armour and clothing, and any leveled list that
    /// leads to some. A list is how Fallout 3 usually dresses its people, so armour alone
    /// is not enough to go on (`slaverclothing` and `vendorarmorcommon` were coming off
    /// inventories and leaving them bare, 2026-12-18).
    clothing: HashSet<u32>,
    /// What recipes take (RCPE's RCIL), of the odds and ends (MISC) and of what is eaten
    /// (ALCH: the plants), and the leveled lists of odds and ends that hold some of it. Never
    /// weapons, armour or ammunition: those are the New Vegas gear left out.
    parts: HashSet<u32>,
    /// Every item a recipe takes, whatever it is.
    taken_by_recipes: HashSet<u32>,
}

/// The caps: every list may hold them, and a recipe or two takes some.
const CAPS: u32 = 0x0000_000F;

/// Which of `taken` (by recipes) are parts, and which leveled lists hold nothing but odds and
/// ends with a part among them: a list of cases, not one of ammunition with a case in it.
fn parts_of(taken: &HashSet<u32>, sig_of: &HashMap<u32, [u8; 4]>, list_items: &HashMap<u32, Vec<u32>>) -> HashSet<u32> {
    let is = |f: &u32, k: &[&[u8; 4]]| sig_of.get(f).is_some_and(|s| k.iter().any(|x| *x == s));
    let mut parts: HashSet<u32> = taken.iter().copied().filter(|f| *f != CAPS && is(f, &[b"MISC", b"ALCH"])).collect();
    for _ in 0..8 {
        let more: Vec<u32> = list_items
            .iter()
            .filter(|(f, items)| !parts.contains(*f) && !items.is_empty() && items.iter().all(|i| is(i, &[b"MISC"]) || (parts.contains(i) && list_items.contains_key(i))) && items.iter().any(|i| parts.contains(i)))
            .map(|(f, _)| *f)
            .collect();
        if more.is_empty() {
            break;
        }
        parts.extend(more);
    }
    parts
}

/// The kinds of record an item list may hold (their editor IDs are read).
const ITEMS: [&[u8; 4]; 13] = [b"WEAP", b"ARMO", b"AMMO", b"ALCH", b"MISC", b"BOOK", b"KEYM", b"NOTE", b"IMOD", b"CHIP", b"CCRD", b"ARMA", b"LIGH"];

/// Fills `scan` from every plugin: the worldspaces, the interiors and who puts something in
/// them, Fallout 3's own lists.
fn scan(all: &[Plugin], nv_count: u32, fo3: &[bool]) -> Scan {
    let mut s = Scan::default();
    let mut nv_interiors: HashSet<u32> = HashSet::new();
    let mut kept_by_others: HashSet<u32> = HashSet::new();
    for pl in all {
        walk_scan(pl, 0, pl.data.len(), (None, None), nv_count, fo3, &mut s, &mut nv_interiors, &mut kept_by_others);
    }
    // (Never the Mojave itself: Tale of Two Wastelands could put a Fallout 3 thing there.)
    s.kept_worlds = s.fo3_in_world.iter().filter(|(w, _)| s.nv_worlds.contains(w) && **w != MAIN_WORLD).map(|(w, n)| (*w, *n)).collect();
    s.kept_worlds.sort();
    for (w, _) in &s.kept_worlds {
        s.nv_worlds.remove(w);
    }
    s.drop_cells = nv_interiors.difference(&kept_by_others).copied().collect();
    // Armour first, then the lists that lead to it, until no more are found (a list of
    // lists of outfits is ordinary in Fallout 3's data; eight rounds is far more than its
    // deepest).
    s.clothing = s.sig_of.iter().filter(|(_, k)| matches!(*k, b"ARMO" | b"ARMA")).map(|(f, _)| *f).collect();
    for _ in 0..8 {
        let more: Vec<u32> = s
            .list_items
            .iter()
            .filter(|(f, items)| !s.clothing.contains(*f) && items.iter().any(|i| s.clothing.contains(i)))
            .map(|(f, _)| *f)
            .collect();
        if more.is_empty() {
            break;
        }
        s.clothing.extend(more);
    }
    s.parts = parts_of(&s.taken_by_recipes, &s.sig_of, &s.list_items);
    s
}

#[allow(clippy::too_many_arguments)]
fn walk_scan(pl: &Plugin, mut off: usize, end: usize, (world, cell): (Option<u32>, Option<u32>), nv_count: u32, fo3: &[bool], s: &mut Scan, nv_interiors: &mut HashSet<u32>, kept_by_others: &mut HashSet<u32>) {
    let d = &pl.data;
    let is_fo3 = fo3[pl.index as usize];
    // A form Fallout 3 (or an add-on of it) made, whichever plugin has it here.
    let of_fo3 = |f: u32| fo3.get((f >> 24) as usize).copied().unwrap_or(false);
    while off + 24 <= end {
        let sig = [d[off], d[off + 1], d[off + 2], d[off + 3]];
        let size = u32_at(d, off + 4) as usize;
        if &sig == b"GRUP" {
            let size = size.max(24);
            let kind = u32_at(d, off + 12);
            // A cell's children (6), persistent (8), temporary (9), visible when distant (10).
            let inner = if matches!(kind, 6 | 8 | 9 | 10) { Some(pl.glob(u32_at(d, off + 8))) } else { cell };
            let world = if kind == 1 { Some(pl.glob(u32_at(d, off + 8))) } else { world };
            walk_scan(pl, off + 24, (off + size).min(end), (world, inner), nv_count, fo3, s, nv_interiors, kept_by_others);
            off += size;
            continue;
        }
        let flags = u32_at(d, off + 8);
        let fid = pl.glob(u32_at(d, off + 12));
        let nv = (fid >> 24) < nv_count;
        let plain = flags & COMPRESSED == 0;
        s.sig_of.entry(fid).or_insert(sig);
        if PLACED.iter().any(|p| **p == sig) {
            if let Some(at) = world.or(cell).filter(|w| (w >> 24) < nv_count) {
                s.placed_in.insert(fid, at);
                if is_fo3 && of_fo3(fid) && world.is_some() {
                    *s.fo3_in_world.entry(at).or_default() += 1;
                }
            }
        }
        // (The last plugin's version of it is the one played.)
        if plain && of_fo3(fid) && matches!(&sig, b"SCPT" | b"INFO" | b"QUST" | b"PACK" | b"TERM") {
            s.names.insert(fid, fields(d, off, size).iter().filter(|(f, v)| f == b"SCRO" && v.len() >= 4).map(|(_, v)| pl.glob(u32_at(v, 0))).collect());
        }
        if plain && (ITEMS.iter().any(|i| **i == sig) || LISTS.iter().any(|l| **l == sig)) {
            if let Some((_, v)) = fields(d, off, size).into_iter().find(|(f, _)| f == b"EDID") {
                let name = String::from_utf8_lossy(v.split(|&b| b == 0).next().unwrap_or(&[])).to_ascii_lowercase();
                if is_fo3 {
                    s.fo3_edids.insert(name.clone());
                }
                s.edid.entry(fid).or_insert(name);
            }
        }
        if &sig == b"WRLD" && nv {
            s.nv_worlds.insert(fid);
        } else if &sig == b"CELL" && nv && plain {
            // Interior: DATA's first bit.
            let interior = fields(d, off, size).iter().any(|(f, v)| f == b"DATA" && v.first().is_some_and(|b| b & 1 != 0));
            if interior {
                nv_interiors.insert(fid);
            }
        } else if PLACED.iter().any(|p| **p == sig) && !nv {
            // A Fallout 3 or TTW plugin's own reference in a cell: the cell stays.
            if let Some(c) = cell {
                kept_by_others.insert(c);
            }
        } else if is_fo3 && plain && LISTS.iter().any(|l| **l == sig) {
            s.fo3_lists.insert(fid, entries(pl, off, size, &sig));
        }
        if plain && &sig == b"RCPE" {
            s.taken_by_recipes.extend(fields(d, off, size).iter().filter(|(f, v)| f == b"RCIL" && v.len() >= 4).map(|(_, v)| pl.glob(u32_at(v, 0))));
        }
        // Whatever plugin it comes from: a leveled list's own entries, so a list that leads
        // to clothing can be told from one that does not.
        if plain && sig.starts_with(b"LVL") {
            s.list_items.insert(fid, entries(pl, off, size, &sig).iter().map(|e| e.item).collect());
        }
        off += 24 + size;
    }
}

/// What Fallout 3's own scripts name that was left out: (the script, line or stage's quest,
/// the reference, the world or interior it stood in).
fn left_dangling(s: &Scan) -> Vec<(u32, u32, u32)> {
    let mut out: Vec<(u32, u32, u32)> = s
        .names
        .iter()
        .flat_map(|(by, refs)| refs.iter().map(move |r| (*by, *r)))
        .filter_map(|(by, r)| s.placed_in.get(&r).filter(|at| s.nv_worlds.contains(at) || s.drop_cells.contains(at)).map(|at| (by, r, *at)))
        .collect();
    out.sort();
    out.dedup();
    out
}

#[derive(Default)]
struct Counts {
    worlds: usize,
    cells: usize,
    records_out: usize,
    lists_changed: usize,
    entries_out: usize,
    compressed_skipped: usize,
    gone: HashMap<u32, usize>,
    /// New Vegas quests no longer started with the game, by editor name.
    quests_off: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn copy(pl: &Plugin, mut off: usize, end: usize, out: &mut Vec<u8>, s: &Scan, nv_count: u32, is_fo3: bool, c: &mut Counts) {
    let d = &pl.data;
    let is_nv = |f: u32| (f >> 24) < nv_count;
    while off + 24 <= end {
        let sig = [d[off], d[off + 1], d[off + 2], d[off + 3]];
        let size = u32_at(d, off + 4) as usize;
        if &sig == b"GRUP" {
            let size = size.max(24);
            let kind = u32_at(d, off + 12);
            let label = pl.glob(u32_at(d, off + 8));
            // A New Vegas world's children, or a dropped interior's.
            let gone = (kind == 1 && s.nv_worlds.contains(&label)) || (matches!(kind, 6 | 8 | 9 | 10) && s.drop_cells.contains(&label));
            if gone {
                let mut n = 0usize;
                crate::logic::records(d, off + 24, (off + size).min(end), &mut |_, _, _, _, _| n += 1);
                c.records_out += n;
                off += size;
                continue;
            }
            let start = out.len();
            out.extend_from_slice(&d[off..off + 24]);
            copy(pl, off + 24, (off + size).min(end), out, s, nv_count, is_fo3, c);
            if out.len() - start == 24 && kind != 0 {
                out.truncate(start);
            } else {
                let n = (out.len() - start) as u32;
                out[start + 4..start + 8].copy_from_slice(&n.to_le_bytes());
            }
            off += size;
            continue;
        }
        let flags = u32_at(d, off + 8);
        let fid = pl.glob(u32_at(d, off + 12));
        let n = (24 + size).min(end - off);
        if &sig == b"WRLD" && s.nv_worlds.contains(&fid) && fid != MAIN_WORLD {
            c.worlds += 1;
            c.records_out += 1;
        } else if &sig == b"CELL" && s.drop_cells.contains(&fid) {
            c.cells += 1;
            c.records_out += 1;
        } else if !is_fo3 && LISTS.iter().any(|l| **l == sig) && s.fo3_lists.contains_key(&fid) {
            // A Fallout 3 list or inventory as a later plugin (TTW) has it.
            if flags & COMPRESSED != 0 {
                c.compressed_skipped += 1;
                out.extend_from_slice(&d[off..off + n]);
            } else {
                // Two classes: who (NPCs, creatures, their lists) and what (every item and
                // item list): TTW swaps a Fallout 3 sub-list for a New Vegas weapon and back.
                let kind = |f: u32| match s.sig_of.get(&f) {
                    Some(k) if matches!(k, b"NPC_" | b"CREA" | b"LVLN" | b"LVLC") => *b"WHO ",
                    _ => *b"WHAT",
                };
                let shared = |f: u32| s.edid.get(&f).is_some_and(|n| s.fo3_edids.contains(n));
                // What a person is wearing is never taken off them, whichever game the
                // record comes from: TTW dresses some of Fallout 3's own people in New
                // Vegas clothing with no Fallout 3 twin to stand in for it, and stripping
                // it left them naked (Grandma Sparkle, Roy Phillips and others, 2026-12-18).
                // The point of this filter is to keep New Vegas guns out of Fallout 3's
                // loot, not to undress its characters. `clothing` holds the lists as well
                // as the armour: Fallout 3 dresses most of its people from a leveled list
                // (`slaverclothing`, `vendorarmorcommon`), so armour alone missed them.
                // Out of a person's own inventory only what is certainly not clothing comes:
                // a kind we know to be a weapon, ammunition, aid or another plain item, and
                // a leveled list whose entries we have read and that leads to no armour.
                // Anything else stays on them, a list whose contents were never read (a
                // compressed one) included: being dressed in something of the Mojave's is a
                // small wrong, standing there naked is a large one, and proving a thing was
                // clothing kept failing on exactly the people who ended up bare (Grandma
                // Sparkle, Roy Phillips, 2026-12-18).
                let bare = |f: u32| match s.sig_of.get(&f) {
                    Some(k) if matches!(k, b"WEAP" | b"AMMO" | b"ALCH" | b"MISC" | b"BOOK" | b"KEYM" | b"NOTE" | b"IMOD" | b"CHIP" | b"CCRD" | b"LIGH") => true,
                    Some(k) if k.starts_with(b"LVL") => s.list_items.contains_key(&f) && !s.clothing.contains(&f),
                    _ => false,
                };
                // Clothing is never taken off anything, a leveled list included: Tale of
                // Two Wastelands points Fallout 3's own outfits at New Vegas's records, so
                // `OutfitWasteland01..03` (FalloutNV.esm) are what a Capital Wasteland
                // settler wears. Taken out of the apparel list they draw from, they stood
                // there in a hat and nothing else [measured: Grandma Sparkle dressed from
                // the untouched data, bare from the filtered, 2026-12-18].
                // (And the parts recipes take stay too.)
                let worn = |f: u32| s.parts.contains(&f) || s.clothing.contains(&f) || (matches!(&sig, b"NPC_" | b"CREA") && !bare(f));
                filter_list(pl, off, size, &sig, &s.fo3_lists[&fid], &is_nv, &kind, &shared, &worn, out, c);
            }
        } else if &sig == b"QUST" && is_nv(fid) && pl.index < nv_count && flags & COMPRESSED == 0 {
            // A New Vegas quest as a New Vegas plugin has it (TTW's own change of one comes
            // later in the load order and is what the game plays).
            let start = out.len();
            out.extend_from_slice(&d[off..off + n]);
            if let Some((at, name)) = nv_quest_start_flag(d, off, size) {
                if at < off + n {
                    out[start + (at - off)] &= !1;
                    c.quests_off.push(name);
                }
            }
        } else {
            out.extend_from_slice(&d[off..off + n]);
        }
        off += 24 + size;
    }
}

/// Writes the record at `off` with the New Vegas gear added beside Fallout 3's own left out
/// (an entry's COED goes with it).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn filter_list(pl: &Plugin, off: usize, size: usize, sig: &[u8; 4], fo3: &[Entry], is_nv: &dyn Fn(u32) -> bool, kind: &dyn Fn(u32) -> [u8; 4], shared: &dyn Fn(u32) -> bool, worn: &dyn Fn(u32) -> bool, out: &mut Vec<u8>, c: &mut Counts) {
    let d = &pl.data;
    let now = entries(pl, off, size, sig);
    let keep = keep_entries(&now, fo3, is_nv, kind, shared, worn);
    if keep.iter().all(|k| *k) || fields(d, off, size).iter().any(|(f, _)| f == b"XXXX") {
        out.extend_from_slice(&d[off..off + 24 + size]);
        return;
    }
    let mut body: Vec<u8> = Vec::with_capacity(size);
    let mut k = 0usize;
    let mut dropping = false;
    for (f, v) in fields(d, off, size) {
        let entry = (&f == b"LVLO" && v.len() >= 10 && sig.starts_with(b"LVL")) || (&f == b"CNTO" && v.len() >= 8 && !sig.starts_with(b"LVL"));
        if entry {
            dropping = !keep.get(k).copied().unwrap_or(true);
            if dropping {
                *c.gone.entry(now[k].item).or_default() += 1;
                c.entries_out += 1;
            }
            k += 1;
            if dropping {
                continue;
            }
        } else if &f == b"COED" {
            if dropping {
                continue;
            }
        } else {
            dropping = false;
        }
        body.extend_from_slice(&f);
        body.extend_from_slice(&(v.len() as u16).to_le_bytes());
        body.extend_from_slice(v);
    }
    c.lists_changed += 1;
    out.extend_from_slice(&d[off..off + 4]);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&d[off + 8..off + 24]);
    out.extend_from_slice(&body);
}

/// Makes the F3 data folder `dir` from the Data folder `data`: the filtered copies of
/// `plugins` (the first `nv_count` New Vegas's own), every other file linked (a hard link,
/// on the same drive) and every folder joined (a junction). Done once for a load order
/// (`key`, the cook's manifest): a second run finds it ready. Lines to report.
pub fn prepare(data: &Path, dir: &Path, plugins: &[&str], nv_count: usize, key: &str) -> Result<Vec<String>, String> {
    let ready = dir.join(".ready");
    let key = format!("{FILTER_VERSION}\n{key}");
    if std::fs::read_to_string(&ready).is_ok_and(|k| k == key) {
        return Ok(vec![format!("Fallout 3 only: the filtered data in {} is ready from before", dir.display())]);
    }
    let _ = remove_dir_links(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut lines = write(data, dir, plugins, nv_count)?;
    // The rest of the Data folder: its archives and loose folders, as they are.
    let lower: HashSet<String> = plugins.iter().map(|p| p.to_ascii_lowercase()).collect();
    let (mut files, mut folders) = (0usize, 0usize);
    for e in std::fs::read_dir(data).map_err(|e| format!("{}: {e}", data.display()))?.flatten() {
        let name = e.file_name();
        if lower.contains(&name.to_string_lossy().to_ascii_lowercase()) {
            continue;
        }
        let (src, dst) = (e.path(), dir.join(&name));
        if src.is_dir() {
            junction(&src, &dst)?;
            folders += 1;
        } else {
            std::fs::hard_link(&src, &dst).map_err(|err| {
                format!(
                    "{} could not be linked into {} ({err}): the cooker's folder must be on the same drive as the game's Data folder for --f3-only",
                    src.display(),
                    dir.display()
                )
            })?;
            files += 1;
        }
    }
    lines.push(format!("the Data folder's {files} other files linked and {folders} folders joined beside them"));
    std::fs::write(&ready, &key).map_err(|e| format!("{}: {e}", ready.display()))?;
    Ok(lines)
}

/// Removes the F3 data folder without following its junctions into the game's own folders.
fn remove_dir_links(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        let link = std::fs::symlink_metadata(&p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
        if p.is_dir() {
            // A junction: removed as a link (remove_dir does not go into it).
            if std::fs::remove_dir(&p).is_err() && !link {
                std::fs::remove_dir_all(&p)?;
            }
        } else {
            std::fs::remove_file(&p)?;
        }
    }
    std::fs::remove_dir(dir)
}

#[cfg(windows)]
fn junction(src: &Path, dst: &Path) -> Result<(), String> {
    let ok = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(dst)
        .arg(src)
        .stdout(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err(format!("the folder {} could not be joined into {}", src.display(), dst.display()))
    }
}

#[cfg(not(windows))]
fn junction(src: &Path, dst: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(src, dst).map_err(|e| format!("{}: {e}", dst.display()))
}

/// Writes the filtered copies of `plugins` (in `data`) into `out`; lines to report.
pub fn write(data: &Path, out: &Path, plugins: &[&str], nv_count: usize) -> Result<Vec<String>, String> {
    let lower: Vec<String> = plugins.iter().map(|p| p.to_ascii_lowercase()).collect();
    let mut all = Vec::new();
    for (i, name) in plugins.iter().enumerate() {
        let bytes = std::fs::read(data.join(name)).map_err(|e| format!("{name}: {e}"))?;
        if bytes.len() < 24 {
            return Err(format!("{name}: not a plugin"));
        }
        let header = u32_at(&bytes, 4) as usize;
        let map = fields(&bytes, 0, header)
            .iter()
            .filter(|(s, _)| s == b"MAST")
            .map(|(_, v)| {
                let m = String::from_utf8_lossy(v.split(|&b| b == 0).next().unwrap_or(&[])).to_ascii_lowercase();
                lower.iter().position(|x| *x == m).map(|k| k as u32).ok_or_else(|| format!("{name}: its master {m} is not in the load order"))
            })
            .collect::<Result<Vec<u32>, String>>()?;
        all.push(Plugin { name: name.to_string(), data: bytes, index: i as u32, map });
    }
    let fo3: Vec<bool> = lower.iter().map(|n| FO3_PLUGINS.contains(&n.as_str())).collect();
    if !fo3.iter().any(|f| *f) {
        return Err("--f3-only needs Fallout3.esm in the load order (the TTW profile's --mods)".into());
    }
    let nv_count = nv_count as u32;
    let s = scan(&all, nv_count, &fo3);
    let mut c = Counts::default();
    let mut lines = vec![format!(
        "Fallout 3 only: {} New Vegas worldspaces and {} of its interiors left out; {} Fallout 3 lists and inventories set against TTW's",
        s.nv_worlds.len(),
        s.drop_cells.len(),
        s.fo3_lists.len()
    )];
    for pl in &all {
        let before = (c.records_out, c.entries_out);
        let mut buf: Vec<u8> = Vec::with_capacity(pl.data.len());
        copy(pl, 0, pl.data.len(), &mut buf, &s, nv_count, fo3[pl.index as usize], &mut c);
        std::fs::write(out.join(&pl.name), &buf).map_err(|e| format!("{}: {e}", pl.name))?;
        lines.push(format!(
            "{}: {:.1} -> {:.1} MiB; {} records of the Mojave left out, {} New Vegas items taken off lists",
            pl.name,
            pl.data.len() as f64 / 1048576.0,
            buf.len() as f64 / 1048576.0,
            c.records_out - before.0,
            c.entries_out - before.1
        ));
    }
    lines.push(format!(
        "in all: {} worldspaces, {} interiors, {} records; {} lists and inventories changed, {} entries taken off; {} compressed ones left as they were",
        c.worlds, c.cells, c.records_out, c.lists_changed, c.entries_out, c.compressed_skipped
    ));
    if !s.kept_worlds.is_empty() {
        let l: Vec<String> = s.kept_worlds.iter().map(|(w, n)| format!("{w:08X} ({n} of Fallout 3's own things in it)")).collect();
        lines.push(format!("worldspaces with a New Vegas number kept, for Fallout 3 uses them: {}", l.join(", ")));
    }
    let lost = left_dangling(&s);
    lines.push(format!("{} of Fallout 3's own scripts, lines and stages name {} placed things that were left out", lost.iter().map(|l| l.0).collect::<HashSet<_>>().len(), lost.iter().map(|l| l.1).collect::<HashSet<_>>().len()));
    for chunk in lost.chunks(8).take(60) {
        lines.push(format!("  left out: {}", chunk.iter().map(|(by, r, at)| format!("{by:08X} names {r:08X} in {at:08X}")).collect::<Vec<_>>().join("; ")));
    }
    c.quests_off.sort();
    c.quests_off.dedup();
    lines.push(format!("{} New Vegas quests no longer start with the game: {}", c.quests_off.len(), c.quests_off.join(", ")));
    // What went most, by name, for the owner to look over.
    let mut gone: Vec<(u32, usize)> = c.gone.into_iter().collect();
    gone.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let names: Vec<String> = gone.iter().take(40).map(|(f, n)| format!("{} x{n}", s.edid.get(f).cloned().unwrap_or_else(|| format!("{f:08X}")))).collect();
    if !names.is_empty() {
        lines.push(format!("New Vegas items taken off most: {}", names.join(", ")));
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stand_ins_stay_and_additions_go() {
        let nv = |f: u32| (f >> 24) == 0;
        let kind = |_: u32| *b"WEAP";
        // Fallout 3's list: its 10mm pistol (01) at level 1, a baseball bat (01) at level 2.
        let fo3 = [Entry { item: 0x0100_0010, level: 1 }, Entry { item: 0x0100_0020, level: 2 }];
        // TTW's: New Vegas's 10mm in the pistol's place, the bat as it was, a varmint rifle added.
        let now = [Entry { item: 0x0000_0010, level: 1 }, Entry { item: 0x0100_0020, level: 2 }, Entry { item: 0x0000_0099, level: 1 }];
        let shared = |_: u32| false;
        // Nothing here is worn (a leveled list of weapons).
        let bare = |_: u32| false;
        assert_eq!(keep_entries(&now, &fo3, &nv, &kind, &shared, &bare), vec![true, true, false]);
        // A TTW item of its own (not New Vegas's) added: stays.
        let now = [Entry { item: 0x0200_0001, level: 5 }];
        assert_eq!(keep_entries(&now, &fo3, &nv, &kind, &shared, &bare), vec![true]);
        // New Vegas's flamer under Fallout 3's name, its level changed: stays.
        let now = [Entry { item: 0x0000_0030, level: 1 }];
        let fo3 = [Entry { item: 0x0100_0030, level: 6 }];
        assert_eq!(keep_entries(&now, &fo3, &nv, &kind, &|f| f == 0x0000_0030, &bare), vec![true]);
    }

    /// Cases, tubing and a plant stay for the recipes that take them, with the list of cases;
    /// the ammunition, the gun and the list they are in with a case do not, nor the caps.
    #[test]
    fn what_recipes_take_stays() {
        let (case, tube, plant, ammo, gun, ashtray) = (0x51, 0x52, 0x53, 0x54, 0x55, 0x56);
        let sig_of: HashMap<u32, [u8; 4]> = [(case, *b"MISC"), (tube, *b"MISC"), (plant, *b"ALCH"), (ammo, *b"AMMO"), (gun, *b"WEAP"), (ashtray, *b"MISC"), (CAPS, *b"MISC"), (0x61, *b"LVLI"), (0x62, *b"LVLI"), (0x63, *b"LVLI"), (0x64, *b"LVLI"), (0x65, *b"LVLI")].into();
        let lists: HashMap<u32, Vec<u32>> = [(0x61, vec![case]), (0x62, vec![ammo, case]), (0x63, vec![ashtray, 0x61]), (0x64, vec![ashtray]), (0x65, vec![])].into();
        let taken = [case, tube, plant, ammo, gun, CAPS].into();
        let mut parts: Vec<u32> = parts_of(&taken, &sig_of, &lists).into_iter().collect();
        parts.sort();
        assert_eq!(parts, vec![case, tube, plant, 0x61, 0x63]);
    }

    #[test]
    fn clothes_stay_on_a_person() {
        let nv = |f: u32| (f >> 24) == 0;
        let kind = |_: u32| *b"WHAT";
        let shared = |_: u32| false;
        // TTW dresses a Fallout 3 character in a New Vegas outfit Fallout 3 never had, and
        // gives them a New Vegas gun as well. Only the gun comes off.
        let fo3: [Entry; 0] = [];
        let now = [Entry { item: 0x0000_00C1, level: 0 }, Entry { item: 0x0000_00D2, level: 0 }];
        let worn = |f: u32| f == 0x0000_00C1;
        assert_eq!(keep_entries(&now, &fo3, &nv, &kind, &shared, &worn), vec![true, false]);
    }

    fn quest(name: &str, script: u32, flags: u8) -> Vec<u8> {
        let mut body = Vec::new();
        let mut field = |sig: &[u8; 4], v: &[u8]| {
            body.extend_from_slice(sig);
            body.extend_from_slice(&(v.len() as u16).to_le_bytes());
            body.extend_from_slice(v);
        };
        field(b"EDID", format!("{name}\0").as_bytes());
        field(b"SCRI", &script.to_le_bytes());
        field(b"DATA", &[flags, 0]);
        let mut rec = b"QUST".to_vec();
        rec.extend_from_slice(&(body.len() as u32).to_le_bytes());
        rec.extend_from_slice(&[0; 16]);
        rec.extend_from_slice(&body);
        rec
    }

    #[test]
    fn nv_quests_with_scripts_stop_starting() {
        let r = quest("VMS01", 0x1234, 0x11);
        let (at, name) = nv_quest_start_flag(&r, 0, r.len() - 24).expect("a scripted start quest");
        assert_eq!((r[at], name.as_str()), (0x11, "vms01"));
        // Kept: no script, not started with the game, a system of both games.
        assert!(nv_quest_start_flag(&quest("VDialogueX", 0, 0x11), 0, quest("VDialogueX", 0, 0x11).len() - 24).is_none());
        assert!(nv_quest_start_flag(&quest("VMS02", 0x1234, 0x10), 0, quest("VMS02", 0x1234, 0x10).len() - 24).is_none());
        assert!(nv_quest_start_flag(&quest("HardcoreQuest", 0x1234, 0x11), 0, quest("HardcoreQuest", 0x1234, 0x11).len() - 24).is_none());
    }

    fn rec(sig: &[u8; 4], fid: u32, fields: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (f, v) in fields {
            body.extend_from_slice(*f);
            body.extend_from_slice(&(v.len() as u16).to_le_bytes());
            body.extend_from_slice(v);
        }
        let mut r = sig.to_vec();
        r.extend_from_slice(&(body.len() as u32).to_le_bytes());
        r.extend_from_slice(&0u32.to_le_bytes());
        r.extend_from_slice(&fid.to_le_bytes());
        r.extend_from_slice(&[0; 8]);
        r.extend(body);
        r
    }

    fn group(label: u32, kind: u32, inner: &[Vec<u8>]) -> Vec<u8> {
        let body = inner.concat();
        let mut g = b"GRUP".to_vec();
        g.extend_from_slice(&(24 + body.len() as u32).to_le_bytes());
        g.extend_from_slice(&label.to_le_bytes());
        g.extend_from_slice(&kind.to_le_bytes());
        g.extend_from_slice(&[0; 8]);
        g.extend(body);
        g
    }

    /// New Vegas's file still has Fallout 3's encounter world: it stays, with New Vegas's
    /// markers and Fallout 3's people in it, and the Mojave and the Strip go.
    #[test]
    fn fallout_3s_encounter_world_stays_though_it_has_a_new_vegas_number() {
        const MEET: u32 = 0x0003_1E12;
        const STRIP: u32 = 0x0013_B308;
        let dir = std::env::temp_dir().join(format!("nvv-f3only-{}", std::process::id()));
        let (data, out) = (dir.join("data"), dir.join("out"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let world = |w: u32, cell: u32, refs: &[Vec<u8>]| {
            vec![rec(b"WRLD", w, &[(b"EDID", b"w\0".to_vec())]), group(w, 1, &[rec(b"CELL", cell, &[(b"DATA", vec![0])]), group(cell, 6, &[group(cell, 8, refs)])])]
        };
        let r = |fid: u32| rec(b"REFR", fid, &[(b"NAME", 0x3Bu32.to_le_bytes().to_vec())]);
        let mast = |m: &str| (b"MAST", format!("{m}\0").into_bytes());
        let nv = [
            rec(b"TES4", 0, &[]),
            group(u32::from_le_bytes(*b"WRLD"), 0, &[world(MAIN_WORLD, 0x100, &[r(0x101)]), world(MEET, 0x200, &[r(0x0004_58C0)]), world(STRIP, 0x300, &[r(0x301)])].concat()),
        ]
        .concat();
        // Fallout 3 (index 1): its own man in the meeting world, and a script naming a
        // marker there and one on the Strip.
        let man = rec(b"ACHR", 0x0104_58C3, &[(b"NAME", 7u32.to_le_bytes().to_vec())]);
        let script = rec(b"SCPT", 0x0103_DBB1, &[(b"SCRO", 0x0004_58C0u32.to_le_bytes().to_vec()), (b"SCRO", 0x301u32.to_le_bytes().to_vec())]);
        let f3 = [
            rec(b"TES4", 0, &[mast("FalloutNV.esm")]),
            group(u32::from_le_bytes(*b"SCPT"), 0, &[script]),
            group(u32::from_le_bytes(*b"WRLD"), 0, &world(MEET, 0x200, &[man])),
        ]
        .concat();
        std::fs::write(data.join("FalloutNV.esm"), &nv).unwrap();
        std::fs::write(data.join("Fallout3.esm"), &f3).unwrap();
        let lines = write(&data, &out, &["FalloutNV.esm", "Fallout3.esm"], 1).unwrap();
        let ids = |name: &str| {
            let d = std::fs::read(out.join(name)).unwrap();
            let mut v = Vec::new();
            crate::logic::records(&d, 0, d.len(), &mut |_, sig, _, fid, _| v.push((sig, fid)));
            v
        };
        let (a, b) = (ids("FalloutNV.esm"), ids("Fallout3.esm"));
        assert!(a.contains(&(*b"WRLD", MEET)) && a.contains(&(*b"CELL", 0x200)) && a.contains(&(*b"REFR", 0x0004_58C0)), "{a:?}");
        assert!(b.contains(&(*b"ACHR", 0x0104_58C3)), "{b:?}");
        assert!(!a.iter().any(|x| matches!(x.1, 0x101 | 0x301 | STRIP)), "the Mojave and the Strip are gone: {a:?}");
        // The groups' sizes add up: the last byte is the last record's.
        assert!(lines.iter().any(|l| l.contains("00031E12 (1 of Fallout 3's own")), "{lines:#?}");
        // What it still misses is told: the Strip's marker, not the encounter's.
        assert!(lines.iter().any(|l| l.contains("0103DBB1 names 00000301 in 0013B308")), "{lines:#?}");
        assert!(!lines.iter().any(|l| l.contains("names 000458C0")));
        std::fs::remove_dir_all(dir).ok();
    }
}
