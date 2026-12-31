//! Fallout 3's slide projector (`meshes\interface\loading\loadinganim01.nif`) and its loading
//! icon (`meshes\interface\circular loading\loading01.nif`), baked for the Vita out of the
//! player's own files: what the menu's slides lie on, what lights them and how it all moves.
//!
//! In the model [read out of the owner's copy, 2026-12-28] a slide is not a picture but a
//! film: a sheet that multiplies what is behind it (blend ZERO, SRC_COLOR), and behind it is
//! a lit glass (`loading_background.dds`), where the menu's green comes from. Two sheets
//! take turns, each with the dark strip of its film over it (`loading_strips.dds`); over them
//! three lights are added: a still glare, a swipe across as a slide sets off and arrives, and
//! a brightening while it is on its way. Three sequences: `Left` (the first slide comes up),
//! `Forward` (one goes, the next comes) and `Backward`.
//!
//! The model's plane is 1280 by 726 units about its middle: the Vita's 960 by 544.5.
//!
//! `ui/menu/film.txt`, a word a line:
//!
//! - `part <who> <texture> <src> <dst>`, back to front: `who` moves it (`-`: nothing);
//!   `texture` is `@going`, `@coming` or a file beside it; the blend as NiAlphaProperty names it;
//! - `v <x> <y> <u> <v>`: a corner of the part above, three a triangle, in the screen's pixels,
//!   where `Forward` has it as it begins;
//! - `run <name> <seconds>`, then `m <part> <dx> <dy> ...`, a step every 1/30 s.

use super::Sources;
use fnv_nif::anim::{sequences, Sequence, TrackData};
use fnv_nif::scene::{Decoded, Transform};
use fnv_nif::schema::Schema;
use nvv_mesh::OverlayPart;
use std::path::Path;

pub const MODEL: &str = "meshes\\interface\\loading\\loadinganim01.nif";
pub const ICON: &str = "meshes\\interface\\circular loading\\loading01.nif";

/// Steps a second.
const RATE: f32 = 30.0;
/// The Vita's pixels in a unit of the model.
const PX: f32 = 960.0 / 1280.0;

/// Where `seq` puts the objects it moves at `t`: name, and place under its parent. What a
/// track leaves out stays as `rest` has it.
fn pose_at(seq: &Sequence, t: f32, rest: &dyn Fn(&str) -> Option<Transform>) -> Vec<(String, Transform)> {
    seq.tracks
        .iter()
        .filter_map(|k| {
            let name = k.node_name.as_deref()?;
            let TrackData::Transform(k) = &k.data else { return None };
            let r = rest(name)?;
            let rotation = k.rotation_at(t).map_or(r.rotation, matrix);
            Some((name.to_string(), Transform { translation: k.translation.sample(t).unwrap_or(r.translation), rotation, scale: k.scale.sample(t).map_or(r.scale, |s| s[0]) }))
        })
        .collect()
}

