//! nvv-loading: the game's loading screens for the Vita, from the player's install: the
//! loading pictures (`textures\interface\loading\loading_desktopNN.dds`), the symbol that
//! turns while the game loads (`glow_loading_VDSGSymbol.dds`, the loading menu's image, as
//! `menus\loading_menu.xml` names it) and the loading screens' texts (LSCR `DESC`).
//!
//! Usage: nvv-loading <Data dir> <cooked dir> [--menu <schema dir>] <plugin>...
//! Writes <cooked dir>/ui/loading/: `screenNN.dds`, `icon.dds`, `tips.txt` (a text a line).
//!
//! With `--menu`, also the main menu's own art in <cooked dir>/ui/menu/, as the original's
//! start menu has it (`menus\options\start_menu.xml`): `slideNN.dds`, the pictures of the
//! loading screens flagged Displays In Main Menu (`fnv_world::loadscreen::main_menu_pictures`,
//! NVForever loading-screens.md §5), `title.dds` (`textures\interface\main\main_title.dds`,
//! its `main_title` image) and `theme.mp3`, the track `Fallout_default.ini` names
//! (`SMainMenuMusicTrack=special\maintitle.mp3`, under `Data\Music`).

use fnv_esm::{LoadOrder, Plugin};

/// The items' pictures the container and barter menus show for the chosen row (NVForever
/// barter-menu.md §2: a 256 × 256 picture, the item's `ICON`): every item record's `ICON`
/// (the last definition winning), each picture written once as `<dir>/<n>.dds`, and
/// `<dir>/index.txt`, a line `<FormID hex> <n>` an item. Also the Pip-Boy STATS lists'
/// pictures and words (NVForever pipboy.md §5.1: AVIF and PERK `FULL`, `ICON`, `DESC`)
/// into `<dir>/stats.txt`, a line `<AVIF|PERK>\t<name>\t<n or ->\t<description>` a record
/// (its line breaks written `\n`).
fn cook_icons(vfs: &fnv_vfs::Vfs, lo: &LoadOrder, dir: &std::path::Path) {
    const ITEMS: [&[u8; 4]; 12] = [b"ALCH", b"AMMO", b"ARMO", b"BOOK", b"CCRD", b"CHIP", b"CMNY", b"IMOD", b"KEYM", b"MISC", b"NOTE", b"WEAP"];
    std::fs::create_dir_all(dir).expect("ui/icons");
    let text_of = |d: &[u8]| nvv_cooked::text::decode_z(d).trim().to_string();
    let mut icon_of: std::collections::BTreeMap<u32, Option<String>> = Default::default();
    let mut named: std::collections::BTreeMap<u32, (&'static str, String, Option<String>, String)> = Default::default();
    for (pi, p) in lo.plugins.iter().enumerate() {
        fnv_esm::raw::visit_records(&p.nodes[1..], &mut |r: &fnv_esm::Record, _stack: &[&fnv_esm::GroupHeader]| {
            let stat = match &r.header.sig {
                b"AVIF" => Some("AVIF"),
                b"PERK" => Some("PERK"),
                b"REPU" => Some("REPU"),
                _ => None,
            };
            if stat.is_none() && !ITEMS.iter().any(|s| **s == r.header.sig) {
                return;
            }
            let Some(id) = lo.to_global(pi, r.header.form_id) else { return };
            let Ok(subs) = r.subrecords() else { return };
            let icon = subs.iter().find(|s| &s.sig == b"ICON").map(|s| text_of(&s.data).to_ascii_lowercase().replace('/', "\\")).filter(|i| !i.is_empty());
            match stat {
                Some(kind) => {
                    let full = subs.iter().find(|s| &s.sig == b"FULL").map(|s| text_of(&s.data)).unwrap_or_default();
                    let desc = subs.iter().find(|s| &s.sig == b"DESC").map(|s| text_of(&s.data)).unwrap_or_default();
                    named.insert(id, (kind, full, icon, desc));
                }
                None => {
                    icon_of.insert(id, icon);
                }
            }
        });
    }
    let mut written: std::collections::HashMap<String, Option<usize>> = Default::default();
    let (mut pictures, mut bytes_total) = (0usize, 0usize);
    let mut picture = |icon: &str| -> Option<usize> {
        if let Some(n) = written.get(icon) {
            return *n;
        }
        let path = format!("textures\\{}", icon.trim_start_matches("textures\\"));
        let n = match vfs.read(&path) {
            Some(Ok(b)) => {
                std::fs::write(dir.join(format!("{pictures}.dds")), &b).expect("icon");
                bytes_total += b.len();
                pictures += 1;
                Some(pictures - 1)
            }
            _ => None,
        };
        written.insert(icon.to_string(), n);
        n
    };
    let mut index = String::new();
    let mut missing = 0;
    for (id, icon) in &icon_of {
        let Some(icon) = icon else { continue };
        match picture(icon) {
            Some(n) => index.push_str(&format!("{id:08X} {n}\n")),
            None => missing += 1,
        }
    }
    std::fs::write(dir.join("index.txt"), &index).expect("icons index");
    let mut stats = String::new();
    let mut stat_pictures = 0;
    for (kind, full, icon, desc) in named.values() {
        if full.is_empty() {
            continue;
        }
        let n = icon.as_deref().and_then(&mut picture);
        stat_pictures += usize::from(n.is_some());
        let desc = desc.replace("\r\n", "\n").replace('\n', "\\n").replace('\t', " ");
        stats.push_str(&format!("{kind}\t{}\t{}\t{desc}\n", full.replace('\t', " "), n.map_or("-".to_string(), |n| n.to_string())));
    }
    // The karma's five pictures [NVForever pipboy.md, General: `karma_evil`, `_bad`,
    // `_neutral`, `_good`, `_saintly`; engine stats::karma_picture's folder].
    for k in ["karma_evil", "karma_bad", "karma_neutral", "karma_good", "karma_saintly"] {
        let n = picture(&format!("interface\\icons\\pipboyimages\\karma icons\\{k}.dds"));
        stat_pictures += usize::from(n.is_some());
        stats.push_str(&format!("KARMA\t{k}\t{}\t\n", n.map_or("-".to_string(), |n| n.to_string())));
    }
    std::fs::write(dir.join("stats.txt"), &stats).expect("stats words");
    println!("item pictures: {} items, {pictures} pictures ({:.1} MiB), {missing} items' pictures missing", index.lines().count(), bytes_total as f64 / 1048576.0);
    println!("STATS pictures and words: {} AVIF and PERK records, {stat_pictures} with a picture", stats.lines().count());
}

/// Cuts pictures out of the shared atlas (`textures\interface\interfaceshared.tai`: a line
/// a picture, its file name, then the atlas's file, a number, a type, the left and top, a
/// depth and the width and height as parts of the atlas [documented: the file's heading;
/// NVForever interface.rs `atlas_index`]) into `<dir>/<out>.rgba`. How many were written.
fn cut_atlas_pieces(vfs: &fnv_vfs::Vfs, dir: &std::path::Path, pieces: &[(&str, &str)]) -> usize {
    cut_atlas_from(vfs, dir, pieces, None, 1)
}

/// As [`cut_atlas_pieces`], the atlas's picture read from `given` instead when there is one
/// (a mod's copy of it, of any size: the `.tai` gives parts of it), each piece `shrink`
/// times smaller (box-averaged).
fn cut_atlas_from(vfs: &fnv_vfs::Vfs, dir: &std::path::Path, pieces: &[(&str, &str)], given: Option<&[u8]>, shrink: u32) -> usize {
    let Some(Ok(tai)) = vfs.read("textures\\interface\\interfaceshared.tai") else {
        println!("  missing: textures\\interface\\interfaceshared.tai");
        return 0;
    };
    let tai = String::from_utf8_lossy(&tai);
    let mut written = 0;
    for (name, out) in pieces {
        let Some(line) = tai.lines().map(str::trim).find(|l| l.split(['\\', '/', '\t', ' ']).any(|p| p.eq_ignore_ascii_case(name))) else {
            println!("  not in the atlas: {name}");
            continue;
        };
        let Some((_, rest)) = line.split_once(char::is_whitespace) else { continue };
        let f: Vec<&str> = rest.split(',').map(str::trim).collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok());
        let (Some(atlas), Some(x), Some(y), Some(w), Some(h)) = (f.first(), num(3), num(4), num(6), num(7)) else { continue };
        let bytes = match given {
            Some(b) => b.to_vec(),
            None => match vfs.read(&format!("textures\\interface\\{}", atlas.to_ascii_lowercase())) {
                Some(Ok(b)) => b,
                _ => {
                    println!("  missing atlas: {atlas}");
                    continue;
                }
            },
        };
        let Ok(hd) = fnv_dds::DdsHeader::parse(&bytes) else { continue };
        let Ok(format) = hd.format() else { continue };
        let (aw, ah) = hd.level_dims(0);
        let Some(src) = bytes.get(hd.data_offset()..hd.data_offset() + format.level_size(aw, ah)) else { continue };
        let rgba = match format.block_bytes() {
            Some(_) => fnv_dds::decode_blocks(format, aw, ah, src),
            None => fnv_dds::to_rgba8(format, src),
        };
        let Some(rgba) = rgba else { continue };
        let (px, py) = ((x * aw as f32).round() as u32, (y * ah as f32).round() as u32);
        let (pw, ph) = ((w * aw as f32).round() as u32, (h * ah as f32).round() as u32);
        let (pw, ph) = (pw.min(aw.saturating_sub(px)), ph.min(ah.saturating_sub(py)));
        let k = shrink.max(1);
        let (ow, oh) = (pw / k, ph / k);
        let mut out_bytes = Vec::with_capacity(8 + (ow * oh * 4) as usize);
        out_bytes.extend_from_slice(&ow.to_le_bytes());
        out_bytes.extend_from_slice(&oh.to_le_bytes());
        for oy in 0..oh {
            for ox in 0..ow {
                let mut sum = [0u32; 4];
                for dy in 0..k {
                    for dx in 0..k {
                        let s = (((py + oy * k + dy) * aw + px + ox * k + dx) * 4) as usize;
                        for (c, v) in sum.iter_mut().enumerate() {
                            *v += u32::from(rgba[s + c]);
                        }
                    }
                }
                out_bytes.extend(sum.iter().map(|v| (v / (k * k)) as u8));
            }
        }
        let (pw, ph) = (ow, oh);
        std::fs::write(dir.join(format!("{out}.rgba")), &out_bytes).expect("atlas piece");
        println!("  {name}: {pw} x {ph} from {atlas}");
        written += 1;
    }
    written
}

