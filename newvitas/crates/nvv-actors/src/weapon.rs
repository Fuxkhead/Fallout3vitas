//! The player's weapon (`--weapon <WEAP Editor ID>`): its model as a one-bone actor model
//! (`actors/models`, every vertex on palette slot 0), its numbers from NVForever's
//! `fnv_combat::data::WeaponStats`, and its sounds, into `weapon/weapon.txt`:
//!
//! - `name <text>`, `model <file>`, `damage <per shot>`, `clip <rounds>`,
//!   `delay <seconds between shots>`, `reload <seconds>`, `range <units>`, `ammo <abbrev>`
//! - `sound <fire|dry|equip|reload1..4> <file,...>` (files under `sound/`, one picked at random)

use crate::{sound_files, Out};
use fnv_esm::LoadOrder;
use fnv_esm::Schema;
use nvv_cooked::actors::{self as fmt, ActorBatch, ModelFile};
use nvv_mesh::Alpha;
use std::collections::HashMap;

fn cstr(d: &[u8]) -> String {
    d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect()
}

/// Editor ID of a record.
fn edid_of(rec: &fnv_esm::Record) -> Option<String> {
    rec.subrecords().ok()?.iter().find(|s| &s.sig == b"EDID").map(|s| cstr(&s.data))
}

/// A weapon's model (`MODL`, relative to `meshes\`) as a one-bone actor model in
/// `actors/models`; its file name.
///
/// A heavy gun's pack and moving parts are models of their own (`crate::heavy`).
pub fn weapon_model(out: &mut Out, modl: &str) -> Result<String, String> {
    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
    if path.contains("\\2handhandle\\") {
        if let Some(name) = out.vfs.read(&path).and_then(|b| out.heavy_gun(&path, &b)) {
            return Ok(name);
        }
    }
    let name = weapon_model_with(out, modl, false)?;
    // The parts its reload and its firing move, beside the whole.
    if let Some(b) = out.vfs.read(&path) {
        out.jointed_gun(&path, &b, &name);
    }
    Ok(name)
}

/// [`weapon_model`]; `additive`: every batch drawn adding its light (alpha 3, a muzzle
/// flash's: its NiAlphaProperty blends one onto the picture).
pub fn weapon_model_with(out: &mut Out, modl: &str, additive: bool) -> Result<String, String> {
    model_glowing(out, modl, if additive { Glow::All } else { Glow::None })
}

/// Which batches of a model are drawn adding their light.
#[derive(Clone, Copy, PartialEq)]
pub enum Glow {
    None,
    All,
    /// The blended ones (a plasma bolt's glow, a missile's flame): the game blends them
    /// onto the picture adding their light [hypothesis: their NiAlphaProperty's source and
    /// destination are both one].
    Blended,
}

/// [`weapon_model_with`] with a choice of glowing batches.
pub fn model_glowing(out: &mut Out, modl: &str, glow: Glow) -> Result<String, String> {
    model_with_bounds(out, modl, glow).map(|m| m.0)
}

/// [`model_glowing`], with the model's bounds (min, max, model units).
pub fn model_with_bounds(out: &mut Out, modl: &str, glow: Glow) -> Result<(String, [f32; 3], [f32; 3]), String> {
    model_drawn(out, modl, glow, false)
}

/// [`model_with_bounds`] of an item as it lies about on its own: one that bends (clothes, a
/// teddy bear) is laid out as its file has it, under a name of its own (the hands' pair of
/// boxing gloves, of the same file, is not that model). Whether it is one of those.
pub fn model_lying(out: &mut Out, modl: &str, alt: Option<&(u32, String)>) -> Result<(String, [f32; 3], [f32; 3], bool), String> {
    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
    let bytes = out.vfs.read(&path).ok_or_else(|| format!("missing {path}"))?;
    let (mut model, soft) = nvv_mesh::extract_lying(&bytes, &out.schema).map_err(|e| e.to_string())?;
    // An armour's own texture on the model it shares: a model of its own.
    if let Some((form, texture)) = alt {
        for p in model.parts.iter_mut().filter(|p| p.texture.is_some()) {
            p.texture = Some(texture.clone());
        }
        let (m, min, max) = write_model(out, &mut model, Glow::None, false, &path, &format!("|lying|{form:08X}"));
        return Ok((m, min, max, soft));
    }
    if !soft {
        return model_with_bounds(out, modl, Glow::None).map(|(m, a, b)| (m, a, b, false));
    }
    let (m, min, max) = write_model(out, &mut model, Glow::None, false, &path, "|lying");
    Ok((m, min, max, true))
}

/// A see-through part that glows takes its material's colour: a laser's muzzle flash is a
/// white glow in its texture and vertices, red only by its material
/// (`laserriflemuzzleflash.nif`: 1, 0.21, 0).
fn glow_colour(p: &mut nvv_mesh::Part) {
    let Some(hue) = p.hue.filter(|h| p.alpha.is_some_and(|a| a.blended()) && h.iter().any(|&x| x < 0.999)) else { return };
    if p.colors.len() != p.positions.len() {
        p.colors = vec![[255; 4]; p.positions.len()];
    }
    for c in &mut p.colors {
        for k in 0..3 {
            c[k] = (c[k] as f32 * hue[k] + 0.5) as u8;
        }
    }
}