/// A quaternion (w, x, y, z) as a row-major rotation.
fn matrix(q: [f32; 4]) -> [f32; 9] {
    let [w, x, y, z] = q;
    [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y - w * z),
        2.0 * (x * z + w * y),
        2.0 * (x * y + w * z),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z - w * x),
        2.0 * (x * z - w * y),
        2.0 * (y * z + w * x),
        1.0 - 2.0 * (x * x + y * y),
    ]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: [f32; 3]) -> Option<[f32; 3]> {
    let l = dot(a, a).sqrt();
    (l > 1e-6).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// The way a flat picture's right and its down go, from where its texture lies on it.
fn axes(p: &OverlayPart) -> Option<([f32; 3], [f32; 3])> {
    let t = p.indices.chunks_exact(3).find(|t| {
        let u = |k: usize| p.uvs.get(t[k] as usize).copied().unwrap_or_default();
        ((u(1)[0] - u(0)[0]) * (u(2)[1] - u(0)[1]) - (u(2)[0] - u(0)[0]) * (u(1)[1] - u(0)[1])).abs() > 1e-4
    })?;
    let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
    let (e1, e2) = (sub(p.positions[b], p.positions[a]), sub(p.positions[c], p.positions[a]));
    let (u1, v1) = (p.uvs[b][0] - p.uvs[a][0], p.uvs[b][1] - p.uvs[a][1]);
    let (u2, v2) = (p.uvs[c][0] - p.uvs[a][0], p.uvs[c][1] - p.uvs[a][1]);
    let d = u1 * v2 - u2 * v1;
    let along = |k1: f32, k2: f32| unit([(e1[0] * k1 + e2[0] * k2) / d, (e1[1] * k1 + e2[1] * k2) / d, (e1[2] * k1 + e2[2] * k2) / d]);
    Some((along(v2, -v1)?, along(-u2, u1)?))
}

/// The blend factors of an alpha property's flags, as they are named there; a shape without
/// one covers.
fn blend(alpha: Option<(u16, u8)>) -> (u16, u16) {
    match alpha {
        Some((f, _)) if f & 1 != 0 => ((f >> 1) & 0xF, (f >> 5) & 0xF),
        _ => (0, 1),
    }
}

/// A model read: its shapes as a pose has them, its sequences, where its objects rest.
struct Read<'a> {
    data: Vec<u8>,
    schema: &'a Schema,
    seqs: Vec<Sequence>,
    rest: std::collections::HashMap<String, Transform>,
}