/// RGBA texels `k` times smaller, box-averaged: (width, height, texels).
fn shrink_rgba(px: &[u8], w: usize, h: usize, k: usize) -> (usize, usize, Vec<u8>) {
    let k = k.max(1);
    let (ow, oh) = (w / k, h / k);
    let mut out = Vec::with_capacity(ow * oh * 4);
    for oy in 0..oh {
        for ox in 0..ow {
            let mut sum = [0u32; 4];
            for dy in 0..k {
                for dx in 0..k {
                    let s = ((oy * k + dy) * w + ox * k + dx) * 4;
                    for (c, v) in sum.iter_mut().enumerate() {
                        *v += u32::from(px[s + c]);
                    }
                }
            }
            out.extend(sum.iter().map(|v| (*v / (k * k) as u32) as u8));
        }
    }
    (ow, oh, out)
}

/// A bumper's button (a frame with a letter and a digit in it, "L1") as the letter alone,
/// centred in the frame: the frame's inside found on the middle row (where the frame's sides
/// stop), the marks inside it split into runs of columns (the letter, then the digit), all
/// cleared and the letter's run put back in the middle. False when it is not that shape.
fn only_first_letter(px: &mut [u8], w: usize, h: usize) -> bool {
    let a = |px: &[u8], x: usize, y: usize| px[(y * w + x) * 4 + 3];
    let solid = 128;
    let mid = h / 2;
    // The frame's sides on the middle row: the first solid run from each end.
    let Some(l0) = (0..w).find(|&x| a(px, x, mid) >= solid) else { return false };
    let Some(l1) = (l0..w).find(|&x| a(px, x, mid) < solid) else { return false };
    let Some(r0) = (0..w).rev().find(|&x| a(px, x, mid) >= solid) else { return false };
    let Some(r1) = (0..=r0).rev().find(|&x| a(px, x, mid) < solid) else { return false };
    // Its top and bottom in the middle column.
    let cx = (l1 + r1) / 2;
    let Some(t0) = (0..h).find(|&y| a(px, cx, y) >= solid) else { return false };
    let Some(t1) = (t0..h).find(|&y| a(px, cx, y) < solid) else { return false };
    let Some(b0) = (0..h).rev().find(|&y| a(px, cx, y) >= solid) else { return false };
    let Some(b1) = (0..=b0).rev().find(|&y| a(px, cx, y) < solid) else { return false };
    // The inside, kept clear of the frame's own glow.
    let pad = 6;
    let (x0, x1, y0, y1) = (l1 + pad, r1.saturating_sub(pad), t1 + pad, b1.saturating_sub(pad));
    if x0 >= x1 || y0 >= y1 {
        return false;
    }
    let marked = |px: &[u8], x: usize| (y0..=y1).any(|y| a(px, x, y) > 40);
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut x = x0;
    while x <= x1 {
        if marked(px, x) {
            let s = x;
            while x <= x1 && marked(px, x) {
                x += 1;
            }
            runs.push((s, x - 1));
        }
        x += 1;
    }
    // The frame's glow reaching in at either side is no mark.
    runs.retain(|&(s, e)| s > x0 && e < x1 && e - s >= 3);
    if runs.len() < 2 {
        return false;
    }
    let (s, e) = runs[0];
    let glyph: Vec<u8> = (y0..=y1).flat_map(|y| px[(y * w + s) * 4..(y * w + e + 1) * 4].to_vec()).collect();
    let gw = e + 1 - s;
    for y in y0..=y1 {
        for x in x0..=x1 {
            px[(y * w + x) * 4 + 3] = 0;
        }
    }
    let nx = (x0 + x1 + 1) / 2 - gw / 2;
    for (row, y) in (y0..=y1).enumerate() {
        let d = (y * w + nx) * 4;
        px[d..d + gw * 4].copy_from_slice(&glyph[row * gw * 4..(row + 1) * gw * 4]);
    }
    true
}

/// Writes a picture as `<name>.rgba`: width and height as little-endian u32s, the texels.
fn write_rgba(path: &std::path::Path, w: usize, h: usize, px: &[u8]) {
    let mut out = Vec::with_capacity(8 + px.len());
    out.extend((w as u32).to_le_bytes());
    out.extend((h as u32).to_le_bytes());
    out.extend_from_slice(px);
    std::fs::write(path, out).expect("pad button");
}

fn read_rgba(path: &std::path::Path) -> Option<(usize, usize, Vec<u8>)> {
    let b = std::fs::read(path).ok()?;
    let (w, h) = (u32::from_le_bytes(b.get(0..4)?.try_into().ok()?) as usize, u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize);
    Some((w, h, b.get(8..8 + w * h * 4)?.to_vec()))
}

/// How much of a button picture's height a button without the face buttons' `)` fills.
const SIGN_TALL: f32 = 0.74;

/// The picture with clear rows above and below, its drawing then `frac` of its height.
fn pad_tall(w: usize, h: usize, px: &[u8], frac: f32) -> (usize, usize, Vec<u8>) {
    let oh = ((h as f32 / frac).round() as usize).max(h);
    let top = (oh - h) / 2;
    let mut out = vec![0u8; w * oh * 4];
    out[top * w * 4..(top + h) * w * 4].copy_from_slice(px);
    (w, oh, out)
}

