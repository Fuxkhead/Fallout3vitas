//! Two of the game's effects that a cooked cell's batches do not keep whole (`effects/`):
//!
//! - `beams.txt`: the glows and light beams that are not simply their picture (the material's
//!   emissive colour and multiplier, 2.5 of the "Brt" beams), by the brightest point of each of
//!   their planes.
//! - `glows.txt`: the pictures drawn with no light on them (BSShaderNoLightingProperty), and
//!   how each fades as it is seen aslant.
//! - `birds.txt`: the vultures that circle: their shapes, each turning round a line of its
//!   own, and where flocks stand. In the cells they are baked in, still.

use std::collections::HashMap;
use std::fmt::Write;

pub const DIR: &str = "effects";
pub const BEAM_TEXTURE: &str = "textures\\effects\\fxsoftglowbeammulti.dds";
pub const BIRD_TEXTURE: &str = "textures\\effects\\vulture01.dds";

/// An interior cell (true) or a worldspace, and its FormID.
pub type Place = (bool, u32);

/// The name a texture has among the cooked ones.
pub fn cooked_name(path: &str) -> String {
    let h = path.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}.dds")
}

fn place_text(p: Place) -> String {
    format!("{} {:08X}", if p.0 { "I" } else { "W" }, p.1)
}

fn place_of<'a>(t: &mut impl Iterator<Item = &'a str>) -> Option<Place> {
    Some((t.next()? == "I", u32::from_str_radix(t.next()?, 16).ok()?))
}

/// How a glow fades: whole from the first cosine, at its last from the second; how solid it
/// is at each.
pub type Fall = [f32; 4];

/// The glows' pictures (cooked names; added or blended) and how they fade.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glows {
    pub of: HashMap<(String, bool), Fall>,
}

impl Glows {
    pub fn write(&self) -> String {
        let mut all: Vec<_> = self.of.iter().collect();
        all.sort_by(|a, b| a.0.cmp(b.0));
        all.iter().map(|((t, add), f)| format!("{t} {} {} {} {} {}\n", if *add { "a" } else { "b" }, f[0], f[1], f[2], f[3])).collect()
    }

    pub fn read(text: &str) -> Glows {
        let mut g = Glows::default();
        for l in text.lines() {
            let mut t = l.split_ascii_whitespace();
            let (Some(name), Some(kind)) = (t.next(), t.next()) else { continue };
            let v: Vec<f32> = t.filter_map(|x| x.parse().ok()).collect();
            if let [a, b, c, d] = v[..] {
                g.of.insert((name.to_string(), kind == "a"), [a, b, c, d]);
            }
        }
        g
    }
}

/// A bright beam's point: how many times brighter, and its colour.
pub type Shine = (f32, [u8; 3]);

/// The bright beams' points (world) and how they shine, by the worldspace or room.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Beams {
    pub at: HashMap<u32, Vec<([f32; 3], Shine)>>,
}

impl Beams {
    pub fn add(&mut self, place: Place, at: [f32; 3], shine: Shine) {
        self.at.entry(place.1).or_default().push((at, shine));
    }

    pub fn write(&self) -> String {
        let mut all: Vec<_> = self.at.iter().flat_map(|(p, v)| v.iter().map(move |x| (*p, x))).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0).then(a.1 .0.partial_cmp(&b.1 .0).unwrap_or(std::cmp::Ordering::Equal)));
        let mut s = String::new();
        for (p, (at, (times, c))) in all {
            let _ = writeln!(s, "{p:08X} {:.1} {:.1} {:.1} {times} {} {} {}", at[0], at[1], at[2], c[0], c[1], c[2]);
        }
        s
    }

    pub fn read(text: &str) -> Beams {
        let mut b = Beams::default();
        for l in text.lines() {
            let mut t = l.split_ascii_whitespace();
            let Some(p) = t.next().and_then(|p| u32::from_str_radix(p, 16).ok()) else { continue };
            let v: Vec<f32> = t.filter_map(|x| x.parse().ok()).collect();
            match v[..] {
                [x, y, z, times, r, g, l] => b.at.entry(p).or_default().push(([x, y, z], (times, [r as u8, g as u8, l as u8]))),
                [x, y, z, times] => b.at.entry(p).or_default().push(([x, y, z], (times, [255; 3]))),
                _ => {}
            }
        }
        b
    }
}