impl<'a> Read<'a> {
    fn new(data: Vec<u8>, schema: &'a Schema) -> Result<Read<'a>, String> {
        let file = fnv_nif::file::NifFile::parse(&data, Some(schema)).map_err(|e| format!("the model does not read ({e})"))?;
        let dec = Decoded::new(&file, &data, schema);
        let seqs = sequences(&file, &dec);
        let rest = fnv_nif::scene::scene_objects(&file, &dec).into_iter().filter_map(|o| Some((o.name?, o.transform))).collect();
        Ok(Read { data, schema, seqs, rest })
    }

    fn seq(&self, name: &str) -> Option<&Sequence> {
        self.seqs.iter().find(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    }

    fn shapes(&self, seq: &Sequence, t: f32) -> Result<Vec<OverlayPart>, String> {
        let pose = pose_at(seq, t, &|n| self.rest.get(n).copied());
        nvv_mesh::overlay_posed(&self.data, self.schema, &|n| pose.iter().find(|p| p.0 == n).map(|p| p.1)).map_err(|e| e.to_string())
    }
}

/// The projector as `film.txt` has it, and the textures it names (`fx_*.dds`, their archive
/// paths).
pub fn projector(data: Vec<u8>, schema: &Schema) -> Result<(String, Vec<(String, String)>), String> {
    let m = Read::new(data, schema)?;
    let forward = m.seq("Forward").ok_or("the model has no Forward")?;
    let start = m.shapes(forward, forward.start_time)?;
    let of = |who: &str| start.iter().find(|p| p.mover.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(who)));
    let (going, _) = (of("Slide01").ok_or("the model has no Slide01")?, of("Slide02").ok_or("the model has no Slide02")?);
    let (right, down) = axes(going).ok_or("its slide has no texture on it")?;
    // The middle of the slide at rest is the middle of the screen.
    let middle = {
        let n = going.positions.len() as f32;
        let s = going.positions.iter().fold([0.0f32; 3], |a, p| [a[0] + p[0], a[1] + p[1], a[2] + p[2]]);
        [s[0] / n, s[1] / n, s[2] / n]
    };
    let place = |p: [f32; 3]| {
        let d = sub(p, middle);
        [480.0 + dot(d, right) * PX, 272.0 + dot(d, down) * PX]
    };
    // Back to front: the lit glass, which the slide lies on, is the farthest of all.
    let away = [right[1] * down[2] - right[2] * down[1], right[2] * down[0] - right[0] * down[2], right[0] * down[1] - right[1] * down[0]];
    let depth = |p: &OverlayPart| dot(p.positions[0], away);
    let glass = start.iter().find(|p| p.texture.as_deref().is_some_and(|t| t.ends_with("loading_background.dds"))).ok_or("the model has no glass behind its slides")?;
    let sign = if depth(glass) >= depth(going) { 1.0 } else { -1.0 };
    let mut order: Vec<usize> = (0..start.len()).collect();
    order.sort_by(|&a, &b| (sign * depth(&start[b])).total_cmp(&(sign * depth(&start[a]))));

    let mut text = String::from("film 1\n");
    let mut files: Vec<(String, String)> = Vec::new();
    for &i in &order {
        let p = &start[i];
        let who = p.mover.as_deref().unwrap_or("-");
        let texture = match who.to_ascii_lowercase().as_str() {
            "slide01" => "@going".to_string(),
            "slide02" => "@coming".to_string(),
            _ => {
                let path = p.texture.clone().ok_or_else(|| format!("{} has no texture", p.name))?;
                let stem = path.rsplit('\\').next().unwrap_or("").trim_start_matches("loading_");
                let file = format!("fx_{stem}");
                if !files.iter().any(|f| f.0 == file) {
                    files.push((file.clone(), path));
                }
                file
            }
        };
        let (src, dst) = blend(p.alpha);
        text += &format!("part {who} {texture} {src} {dst}\n");
        for &k in &p.indices {
            let ([x, y], uv) = (place(p.positions[k as usize]), p.uvs.get(k as usize).copied().unwrap_or_default());
            text += &format!("v {x:.2} {y:.2} {:.4} {:.4}\n", uv[0], uv[1]);
        }
    }
    for name in ["Left", "Forward", "Backward"] {
        let Some(seq) = m.seq(name) else { continue };
        let length = (seq.stop_time - seq.start_time).max(0.0);
        let steps = (length * RATE).round() as usize;
        let mut moves: Vec<Vec<[f32; 2]>> = vec![Vec::new(); order.len()];
        for s in 0..=steps {
            let at = m.shapes(seq, (seq.start_time + s as f32 / RATE).min(seq.stop_time))?;
            if at.len() != start.len() {
                return Err(format!("{name} shows other parts than Forward"));
            }
            for (k, &i) in order.iter().enumerate() {
                let (a, b) = (place(start[i].positions[0]), place(at[i].positions[0]));
                moves[k].push([b[0] - a[0], b[1] - a[1]]);
            }
        }
        text += &format!("run {name} {length:.4}\n");
        for (k, mv) in moves.iter().enumerate() {
            if mv.iter().any(|d| d[0].abs() > 0.01 || d[1].abs() > 0.01) {
                text += &format!("m {k}{}\n", mv.iter().map(|d| format!(" {:.2} {:.2}", d[0], d[1])).collect::<String>());
            }
        }
    }
    Ok((text, files))
}

/// The loading icon as `ui/loading/icon.txt` has it: a dial that stands and a hand that ticks
/// round it, sixteen ticks in 5.33 s [read out of the owner's copy]. `size <w>`: the dial's
/// width in the file's units; `part <texture>` and its `v` lines as the projector's, in those
/// units about the hand's pivot; `turn <degrees> ...` after the hand's: how far it is round,
/// clockwise, every 1/30 s.
pub fn icon(data: Vec<u8>, schema: &Schema) -> Result<(String, Vec<(String, String)>), String> {
    let m = Read::new(data, schema)?;
    let idle = m.seq("Idle").ok_or("the icon has no Idle")?;
    // The shapes as the file lays them; its clip turns the whole about its root besides.
    let flat = nvv_mesh::extract_overlay(&m.data, schema).map_err(|e| e.to_string())?;
    let hand = flat.iter().position(|p| p.name.to_ascii_lowercase().starts_with("pointer")).ok_or("the icon has no hand")?;
    let dial = flat.iter().position(|p| p.name.eq_ignore_ascii_case("main_timer")).ok_or("the icon has no dial")?;
    let pivot = m.rest.get("Pointer").map(|t| t.translation).ok_or("the icon's hand has no place")?;
    let (right, down) = axes(&flat[dial]).ok_or("the icon's dial has no texture on it")?;
    let place = |p: [f32; 3]| {
        let d = sub(p, pivot);
        [dot(d, right), dot(d, down)]
    };
    // Where the hand points: from its texture's lowest corner to its highest.
    let by_v = |a: &usize, b: &usize| flat[hand].uvs[*a][1].total_cmp(&flat[hand].uvs[*b][1]);
    let (Some(tip), Some(foot)) = ((0..flat[hand].uvs.len()).min_by(by_v), (0..flat[hand].uvs.len()).max_by(by_v)) else { return Err("the icon's hand has no texture on it".into()) };
    let steps = ((idle.stop_time - idle.start_time) * RATE).round().max(1.0) as usize;
    let mut turn: Vec<f32> = Vec::with_capacity(steps + 1);
    let mut first = None;
    for s in 0..=steps {
        let at = m.shapes(idle, (idle.start_time + s as f32 / RATE).min(idle.stop_time))?;
        let (Some(h), Some((r, d))) = (at.get(hand), at.get(dial).and_then(axes)) else { return Err("the icon's clip shows other parts".into()) };
        let v = sub(h.positions[tip], h.positions[foot]);
        let a = dot(v, r).atan2(-dot(v, d)).to_degrees();
        let a = (a - *first.get_or_insert(a)).rem_euclid(360.0);
        // On from the step before, never back by a hair.
        let was = turn.last().copied().unwrap_or(0.0);
        let near = a + 360.0 * ((was - a) / 360.0).round();
        turn.push(if (near - was).abs() < 0.05 { was } else { near });
    }
    let width = {
        let xs: Vec<f32> = flat[dial].positions.iter().map(|&p| place(p)[0]).collect();
        xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min)
    };
    let mut text = format!("icon 1\nsize {width:.2}\n");
    let mut files: Vec<(String, String)> = Vec::new();
    for i in [dial, hand] {
        let p = &flat[i];
        let path = p.texture.clone().ok_or_else(|| format!("{} has no texture", p.name))?;
        let file = path.rsplit('\\').next().unwrap_or("").to_string();
        if !files.iter().any(|f| f.0 == file) {
            files.push((file.clone(), path));
        }
        text += &format!("part {file}\n");
        for &k in &p.indices {
            let ([x, y], uv) = (place(p.positions[k as usize]), p.uvs.get(k as usize).copied().unwrap_or_default());
            text += &format!("v {x:.3} {y:.3} {:.4} {:.4}\n", uv[0], uv[1]);
        }
        if i == hand {
            text += &format!("turn{}\n", turn.iter().map(|a| format!(" {a:.1}")).collect::<String>());
        }
    }
    Ok((text, files))
}