/// A beam's core (its part on plain white) laid over the picture in the beam's own colour
/// instead of added to it. Added, the laser rifle's (1, 0.85, 0.42) over anything but the dark
/// ran past full in every channel: a white line, which the game's own tone mapping keeps
/// red and the Vita, without it, does not. The glow round it is still added.
/// [design: three quarters of the way to the glow's colour]
fn beam_colour(parts: &mut [nvv_mesh::Part]) {
    let core = |p: &nvv_mesh::Part| p.alpha == Some(Alpha::Add) && p.texture.as_deref().is_some_and(|t| t.to_ascii_lowercase().ends_with("fxwhite.dds"));
    // The colour of what surrounds the core, by how much each vertex shows; the core's own
    // where there is nothing else.
    let mean = |of: &dyn Fn(&nvv_mesh::Part) -> bool| {
        let mut sum = [0f32; 3];
        for c in parts.iter().filter(|p| p.alpha == Some(Alpha::Add) && of(p)).flat_map(|p| &p.colors) {
            for k in 0..3 {
                sum[k] += c[k] as f32 * c[3] as f32;
            }
        }
        let top = sum[0].max(sum[1]).max(sum[2]);
        (top > 0.0).then(|| sum.map(|x| x / top))
    };
    let Some(hue) = mean(&|p| !core(p)).or_else(|| mean(&|p| core(p))) else { return };
    for p in parts.iter_mut().filter(|p| core(p)) {
        for c in &mut p.colors {
            let lit: [f32; 3] = std::array::from_fn(|k| c[k] as f32 * (0.25 + 0.75 * hue[k]));
            // As bright as it was by how much it covers, at its full colour: a vertex dark
            // in the added core is a clear one here.
            let top = lit[0].max(lit[1]).max(lit[2]);
            let shown = c[0].max(c[1]).max(c[2]) as f32 / 255.0;
            for k in 0..3 {
                c[k] = if top > 0.0 { (lit[k] / top * 255.0 + 0.5) as u8 } else { (hue[k] * 255.0) as u8 };
            }
            c[3] = (c[3] as f32 * shown + 0.5) as u8;
        }
        p.alpha = Some(Alpha::Blend);
    }
}

/// [`model_with_bounds`]; `beam`: a shot's beam ([`beam_colour`]).
fn model_drawn(out: &mut Out, modl: &str, glow: Glow, beam: bool) -> Result<(String, [f32; 3], [f32; 3]), String> {
    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
    let bytes = out.vfs.read(&path).ok_or_else(|| format!("missing {path}"))?;
    let mut model = nvv_mesh::extract(&bytes, &out.schema).map_err(|e| e.to_string())?;
    // A heavy gun in one piece, as it lies in the world, goes by a name of its own: the one in
    // the hands (`crate::heavy`) has the plain one, and either step wrote over the other's.
    let whole = glow == Glow::None && !beam && out.heavy_gun(&path, &bytes).is_some();
    Ok(write_model(out, &mut model, glow, beam, &path, if whole { "|whole" } else { "" }))
}

/// Writes `model`, read from `path`, as a one-bone model; `piece` tells the parts of one file
/// apart. Its file name and bounds.
pub fn write_model(out: &mut Out, model: &mut nvv_mesh::Model, glow: Glow, beam: bool, path: &str, piece: &str) -> (String, [f32; 3], [f32; 3]) {
    let additive = glow == Glow::All;
    for p in &mut model.parts {
        glow_colour(p);
    }
    if beam {
        beam_colour(&mut model.parts);
    }
    eprintln!("weapon model {path}{piece}: {} parts, {} triangles, bounds {:?} .. {:?}", model.parts.len(), model.triangle_count(), model.min, model.max);

    // One bone: palette slot 0 is bone 0, which the game leaves at identity.
    let mut file = ModelFile { palette: vec![0], min: model.min, max: model.max, ..Default::default() };
    let mut tex_index: HashMap<String, u16> = HashMap::new();
    let mut batch_of: HashMap<(u16, u8, u8), usize> = HashMap::new();
    for p in &model.parts {
        let tex = match p.texture.as_deref().and_then(|t| out.texture(t)) {
            Some(name) => *tex_index.entry(name.clone()).or_insert_with(|| {
                file.textures.push(name);
                (file.textures.len() - 1) as u16
            }),
            None => u16::MAX,
        };
        let (alpha, aref) = match p.alpha.unwrap_or(Alpha::Opaque) {
            _ if additive => (3, 0),
            Alpha::Opaque => (0, 0),
            Alpha::Test(t) => (1, t),
            Alpha::Blend if glow == Glow::Blended => (3, 0),
            Alpha::Blend => (2, 0),
            Alpha::Add => (4, 0),
        };
        // No light falls on what glows by itself.
        let alpha = if p.unlit && alpha >= 2 { alpha | 0x10 } else { alpha };
        let key = (tex, alpha, aref);
        let n = p.positions.len();
        let i = match batch_of.get(&key) {
            Some(&i) if file.batches[i].vertices.len() / fmt::VERTEX_BYTES + n <= u16::MAX as usize => i,
            _ => {
                file.batches.push(ActorBatch { texture: tex, alpha, alpha_ref: aref, vertices: Vec::new(), indices: Vec::new() });
                batch_of.insert(key, file.batches.len() - 1);
                file.batches.len() - 1
            }
        };
        let b = &mut file.batches[i];
        let base = (b.vertices.len() / fmt::VERTEX_BYTES) as u16;
        for v in 0..n {
            let nrm = p.normals.get(v).copied().unwrap_or([0.0, 0.0, 1.0]);
            let uv = p.uvs.get(v).copied().unwrap_or([0.0, 0.0]);
            let c = p.colors.get(v).copied().unwrap_or([255; 4]);
            fmt::pack_vertex(&mut b.vertices, p.positions[v], nrm, uv, c, [0; 4], [1.0, 0.0, 0.0, 0.0]);
        }
        b.indices.extend(p.indices.iter().map(|&i| base + i as u16));
    }
    let tag = match glow {
        Glow::None => "",
        Glow::All => "|add",
        Glow::Blended => "|glow",
    };
    let tag = if beam { "|beam" } else { tag };
    let model_name = format!("{}.nvm", crate::short_hash(&format!("weapon|{path}{tag}{piece}")));
    out.write("models", &model_name, &file.to_packed());

    (model_name, model.min, model.max)
}

