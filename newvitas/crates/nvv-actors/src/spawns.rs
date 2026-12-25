//! `--spawns`: what scripts create while the game runs (`PlaceAtMe`, `PlaceAtReticle`,
//! `MoveTo`-less clones): NVForever's world gets a reference made at run time
//! (`fnv_sim::World::created`), which has no cooked placement, so New Vitas cannot draw it
//! unless its base's model is cooked. This scans every script of the load order for the
//! bases they name and reports them by record type (the first step: what is there to cook).

use fnv_esm::LoadOrder;
use fnv_sim::FormStore;
use std::collections::{BTreeMap, HashMap};

/// The place the templates are cooked in: no cell is numbered so, so nobody is ever in it.
pub const TEMPLATE_CELL: u32 = 0xFFFF_FFF0;

/// The actor bases among them (`NPC_` people, `CREA` creatures), with the placed kind
/// (`ACHR`, `ACRE`) the cook treats them as: those named, and those of the lists named (a
/// leveled list `LVLC` or `LVLN`, a form list): the wasteland's encounters are placed by such
/// lists (`EncWastelandMoleRat`), and the game's pick of one was never drawn (device log
/// 2026-12-24: a mole rat, a dog and a brahmin among eight).
pub fn actor_bases(lo: &LoadOrder, forms: &FormStore, found: &BTreeMap<u32, Spawn>) -> HashMap<u32, [u8; 4]> {
    let mut out = HashMap::new();
    let mut seen: std::collections::HashSet<u32> = Default::default();
    let mut next: Vec<u32> = found.keys().copied().collect();
    while let Some(b) = next.pop() {
        if !seen.insert(b) {
            continue;
        }
        match forms.sig(fnv_sim::FormId(b)) {
            Some(s) if &s == b"NPC_" => {
                out.insert(b, *b"ACHR");
            }
            Some(s) if &s == b"CREA" => {
                out.insert(b, *b"ACRE");
            }
            Some(s) if &s == b"LVLC" || &s == b"LVLN" || &s == b"FLST" => next.extend(entries(lo, b)),
            _ => {}
        }
    }
    out
}

/// The creatures the placed ones may turn out as: of each placed base that is a leveled list,
/// or takes its body from one (TPLT with "Use Model/Animation"), every body its lists can
/// give, whatever the level. The game picks one by the player's level when the place is first
/// entered; the roster has the pick of level 1, and so at level 6 a Protectron stood there as
/// a mole rat and shot (owner and device log 2026-12-25; 480 of Fallout 3's 3,900 are another
/// creature at level 6, 1,340 at level 15). New Vitas draws the game's pick from these.
pub fn leveled_creatures(lo: &LoadOrder, placed: impl Iterator<Item = u32>) -> std::collections::BTreeSet<u32> {
    let mut out = std::collections::BTreeSet::new();
    let bases: std::collections::BTreeSet<u32> = placed.collect();
    for b in bases {
        let (mut seen, mut next, mut ends) = (std::collections::HashSet::new(), vec![b], Vec::new());
        let mut lists = 0;
        while let Some(id) = next.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { continue };
            if &rec.header.sig == b"LVLC" {
                lists += 1;
                next.extend(entries(lo, id));
            } else if &rec.header.sig == b"CREA" {
                match rec.subrecords().ok().and_then(|s| body_template(&s)).and_then(|t| fnv_world::fields::global(lo, pi, t)) {
                    Some(t) => next.push(t),
                    None => ends.push(id),
                }
            }
        }
        if lists > 0 {
            out.extend(ends);
        }
    }
    out
}

/// The template (TPLT) a creature takes its body from: ACBS's template flags (bytes 22-23)
/// with 0x0040, "Use Model/Animation" [documented: xEdit's ACBS].
fn body_template(subs: &[fnv_esm::Subrecord]) -> Option<u32> {
    let acbs = &subs.iter().find(|s| &s.sig == b"ACBS")?.data;
    let flags = u16::from_le_bytes([*acbs.get(22)?, *acbs.get(23)?]);
    let t = subs.iter().find(|s| &s.sig == b"TPLT")?.data.get(..4)?.try_into().ok().map(u32::from_le_bytes)?;
    (flags & 0x0040 != 0 && t != 0).then_some(t)
}

