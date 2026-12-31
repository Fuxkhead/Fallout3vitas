//! Fallout 3's Gene Projector, the set the player's looks are made on (`meshes\terminals\
//! racesexinterface01.nif`), as one picture for the Vita: the model seen from its front, lit by
//! its own three lights, with the round glass left open for the face behind it. Drawn whole
//! each frame it was a thousand triangles and four textures; so it is one rectangle.
//!
//! `ui/genes/set.dds` ([`W`] by [`H`], over the whole screen) and `ui/genes/lamp.dds`, the
//! light of the step gone through. Made only from the player's own Fallout 3.

use super::Sources;
use fnv_nif::schema::Schema;
use nvv_cooked::genes::{at, HEIGHT, SCALE, WIDTH};
use nvv_mesh::OverlayPart;
use std::path::Path;

pub const MODEL: &str = "meshes\\terminals\\racesexinterface01.nif";
const LAMP: &str = "textures\\pipboy3000\\pipboybtnglow01.dds";
/// Without the names of another console's keys on it.
const FACES: [&str; 2] = ["textures\\terminals\\pc\\english\\racesexinterface01.dds", "textures\\terminals\\racesexinterface01.dds"];

const W: usize = 1024;
const H: usize = 512;
/// Each texel is looked at so many times across and down.
const FINE: usize = 2;

/// The model's lights: place, colour by strength [observed: its Omni01 to Omni03].
const LIGHTS: [([f32; 3], [f32; 3]); 3] = [([-18.14, -18.74, 24.75], [1.161, 1.475, 1.481]), ([-10.80, -26.57, -20.50], [0.096, 0.135, 0.147]), ([30.74, -18.59, 6.95], [1.167, 1.481, 1.468])];
/// What reaches everything [design: by eye, beside the original's screen].
const AMBIENT: [f32; 3] = [0.10, 0.13, 0.12];
/// The small screen's green behind its words.
const SCREEN: [f32; 3] = [0.012, 0.075, 0.045];

/// The round glass: its middle and half its width; and what lies behind it.
const GLASS: (f32, f32, f32) = (-4.68, 2.185, 7.79);
const BEHIND: f32 = -10.5;

struct Picture {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Picture {
    fn read(bytes: &[u8]) -> Option<Picture> {
        let d = fnv_dds::Dds::parse(bytes).ok()?;
        let (w, h) = d.header.level_dims(0);
        let data = d.levels.first()?.first()?;
        let px = fnv_dds::decode_blocks(d.format, w, h, data).or_else(|| fnv_dds::to_rgba8(d.format, data))?;
        (px.len() >= (w * h * 4) as usize).then_some(Picture { w: w as usize, h: h as usize, px })
    }