/// Cooks the weapon `edid`; returns the lines written.
pub fn cook(lo: &LoadOrder, schema: &Schema, out: &mut Out, edid: &str, listing: &[String]) -> Result<String, String> {
    let forms = fnv_combat::CombatForms::build(lo, schema);
    let id = forms.by_edid(edid).ok_or_else(|| format!("no form {edid}"))?;
    let text = cook_weapon(lo, &forms, out, id, listing)?;
    std::fs::create_dir_all(out.dir.join("weapon")).map_err(|e| e.to_string())?;
    std::fs::write(out.dir.join("weapon").join("weapon.txt"), &text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// Indexes all `SOUN` Editor IDs in `lo` (lowercased -> FormID) once for weapon cooking.
pub fn build_soun_index(lo: &LoadOrder) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    for (&g, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"SOUN" {
            continue;
        }
        if let Some(e) = edid_of(r) {
            map.insert(e.to_ascii_lowercase(), g);
        }
    }
    map
}

/// Extracts `sound reload<n>` lines directly from `Sound:` text keys in the cooked reload clip.
pub fn cook_reload_sounds_from_clip(lo: &LoadOrder, out: &mut Out, reload_clip: &str, soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    let mut keys = out.clip_sound_keys(reload_clip);
    if keys.is_empty() {
        return String::new();
    }
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cache = HashMap::new();
    let mut text = String::new();
    let mut idx = 1usize;
    for (_, name) in keys {
        let low = name.to_ascii_lowercase();
        let Some(&g) = soun_edids.get(&low) else { continue };
        if let Some(files) = sound_files(lo, out, g, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("");
            if !files.is_empty() {
                text += &format!("sound reload{idx} {files}\n");
                idx += 1;
                if idx > 4 {
                    break;
                }
            }
        }
    }
    text
}

/// Fallback reload sound lookup using `SOUN` Editor IDs when `.kf` `Sound:` keys were absent.
pub fn cook_reload_sounds_fallback(lo: &LoadOrder, out: &mut Out, edid: &str, soun_edids: &HashMap<String, u32>, listing: &[String]) -> String {
    let stem = edid.to_ascii_lowercase().replace("weapnv", "").replace("weap", "").replace("pistol", "");
    if stem.is_empty() {
        return String::new();
    }
    let mut reload: Vec<(String, u32)> = soun_edids
        .iter()
        .filter(|(l, _)| l.contains("reload") && l.contains(&stem))
        .map(|(l, &g)| (l.clone(), g))
        .collect();
    reload.sort();
    let mut cache = HashMap::new();
    let mut text = String::new();
    for (k, (_, g)) in reload.iter().take(4).enumerate() {
        if let Some(files) = sound_files(lo, out, *g, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("");
            if !files.is_empty() {
                text += &format!("sound reload{} {files}\n", k + 1);
            }
        }
    }
    text
}

/// The `weapon.txt` lines of weapon `id` (its model cooked on the way).
pub fn cook_weapon(lo: &LoadOrder, forms: &fnv_combat::CombatForms, out: &mut Out, id: fnv_sim::FormId, listing: &[String]) -> Result<String, String> {
    let soun_edids = build_soun_index(lo);
    let mut t = cook_weapon_with(lo, forms, out, id, listing, &soun_edids)?;
    if let Some((_, rec)) = fnv_world::fields::winner(lo, id.0) {
        let edid = edid_of(rec).unwrap_or_else(|| format!("{:08X}", id.0));
        t += &cook_reload_sounds_fallback(lo, out, &edid, &soun_edids, listing);
    }
    Ok(t)
}

/// Same as [`cook_weapon`], without fallback reload scanning (callers add clip keys first).
pub fn cook_weapon_with(lo: &LoadOrder, forms: &fnv_combat::CombatForms, out: &mut Out, id: fnv_sim::FormId, listing: &[String], _soun_edids: &HashMap<String, u32>) -> Result<String, String> {
    let w = forms.weapons.get(&id).ok_or_else(|| format!("{:08X} is not a weapon", id.0))?;
    let (pi, rec) = fnv_world::fields::winner(lo, id.0).ok_or("no record")?;
    let edid = edid_of(rec).unwrap_or_else(|| format!("{:08X}", id.0));
    let edid = edid.as_str();
    let subs = rec.subrecords().map_err(|e| e.to_string())?;
    if std::env::var("NVV_DEBUG_WEAPON").is_ok() {
        eprintln!("WEAP {:08X} subrecords: {:?}", id.0, subs.iter().map(|s| String::from_utf8_lossy(&s.sig).to_string()).collect::<Vec<_>>());
        eprintln!("{w:#?}");
    }
    let modl = subs.iter().find(|s| &s.sig == b"MODL").map(|s| cstr(&s.data)).filter(|m| !m.trim().is_empty());
    // Fists, and the unarmed weapons worn on the hands (brass knuckles, gauntlets, gloves:
    // no MODL, the hands' look from their biped list BIPL, a ground model in MOD4) hold
    // nothing: they punch with the fists' clips and their own numbers (17 were left out
    // as "no MODL", 2026-12-03).
    let unarmed = w.anim_type.as_deref().is_some_and(|a| a.starts_with("Hand to Hand"));
    let model_name = match modl.as_deref() {
        Some(m) => Some(weapon_model(out, m)?),
        // A weapon built into a creature or a robot has no model of its own either: it IS part
        // of the body mesh (a Protectron's laser is its eye), which is why `drawable` leaves it
        // out of the hand. Cooking still has to go on for the rest of it, or the shot, the beam
        // and the sounds never arrive and the fight finds the actor no weapon at all: 113 of the
        // 119 stopped here as "no MODL" (2026-12-24).
        None if id.0 == 0x0000_01F4 || unarmed || w.embedded => None,
        None => return Err("no MODL".into()),
    };

    // Seconds between shots: an automatic weapon's fire rate, else the attack shots a second
    // (DNAM), else a stand-in [hypothesis: the game also scales by the attack animation].
    let delay = if w.automatic && w.fire_rate > 0.0 {
        1.0 / w.fire_rate
    } else if w.attack_shots_per_sec > 0.0 {
        1.0 / w.attack_shots_per_sec
    } else {
        0.35
    };
    let ammo = w.ammo.and_then(|a| forms.ammo.get(&a).or_else(|| forms.form_lists.get(&a)?.iter().find_map(|x| forms.ammo.get(x))));
    let abbrev = ammo.and_then(|a| a.abbrev.clone().or(a.short_name.clone())).unwrap_or_default();
    let name = w.name.clone().unwrap_or_else(|| edid.to_string());
    let mut text = format!(
        "name {}\n",
        name.trim()
    );
    if let Some(m) = &model_name {
        text += &format!("model {m}\n");
    }
    // Its look with its mods on (MWD1 to MWD7: the models of mod 1, 2, 1+2, 3, 1+3, 2+3 and
    // all three [documented: xEdit WEAP]; NVForever `Weapon::modded_model`): each cooked as
    // the plain one, with its own sights (a scope moves them).
    if model_name.is_some() {
        for k in 1..=7u8 {
            let sig = [b'M', b'W', b'D', b'0' + k];
            let Some(path) = subs.iter().find(|s| s.sig == sig).map(|s| cstr(&s.data)).filter(|m| !m.trim().is_empty()) else { continue };
            let Ok(m) = weapon_model(out, &path) else { continue };
            text += &format!("model_mod {k} {m}\n");
            let full = format!("meshes\\{}", path.to_ascii_lowercase().replace('/', "\\"));
            if let Some(t) = out.vfs.read(&full).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["##SightingNode", "SightingNode"])) {
                text += &format!("sighting_mod {k} {:.3} {:.3} {:.3}\n", t.translation[0], t.translation[1], t.translation[2]);
            }
        }
    }
    text += &format!(
        "damage {}\nclip {}\ndelay {delay:.3}\nreload {:.2}\nrange {:.0}\nammo {}\n",
        w.base_damage,
        w.clip_size.max(1),
        if w.reload_time > 0.0 { w.reload_time } else { 2.0 },
        if w.max_range > 0.0 { w.max_range } else { 6000.0 },
        abbrev.trim()
    );
    // The ammunition it takes, by FormID (the AMMO, or each of its FLST's): the Vita counts
    // them in NVForever's inventory (phase 5).
    let ids: Vec<String> = match w.ammo {
        Some(a) if forms.ammo.contains_key(&a) => vec![format!("{:08X}", a.0)],
        Some(a) => forms.form_lists.get(&a).map(|l| l.iter().filter(|x| forms.ammo.contains_key(x)).map(|x| format!("{:08X}", x.0)).collect()).unwrap_or_default(),
        None => Vec::new(),
    };
    if !ids.is_empty() {
        text += &format!("ammo_ids {}
", ids.join(","));
    }
    // The zoom down the sights: the weapon's own Sight FOV (WEAP DNAM) [documented: xEdit].
    if w.sight_fov > 0.0 {
        text += &format!("sight_fov {:.1}
", w.sight_fov);
    }
    // True iron sights: where the eye goes down the sights, the model's `##SightingNode`
    // (`SightingNode` on 18 guns) in the model's space; the barrel looks along the model's
    // +X [observed by NVForever: engine/nvforever/src/iron_sights.rs].
    if let Some(modl_str) = modl.as_deref() {
        let path = format!("meshes\\{}", modl_str.to_ascii_lowercase().replace('/', "\\"));
        if let Some(t) = out.vfs.read(&path).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["##SightingNode", "SightingNode"])) {
            text += &format!("sighting {:.3} {:.3} {:.3}\n", t.translation[0], t.translation[1], t.translation[2]);
        }
    }

    // Sounds: XNAM shoot 2D, WMS2/WMS1 silenced mod shoot, TNAM no ammo, NAM9 equip, NAM8 unequip.
    let u32_of = |d: &[u8]| d.get(0..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut cache = HashMap::new();
    let mut add = |kind: &str, soun: Option<u32>, out: &mut Out, text: &mut String| {
        let Some(s) = soun else { return };
        if let Some(files) = sound_files(lo, out, s, &mut cache, listing) {
            let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
            if !files.is_empty() {
                *text += &format!("sound {kind} {files}\n");
            }
        }
    };
    let sub = |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).and_then(|s| u32_of(&s.data)).and_then(|f| fnv_world::fields::global(lo, pi, f));
    // The shot: Shoot 2D, else the first Shoot 3D (a weapon built into a creature or a robot
    // has no 2D: nobody holds it to their own ear), else its Shoot 3D Looping when that SOUN
    // does not in fact loop (the power fists', a ceiling turret's). One that does loop (every
    // flame's, the miniguns') goes round while the shots keep coming: `fire_loop`
    // [documented: xEdit WEAP SNAM, XNAM, NAM7; SOUN SNDD flags: 0x10 loop, 0x200 and up the
    // looping kinds "LPM"; observed: of the 35 weapons in FalloutNV.esm with NAM7, 18 have
    // neither of the others, the fire ants', the geckos' and both flamers among them].
    let around = sub(b"NAM7");
    let shot = sub(b"XNAM").or_else(|| sub(b"SNAM"));
    let loops = around.is_some_and(|s| sound_loops(lo, s));
    // A single shot's own sound is enough (the bloatfly's sting has both).
    if loops && (shot.is_none() || w.automatic) {
        add("fire_loop", around, out, &mut text);
    }
    add("fire", shot.or(around.filter(|_| !loops)), out, &mut text);
    add("fire_silenced", sub(b"WMS2").or_else(|| sub(b"WMS1")), out, &mut text);
    add("dry", sub(b"TNAM"), out, &mut text);
    add("equip", sub(b"NAM9"), out, &mut text);
    add("unequip", sub(b"NAM8"), out, &mut text);
    // Where a built-in weapon's shots leave the body (NNAM "Embedded Weapon Node").
    if let Some(n) = subs.iter().find(|s| &s.sig == b"NNAM").map(|s| cstr(&s.data)).filter(|n| !n.trim().is_empty()) {
        text += &format!("node {}\n", n.trim());
    }
    Ok(text)
}

