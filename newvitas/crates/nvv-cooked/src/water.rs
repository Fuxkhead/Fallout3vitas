//! A worldspace's water surfaces as cooked for the Vita (`water/water.txt`): the water types it
//! uses and every exterior cell whose water lies above some of its land. A cell has water
//! when CELL DATA bit 1 is set, at XCLW or else the worldspace's default height (WRLD DNAM),
//! of type XCWT or else WRLD NAM2 [hypothesis: NVForever world.md §6 "Water"].

use std::io;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterLook {
    pub name: String,
    pub shallow: [u8; 3],
    pub deep: [u8; 3],
    pub reflection: [u8; 3],
    /// Whether it reflects the sky (WATR FNAM bit 1); otherwise its reflection colour.
    pub reflective: bool,
    pub reflectivity: f32,
    pub fresnel: f32,
    /// Above-water fog amount: how opaque the deep colour is (0-1).
    pub fog_amount: f32,
    pub shininess: f32,
    /// Cooked noise texture name.
    pub noise_texture: Option<String>,
    /// Units per noise texture repeat.
    pub noise_uv_scale: f32,
    /// Noise layers: wind direction (degrees) and speed.
    pub wind_direction: [f32; 3],
    pub wind_speed: [f32; 3],
    /// Depths, in units, where the water begins to hide what is under it and where it does by
    /// [`Self::fog_amount`] (0 and 0: cooked before 2026-12-31).
    pub fog_near: f32,
    pub fog_far: f32,
    /// Where its edge is wholly there, a share of `fog_far`.
    pub edge: f32,
    /// Its waves' height (amplitude × scale).
    pub waves: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterCell {
    pub grid: (i32, i32),
    pub height: f32,
    /// Index into [`WaterData::types`].
    pub look: u16,
}

/// A water surface that is no exterior cell's: an interior's own, or one placed by itself (a
/// pool, a fountain, a flooded tunnel: REFR of a PWAT). `water/placed.txt` holds them all.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    /// An interior cell (true) or a worldspace, and its FormID.
    pub place: (bool, u32),
    /// Its reference (0: the cell's own water).
    pub reference: u32,
    pub look: u16,
    pub origin: [f32; 3],
    /// From the origin, and three to a triangle.
    pub verts: Vec<[f32; 3]>,
    pub tris: Vec<u16>,
}

impl Surface {
    /// Its height over `x, y`, when that lies on it.
    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        let p = [x - self.origin[0], y - self.origin[1]];
        self.tris.chunks_exact(3).find_map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| self.verts.get(i as usize).copied().unwrap_or_default());
            let side = |a: [f32; 3], b: [f32; 3]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-3 {
                return None;
            }
            let k = [side(b, c) / area, side(c, a) / area, side(a, b) / area];
            k.iter().all(|v| *v >= -1e-3).then(|| self.origin[2] + a[2] * k[0] + b[2] * k[1] + c[2] * k[2])
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterData {
    pub types: Vec<WaterLook>,
    pub cells: Vec<WaterCell>,
    /// Each type's WATR FormID (load order), where known (`form <index> <id>` lines): a
    /// script's RemapWaterType names them (Broken Steel's clean Potomac). The types no cell
    /// uses are listed for it too.
    pub forms: Vec<(u16, u32)>,
    /// `placed.txt`'s only.
    pub surfaces: Vec<Surface>,
}

impl WaterData {
    pub fn write(&self) -> String {
        let mut o = String::from("NVW1\n");
        for t in &self.types {
            o += &format!(
                "type {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                t.name,
                t.shallow[0], t.shallow[1], t.shallow[2],
                t.deep[0], t.deep[1], t.deep[2],
                t.reflection[0], t.reflection[1], t.reflection[2],
                t.reflective as u8,
                t.reflectivity,
                t.fresnel,
                t.fog_amount,
                t.shininess,
                t.noise_texture.as_deref().unwrap_or("-"),
                t.noise_uv_scale,
                t.wind_direction[0], t.wind_direction[1], t.wind_direction[2],
                t.wind_speed[0], t.wind_speed[1], t.wind_speed[2],
                t.fog_near, t.fog_far, t.edge, t.waves,
            );
        }
        for c in &self.cells {
            o += &format!("cell {} {} {} {}\n", c.grid.0, c.grid.1, c.height, c.look);
        }
        for s in &self.surfaces {
            let v: Vec<String> = s.verts.iter().map(|p| format!("{:.1},{:.1},{:.1}", p[0], p[1], p[2])).collect();
            let t: Vec<String> = s.tris.iter().map(|i| i.to_string()).collect();
            o += &format!("surface {}{:08X} {:08X} {} {:.1} {:.1} {:.1} {} {}\n", if s.place.0 { 'I' } else { 'W' }, s.place.1, s.reference, s.look, s.origin[0], s.origin[1], s.origin[2], v.join(";"), t.join(","));
        }
        for (i, f) in &self.forms {
            o += &format!("form {i} {f:08X}\n");
        }
        o
    }