/// The lines a little thicker: each texel's cover at least most of its neighbours'.
fn bolden(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = px.to_vec();
    for y in 0..h {
        for x in 0..w {
            let mut a = px[(y * w + x) * 4 + 3] as f32;
            for (dx, dy, k) in [(-1i32, 0i32, 0.85f32), (1, 0, 0.85), (0, -1, 0.85), (0, 1, 0.85), (-1, -1, 0.55), (1, -1, 0.55), (-1, 1, 0.55), (1, 1, 0.55)] {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                    a = a.max(px[(ny as usize * w + nx as usize) * 4 + 3] as f32 * k);
                }
            }
            let o = (y * w + x) * 4;
            out[o..o + 3].copy_from_slice(&[255, 255, 255]);
            out[o + 3] = a as u8;
        }
    }
    out
}

/// The picture cut to what is drawn in it (a texel's cover over 16), one clear texel around.
fn trim_rgba(px: &[u8], w: usize, h: usize) -> (usize, usize, Vec<u8>) {
    let on = |x: usize, y: usize| px[(y * w + x) * 4 + 3] > 16;
    let (Some(y0), Some(y1)) = ((0..h).find(|&y| (0..w).any(|x| on(x, y))), (0..h).rev().find(|&y| (0..w).any(|x| on(x, y)))) else {
        return (w, h, px.to_vec());
    };
    let x0 = (0..w).find(|&x| (y0..=y1).any(|y| on(x, y))).unwrap_or(0);
    let x1 = (0..w).rev().find(|&x| (y0..=y1).any(|y| on(x, y))).unwrap_or(w - 1);
    let (x0, y0, x1, y1) = (x0.saturating_sub(1), y0.saturating_sub(1), (x1 + 1).min(w - 1), (y1 + 1).min(h - 1));
    let (tw, th) = (x1 + 1 - x0, y1 + 1 - y0);
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in y0..=y1 {
        out.extend_from_slice(&px[(y * w + x0) * 4..(y * w + x1 + 1) * 4]);
    }
    (tw, th, out)
}

/// A white picture `w` x `h` whose cover is how much of each texel `inside` holds (4 x 4
/// samples a texel; coordinates in texels, the texel's middle at +0.5).
fn draw_shape(w: usize, h: usize, inside: impl Fn(f32, f32) -> bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let mut n = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    if inside(x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0) {
                        n += 1;
                    }
                }
            }
            out.extend_from_slice(&[255, 255, 255, (n * 255 / 16) as u8]);
        }
    }
    out
}

/// Whether (x, y) is in a rectangle centred on (cx, cy), `hw` x `hh` to each side, its
/// corners rounded by `r`.
fn in_round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> bool {
    let (dx, dy) = ((x - cx).abs() - (hw - r), (y - cy).abs() - (hh - r));
    if dx <= 0.0 || dy <= 0.0 {
        return dx <= r && dy <= r;
    }
    dx * dx + dy * dy <= r * r
}

/// The pad's buttons the PlayStation Prompts atlas has no picture of, drawn in its manner
/// (white lines about a ninth of the height thick, tinted by the line's colour when drawn),
/// as tall as its trimmed face buttons. Our own drawings, not the console maker's.
fn own_buttons(dir: &std::path::Path) -> usize {
    let h = 36usize;
    let (hf, s) = (h as f32, 4.0f32);
    let c = hf * 0.5;
    let mut made = 0;
    // The d-pad: a cross's outline, the arms the hint names filled.
    let arm = 6.5f32;
    let plus = |x: f32, y: f32, a: f32, l: f32| ((x - c).abs() <= a && (y - c).abs() <= l) || ((y - c).abs() <= a && (x - c).abs() <= l);
    let outline = move |x: f32, y: f32| plus(x, y, arm, c - 0.5) && !plus(x, y, arm - s, c - 0.5 - s);
    for (name, lit) in [("dpad", 0u8), ("dpad_lr", 1), ("dpad_ud", 2)] {
        let px = draw_shape(h, h, |x, y| {
            outline(x, y) || (lit == 1 && (y - c).abs() <= arm && (x - c).abs() >= arm) || (lit == 2 && (x - c).abs() <= arm && (y - c).abs() >= arm)
        });
        let (pw, ph, px) = pad_tall(h, h, &px, SIGN_TALL);
        write_rgba(&dir.join(format!("{name}.rgba")), pw, ph, &px);
        made += 1;
    }
    // A stick: a ring and its cap.
    let px = draw_shape(h, h, |x, y| {
        let d = ((x - c).powi(2) + (y - c).powi(2)).sqrt();
        (d <= c - 0.5 && d >= c - 0.5 - s) || d <= c * 0.42
    });
    let (pw, ph, px) = pad_tall(h, h, &px, SIGN_TALL);
    write_rgba(&dir.join("stick.rgba"), pw, ph, &px);
    made += 1;
    // SELECT: the Vita's small oval button, filled, half as tall as the others.
    let w = (hf * 1.5) as usize;
    let px = draw_shape(w, h, |x, y| in_round_rect(x, y, w as f32 * 0.5, c, w as f32 * 0.5 - 0.5, hf * 0.27, hf * 0.27));
    let (pw, ph, px) = pad_tall(w, h, &px, SIGN_TALL);
    write_rgba(&dir.join("select.rgba"), pw, ph, &px);
    made += 1;
    // The rear touch pad: the console seen from the back (a wide body with round ends),
    // its pad filled in the middle.
    let w = (hf * 2.0) as usize;
    let (cx, bw, bh) = (w as f32 * 0.5, w as f32 * 0.5 - 0.5, c - 3.5);
    let px = draw_shape(w, h, |x, y| {
        let body = in_round_rect(x, y, cx, c, bw, bh, bh * 0.85) && !in_round_rect(x, y, cx, c, bw - s * 0.8, bh - s * 0.8, bh * 0.85 - s * 0.8);
        body || in_round_rect(x, y, cx, c, bw * 0.48, bh * 0.52, 3.0)
    });
    let (pw, ph, px) = pad_tall(w, h, &px, SIGN_TALL);
    write_rgba(&dir.join("reartouch.rgba"), pw, ph, &px);
    made += 1;
    // L/R: the two bumpers' pictures side by side.
    if let (Some((lw, lh, l)), Some((rw, rh, r))) = (read_rgba(&dir.join("l.rgba")), read_rgba(&dir.join("r.rgba"))) {
        let (gap, oh) = (3usize, lh.max(rh));
        let ow = lw + gap + rw;
        let mut out = vec![0u8; ow * oh * 4];
        for (pw, ph, px, at) in [(lw, lh, &l, 0usize), (rw, rh, &r, lw + gap)] {
            let top = (oh - ph) / 2;
            for y in 0..ph {
                out[((top + y) * ow + at) * 4..((top + y) * ow + at + pw) * 4].copy_from_slice(&px[y * pw * 4..(y + 1) * pw * 4]);
            }
        }
        write_rgba(&dir.join("lr.rgba"), ow, oh, &out);
        made += 1;
    }
    made
}

/// Fallout 3's own menu art (`--f3`): read from Fallout 3's archives as TTW installs them
/// (`Fallout3 - *.bsa`) before the load order's winner, which is TTW's or New Vegas's where
/// both have the same file. Every choice is printed with where it came from.
struct F3Art {
    own: fnv_vfs::Vfs,
    /// Load-order indices of Fallout 3 and its add-ons; of New Vegas's plugins (those
    /// before Fallout3.esm).
    fo3: Vec<u8>,
    nv: Vec<u8>,
}

impl F3Art {
    const PLUGINS: [&'static str; 6] = ["fallout3.esm", "anchorage.esm", "thepitt.esm", "brokensteel.esm", "pointlookout.esm", "zeta.esm"];

    fn open(data: &std::path::Path, order: &[String], names: &[&str]) -> F3Art {
        let mine: Vec<String> = order.iter().filter(|n| n.to_ascii_lowercase().starts_with("fallout3 - ")).cloned().collect();
        println!("Fallout 3 only: Fallout 3's own archives read first: {}", mine.join(", "));
        let own = fnv_vfs::Vfs::open(data, &mine).expect("Fallout 3's archives");
        let lower: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
        let first = lower.iter().position(|n| n == "fallout3.esm").unwrap_or(lower.len());
        let fo3 = (0..lower.len()).filter(|&i| Self::PLUGINS.contains(&lower[i].as_str())).map(|i| i as u8).collect();
        let nv = (0..first).map(|i| i as u8).collect();
        F3Art { own, fo3, nv }
    }

    fn is_fo3(&self, id: u32) -> bool {
        self.fo3.contains(&((id >> 24) as u8))
    }

    fn is_nv(&self, id: u32) -> bool {
        self.nv.contains(&((id >> 24) as u8))
    }

    /// `path` from Fallout 3's own archives (not a loose file over them).
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.own.read_archived(path).and_then(|r| r.ok())
    }