    /// Between its texels, 0 to 1, going round its edges.
    fn at(&self, u: f32, v: f32) -> [f32; 4] {
        let (x, y) = (u * self.w as f32 - 0.5, v * self.h as f32 - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let mut out = [0.0; 4];
        for (dx, dy, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            let (i, j) = ((x.floor() as i64 + dx).rem_euclid(self.w as i64) as usize, (y.floor() as i64 + dy).rem_euclid(self.h as i64) as usize);
            for (o, c) in out.iter_mut().zip(&self.px[(j * self.w + i) * 4..]) {
                *o += k * *c as f32 / 255.0;
            }
        }
        out
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn unit(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(1e-9);
    a.map(|v| v / l)
}

/// Goes over the texels (finer ones) a part covers from the front: texel, how near (smaller is
/// nearer), place, normal, texture place, colour.
fn over(p: &OverlayPart, out: &mut dyn FnMut(usize, f32, [f32; 3], [f32; 3], [f32; 2], [f32; 4])) {
    let (w, h) = (W * FINE, H * FINE);
    // Smooth normals: each corner's from the faces round every corner at its place, within
    // sixty degrees of the face's own.
    let faces: Vec<[f32; 3]> = p.indices.chunks_exact(3).map(|t| {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| p.positions[i as usize]);
        let (e, f) = (sub(b, a), sub(c, a));
        [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]]
    }).collect();
    let key = |v: [f32; 3]| v.map(|x| (x * 200.0).round() as i32);
    let mut round: std::collections::HashMap<[i32; 3], Vec<usize>> = Default::default();
    for (t, i) in p.indices.chunks_exact(3).enumerate() {
        for &c in i {
            round.entry(key(p.positions[c as usize])).or_default().push(t);
        }
    }
    for (t, tri) in p.indices.chunks_exact(3).enumerate() {
        let own = unit(faces[t]);
        let v = [tri[0], tri[1], tri[2]].map(|i| i as usize);
        let pos = v.map(|i| p.positions[i]);
        let n = pos.map(|q| {
            let mut s = [0.0f32; 3];
            for &f in &round[&key(q)] {
                if dot(unit(faces[f]), own) > 0.5 {
                    (0..3).for_each(|k| s[k] += faces[f][k]);
                }
            }
            unit(s)
        });
        let s = pos.map(|q| {
            let (x, y) = at(q[0], q[2]);
            (x / WIDTH * w as f32, y / HEIGHT * h as f32)
        });
        let area = (s[1].0 - s[0].0) * (s[2].1 - s[0].1) - (s[1].1 - s[0].1) * (s[2].0 - s[0].0);
        if area.abs() < 1e-6 {
            continue;
        }
        let low = |f: fn(f32, f32) -> f32, k: usize| s.iter().map(|q| if k == 0 { q.0 } else { q.1 }).reduce(f).unwrap_or(0.0);
        let (x0, x1) = (low(f32::min, 0).floor().max(0.0) as usize, (low(f32::max, 0).ceil().max(0.0) as usize).min(w));
        let (y0, y1) = (low(f32::min, 1).floor().max(0.0) as usize, (low(f32::max, 1).ceil().max(0.0) as usize).min(h));
        for y in y0..y1 {
            for x in x0..x1 {
                let q = (x as f32 + 0.5, y as f32 + 0.5);
                let e = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0) * (q.1 - a.1) - (b.1 - a.1) * (q.0 - a.0)) / area;
                let k = [e(s[1], s[2]), e(s[2], s[0]), e(s[0], s[1])];
                if k.iter().any(|v| *v < -1e-4) {
                    continue;
                }
                let mix3 = |a: [[f32; 3]; 3]| [0, 1, 2].map(|c| (0..3).map(|j| a[j][c] * k[j]).sum::<f32>());
                let place = mix3(pos);
                let uv = [0, 1].map(|c| (0..3).map(|j| p.uvs.get(v[j]).map_or(0.0, |u| u[c]) * k[j]).sum::<f32>());
                let col = [0, 1, 2, 3].map(|c| (0..3).map(|j| p.colors.get(v[j]).map_or(1.0, |u| u[c] as f32 / 255.0) * k[j]).sum::<f32>());
                out(y * w + x, place[1], place, unit(mix3(n)), uv, col);
            }
        }
    }
}

/// The set as one picture, RGBA, its top row first.
fn draw(parts: &[OverlayPart], face: &Picture, glares: &dyn Fn(&str) -> Option<Picture>) -> Vec<u8> {
    let n = W * FINE * H * FINE;
    let (mut near, mut px) = (vec![f32::MAX; n], vec![[0.0f32; 4]; n]);
    for p in parts {
        let tex = p.texture.as_deref().unwrap_or("").to_ascii_lowercase();
        if tex.contains("racesexinterface01") {
            over(p, &mut |i, depth, at, mut normal, uv, col| {
                let t = face.at(uv[0], uv[1]);
                // The box's inside, seen through the round glass, is left out.
                let through = (at[0] - GLASS.0).hypot(at[2] - GLASS.1) < GLASS.2 && depth > BEHIND;
                if through || t[3] * 255.0 < p.alpha.map_or(0.0, |a| a.1 as f32) || depth > near[i] {
                    return;
                }
                if normal[1] > 0.0 {
                    normal = normal.map(|v| -v);
                }
                let mut light = AMBIENT;
                for (from, c) in LIGHTS {
                    let l = dot(unit(sub(from, at)), normal).max(0.0);
                    (0..3).for_each(|k| light[k] += l * c[k]);
                }
                near[i] = depth;
                px[i] = [t[0] * col[0] * light[0], t[1] * col[1] * light[1], t[2] * col[2] * light[2], 1.0];
            });
        } else if tex.contains("screen.dds") {
            // The small screen; the round one is left open.
            over(p, &mut |i, depth, at, _, _, _| {
                if at[0] > 3.8 && depth <= near[i] {
                    near[i] = depth;
                    px[i] = [SCREEN[0], SCREEN[1], SCREEN[2], 1.0];
                }
            });
        }
    }
    for p in parts.iter().filter(|p| p.texture.as_deref().is_some_and(|t| t.to_ascii_lowercase().contains("glare"))) {
        let Some(g) = p.texture.as_deref().and_then(glares) else { continue };
        over(p, &mut |i, depth, _, _, uv, col| {
            if depth > near[i] {
                return;
            }
            let t = g.at(uv[0], uv[1]);
            let add = [0, 1, 2].map(|k| t[k] * col[k] * col[3] * p.material[3]);
            if px[i][3] > 0.5 {
                (0..3).for_each(|k| px[i][k] += add[k]);
            } else {
                // Light on the open glass: as thick as it is bright.
                let a = add.iter().copied().fold(0.0, f32::max).min(1.0);
                px[i] = if a > 0.0 { [add[0] / a, add[1] / a, add[2] / a, a] } else { [0.0; 4] };
            }
        });
    }
    let mut out = Vec::with_capacity(W * H * 4);
    for y in 0..H {
        for x in 0..W {
            let mut s = [0.0f32; 4];
            for j in 0..FINE {
                for i in 0..FINE {
                    let p = px[(y * FINE + j) * W * FINE + x * FINE + i];
                    (0..3).for_each(|k| s[k] += p[k].min(1.0) * p[3]);
                    s[3] += p[3];
                }
            }
            let a = s[3];
            for k in 0..3 {
                out.push(if a > 0.0 { (s[k] / a * 255.0).round() as u8 } else { 0 });
            }
            out.push((a / (FINE * FINE) as f32 * 255.0).round() as u8);
        }
    }
    out
}