    pub fn read(text: &str) -> io::Result<WaterData> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("water.txt: {what}"));
        let mut lines = text.lines();
        if lines.next() != Some("NVW1") {
            return Err(bad("not an NVW1 file"));
        }
        let mut w = WaterData::default();
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok()).ok_or_else(|| bad(line));
            let late = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0);
            let byte = |i: usize| f.get(i).and_then(|v| v.parse::<u8>().ok()).ok_or_else(|| bad(line));
            match f.first().copied() {
                Some("type") => w.types.push(WaterLook {
                    name: f.get(1).ok_or_else(|| bad(line))?.to_string(),
                    shallow: [byte(2)?, byte(3)?, byte(4)?],
                    deep: [byte(5)?, byte(6)?, byte(7)?],
                    reflection: [byte(8)?, byte(9)?, byte(10)?],
                    reflective: byte(11)? != 0,
                    reflectivity: num(12)?,
                    fresnel: num(13)?,
                    fog_amount: num(14)?,
                    shininess: num(15)?,
                    noise_texture: f.get(16).filter(|s| **s != "-").map(|s| s.to_string()),
                    noise_uv_scale: num(17)?,
                    wind_direction: [num(18)?, num(19)?, num(20)?],
                    wind_speed: [num(21)?, num(22)?, num(23)?],
                    fog_near: late(24),
                    fog_far: late(25),
                    edge: late(26),
                    waves: late(27),
                }),
                Some("cell") => w.cells.push(WaterCell {
                    grid: (num(1)? as i32, num(2)? as i32),
                    height: num(3)?,
                    look: num(4)? as u16,
                }),
                Some("surface") => {
                    let hex = |v: Option<&str>| v.and_then(|v| u32::from_str_radix(v, 16).ok()).ok_or_else(|| bad(line));
                    let place = f.get(1).copied().unwrap_or_default();
                    let verts: Vec<[f32; 3]> = f.get(7).copied().unwrap_or_default().split(';').filter_map(|p| {
                        let mut n = p.split(',').map(|v| v.parse::<f32>().ok());
                        Some([n.next()??, n.next()??, n.next()??])
                    }).collect();
                    let tris: Vec<u16> = f.get(8).copied().unwrap_or_default().split(',').filter_map(|v| v.parse().ok()).collect();
                    if tris.len() < 3 || tris.iter().any(|&i| i as usize >= verts.len()) {
                        return Err(bad(line));
                    }
                    w.surfaces.push(Surface { place: (place.starts_with('I'), hex(place.get(1..))?), reference: hex(f.get(2).copied())?, look: num(3)? as u16, origin: [num(4)?, num(5)?, num(6)?], verts, tris });
                }
                Some("form") => {
                    let i = num(1)? as u16;
                    let f = f.get(2).and_then(|v| u32::from_str_radix(v, 16).ok()).ok_or_else(|| bad(line))?;
                    w.forms.push((i, f));
                }
                Some(_) => return Err(bad(line)),
                None => {}
            }
        }
        if w.cells.iter().any(|c| c.look as usize >= w.types.len()) || w.surfaces.iter().any(|s| s.look as usize >= w.types.len()) {
            return Err(bad("a cell names a missing type"));
        }
        Ok(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        let w = WaterData {
            types: vec![WaterLook {
                name: "NVCleanWater".into(),
                shallow: [52, 75, 66],
                deep: [22, 41, 34],
                reflection: [21, 32, 23],
                reflective: true,
                reflectivity: 0.6,
                fresnel: 0.75,
                fog_amount: 0.75,
                shininess: 500.0,
                noise_texture: Some("abc.dds".into()),
                noise_uv_scale: 1000.0,
                wind_direction: [180.0, 10.0, 67.0],
                wind_speed: [0.065, 0.033, 0.029],
                fog_near: -80.0,
                fog_far: 850.0,
                edge: 0.0109,
                waves: 7.0,
            }],
            cells: vec![WaterCell { grid: (13, 9), height: 2600.0, look: 0 }, WaterCell { grid: (-2, 40), height: -2300.0, look: 0 }],
            forms: vec![(0, 0x000E2C2A)],
            surfaces: vec![Surface { place: (true, 0x0A02_8138), reference: 0x0A00_0001, look: 0, origin: [100.0, 200.0, -50.0], verts: vec![[-64.0, -64.0, 0.0], [64.0, -64.0, 0.0], [64.0, 64.0, 0.0], [-64.0, 64.0, 0.0]], tris: vec![0, 1, 2, 0, 2, 3] }],
        };
        assert_eq!((w.surfaces[0].height_at(130.0, 170.0), w.surfaces[0].height_at(300.0, 200.0)), (Some(-50.0), None));
        assert_eq!(WaterData::read(&w.write()).unwrap(), w);
    }
}