/// What list `id` holds: a leveled list's LVLO entries (level, the form at 4), a form list's
/// LNAM.
fn entries(lo: &LoadOrder, id: u32) -> Vec<u32> {
    let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { return Vec::new() };
    let Ok(subs) = rec.subrecords() else { return Vec::new() };
    subs.iter()
        .filter_map(|s| {
            let at = match &s.sig {
                b"LVLO" => 4,
                b"LNAM" => 0,
                _ => return None,
            };
            let raw = s.data.get(at..at + 4)?;
            fnv_world::fields::global(lo, pi, u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
        })
        .collect()
}

/// The pile an energy weapon's critical kill leaves of a body, and the goo pile
/// (`DefaultAshPile1`, `DefaultAshPile2`, NVForever ash-piles.md): created by `AttachAshPile`,
/// not named by a script's PlaceAtMe.
pub const ASH_PILES: [u32; 2] = [0x0000_001B, 0x0000_0022];

/// Cooks `actors/props.txt`: the things the game creates that are only seen (the ash and
/// goo piles, a placed mine, a snow globe, a car): `<base> <model> <scale>`, their models in
/// `actors/models`. Effects (an artillery strike's flash, a trap's gas) are particle systems
/// this renderer does not draw and are left out. Returns a summary.
pub fn cook_props(lo: &LoadOrder, forms: &FormStore, found: &BTreeMap<u32, Spawn>, out: &mut crate::Out) -> String {
    let mut bases: Vec<u32> = found.iter().filter(|(_, s)| !s.maybe).map(|(b, _)| *b).chain(ASH_PILES).collect();
    bases.sort();
    bases.dedup();
    let mut text = String::new();
    let (mut n, mut missing) = (0, 0);
    for b in bases {
        let Some(sig) = forms.sig(fnv_sim::FormId(b)) else { continue };
        let pile = ASH_PILES.contains(&b);
        if !(pile || &sig == b"STAT" || &sig == b"MSTT" || &sig == b"PROJ" || &sig == b"WEAP") {
            continue;
        }
        let Some(modl) = crate::loose::model_path(lo, b, sig) else { continue };
        match crate::weapon::model_with_bounds(out, &modl, crate::weapon::Glow::None) {
            // A beam as long as the sky (the C-Finder's targeting laser) is no prop.
            Ok((_, min, max)) if (0..3).any(|k| max[k] - min[k] > 3000.0) => missing += 1,
            Ok((model, ..)) => {
                text += &format!("{b:08X} {model} 1\n");
                n += 1;
            }
            Err(_) => missing += 1,
        }
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("props.txt"), &text).expect("props.txt");
    format!("props: {n} things the game creates are cooked as models ({missing} without a usable model)")
}

/// The mines and the charges that wait for a detonator (C-4): their PROJ and the weapons
/// that fire them (what a disarmed mine becomes, what the player lays), so the placed
/// mines of the plugins (PGRE), the ones thrown and the loose item a disarm leaves are all
/// cooked as models.
pub fn mine_bases(forms: &fnv_combat::CombatForms) -> Vec<u32> {
    let projs: std::collections::HashSet<_> = forms.projectiles.iter().filter(|(_, p)| fnv_combat::mine::is_mine(p) || p.has("Detonates")).map(|(&id, _)| id).collect();
    let mut out: Vec<u32> = projs.iter().map(|p| p.0).collect();
    out.extend(forms.weapons.iter().filter(|(_, w)| w.projectile.is_some_and(|p| projs.contains(&p))).map(|(&id, _)| id.0));
    out.sort();
    out
}

/// A base a script creates: how many calls name it and one example script.
#[derive(Clone, Debug, Default)]
pub struct Spawn {
    pub calls: usize,
    pub example: String,
    /// Only among the references of a script that names what it creates by a variable.
    pub maybe: bool,
}

/// The bases named by the `PlaceAtMe` calls (and kin: `PlaceLeveledActorAtMe`) of every script, and how many calls
/// name a base through a variable instead (not known here).
pub fn scan(lo: &LoadOrder, schema: &fnv_esm::Schema, table: &fnv_script::FunctionTable) -> (BTreeMap<u32, Spawn>, usize) {
    use fnv_script::ir::{Arg, Stmt, Token};
    use fnv_script::unit::RefSlot;
    // Fallout 3's encounters are placed by the second (188 calls in TaleOfTwoWastelands.esm):
    // without it their brahmin, dogs and mole rats were created and never drawn (device log
    // 2026-12-24).
    let opcodes: Vec<u16> = ["PlaceAtMe", "PlaceLeveledActorAtMe", "PlaceAtReticle"].iter().filter_map(|n| table.by_name(n)).collect();
    let (units, _) = fnv_script::unit::read_load_order(lo, schema);
    let mut out: BTreeMap<u32, Spawn> = BTreeMap::new();
    let mut unknown = 0;
    for u in &units {
        let d = fnv_script::decode(&u.bytes, table);
        let mut found: Vec<Option<u32>> = Vec::new();
        let mut of = |c: &fnv_script::ir::Call| {
            if !opcodes.contains(&c.opcode) {
                return;
            }
            let base = match c.args.first() {
                Some(Arg::Ref(r)) => match u.slot(*r) {
                    Some(RefSlot::Form(f)) => Some(f),
                    _ => None,
                },
                _ => None,
            };
            found.push(base);
        };
        d.program.walk(&mut |s| match s {
            Stmt::Call { call } => of(call),
            Stmt::Set { expr, .. } => expr.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            Stmt::If { arms, .. } => arms.iter().for_each(|a| a.cond.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) })),
            Stmt::Unmatched { cond: Some(e), .. } => e.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            _ => {}
        });
        // A call that names its base through a variable: any of the actors and lists of them
        // the script names may be in it.
        if found.iter().any(Option::is_none) {
            for k in 1.. {
                match u.slot(fnv_script::ir::RefIndex(k)) {
                    Some(RefSlot::Form(f)) => {
                        out.entry(f).or_insert_with(|| Spawn { calls: 0, example: format!("{:?}, by a variable", u.owner), maybe: true });
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }
        for base in found {
            match base {
                Some(b) => {
                    let e = out.entry(b).or_default();
                    e.maybe = false;
                    e.calls += 1;
                    if e.example.is_empty() {
                        e.example = format!("{:?}", u.owner);
                    }
                }
                None => unknown += 1,
            }
        }
    }
    (out, unknown)
}


/// Every call of the functions called `names` in every script of the load order, with
/// where it is: `<function> on <who> in <script owner>` (who: the script's own reference, a
/// form, a local variable, or the player when it names form 14).
pub fn calls_report(lo: &LoadOrder, schema: &fnv_esm::Schema, table: &fnv_script::FunctionTable, names: &[&str]) -> String {
    use fnv_script::ir::{Stmt, Token};
    use fnv_script::unit::RefSlot;
    let opcodes: Vec<(u16, String)> = names.iter().filter_map(|n| table.by_name(n).map(|o| (o, n.to_string()))).collect();
    let (units, _) = fnv_script::unit::read_load_order(lo, schema);
    let mut text = String::new();
    for u in &units {
        let d = fnv_script::decode(&u.bytes, table);
        let mut found: Vec<(String, Option<fnv_script::ir::RefIndex>)> = Vec::new();
        let mut of = |c: &fnv_script::ir::Call| {
            if let Some((_, n)) = opcodes.iter().find(|(o, _)| *o == c.opcode) {
                found.push((n.clone(), c.on));
            }
        };
        d.program.walk(&mut |s| match s {
            Stmt::Call { call } => of(call),
            Stmt::Set { expr, .. } => expr.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            Stmt::If { arms, .. } => arms.iter().for_each(|a| a.cond.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) })),
            Stmt::Unmatched { cond: Some(e), .. } => e.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            _ => {}
        });
        for (n, on) in found {
            let who = match on.and_then(|r| u.slot(r)) {
                Some(RefSlot::Form(f)) if f == 0x14 => "the player".to_string(),
                Some(RefSlot::Form(f)) => format!("form {f:08X}"),
                Some(RefSlot::Local(v)) => format!("local {v}"),
                Some(RefSlot::Unmapped(f)) => format!("unmapped {f:08X}"),
                None => "its own reference".to_string(),
            };
            text += &format!("{n} on {who} in {:?}
", u.owner);
        }
    }
    text
}