    /// The first of `found` (normalised paths) Fallout 3's archives hold, else the first
    /// whose path names Fallout 3; each candidate printed.
    fn pick(&self, what: &str, found: &[String], all: &fnv_vfs::Vfs) -> Option<Vec<u8>> {
        for p in found {
            println!("  {what} candidate: {p} (from {})", all.source_of(p).unwrap_or("?"));
        }
        if let Some((p, b)) = found.iter().find_map(|p| self.read(p).map(|b| (p, b))) {
            println!("  {what}: {p}, Fallout 3's own");
            return Some(b);
        }
        let named = found.iter().find(|p| p.contains("fo3") || p.contains("fallout3") || p.contains("fallout 3"))?;
        println!("  {what}: {named}, by its name");
        all.read(named).and_then(|r| r.ok())
    }

    /// Fallout 3's stand-by screen ("Please Stand By") or its menu's own picture (the power
    /// armour), looked for by name in Fallout 3's archives, then in all; every picture of
    /// the interface's `main` folder is printed, to name them should these miss.
    fn menu_picture(&self, all: &fnv_vfs::Vfs, what: &str) -> Option<Vec<u8>> {
        let standby = what.starts_with("stand");
        let fits = |p: &str| {
            p.starts_with("textures\\interface\\")
                && p.ends_with(".dds")
                && if standby {
                    ["standby", "stand_by", "pleasestand", "please_stand", "testpattern", "test_pattern"].iter().any(|k| p.contains(k))
                } else {
                    p.contains("\\main\\") && ["background", "_bg", "main_menu", "mainmenu", "menu_bg"].iter().any(|k| p.contains(k))
                }
        };
        if standby {
            for p in self.own.paths(|p| p.starts_with("textures\\interface\\main\\")) {
                println!("  Fallout 3's interface\\main: {p}");
            }
        }
        let mut found = self.own.paths(&fits);
        found.extend(all.paths(&fits));
        found.dedup();
        self.pick(what, &found, all).or_else(|| {
            let p = found.first()?;
            println!("  {what}: {p} (from {})", all.source_of(p).unwrap_or("?"));
            all.read(p).and_then(|r| r.ok())
        })
    }

    /// The menu's title picture: `main_title.dds` as Fallout 3's archives hold it, else a
    /// title or logo picture of the menu's that names Fallout 3.
    fn title(&self, all: &fnv_vfs::Vfs) -> Option<Vec<u8>> {
        let mut found: Vec<String> = vec!["textures\\interface\\main\\main_title.dds".into()];
        found.extend(self.own.paths(|p| p.starts_with("textures\\interface\\") && p.ends_with(".dds") && (p.contains("title") || p.contains("logo"))));
        found.extend(all.paths(|p| p.starts_with("textures\\interface\\") && p.ends_with(".dds") && (p.contains("title") || p.contains("logo"))));
        found.dedup();
        let got = self.pick("menu title", &found, all);
        if got.is_none() {
            println!("  menu title: no Fallout 3 one found, the install's is used");
        }
        got
    }

    /// The menu's music: Fallout 3's main title track, from its archives or a loose file
    /// whose path names Fallout 3.
    fn theme(&self, all: &fnv_vfs::Vfs, data: &std::path::Path) -> Option<Vec<u8>> {
        let is_theme = |p: &str| p.contains("maintitle") || p.contains("main_title") || p.contains("main title");
        let mut found: Vec<String> = vec!["music\\special\\maintitle.mp3".into()];
        found.extend(self.own.paths(|p| is_theme(p) && !p.starts_with("textures")));
        found.extend(all.paths(|p| is_theme(p) && !p.starts_with("textures")));
        found.dedup();
        if let Some(b) = self.pick("menu music", &found, all) {
            return Some(b);
        }
        // Loose under Data\Music, which the archives' index may not name.
        let music = data.join("Music");
        let mut stack = vec![music.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                // Its path under Music only (the cooker's own folder may name Fallout 3).
                let l = p.strip_prefix(&music).unwrap_or(&p).to_string_lossy().to_ascii_lowercase();
                if p.is_dir() {
                    stack.push(p);
                } else if is_theme(&l) && (l.contains("fo3") || l.contains("fallout3") || l.contains("fallout 3")) {
                    println!("  menu music: {}, loose, by its name", p.display());
                    return std::fs::read(&p).ok();
                }
            }
        }
        println!("  menu music: no Fallout 3 track found, the install's is used");
        None
    }
}

fn cook_credits(data: &std::path::Path, out: &std::path::Path, vfs: &fnv_vfs::Vfs) -> std::io::Result<()> {
    let text = fnv_util::text::decode(&std::fs::read(data.join("Credits.txt"))?);
    std::fs::create_dir_all(out)?;
    std::fs::write(out.join("credits.txt"), text)?;
    let mut pictures = 0;
    for name in ["falloutlogo.dds", "thirdpartylogos.dds"] {
        if let Some(Ok(bytes)) = vfs.read(&format!("textures\\interface\\credits\\{name}")) {
            std::fs::write(out.join(name), bytes)?;
            pictures += 1;
        }
    }
    println!("Credits: {pictures} pictures and credits.txt in {}", out.display());
    Ok(())
}

