//! The interiors the game's scripts send the player into (`@scriptcells`): no door leads
//! there, so the interiors step, which follows doors, never cooked them, and the Vita
//! found no file on arrival. Fallout 3 has many: Tranquility Lane's way back, the Vault 112
//! pods, Mothership Zeta's abduction, Raven Rock's cell, the add-ons' arrivals.
//!
//! Every compiled script in the load order (script records, quest stages, dialogue
//! results) is read for `MoveTo` and `MoveToMarkerWithFade` calls; the reference each
//! names (its `SCRO` list) is looked up, and an interior holding it is written to
//! `interiors/script_cells.txt`, one line each: `<cell> moveto_<marker>_in_<plugin>|<where>`
//! (New Vitas 0.6's layout). `nvv-cook --interiors` starts from them besides the doors.
//!
//! The call is read as the game compiles it: the opcode (u16), the parameters' length (u16),
//! their count (u16), then a reference parameter as `r` (0x72) and its 1-based index into
//! the script's `SCRO` list [observed: Fallout3.esm, 61 interiors found, among them the
//! Vault 101 birth's and the add-ons' arrivals, 2026-12-15].

use crate::logic::{fields, u16_at, u32_at, COMPRESSED};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// MoveTo and MoveToMarkerWithFade (NVForever's `command_opcodes.json`: 4254, 4687).
const OPCODES: [u16; 2] = [0x109E, 0x124F];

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

/// One compiled script: its bytes and the references it names (None: a variable).
struct Block<'a> {
    code: &'a [u8],
    refs: Vec<Option<u32>>,
}

#[derive(Default)]
struct Found {
    /// Reference → the cell it is placed in (the last plugin's say).
    cell_of: HashMap<u32, u32>,
    /// Interior cells (the last plugin's say).
    interior: HashSet<u32>,
    /// (marker reference, plugin, where) for every MoveTo found.
    calls: Vec<(u32, String, String)>,
}

pub fn write(data: &Path, out: &Path, plugins: &[&str]) -> Result<Vec<String>, String> {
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
    let mut f = Found::default();
    for pl in &all {
        let header = 24 + u32_at(&pl.data, 4) as usize;
        walk(pl, header, pl.data.len(), None, &mut f);
    }
    let mut cells: BTreeMap<u32, String> = BTreeMap::new();
    for (marker, plugin, at) in &f.calls {
        if let Some(&c) = f.cell_of.get(marker) {
            if f.interior.contains(&c) {
                cells.entry(c).or_insert_with(|| format!("moveto_{marker:08X}_in_{plugin}|{at}"));
            }
        }
    }
    let dir = out.join("interiors");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let text: String = cells.iter().map(|(c, how)| format!("{c:08X} {how}\n")).collect();
    std::fs::write(dir.join("script_cells.txt"), text).map_err(|e| format!("script_cells.txt: {e}"))?;
    Ok(vec![format!("{} interiors the scripts send the player into ({} MoveTo calls read)", cells.len(), f.calls.len())])
}

fn walk(pl: &Plugin, mut off: usize, end: usize, cell: Option<u32>, f: &mut Found) {
    let d = &pl.data;
    while off + 24 <= end {
        let sig = [d[off], d[off + 1], d[off + 2], d[off + 3]];
        let size = u32_at(d, off + 4) as usize;
        if &sig == b"GRUP" {
            let size = size.max(24);
            let kind = u32_at(d, off + 12);
            let inner = if matches!(kind, 6 | 8 | 9 | 10) { Some(pl.glob(u32_at(d, off + 8))) } else { cell };
            walk(pl, off + 24, (off + size).min(end), inner, f);
            off += size;
            continue;
        }
        let flags = u32_at(d, off + 8);
        let fid = pl.glob(u32_at(d, off + 12));
        if flags & COMPRESSED == 0 {
            let fl = fields(d, off, size);
            match &sig {
                b"REFR" | b"ACHR" | b"ACRE" | b"PGRE" | b"PMIS" => {
                    if let Some(c) = cell {
                        f.cell_of.insert(fid, c);
                    }
                }
                b"CELL" => {
                    if let Some((_, v)) = fl.iter().find(|(s, _)| s == b"DATA") {
                        if v.first().is_some_and(|b| b & 1 != 0) {
                            f.interior.insert(fid);
                        } else {
                            f.interior.remove(&fid);
                        }
                    }
                }
                _ => {}
            }
            // The record's compiled scripts, each with the references after it.
            let mut blocks: Vec<Block> = Vec::new();
            let mut stage: Option<i32> = None;
            for (s, v) in &fl {
                match s {
                    b"INDX" => {
                        stage = v.get(..2).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32);
                    }
                    b"SCDA" => blocks.push(Block { code: v, refs: Vec::new() }),
                    b"SCRO" if v.len() >= 4 => {
                        if let Some(b) = blocks.last_mut() {
                            b.refs.push(Some(pl.glob(u32_at(v, 0))));
                        }
                    }
                    b"SCRV" => {
                        if let Some(b) = blocks.last_mut() {
                            b.refs.push(None);
                        }
                    }
                    _ => {}
                }
            }
            for (k, b) in blocks.iter().enumerate() {
                for marker in moveto_targets(b) {
                    let at = match (&sig, stage) {
                        (b"QUST", Some(s)) => format!("QUST_0x{fid:08X}_stage_{s}_entry_{k}"),
                        _ => format!("{}_0x{fid:08X}", String::from_utf8_lossy(&sig)),
                    };
                    f.calls.push((marker, pl.name.clone(), at));
                }
            }
        }
        off += 24 + size;
    }
}

/// The references a compiled script moves something to.
fn moveto_targets(b: &Block) -> Vec<u32> {
    let c = b.code;
    let mut out = Vec::new();
    let mut k = 0;
    while k + 9 <= c.len() {
        let op = u16_at(c, k);
        if OPCODES.contains(&op) && c[k + 6] == 0x72 {
            let idx = u16_at(c, k + 7) as usize;
            if let Some(Some(r)) = idx.checked_sub(1).and_then(|i| b.refs.get(i)) {
                out.push(*r);
            }
        }
        k += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_moveto() {
        // player.MoveTo SCRO#2 (the call's opcode, 4 bytes of parameters, 1 of them, r #2).
        let code = [0x1C, 0x00, 0x01, 0x00, 0x9E, 0x10, 0x05, 0x00, 0x01, 0x00, 0x72, 0x02, 0x00];
        let b = Block { code: &code, refs: vec![Some(0x14), Some(0x0A00_1234)] };
        assert_eq!(moveto_targets(&b), vec![0x0A00_1234]);
        // A variable in its place: nothing.
        let b = Block { code: &code, refs: vec![Some(0x14), None] };
        assert!(moveto_targets(&b).is_empty());
    }
}