/// Whether SOUN `id` goes round: its own Loop flag (SNDD 0x10) or a name that says so. The
/// weapons' loops carry the envelope flags instead of Loop, and are named `...LPM` or `...Lp`
/// [observed: FalloutNV.esm, WPNFlamerFire3DLPM 0x1200, NPCGeckoFireLp 0x1200, against
/// WPNPowerFistFire2D 0x10C0, WPN9mmFire3D 0x1080, which are single shots].
fn sound_loops(lo: &LoadOrder, id: u32) -> bool {
    let Some((_, rec)) = fnv_world::fields::winner(lo, id) else { return false };
    let Ok(subs) = rec.subrecords() else { return false };
    let flags = subs.iter().find(|s| &s.sig == b"SNDD").and_then(|s| s.data.get(4..8)).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let file = subs.iter().find(|s| &s.sig == b"FNAM").map(|s| cstr(&s.data)).unwrap_or_default();
    loops(&edid_of(rec).unwrap_or_default(), &file, flags)
}

fn loops(edid: &str, file: &str, flags: u32) -> bool {
    let (edid, stem) = (edid.to_ascii_lowercase(), file.to_ascii_lowercase());
    let stem = stem.trim_end_matches(".wav").trim_end_matches(".ogg");
    flags & 0x10 != 0 || [edid.as_str(), stem].iter().any(|n| ["lp", "lpm", "loop"].iter().any(|e| n.ends_with(e)))
}