/// The Pip-Boy's own pictures (`--pipboy-art`): the Vault Boy of the condition page
/// (`textures\interface\stats`: his parts, whole and broken, and his faces) as
/// `ui/vb_*.dds`, and the brackets beside his parts, which are V.A.T.S.'s, in `ui/hud`. Only
/// these files are written: the menu's art stays as it is.
fn cook_pipboy_art(ui: &std::path::Path, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> std::io::Result<()> {
    std::fs::create_dir_all(ui.join("hud"))?;
    let (mut wrote, mut all) = (0, 0);
    let mut one = |from: String, to: std::path::PathBuf| -> std::io::Result<()> {
        all += 1;
        match read(&from) {
            Some(b) => {
                std::fs::write(to, b)?;
                wrote += 1;
            }
            None => println!("  missing: {from}"),
        }
        Ok(())
    };
    for part in ["head", "torso", "left_arm", "right_arm", "left_leg", "right_leg"] {
        for n in [part.to_string(), format!("{part}_broken")] {
            one(format!("textures\\interface\\stats\\{n}.dds"), ui.join(format!("vb_{n}.dds")))?;
        }
    }
    for k in 0..5 {
        one(format!("textures\\interface\\stats\\face_{k:02}.dds"), ui.join(format!("vb_face_{k:02}.dds")))?;
    }
    for n in ["head", "left", "right"] {
        one(format!("textures\\interface\\vats\\vats_{n}_divider.dds"), ui.join("hud").join(format!("vats_{n}.dds")))?;
    }
    println!("Pip-Boy: {wrote} of {all} pictures of the condition page in {}", ui.display());
    Ok(())
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // --f3 (the F3 profile, `nvv-cooker --f3-only`): Fallout 3's own menu and loading
    // screens, not Tale of Two Wastelands' or New Vegas's (`F3Art`).
    let f3 = args.iter().any(|a| a == "--f3");
    let args: Vec<String> = args.into_iter().filter(|a| a != "--f3").collect();
    if args.len() < 3 {
        eprintln!("usage: nvv-loading <Data dir> <cooked dir> [--menu <schema dir> | --credits-only | --pipboy-art] <plugin>...");
        std::process::exit(2);
    }
    let data = std::path::PathBuf::from(&args[0]);
    let out = std::path::PathBuf::from(&args[1]).join("ui").join("loading");
    let credits_only = args[2] == "--credits-only";
    let (menu_schema, rest) = match args.get(2).map(|s| s.as_str()) {
        Some("--menu") => (args.get(3).cloned(), &args[4..]),
        Some("--credits-only" | "--pipboy-art") => (None, &args[3..]),
        _ => (None, &args[2..]),
    };
    let names: Vec<&str> = rest.iter().map(|s| s.as_str()).collect();
    let order = fnv_vfs::Vfs::archive_order(&data, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &names);
    let vfs = fnv_vfs::Vfs::open(&data, &order).expect("archives");
    let f3art = f3.then(|| F3Art::open(&data, &order, &names));
    // A second source: the player's own Fallout 3 install, given by `NVV_F3DATA` (the
    // Fallout3vitas cooker finds it and passes it). Tale of Two Wastelands does not carry
    // everything of Fallout 3's — its welcome screens are missing, as its stand-by screen
    // always was, and Fallout 3's menu theme is a loose file under `Music\` that is in no
    // archive at all, so a TTW cook would otherwise take New Vegas's [owner 2026-12-19].
    let f3data = std::env::var_os("NVV_F3DATA").map(std::path::PathBuf::from).filter(|p| p.is_dir());
    let f3vfs = f3data.as_ref().and_then(|d| {
        let own = fnv_vfs::Vfs::archive_order(d, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &["Fallout3.esm"]);
        match fnv_vfs::Vfs::open(d, &own) {
            Ok(v) => {
                println!("Fallout 3 install also read: {}", d.display());
                Some(v)
            }
            Err(e) => {
                println!("Fallout 3 install at {} could not be read ({e}); carrying on without it", d.display());
                None
            }
        }
    });
    if args[2] == "--pipboy-art" {
        // The load order's own first, then the player's Fallout 3.
        let read = |p: &str| [Some(&vfs), f3vfs.as_ref()].into_iter().flatten().find_map(|v| v.read(p).and_then(|r| r.ok()));
        cook_pipboy_art(out.parent().expect("ui"), &read).expect("the Pip-Boy's pictures");
        return;
    }
    let credits = out.with_file_name("credits");
    if credits_only {
        cook_credits(&data, &credits, &vfs).expect("prepare credits");
        return;
    }
    if data.join("Credits.txt").is_file() {
        cook_credits(&data, &credits, &vfs).expect("prepare credits");
    }
    std::fs::create_dir_all(&out).expect("ui/loading");
    // The pictures of a cook before go first (a profile's set is not another's).
    for e in std::fs::read_dir(&out).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        if n.starts_with("screen") && n.ends_with(".dds") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mut screens = 0;
    // Fallout 3 only: no New Vegas desktops (Fallout 3 has none of its own): its loading
    // screens' pictures stand in, as the menu's slides below (2026-12-15).
    for i in (1..=30).filter(|_| f3art.is_none()) {
        let path = format!("textures\\interface\\loading\\loading_desktop{i:02}.dds");
        let own = f3art.as_ref().and_then(|a| a.read(&path));
        if let Some(Ok(bytes)) = own.map(Ok).or_else(|| vfs.read(&path)) {
            screens += 1;
            std::fs::write(out.join(format!("screen{screens:02}.dds")), &bytes).expect("screen");
        }
    }
    let icon = match vfs.read("textures\\interface\\loading\\glow_loading_vdsgsymbol.dds") {
        Some(Ok(bytes)) => {
            std::fs::write(out.join("icon.dds"), &bytes).expect("icon");
            true
        }
        _ => false,
    };
    // The roulette that turns while the game loads: the loading menu's `loading_pinwheel`
    // (`meshes\interface\circular loading\loading01.nif`) draws these three on its wheel,
    // its ball and the bars at its sides.
    let mut roulette = 0;
    for part in ["wheel", "ball", "bars"] {
        if let Some(Ok(bytes)) = vfs.read(&format!("textures\\interface\\loading\\load_roulette_{part}.dds")) {
            std::fs::write(out.join(format!("roulette_{part}.dds")), &bytes).expect("roulette");
            roulette += 1;
        }
    }
    println!("loading roulette: {roulette} of 3 pictures");
    // The HUD's pictures (NVForever hud.md §2-§4: the brackets, a bar's tick, the compass
    // strip, the condition's arrows, the crosshair), the pause screen (NVForever
    // pause.rs: `pausescreen01.dds`) and the Sleep / Wait menu's slider (wait-menu.md §2:
    // `wait_meter.dds`), into <cooked>/ui/hud/.
    let hud = std::path::PathBuf::from(&args[1]).join("ui").join("hud");
    std::fs::create_dir_all(&hud).expect("ui/hud");
    let mut pictures = 0;
    for (src, name) in [
        ("textures\\interface\\hud\\glow_hud_left_seperatorglow.dds", "left_bracket.dds"),
        ("textures\\interface\\hud\\glow_hud_right_seperatorglow.dds", "right_bracket.dds"),
        ("textures\\interface\\hud\\hud_tick_mark.dds", "tick.dds"),
        ("textures\\interface\\hud\\glow_hud_comp_direction_strip.dds", "compass.dds"),
        ("textures\\interface\\shared\\arrow\\repair_meter_pips.dds", "cnd_arrows.dds"),
        ("textures\\interface\\hud\\glow_crosshair.dds", "crosshair.dds"),
        ("textures\\interface\\pause\\pausescreen01.dds", "pause.dds"),
        ("textures\\interface\\wait\\wait_meter.dds", "wait_meter.dds"),
        // The container, barter and quantity menus' pictures (NVForever barter-menu.md §1,
        // §7): the headings' and the meter's arrows, the caps flow's two arrows, the item
        // arrow between the container menu's halves.
        ("textures\\interface\\main\\main_arrow_left.dds", "arrow_left.dds"),
        ("textures\\interface\\main\\main_arrow_right.dds", "arrow_right.dds"),
        ("textures\\interface\\barter\\barter_arrow_buy.dds", "caps_buy.dds"),
        ("textures\\interface\\barter\\barter_arrow_sell.dds", "caps_sell.dds"),
        ("textures\\interface\\shared\\arrow\\left.dds", "item_left.dds"),
        ("textures\\interface\\shared\\arrow\\right.dds", "item_right.dds"),
        // The compass's marks and the enemy's health bracket (NVForever hud.md §8, §11): an
        // actor's tick, a place not yet found and one found, the quest target, the player's
        // own marker, the bracket under the enemy's ticks.
        ("textures\\interface\\hud\\glow_hud_tick_mark.dds", "compass_tick.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_landmark.dds", "compass_landmark.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_landmark_discovered.dds", "compass_found.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_objective_marker.dds", "compass_quest.dds"),
        ("textures\\interface\\hud\\glow_hud_compass_pc_marker.dds", "compass_player.dds"),
        ("textures\\interface\\hud\\glow_enemy_health_seperator.dds", "enemy_bracket.dds"),
        // V.A.T.S.'s pictures (menus\vats_menu.xml): a body part's bracket by its side
        // (right, left, chest, head) and its shadow, the queue's divider.
        ("textures\\interface\\vats\\vats_right_divider.dds", "vats_right.dds"),
        ("textures\\interface\\vats\\vats_left_divider.dds", "vats_left.dds"),
        ("textures\\interface\\vats\\vats_chest_divider.dds", "vats_chest.dds"),
        ("textures\\interface\\vats\\vats_head_divider.dds", "vats_head.dds"),
        ("textures\\interface\\vats\\vats_right_divider_shadow.dds", "vats_right_shadow.dds"),
        ("textures\\interface\\vats\\vats_left_divider_shadow.dds", "vats_left_shadow.dds"),
        ("textures\\interface\\vats\\vats_chest_divider_shadow.dds", "vats_chest_shadow.dds"),
        ("textures\\interface\\vats\\vats_head_divider_shadow.dds", "vats_head_shadow.dds"),
        ("textures\\interface\\vats\\glow_vats_queue_divider.dds", "vats_queue.dds"),
        ("textures\\interface\\barter\\barter_arrow_sell_on.dds", "caps_sell_on.dds"),
        ("textures\\interface\\barter\\barter_arrow_buy_on.dds", "caps_buy_on.dds"),
        // The radiation meter (NVForever radiation.md §6): its bracket and pointer.
        ("textures\\interface\\hud\\glow_messages_radiation_seperator_right.dds", "rad_bracket.dds"),
        ("textures\\interface\\hud\\glow_messages_radiation_seperator_arrow.dds", "rad_pointer.dds"),
    ] {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(hud.join(name), &bytes).expect("hud picture");
                pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("HUD, pause, wait, item menu, compass V.A.T.S. and radiation pictures: {pictures} of 33");
    // The Pip-Boy map's pictures (NVForever pipboy.md §5.3): a marker type's icon and its
    // inverted form (under the highlight box), the undiscovered one, the player's arrow and
    // the highlight box's dot, into <cooked>/ui/map/ as `icon_<type>.dds`,
    // `icon_<type>_inv.dds` (type 1 City … 14 Vault, 0 undiscovered), `cursor.dds`,
    // `node.dds`.
    let map = std::path::PathBuf::from(&args[1]).join("ui").join("map");
    std::fs::create_dir_all(&map).expect("ui/map");
    let kinds = ["undiscovered", "city", "settlement", "encampment", "natural_landmark", "cave", "factory", "monument", "military", "office", "ruins_town", "ruins_urban", "ruins_sewer", "metro", "vault"];
    let mut map_pictures = 0;
    let mut wanted = Vec::new();
    for (k, kind) in kinds.iter().enumerate() {
        wanted.push((format!("textures\\interface\\icons\\world map\\icon_map_{kind}.dds"), format!("icon_{k}.dds")));
        wanted.push((format!("textures\\interface\\icons\\world map\\inverted\\icon_map_{kind}_inverted.dds"), format!("icon_{k}_inv.dds")));
    }
    wanted.push(("textures\\interface\\icons\\misc\\glow_cursor.dds".into(), "cursor.dds".into()));
    wanted.push(("textures\\interface\\worldmap\\waypoint_node.dds".into(), "node.dds".into()));
    // The dotted way to a quest target (outdoors, indoors) and the local map's door.
    wanted.push(("textures\\interface\\worldmap\\waypoint_path.dds".into(), "path.dds".into()));
    wanted.push(("textures\\interface\\worldmap\\waypoint_path_interior.dds".into(), "path_interior.dds".into()));
    wanted.push(("textures\\interface\\icons\\world map\\icon_map_door.dds".into(), "door.dds".into()));
    for (src, name) in &wanted {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(map.join(name), &bytes).expect("map picture");
                map_pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("map pictures: {map_pictures} of {}", wanted.len());
    // The companion wheel's pictures (NVForever companion-wheel.md §1, §2: the matte, the
    // pie, the eight slices, the commands' icons off and on), into <cooked>/ui/wheel/.
    let wheel = std::path::PathBuf::from(&args[1]).join("ui").join("wheel");
    std::fs::create_dir_all(&wheel).expect("ui/wheel");
    let mut wheel_names: Vec<String> = vec!["hud_comp_bkg".into(), "hud_comp_pie".into()];
    wheel_names.extend((1..=8).map(|k| format!("hud_comp_slice{k}")));
    for icon in ["peaceful", "aggressive", "stimpack", "follow", "stay", "talk", "stepback", "stayclose", "stayfar", "inven", "melee", "ranged"] {
        wheel_names.push(format!("comp_{icon}_off"));
        wheel_names.push(format!("comp_{icon}_on"));
    }
    let mut wheel_pictures = 0;
    for n in &wheel_names {
        match vfs.read(&format!("textures\\interface\\companion_wheel\\{n}.dds")) {
            Some(Ok(bytes)) => {
                std::fs::write(wheel.join(format!("{n}.dds")), &bytes).expect("wheel picture");
                wheel_pictures += 1;
            }
            _ => println!("  missing: companion_wheel/{n}.dds"),
        }
    }
    println!("companion wheel pictures: {wheel_pictures} of {}", wheel_names.len());
    // The hotkeys menu's pictures (nvv_game::hotkeys; documented: `menus\prefabs\hotkeys.xml`,
    // `hotkey.xml`): the compass rose, a key's frame and selection, the type icons, into
    // <cooked>/ui/hotkeys/ (about 0.1 MiB). Without them the menu draws its own frames and
    // the icons' letters.
    let hotkeys = std::path::PathBuf::from(&args[1]).join("ui").join("hotkeys");
    std::fs::create_dir_all(&hotkeys).expect("ui/hotkeys");
    let mut hotkey_wanted: Vec<(String, String)> = ["hot_keys_rose", "hot_keys_box", "hot_keys_selection"]
        .iter()
        .map(|n| (format!(r"textures\interface\hotkeys\{n}.dds"), format!("{n}.dds")))
        .collect();
    for icon in nvv_game::hotkeys::Icon::ALL {
        if let Some(f) = icon.file() {
            hotkey_wanted.push((format!(r"textures\interface\icons\typeicons\hot_keys_icon_{f}.dds"), format!("hot_keys_icon_{f}.dds")));
        }
    }
    let mut hotkey_pictures = 0;
    for (src, name) in &hotkey_wanted {
        match vfs.read(src) {
            Some(Ok(bytes)) => {
                std::fs::write(hotkeys.join(name), &bytes).expect("hotkeys picture");
                hotkey_pictures += 1;
            }
            _ => println!("  missing: {src}"),
        }
    }
    println!("hotkeys menu pictures: {hotkey_pictures} of {}", hotkey_wanted.len());
    // The corner messages' bracket and default icon, pieces of the interface's shared atlas
    // (NVForever corner-messages.md §2.1, §2.2, §5), cut out as `<name>.rgba` (width and
    // height, little-endian u32s, then the RGBA texels).
    let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_messages_seperator_left.dds", "message_bracket"), ("glow_message_vaultboy_neutral.dds", "message_icon")]);
    println!("corner message pictures: {cut} of 2");
    // The crosshair over something to use: the same arrows in a box open at the top and
    // bottom, `[> <]` (NVForever reticle.md §2-§3), a piece of the same atlas.
    let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_crosshair_filled.dds", "crosshair_filled")]);
    println!("filled crosshair: {cut} of 1");
    // The pad's buttons for the key hints, from the PlayStation Prompts mod's copy of the
    // shared atlas (Nexus Mods 86805, the player's own download: `NVV_PROMPTS_ATLAS`, its
    // `textures\interface\interfaceshared0.dds`): the pieces the original draws its pad's
    // hints with, `glow_general_button_*`, there as the PlayStation's, each with its `)`.
    // Without it the hints stay words. When the variable is not set, the copy is looked for
    // beside the cooked folder: `<cooked>/../newvitas-mods/playstation-prompts/interfaceshared0.dds`.
    let buttons = std::path::PathBuf::from(&args[1]).join("ui").join("buttons");
    let beside = std::path::Path::new(&args[1]).parent().map(|p| p.join("newvitas-mods").join("playstation-prompts").join("interfaceshared0.dds")).filter(|p| p.exists());
    let prompts = std::env::var_os("NVV_PROMPTS_ATLAS").map(std::path::PathBuf::from).or(beside);
    match prompts.map(std::fs::read) {
        Some(Ok(atlas)) => {
            std::fs::create_dir_all(&buttons).expect("ui/buttons");
            let pieces = [
                ("glow_general_button_a.dds", "cross"),
                ("glow_general_button_b.dds", "circle"),
                ("glow_general_button_x.dds", "square"),
                ("glow_general_button_y.dds", "triangle"),
                ("glow_general_button_lb.dds", "l"),
                ("glow_general_button_rb.dds", "r"),
                ("glow_general_button_start.dds", "start"),
            ];
            // The original atlas is 1024 wide: a bigger copy is shrunk back to that.
            let shrink = fnv_dds::DdsHeader::parse(&atlas).map_or(1, |h| (h.level_dims(0).0 / 1024).max(1));
            // Cut whole, the Vita's L and R made from L1 and R1 (the 1 taken out, the letter
            // centred in its frame), then shrunk.
            let cut = cut_atlas_from(&vfs, &buttons, &pieces, Some(&atlas), 1);
            for (_, name) in pieces {
                let file = buttons.join(format!("{name}.rgba"));
                let Ok(bytes) = std::fs::read(&file) else { continue };
                let (w, h) = (u32::from_le_bytes(bytes[0..4].try_into().unwrap()), u32::from_le_bytes(bytes[4..8].try_into().unwrap()));
                let mut px = bytes[8..].to_vec();
                if name == "l" || name == "r" {
                    let moved = only_first_letter(&mut px, w as usize, h as usize);
                    println!("  {name}: the 1 taken out, the letter centred: {moved}");
                }
                let (sw, sh, small) = shrink_rgba(&px, w as usize, h as usize, shrink as usize);
                // Thicker lines and the empty margin cut off: drawn as tall as a capital
                // letter their thin lines and the padding around them left a speck.
                let bold = bolden(&small, sw, sh);
                let (tw, th, trimmed) = trim_rgba(&bold, sw, sh);
                // The face buttons' `)` stands taller than their sign: the others are given
                // room above and below so that each sign comes out about as tall.
                let (tw, th, trimmed) = if matches!(name, "l" | "r" | "start") { pad_tall(tw, th, &trimmed, SIGN_TALL) } else { (tw, th, trimmed) };
                write_rgba(&file, tw, th, &trimmed);
            }
            println!("pad buttons (PlayStation Prompts): {cut} of {}", pieces.len());
            // The buttons the mod has no picture for, drawn here: the Vita's rear touch pad,
            // the d-pad (its left and right or up and down lit), a stick, SELECT, and L and R
            // side by side.
            let own = own_buttons(&buttons);
            println!("pad buttons of our own: {own}");
        }
        Some(Err(e)) => println!("pad buttons: NVV_PROMPTS_ATLAS unreadable: {e}"),
        None => println!("pad buttons: no NVV_PROMPTS_ATLAS, the hints stay words"),
    }
    // A place not yet found: not loose in the archives, a piece of the shared atlas.
    if !hud.join("compass_landmark.dds").exists() {
        let cut = cut_atlas_pieces(&vfs, &hud, &[("glow_hud_compass_landmark.dds", "compass_landmark")]);
        println!("compass landmark from the atlas: {cut} of 1");
    }
    // The terminals' hacking game takes its words from the game's own list.
    match vfs.read("menus\\falloutdict.txt") {
        Some(Ok(bytes)) => {
            std::fs::write(out.parent().expect("ui").join("falloutdict.txt"), &bytes).expect("falloutdict");
            println!("hacking words: {} bytes", bytes.len());
        }
        _ => println!("hacking words: menus\\falloutdict.txt not found"),
    }
    // The loading screens' texts (LSCR DESC), the last definition of each winning.
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let mut tips: std::collections::BTreeMap<u32, String> = Default::default();
    for (pi, p) in lo.plugins.iter().enumerate() {
        fnv_esm::raw::visit_records(&p.nodes[1..], &mut |r: &fnv_esm::Record, _stack: &[&fnv_esm::GroupHeader]| {
            if &r.header.sig != b"LSCR" {
                return;
            }
            let Some(id) = lo.to_global(pi, r.header.form_id) else { return };
            if f3art.as_ref().is_some_and(|a| !a.is_fo3(id)) {
                return;
            }
            let Ok(subs) = r.subrecords() else { return };
            let text = subs.iter().find(|s| &s.sig == b"DESC").map(|s| nvv_cooked::text::decode_z(&s.data).split_whitespace().collect::<Vec<_>>().join(" "));
            match text.filter(|t| !t.is_empty()) {
                Some(t) => {
                    tips.insert(id, t);
                }
                None => {
                    tips.remove(&id);
                }
            }
        });
    }
    let text: String = tips.values().map(|t| format!("{t}\n")).collect();
    std::fs::write(out.join("tips.txt"), &text).expect("tips.txt");
    cook_icons(&vfs, &lo, &out.parent().expect("ui").join("icons"));
    println!("loading screens: {screens} pictures, icon {icon}, {} texts", tips.len());
    if let Some(schema_dir) = menu_schema {
        let schema = fnv_esm::Schema::load_dir(std::path::Path::new(&schema_dir)).expect("schema");
        let menu = out.parent().expect("ui").join("menu");
        std::fs::create_dir_all(&menu).expect("ui/menu");
        let mut all = fnv_world::loadscreen::load_screens(&lo, &schema);
        if let Some(a) = &f3art {
            // Fallout 3's own screens, and those TTW places somewhere (the Capital Wasteland's
            // places; the Mojave's are never reached): no New Vegas screen for anywhere.
            let before = all.len();
            all.retain(|sc| a.is_fo3(sc.form_id) || (!a.is_nv(sc.form_id) && !sc.locations.is_empty()));
            println!("Fallout 3 only: {} of {before} loading screens kept", all.len());
        }
        // The screens with the places each belongs to (LSCR LNAM), so the game shows the
        // Capital Wasteland's tips there and the Mojave's in the Mojave, as the original
        // picks them (fnv_world::loadscreen::choose): `screens.txt`, a line a screen:
        // `<FormID>\t<EDID>\t<places>\t<text>`, the places `D<id>` (a cell or a
        // worldspace) or `G<world>:<x>:<y>` (a grid square) by commas, `-` for anywhere.
        let mut lines = String::new();
        for sc in all.iter().filter(|sc| !sc.text.trim().is_empty()) {
            let places: Vec<String> = sc
                .locations
                .iter()
                .map(|l| match *l {
                    fnv_world::loadscreen::ScreenLocation::Direct(id) => format!("D{id:08X}"),
                    fnv_world::loadscreen::ScreenLocation::Grid { world, x, y } => format!("G{world:08X}:{x}:{y}"),
                })
                .collect();
            let text = sc.text.split_whitespace().collect::<Vec<_>>().join(" ");
            lines += &format!("{:08X}\t{}\t{}\t{}\n", sc.form_id, sc.edid.as_deref().unwrap_or("-"), if places.is_empty() { "-".to_string() } else { places.join(",") }, text);
        }
        std::fs::write(out.join("screens.txt"), &lines).expect("screens.txt");
        println!("loading screens with their places: {} (screens.txt)", lines.lines().count());
        // Fallout 3's menu shows its own screens for anywhere (none is flagged for the menu);
        // TTW's flagged ones are its own billboards.
        let pictures = match &f3art {
            Some(a) => {
                let own: Vec<_> = all.iter().filter(|sc| a.is_fo3(sc.form_id)).cloned().collect();
                fnv_world::loadscreen::main_menu_pictures(&own)
            }
            None => fnv_world::loadscreen::main_menu_pictures(&all),
        };
        println!("main menu: {} loading screens flagged Displays In Main Menu of {}", all.iter().filter(|s| s.main_menu).count(), all.len());
        // The slides of a cook before go first (a profile's set is not another's: the F3
        // cook's own over TTW's left TTW's beyond them, 2026-12-14).
        for e in std::fs::read_dir(&menu).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            if n.starts_with("slide") && n.ends_with(".dds") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let mut slides = 0;
        for p in &pictures {
            let p = p.to_ascii_lowercase().replace('/', "\\");
            let path = format!("textures\\{}", p.trim_start_matches("textures\\"));
            let own = f3art.as_ref().and_then(|a| a.read(&path));
            match own.map(Ok).or_else(|| vfs.read(&path)) {
                Some(Ok(bytes)) => {
                    slides += 1;
                    std::fs::write(menu.join(format!("slide{slides:02}.dds")), &bytes).expect("slide");
                    println!("  slide{slides:02}: {path} ({} bytes)", bytes.len());
                }
                _ => println!("  missing: {path}"),
            }
        }
        if f3art.is_some() {
            let mut n = 0;
            for k in 1..=slides.min(30) {
                if let Ok(b) = std::fs::read(menu.join(format!("slide{k:02}.dds"))) {
                    n += 1;
                    let _ = std::fs::write(out.join(format!("screen{n:02}.dds")), b);
                }
            }
            println!("  Fallout 3 only: the loading screens show the menu's {n} slides (Fallout 3's own pictures)");
        }
        // Fallout 3's own start: its "Please Stand By" screen first, then the menu over its
        // own picture (not the loading screens' slideshow). Kept elsewhere than the loading
        // screens; written only for the F3 cook (and an earlier cook's taken away).
        for n in ["standby.dds", "background.dds"] {
            let _ = std::fs::remove_file(menu.join(n));
        }
        if let Some(a) = &f3art {
            // A picture of the player's own beside the profile's cooked folder goes first
            // (`profiles/F3/menu-art/standby.dds`: Fallout 3's stand-by screen is in none of
            // TTW's archives, 2026-12-14).
            let mine = std::path::Path::new(&args[1]).parent().map(|p| p.join("menu-art"));
            // A picture of the player's own beside the cooked folder
            // (`profiles/F3/menu-art/`) comes first [owner 2026-12-19: "lets go back to my
            // stand by and backround images for the menu"]. Fallout 3's own, which
            // `sMainMenuBackground=main_background` names, is a bare plate the menu
            // recolours green, and stands in when the player has none of their own.
            for (what, file) in [("stand-by screen", "standby.dds"), ("menu picture", "background.dds")] {
                let spare = (file == "background.dds")
                    .then(|| f3vfs.as_ref().and_then(|v| v.read("textures\\interface\\main\\main_background.dds")))
                    .flatten()
                    .and_then(|r| r.ok());
                let (from, bytes) = match mine.as_ref().and_then(|d| std::fs::read(d.join(file)).ok()) {
                    Some(b) => ("menu-art/ (the player's own)", Some(b)),
                    None => match a.menu_picture(&vfs, what) {
                        Some(b) => ("the game's archives", Some(b)),
                        None => ("Fallout 3's own main_background.dds", spare),
                    },
                };
                match bytes {
                    Some(b) => {
                        let ok = std::fs::write(menu.join(file), b).is_ok();
                        println!("  {what}: {from} -> ui/menu/{file} written {ok}");
                        // Fallout 3's own is a bare plate the menu recolours green; a picture
                        // of the player's own already has its colours and must be left alone.
                        // The menu cannot tell them apart, so the cook says which it is.
                        if file == "background.dds" {
                            let plate = menu.join("background-plate.txt");
                            match from.starts_with("Fallout 3's own") {
                                true => {
                                    let _ = std::fs::write(&plate, "the menu recolours this picture by its system colour\n");
                                }
                                false => {
                                    let _ = std::fs::remove_file(&plate);
                                }
                            }
                        }
                    }
                    None => println!("  {what}: none found (the slideshow stands in)"),
                }
            }
        }
        // Fallout 3's welcome screens: the slides shown before the menu, which a button
        // advances one at a time. Their names are in the game's own
        // `Fallout_default.ini` under `[Loading]` (`sWelcomeScreen1..4`, and
        // `iMaxScreens=4`); the stock four are used when that file is not beside the Data
        // folder [read off the game 2026-12-19].
        let ini = data.parent().map(|p| p.join("Fallout_default.ini")).and_then(|p| std::fs::read_to_string(p).ok());
        let mut names: Vec<String> = Vec::new();
        for k in 1..=4 {
            let key = format!("swelcomescreen{k}=");
            let from_ini = ini.as_deref().and_then(|t| {
                t.lines()
                    .map(|l| l.trim())
                    .find(|l| l.to_ascii_lowercase().starts_with(&key))
                    .and_then(|l| l.split_once('='))
                    .map(|(_, v)| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            });
            names.push(from_ini.unwrap_or_else(|| {
                ["loading_screen01", "loading_screen_bethsoft", "loading_screen_BGS", "loading_screen_legal"][k - 1].to_string()
            }));
        }
        // The game's `sWelcomeScreen1` (`loading_screen01`) is the stand-by screen, and it
        // comes last of the four, right before the menu — the logos and the legal card are
        // what you click past first [owner 2026-12-19: "the please stand by should be after
        // the first few slides, it should be the one before background image"].
        names.rotate_left(1);
        println!("  welcome screens, in the order shown: {}", names.join(", "));
        for k in 1..=4 {
            let _ = std::fs::remove_file(menu.join(format!("welcome{k:02}.dds")));
        }
        let mut welcomes = 0;
        for (k, n) in names.iter().enumerate() {
            let path = format!("textures\\interface\\loading\\{}.dds", n.to_ascii_lowercase());
            // The Fallout 3 install first: Tale of Two Wastelands ships its own versions of
            // these, and the cook was taking those [owner 2026-12-19: "it still plays the ttw
            // menu images on boot"].
            let own = f3vfs.as_ref().and_then(|v| v.read(&path)).or_else(|| f3art.as_ref().and_then(|a| a.read(&path)).map(Ok));
            // The last of them is the stand-by screen, and the player's own stands in its
            // place when they have one beside the cooked folder.
            let last = k + 1 == names.len();
            let art_dir = std::path::Path::new(&args[1]).parent().map(|p| p.join("menu-art"));
            let mine_sb = last.then(|| art_dir.as_ref().and_then(|d| std::fs::read(d.join("standby.dds")).ok())).flatten();
            let (from, bytes) = match mine_sb {
                Some(b) => ("menu-art/standby.dds (the player's own)".to_string(), Some(Ok(b))),
                None => (path.clone(), own.or_else(|| vfs.read(&path))),
            };
            match bytes {
                Some(Ok(bytes)) => {
                    welcomes += 1;
                    let file = format!("welcome{:02}.dds", k + 1);
                    let ok = std::fs::write(menu.join(&file), &bytes).is_ok();
                    println!("  welcome{:02}: {from} ({} bytes) written {ok}", k + 1, bytes.len());
                }
                _ => println!("  welcome{:02}: {from} not found (skipped)", k + 1),
            }
        }
        if welcomes == 0 {
            println!("  no welcome screens found: the stand-by screen alone stands in");
        }
        let own_title = f3art.as_ref().and_then(|a| a.title(&vfs));
        let title = match own_title.map(Ok).or_else(|| vfs.read("textures\\interface\\main\\main_title.dds")).or_else(|| f3vfs.as_ref().and_then(|v| v.read("textures\\interface\\main\\main_title.dds"))) {
            Some(Ok(b)) => std::fs::write(menu.join("title.dds"), b).is_ok(),
            _ => false,
        };
        // Fallout 3's own menu theme (`SMainMenuMusicTrack=special\\maintitle.mp3`), taken
        // from the Fallout 3 install first when there is one: in a TTW folder that file is
        // New Vegas's, so a Fallout 3 cook was quietly getting the wrong theme.
        let from_f3 = f3data.as_ref().filter(|_| f3).and_then(|d| std::fs::read(d.join("Music").join("Special").join("MainTitle.mp3")).ok());
        if from_f3.is_some() {
            println!("  theme: Fallout 3's own Music\\Special\\MainTitle.mp3");
        }
        // The engine's own lookup is only run when Fallout 3's file did not win: it reports
        // on itself as it goes, and running it anyway printed a line saying no Fallout 3
        // track was found right after the line saying one was [owner 2026-12-19].
        let theme = match from_f3 {
            Some(b) => Some(b),
            None => {
                let own_theme = f3art.as_ref().and_then(|a| a.theme(&vfs, &data));
                match own_theme.map(Ok).or_else(|| vfs.read("music\\special\\maintitle.mp3")) {
                    Some(Ok(b)) => Some(b),
                    _ => std::fs::read(data.join("Music").join("Special").join("MainTitle.mp3")).ok(),
                }
            }
        };
        let theme = theme.is_some_and(|b| std::fs::write(menu.join("theme.mp3"), b).is_ok());
        println!("main menu: {slides} pictures, {welcomes} welcome screens, title {title}, theme {theme}");
    }
}