/// The report: the bases by record type, with the editor IDs of the first few.
pub fn report(lo: &LoadOrder, forms: &FormStore, found: &BTreeMap<u32, Spawn>, unknown: usize) -> String {
    let mut by_sig: HashMap<String, Vec<(u32, usize)>> = HashMap::new();
    for (&b, s) in found.iter().filter(|(_, s)| !s.maybe) {
        let sig = forms.sig(fnv_sim::FormId(b)).map(|s| String::from_utf8_lossy(&s).to_string()).unwrap_or_else(|| "?".into());
        by_sig.entry(sig).or_default().push((b, s.calls));
    }
    let mut keys: Vec<_> = by_sig.keys().cloned().collect();
    keys.sort();
    let mut text = format!("{} bases named by constant, {unknown} calls through a variable\n", found.len());
    for k in keys {
        let v = &by_sig[&k];
        let sample: Vec<String> = v.iter().take(6).map(|(b, n)| format!("{b:08X}x{n}")).collect();
        text += &format!("  {k}: {} bases ({} calls): {}\n", v.len(), v.iter().map(|x| x.1).sum::<usize>(), sample.join(" "));
    }
    // Every base that is not an explosion, with its editor ID and an example script.
    for (&b, sp) in found.iter().filter(|(_, s)| !s.maybe) {
        let sig = forms.sig(fnv_sim::FormId(b)).map(|s| String::from_utf8_lossy(&s).to_string()).unwrap_or_else(|| "?".into());
        if sig == "EXPL" {
            continue;
        }
        let edid = fnv_world::fields::winner(lo, b)
            .and_then(|(_, rec)| rec.subrecords().ok())
            .and_then(|subs| subs.iter().find(|x| &x.sig == b"EDID").map(|e| e.data.split(|&c| c == 0).next().unwrap_or(&[]).iter().map(|&c| c as char).collect::<String>()))
            .unwrap_or_default();
        text += &format!("{sig} {b:08X} {edid} x{} {}\n", sp.calls, sp.example);
    }
    text
}