#[cfg(test)]
mod sound_tests {
    #[test]
    fn a_flame_goes_round_and_a_punch_does_not() {
        assert!(super::loops("NPCGeckoFireLp", "fx\\npc\\gecko_fire\\npc_fire_gecko_flame_lp.wav", 0x1200));
        assert!(super::loops("WPNFlamerFire3DLPM", "fx\\wpn\\flamer\\fire\\wpn_flamer_fire_3d_lpm.wav", 0x1200));
        assert!(super::loops("NPCBlowFlyFireLp", "fx\\npc\\blowfly\\npc_blowfly_fire_3d_loop.wav", 0x3010));
        assert!(!super::loops("WPNPowerFistFire2D", "fx\\wpn\\powerfist\\fire\\wpn_powerfist_fire_2d.wav", 0x10C0));
        assert!(!super::loops("WPN9mmFire3D", "fx\\wpn\\9mm\\fire_3d\\", 0x1080));
    }
}

/// The texture of an effect model (an impact's particles): the first `.dds` path its file
/// names (particle systems are not shapes [`nvv_mesh::extract`] reads).
fn first_texture(bytes: &[u8]) -> Option<String> {
    textures_in(bytes).into_iter().next()
}

/// Every `.dds` path an effect model's file names, in order, each once.
fn textures_in(bytes: &[u8]) -> Vec<String> {
    let low: Vec<u8> = bytes.iter().map(|b| b.to_ascii_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    for (at, _) in low.windows(4).enumerate().filter(|(_, w)| *w == b".dds") {
        let mut start = at;
        while start > 0 && (low[start - 1].is_ascii_alphanumeric() || b"\\/_-. ".contains(&low[start - 1])) {
            start -= 1;
        }
        let s = String::from_utf8_lossy(&bytes[start..at + 4]).trim().to_string();
        if let Some(t) = nvv_mesh::normalize_texture(&s) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// An explosion's fireball among its model's textures: the first named for fire, else the
/// first that is not smoke or dust, else the first.
fn fireball_texture(bytes: &[u8]) -> Option<String> {
    let all = textures_in(bytes);
    let fire = |t: &&String| ["fire", "flame", "explo", "blast", "burst", "flash"].iter().any(|k| t.contains(k));
    let dull = |t: &&String| ["smoke", "dust", "dirt", "debris", "decal", "scorch"].iter().any(|k| t.contains(k));
    all.iter().find(fire).or_else(|| all.iter().find(|t| !dull(t))).or(all.first()).cloned()
}

/// The streak a gun's bullets draw: the model and the record of projectile `pid`, when it
/// strikes at once and is ever drawn. Tale of Two Wastelands gives Fallout 3's guns New
/// Vegas's projectiles, whose tracer chance is 0, but Fallout 3's own of the same number is
/// there beside them: its 10mm, 5.56 and .44 rounds and its minigun's show every shot.
fn tracer_of<'a>(lo: &LoadOrder, combat: &'a fnv_combat::CombatForms, pid: fnv_sim::FormId) -> Option<(String, &'a fnv_combat::data::ProjectileStats)> {
    let bullet = |id: u32| {
        let p = combat.projectiles.get(&fnv_sim::FormId(id))?;
        let model = p.model.clone().filter(|m| !m.trim().is_empty())?;
        (p.has("Hitscan") && matches!(p.kind.as_deref(), None | Some("Missile")) && p.tracer_chance > 0.0).then_some((model, p))
    };
    let own = lo.plugins.iter().position(|p| p.name.eq_ignore_ascii_case("fallout3.esm")).map(|k| (k as u32) << 24 | (pid.0 & 0x00FF_FFFF));
    own.and_then(bullet).or_else(|| bullet(pid.0))
}

/// The weapon's muzzle flash and impacts, as lines of `weapon/<id>.txt`:
/// - `muzzle <model> <seconds> <rotation 9> <translation 3> <scale>`: its projectile's
///   flash model (PROJ NAM1, drawn adding its light) and how long it shows, placed by the
///   weapon model's `ProjectileNode` [as NVForever's shot_fx.rs: under that node];
/// - `impact <material> <texture> <seconds>`: the texture of the impact its data set
///   (IPDS) has for organic, stone, dirt, metal and wood (the IPCT's model's particles).
/// - `projectile <PROJ id> <model|-> <kind> [billboard]`: a shot that flies (not hitscan),
///   its model (PROJ MODL, its blended batches glowing; `billboard` when flat, turned to the
///   view) and its PROJ type (Missile, Lobber, Flame);
/// - `tracer <model> <chance> <units a second> <its back> <its front>`: the streak of a bullet
///   that strikes at once, how often it is seen, and how far it reaches along +Y;
/// - `hit <material> <IPCT id>` and `sound hit_<material> <files>`: what it does to what it
///   strikes (`combat/explosion_fx.json.gz`);
/// - `explosion <EXPL id> <texture|-> <radius>` and `sound explode <files>`: what it sets
///   off, the texture of the EXPL's model (its fireball's particles) and its sound (SNAM);
/// - `thrown`: a weapon thrown from the hand (grenades, dynamite, spears), its own
///   ammunition (`ammo_ids` itself), each throw from the next in the hand.
#[allow(clippy::too_many_arguments)]
pub fn weapon_fx(lo: &LoadOrder, combat: &fnv_combat::CombatForms, fx: &fnv_combat::fx::FxForms, out: &mut Out, id: fnv_sim::FormId, w: &fnv_combat::data::WeaponStats, modl: &str, listing: &[String]) -> String {
    let mut text = String::new();
    let chain = combat.chain_with(id, w, None);
    // `Land Mine (1 Hand)` and `Mine Drop (1 Hand)` belong here beside `Thrown` and
    // `Grenade Throw`: a mine is its own ammunition and comes straight back to the hand, as a
    // grenade does. Without the flag the cooked weapon had no `ammo_ids`, no magazine and no
    // reload, so a Frag Mine could not be used at all, and the runtime's half of this was
    // already waiting for it (`World::ammo_pool`, which names the mine, 2026-12-17/2026-12-24).
    let thrown = w
        .anim_type
        .as_deref()
        .is_some_and(|a| ["Thrown", "Grenade Throw", "Land Mine", "Mine Drop"].iter().any(|t| a.contains(t)));
    if thrown {
        text += &format!("thrown\nammo_ids {:08X}\nclip 1\nreload 0.30\n", id.0);
    }
    // A bullet that strikes at once is seen as the streak its projectile's tracer chance
    // draws.
    if let Some((model, p)) = chain.projectile.and_then(|p| tracer_of(lo, combat, p)) {
        let bounds = out.vfs.read(&format!("meshes\\{}", model.to_ascii_lowercase().replace('/', "\\"))).and_then(|b| nvv_mesh::extract(&b, &out.schema).ok()).map(|m| (m.min[1], m.max[1]));
        match (model_drawn(out, &model, Glow::None, true), bounds) {
            (Ok((n, ..)), Some((back, front))) => text += &format!("tracer {n} {:.3} {:.0} {back:.1} {front:.1}\n", p.tracer_chance, p.speed.max(1000.0)),
            (Err(e), _) => eprintln!("tracer {model}: {e}"),
            _ => {}
        }
    }
    if let Some((pid, p)) = chain.projectile.and_then(|p| Some((p, combat.projectiles.get(&p)?))) {
        if !p.has("Hitscan") && !matches!(p.kind.as_deref(), Some("Beam") | Some("Continuous Beam")) {
            let model = p.model.as_deref().filter(|m| !m.trim().is_empty()).and_then(|m| match model_glowing(out, m, Glow::Blended) {
                Ok(n) => Some(n),
                Err(e) => {
                    eprintln!("projectile model {m}: {e}");
                    None
                }
            });
            // A flat model (the plasma bolt's quad) is a sprite the game turns to face the
            // view [observed: plasmaprojectile02.nif is 4 triangles in its XY plane].
            let flat = p
                .model
                .as_deref()
                .and_then(|m| out.vfs.read(&format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\"))))
                .and_then(|b| nvv_mesh::extract(&b, &out.schema).ok())
                .is_some_and(|m| {
                    let ext = [m.max[0] - m.min[0], m.max[1] - m.min[1], m.max[2] - m.min[2]];
                    // No thickness, and wide both ways (a spear is thin, not flat).
                    ext[2] < 0.02 * ext[0].max(ext[1]) && ext[0].min(ext[1]) > 0.3 * ext[0].max(ext[1])
                });
            text += &format!("projectile {:08X} {} {}{}\n", pid.0, model.as_deref().unwrap_or("-"), p.kind.as_deref().unwrap_or("Missile").replace(' ', "_"), if flat { " billboard" } else { "" });
        } else if p.kind.as_deref() == Some("Flame") {
            // A flamer's jet: its model (FlamerFlame01.nif) has no triangles, only particles,
            // which the explosions' particle cook takes under the projectile's own id.
            text += &format!("effect {:08X} - jet {:.0} {:.3} 1 1.00\n", pid.0, p.range, p.fade_duration.max(0.05));
        } else if let Some(m) = p.model.as_deref().filter(|m| !m.trim().is_empty() && matches!(p.kind.as_deref(), Some("Beam") | Some("Continuous Beam"))) {
            // A laser's beam, stretched from the muzzle to what it struck. An instant `Missile`
            // is an ordinary bullet (308projectile.nif, 3 units long) and gets no line: drawn
            // this way it would be a spike across the room. The model's longest side is the one
            // it runs along (testlaserbeamsteady.nif: 0 to 2048 in Y).
            let ext = out
                .vfs
                .read(&format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\")))
                .and_then(|b| nvv_mesh::extract(&b, &out.schema).ok())
                .map(|mm| [mm.max[0] - mm.min[0], mm.max[1] - mm.min[1], mm.max[2] - mm.min[2]]);
            let (axis, span) = ext.map_or((1, 0.0), |e| (0..3).map(|k| (k, e[k])).fold((1, e[1]), |a, b| if b.1 > a.1 { b } else { a }));
            if span > 1.0 {
                match model_drawn(out, m, Glow::None, true).map(|b| b.0) {
                    Ok(n) => text += &format!("effect {:08X} {n} beam {:.0} {:.3} {axis} {span:.2}\n", pid.0, p.range, p.fade_duration.max(0.05)),
                    Err(e) => eprintln!("effect model {m}: {e}"),
                }
            } else {
                eprintln!("effect model {m}: nothing to stretch");
            }
        }
    }
    if let Some((eid, e)) = chain.explosion.and_then(|x| Some((x, combat.explosions.get(&x)?))) {
        let efx = fx.explosions.get(&eid);
        let tex = efx.and_then(|f| f.model.as_deref()).and_then(|m| {
            let path = format!("meshes\\{}", m.to_ascii_lowercase().replace('/', "\\"));
            let b = out.vfs.read(&path)?;
            eprintln!("explosion {:08X} {path}: textures {:?}", eid.0, textures_in(&b));
            fireball_texture(&b)
        });
        // The fireball textures are flipbooks two frames high, as many across as the
        // picture is wider [observed: grenadeflash01 and fxexplosionburst01 2 x 2 at 64 x 64,
        // fxflamesmallsub01 4 x 2 at 128 x 64].
        let grid = tex.as_ref().and_then(|t| out.vfs.read(t)).filter(|b| b.len() >= 20).map_or((1, 1), |b| {
            let h = u32::from_le_bytes([b[12], b[13], b[14], b[15]]).max(1);
            let w = u32::from_le_bytes([b[16], b[17], b[18], b[19]]).max(1);
            ((2 * w / h).clamp(1, 8), 2)
        });
        let tex = tex.and_then(|t| out.texture(&t));
        text += &format!("explosion {:08X} {} {:.0} {} {}\n", eid.0, tex.as_deref().unwrap_or("-"), e.radius, grid.0, grid.1);
        let mut cache = HashMap::new();
        if let Some(s) = efx.and_then(|f| f.sound_1.or(f.sound_2)) {
            if let Some(files) = sound_files(lo, out, s.0, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
                if !files.is_empty() {
                    text += &format!("sound explode {files}\n");
                }
            }
        }
    }
    // A mine's tick while its fuse burns and the sound of disarming it (PROJ DATA
    // sound_countdown, sound_disable: NVForever fx.rs).
    if let Some(pfx) = chain.projectile.and_then(|p| fx.projectiles.get(&p)) {
        let mut cache = HashMap::new();
        for (kind, s) in [("countdown", pfx.sound_countdown), ("disable", pfx.sound_disable)] {
            let Some(s) = s else { continue };
            if let Some(files) = sound_files(lo, out, s.0, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
                if !files.is_empty() {
                    text += &format!("sound {kind} {files}\n");
                }
            }
        }
    }
    if let Some(p) = chain.projectile.and_then(|p| combat.projectiles.get(&p)) {
        if let Some(m) = p.muzzle_flash_model.as_deref().filter(|m| !m.trim().is_empty()) {
            match weapon_model_with(out, m, true) {
                Ok(name) => {
                    let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
                    let t = out.vfs.read(&path).and_then(|b| nvv_mesh::node_transform(&b, &out.schema, &["ProjectileNode", "##ProjectileNode"]));
                    let (r, tr, sc) = t.map_or(([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], [0.0; 3], 1.0), |t| (t.rotation, t.translation, t.scale));
                    let dur = if p.muzzle_flash_duration > 0.0 { p.muzzle_flash_duration } else { 0.05 };
                    text += &format!(
                        "muzzle {name} {dur:.3} {} {} {sc}\n",
                        r.iter().map(|v| format!("{v:.5}")).collect::<Vec<_>>().join(" "),
                        tr.iter().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(" ")
                    );
                }
                Err(e) => eprintln!("muzzle flash {m}: {e}"),
            }
        }
    }
    if let Some(set) = w.impact_dataset {
        for mat in ["organic", "stone", "dirt", "metal", "wood"] {
            let Some(imp) = fx.impact(set, mat) else { continue };
            let Some(model) = imp.model.as_deref() else { continue };
            let path = format!("meshes\\{}", model.to_ascii_lowercase().replace('/', "\\"));
            let Some(tex) = out.vfs.read(&path).and_then(|b| first_texture(&b)) else { continue };
            if let Some(name) = out.texture(&tex) {
                text += &format!("impact {mat} {name} {:.2}\n", if imp.effect_duration > 0.0 { imp.effect_duration } else { 0.5 });
            }
        }
        // The impact itself (its particles and its mark are cooked by `--explosion-fx` under
        // its own form) and how it sounds.
        let mut cache = HashMap::new();
        for mat in ["organic", "stone", "dirt", "metal"] {
            let (Some(iid), Some(imp)) = (fx.impact_id(set, mat), fx.impact(set, mat)) else { continue };
            text += &format!("hit {mat} {:08X}\n", iid.0);
            if let Some(files) = imp.sound_1.or(imp.sound_2).and_then(|s| sound_files(lo, out, s.0, &mut cache, listing)) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("").to_string();
                if !files.is_empty() {
                    text += &format!("sound hit_{mat} {files}\n");
                }
            }
        }
    }
    text
}

#[cfg(test)]
mod glow_tests {
    use super::*;

    fn part(texture: &str, colors: Vec<[u8; 4]>, hue: Option<[f32; 3]>) -> nvv_mesh::Part {
        nvv_mesh::Part { positions: vec![[0.0; 3]; colors.len().max(2)], colors, texture: Some(texture.into()), alpha: Some(Alpha::Add), unlit: true, hue, ..Default::default() }
    }

    /// The laser rifle's beam (its colours as the file has them) over a light wall.
    #[test]
    fn a_laser_is_red_over_anything() {
        let mut parts = vec![
            part("textures\\effects\\fxwhite.dds", vec![[255, 217, 107, 255], [194, 0, 0, 0]], None),
            part("textures\\effects\\fxenerygtiler.dds", vec![[255, 115, 0, 255], [255, 0, 0, 0]], None),
        ];
        beam_colour(&mut parts);
        assert_eq!(parts[0].alpha, Some(Alpha::Blend));
        assert_eq!(parts[1].alpha, Some(Alpha::Add));
        let c = parts[0].colors[0];
        assert!(c[0] == 255 && c[1] < 150 && c[2] < 60 && c[3] == 255, "{c:?}");
        assert_eq!(parts[0].colors[1][3], 0);
    }

    #[test]
    fn a_muzzle_flash_takes_its_materials_colour() {
        let mut p = part("textures\\effects\\fxparttinyglowy.dds", vec![], Some([1.0, 0.21, 0.0]));
        glow_colour(&mut p);
        assert_eq!(p.colors[0], [255, 54, 0, 255]);
    }
}