/// Birds that turn together: once round `axis` through `pivot` in `seconds` (all in their
/// flock's own space).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ring {
    pub model: u16,
    pub seconds: f32,
    pub pivot: [f32; 3],
    /// The turn is counter-clockwise about it.
    pub axis: [f32; 3],
    /// Position, texture coordinates and how solid.
    pub verts: Vec<([f32; 3], [f32; 2], f32)>,
    pub tris: Vec<u16>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Flock {
    pub place: Place,
    pub reference: u32,
    pub model: u16,
    pub pos: [f32; 3],
    /// Rows of its turn, scaled.
    pub turn: [[f32; 3]; 3],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Birds {
    pub texture: String,
    pub rings: Vec<Ring>,
    pub flocks: Vec<Flock>,
}

impl Birds {
    pub fn write(&self) -> String {
        let mut s = format!("x {}\n", self.texture);
        for r in &self.rings {
            let _ = writeln!(s, "r {} {} {} {} {} {} {} {}", r.model, r.seconds, r.pivot[0], r.pivot[1], r.pivot[2], r.axis[0], r.axis[1], r.axis[2]);
            for (p, uv, a) in &r.verts {
                let _ = writeln!(s, "v {:.2} {:.2} {:.2} {:.4} {:.4} {:.3}", p[0], p[1], p[2], uv[0], uv[1], a);
            }
            for t in r.tris.chunks_exact(3) {
                let _ = writeln!(s, "t {} {} {}", t[0], t[1], t[2]);
            }
        }
        for f in &self.flocks {
            let _ = write!(s, "f {} {:08X} {}", place_text(f.place), f.reference, f.model);
            for v in f.pos.iter().chain(f.turn.iter().flatten()) {
                let _ = write!(s, " {v}");
            }
            s.push('\n');
        }
        s
    }

    /// None when it is not whole.
    pub fn read(text: &str) -> Option<Birds> {
        let mut b = Birds::default();
        for l in text.lines() {
            let mut t = l.split_ascii_whitespace();
            match t.next() {
                Some("x") => b.texture = t.next()?.to_string(),
                Some("r") => {
                    let model = t.next()?.parse().ok()?;
                    let v: Vec<f32> = t.filter_map(|x| x.parse().ok()).collect();
                    let [seconds, a, c, d, e, f, g] = v[..] else { return None };
                    b.rings.push(Ring { model, seconds: seconds.max(1.0), pivot: [a, c, d], axis: [e, f, g], ..Default::default() });
                }
                Some("v") => {
                    let v: Vec<f32> = t.filter_map(|x| x.parse().ok()).collect();
                    let [x, y, z, u, w, a] = v[..] else { return None };
                    b.rings.last_mut()?.verts.push(([x, y, z], [u, w], a));
                }
                Some("t") => b.rings.last_mut()?.tris.extend(t.filter_map(|x| x.parse::<u16>().ok())),
                Some("f") => {
                    let place = place_of(&mut t)?;
                    let reference = u32::from_str_radix(t.next()?, 16).ok()?;
                    let model = t.next()?.parse().ok()?;
                    let v: Vec<f32> = t.filter_map(|x| x.parse().ok()).collect();
                    if v.len() != 12 {
                        return None;
                    }
                    b.flocks.push(Flock { place, reference, model, pos: [v[0], v[1], v[2]], turn: std::array::from_fn(|i| std::array::from_fn(|k| v[3 + i * 3 + k])) });
                }
                _ => {}
            }
        }
        let whole = b.rings.iter().all(|r| r.tris.len() % 3 == 0 && r.tris.iter().all(|&i| (i as usize) < r.verts.len()));
        (whole && !b.rings.is_empty() && !b.flocks.is_empty()).then_some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_files_read_back() {
        let mut b = Beams::default();
        b.add((true, 0x0A01_0203), [1.5, -2.0, 300.0], (2.5, [255; 3]));
        b.add((false, 0x0A07_EA1F), [-81000.5, 2.0, 3.0], (1.0, [20, 255, 0]));
        assert_eq!(Beams::read(&b.write()), b);
        let g = Glows { of: HashMap::from([(("a.dds".to_string(), true), [0.98, 0.17, 1.0, 0.0]), (("a.dds".to_string(), false), [1.0, 0.0, 1.0, 1.0])]) };
        assert_eq!(Glows::read(&g.write()), g);
        let ring = Ring { model: 1, seconds: 34.0, pivot: [1.0, 2.0, 3.0], axis: [0.0, 0.5, -1.0], verts: vec![([1.0, 2.0, 3.0], [0.5, 1.0], 0.5); 3], tris: vec![0, 1, 2] };
        let f = Flock { place: (false, 0x0A07_EA1F), reference: 7, model: 1, pos: [1.0, 2.0, 3.0], turn: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
        let b = Birds { texture: "a.dds".into(), rings: vec![ring], flocks: vec![f] };
        assert_eq!(Birds::read(&b.write()), Some(b));
        assert_eq!(Birds::read("f W 1 2"), None);
    }
}