/// An uncompressed DDS of one level (A8R8G8B8).
fn dds(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut v = b"DDS ".to_vec();
    let mut head = [0u32; 31];
    (head[0], head[1], head[2], head[3], head[4]) = (124, 0x100F, h as u32, w as u32, w as u32 * 4);
    (head[18], head[19], head[21], head[22], head[23], head[24], head[25], head[26]) = (32, 0x41, 32, 0x00FF_0000, 0xFF00, 0xFF, 0xFF00_0000, 0x1000);
    v.extend(head.iter().flat_map(|x| x.to_le_bytes()));
    v.extend(rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    v
}

/// Makes both pictures in `ui` (the cooked folder's). A line to report.
pub fn cook(src: &mut Sources, nif_schema: &Path, ui: &Path) -> Result<String, String> {
    let schema = Schema::load_dir(nif_schema).map_err(|e| format!("the model schema: {e}"))?;
    let (model, from) = src.read(MODEL).ok_or_else(|| format!("{MODEL} is missing"))?;
    let parts = nvv_mesh::extract_overlay(&model, &schema).map_err(|e| format!("the model does not read ({e:?})"))?;
    let face = FACES.iter().find_map(|f| src.read(f)).and_then(|(b, _)| Picture::read(&b)).ok_or_else(|| format!("{} is missing", FACES[1]))?;
    let mut glares = std::collections::HashMap::new();
    for t in parts.iter().filter_map(|p| p.texture.clone()).filter(|t| t.to_ascii_lowercase().contains("glare")) {
        if let Some(p) = src.read(&t).and_then(|(b, _)| Picture::read(&b)) {
            glares.insert(t, p);
        }
    }
    let mut glares = std::cell::RefCell::new(glares);
    let set = draw(&parts, &face, &|t| glares.borrow_mut().remove(t));
    glares.get_mut().clear();
    let dir = ui.join("genes");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (lamp, _) = src.read(LAMP).ok_or_else(|| format!("{LAMP} is missing"))?;
    std::fs::write(dir.join("lamp.dds"), lamp).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("set.dds"), dds(&set, W, H)).map_err(|e| e.to_string())?;
    Ok(format!("Gene Projector: Fallout 3's own, {SCALE:.0} pixels a unit, from {from}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the player's own files (`NVV_TEST_GENES`: the folder of them, `\` as `__`).
    #[test]
    fn the_real_set_is_drawn_with_its_glass_open() {
        let Ok(dir) = std::env::var("NVV_TEST_GENES") else { return };
        let read = |p: &str| std::fs::read(Path::new(&dir).join(p.replace('\\', "__"))).unwrap();
        let schema = Schema::load_dir(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../nvforever/schemas/nif"))).unwrap();
        let parts = nvv_mesh::extract_overlay(&read(MODEL), &schema).unwrap();
        let face = Picture::read(&read(FACES[0])).unwrap();
        let px = draw(&parts, &face, &|t| Picture::read(&read(t)));
        if let Ok(out) = std::env::var("NVV_TEST_OUT") {
            std::fs::write(Path::new(&out).join("set.dds"), dds(&px, W, H)).unwrap();
        }
        let alpha = |x: f32, z: f32| {
            let (sx, sy) = at(x, z);
            px[((sy / HEIGHT * H as f32) as usize * W + (sx / WIDTH * W as f32) as usize) * 4 + 3]
        };
        assert!(alpha(-4.7, 2.2) < 60, "the glass is open: {}", alpha(-4.7, 2.2));
        assert_eq!((alpha(8.5, 0.9), alpha(3.6, -7.5), alpha(-15.0, 9.0)), (255, 255, 255));
    }
}