/// Bakes both into the cooked folder. Lines to report.
pub fn cook(src: &mut Sources, nif_schema: &Path, menu: &Path, loading: &Path) -> Result<Vec<String>, String> {
    // What an older cook left goes first: New Vegas's roulette is not Fallout 3's.
    let old = [menu.join("film.txt"), loading.join("icon.txt")].into_iter().chain(["wheel", "ball", "bars"].map(|p| loading.join(format!("roulette_{p}.dds"))));
    for f in old {
        let _ = std::fs::remove_file(f);
    }
    let schema = Schema::load_dir(nif_schema).map_err(|e| format!("the model schema: {e}"))?;
    let mut lines = Vec::new();
    let take = |files: Vec<(String, String)>, dir: &Path, src: &mut Sources| -> Result<(), String> {
        for (file, path) in files {
            let (b, _) = src.read(&path).ok_or_else(|| format!("{path} is missing"))?;
            std::fs::write(dir.join(file), b).map_err(|e| e.to_string())?;
        }
        Ok(())
    };
    let (b, from) = src.read(MODEL).ok_or_else(|| format!("{MODEL} is missing"))?;
    let (text, files) = projector(b, &schema)?;
    let lights = files.len();
    take(files, menu, src)?;
    std::fs::write(menu.join("film.txt"), text).map_err(|e| e.to_string())?;
    lines.push(format!("slide projector: its glass, strips and lights ({lights} pictures), from {from}"));
    // The icon by itself: the menu does without.
    let icon_made = src.read(ICON).ok_or_else(|| format!("{ICON} is missing")).and_then(|(b, _)| icon(b, &schema)).and_then(|(text, files)| {
        take(files, loading, src)?;
        std::fs::write(loading.join("icon.txt"), text).map_err(|e| e.to_string())
    });
    lines.push(match icon_made {
        Ok(()) => "loading icon: Fallout 3's own".to_string(),
        Err(e) => format!("loading icon: {e}"),
    });
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blend_is_read_out_of_its_flags() {
        assert_eq!(blend(Some((4163, 0))), (1, 2)); // a slide: ZERO, SRC_COLOR
        assert_eq!(blend(Some((4109, 0))), (6, 0)); // a light: SRC_ALPHA, ONE
        assert_eq!(blend(Some((4333, 0))), (6, 7)); // the glass
        assert_eq!(blend(None), (0, 1));
    }

    #[test]
    fn a_picture_says_which_way_is_right_and_down() {
        let p = OverlayPart { positions: vec![[640.0, 5.0, -363.0], [640.0, 5.0, 363.0], [-640.0, 5.0, -363.0]], uvs: vec![[1.0, 1.0], [1.0, 0.0], [0.0, 1.0]], indices: vec![0, 1, 2], ..Default::default() };
        let (r, d) = axes(&p).unwrap();
        assert!((r[0] - 1.0).abs() < 1e-5 && (d[2] + 1.0).abs() < 1e-5, "{r:?} {d:?}");
    }

    /// The owner's own files, where they are at hand (`NVV_TEST_MENU`: the folder).
    #[test]
    fn the_real_projector_bakes() {
        let Some(dir) = std::env::var_os("NVV_TEST_MENU").map(std::path::PathBuf::from) else { return };
        let schema = Schema::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../nvforever/schemas/nif")).unwrap();
        let (text, files) = projector(std::fs::read(dir.join("loadinganim01.nif")).unwrap(), &schema).unwrap();
        let parts: Vec<&str> = text.lines().filter(|l| l.starts_with("part ")).collect();
        assert_eq!(parts[0], "part - fx_background.dds 6 7");
        assert_eq!(parts.len(), 8);
        assert!(parts.contains(&"part Slide01 @going 1 2") && parts.contains(&"part Slide02 @coming 1 2"));
        assert_eq!(*parts.last().unwrap(), "part - fx_glare.dds 6 0");
        assert_eq!(files.len(), 5);
        std::fs::write(dir.join("film.txt"), &text).unwrap();
        let (text, files) = icon(std::fs::read(dir.join("loading01.nif")).unwrap(), &schema).unwrap();
        std::fs::write(dir.join("icon.txt"), &text).unwrap();
        assert_eq!(files.len(), 1);
        let turn: Vec<f32> = text.lines().find_map(|l| l.strip_prefix("turn ")).unwrap().split(' ').map(|v| v.parse().unwrap()).collect();
        assert_eq!((turn.len(), turn[0], *turn.last().unwrap()), (161, 0.0, 360.0));
        assert!(turn.windows(2).all(|w| w[1] >= w[0]), "{turn:?}");
    }
}
