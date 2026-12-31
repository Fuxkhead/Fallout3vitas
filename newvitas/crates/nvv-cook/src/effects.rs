//! Reads the game's light beams and circling birds (`nvv_cooked::effects`) from their models.

use fnv_nif::file::NifFile;
use fnv_nif::scene::{scene_objects, Decoded, SceneObject, SHAPE_TYPES};
use fnv_nif::schema::Schema;
use nvv_cooked::effects::{Fall, Ring, Shine};
use nvv_mesh::Alpha;

/// A model's glows: shapes that are seen through and have no light on them.
#[derive(Clone, Debug, Default)]
pub struct Glowing {
    /// Each one's picture, whether it is added, and how it fades.
    pub looks: Vec<(String, bool, Fall)>,
    /// The brightest point of each plane of those that are not simply their picture.
    pub points: Vec<([f32; 3], Shine)>,
}

/// BSShaderFlags bit 6: the falloff's angles count [documented: nif.xml `SF_Use_Falloff`;
/// observed: set on every beam, not on the vultures].
const USE_FALLOFF: i64 = 0x40;

fn named(t: &str) -> String {
    let t = t.to_ascii_lowercase().replace('/', "\\");
    if t.starts_with("textures\\") { t } else { format!("textures\\{t}") }
}

pub fn glowing(data: &[u8], schema: &Schema) -> Option<Glowing> {
    let file = NifFile::parse(data, Some(schema)).ok()?;
    let dec = Decoded::new(&file, data, schema);
    // The shapes with no light on them: picture, fall, colour and strength.
    let mut shapes: Vec<(String, Fall, [f32; 3], f32)> = Vec::new();
    for o in scene_objects(&file, &dec).iter().filter(|o| !o.is_node) {
        let Some(props) = dec.get(o.block as i32).and_then(|b| b.refs("properties")) else { continue };
        let Some(&p) = props.iter().find(|&&p| p >= 0 && dec.is_a(p as usize, "BSShaderNoLightingProperty")) else { continue };
        let Some(p) = dec.get(p) else { continue };
        let Some(t) = p.text("file_name").filter(|t| !t.is_empty()) else { continue };
        let f = |n: &str, or: f32| p.float(n).filter(|v| v.is_finite()).unwrap_or(or);
        let (a, b) = (f("falloff_start_angle", 1.0), f("falloff_stop_angle", 0.0));
        let falls = p.int("shader_flags").is_some_and(|x| x & USE_FALLOFF != 0) && (a - b).abs() > 0.001;
        let round = |v: f32| (v * 1000.0).round() / 1000.0 + 0.0;
        let fall = if falls { [round(a), round(b), round(f("falloff_start_opacity", 1.0)), round(f("falloff_stop_opacity", 0.0))] } else { [1.0, 0.0, 1.0, 1.0] };
        let m = props.iter().filter_map(|&p| dec.get(p)).find_map(|p| Some((p.floats("emissive_color").filter(|c| c.len() >= 3).map(|c| [c[0], c[1], c[2]])?, p.float("emissive_mult").unwrap_or(1.0))));
        let (c, times) = m.unwrap_or(([1.0; 3], 1.0));
        shapes.push((named(t), fall, c, times));
    }
    if shapes.is_empty() {
        return None;
    }
    let model = nvv_mesh::extract(data, schema).ok()?;
    let mut out = Glowing::default();
    for part in model.parts.iter().filter(|p| p.unlit) {
        let add = match part.alpha {
            Some(Alpha::Add) => true,
            Some(Alpha::Blend) => false,
            _ => continue,
        };
        let Some(t) = &part.texture else { continue };
        let Some(k) = shapes.iter().position(|s| s.0 == *t) else { continue };
        // Two of one picture: each takes its own, in their order.
        let (t, fall, c, times) = if shapes.iter().filter(|s| s.0 == *t).count() > 1 { shapes.remove(k) } else { shapes[k].clone() };
        out.looks.push((t, add, fall));
        // An added light is brighter by its alpha, its colour by its vertices'.
        let top = c[0].max(c[1]).max(c[2]).max(0.001);
        let times = if add { (times * top).clamp(0.0, 20.0) } else { 1.0 };
        let c = if add { c.map(|v| v / top) } else { c.map(|v| v.clamp(0.0, 1.0)) };
        for island in islands(part.positions.len(), &part.indices) {
            let Some(&i) = island.iter().max_by_key(|&&i| part.colors.get(i).map_or(255, |c| c[3])) else { continue };
            let own = part.colors.get(i).copied().unwrap_or([255; 4]);
            let c: [u8; 3] = std::array::from_fn(|k| (own[k] as f32 * c[k]).round() as u8);
            if (times - 1.0).abs() < 0.03 && c.iter().all(|&v| v > 247) {
                continue;
            }
            let p = part.positions[i];
            if !out.points.iter().any(|(q, _)| (0..3).all(|k| (q[k] - p[k]).abs() < 0.5)) {
                out.points.push((p, (times, c)));
            }
        }
    }
    (!out.looks.is_empty()).then_some(out)
}

/// The vertices joined by triangles, plane by plane.
fn islands(n: usize, tris: &[u32]) -> Vec<Vec<usize>> {
    let mut to: Vec<usize> = (0..n).collect();
    fn root(to: &mut [usize], mut i: usize) -> usize {
        while to[i] != i {
            to[i] = to[to[i]];
            i = to[i];
        }
        i
    }
    for t in tris.chunks_exact(3) {
        let r = root(&mut to, t[0] as usize);
        for &i in &t[1..] {
            let q = root(&mut to, i as usize);
            to[q] = r;
        }
    }
    let mut of: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..n {
        let r = root(&mut to, i);
        of.entry(r).or_default().push(i);
    }
    of.into_values().filter(|v| v.len() > 2).collect()
}

/// The groups of birds of a model, each with the turn its node's controller gives it.
pub fn rings(data: &[u8], schema: &Schema, model: u16) -> Vec<Ring> {
    let Ok(file) = NifFile::parse(data, Some(schema)) else { return Vec::new() };
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by = |b: usize| objects.iter().find(|o| o.block == b);
    let Ok(m) = nvv_mesh::extract(data, schema) else { return Vec::new() };
    // The shapes under a turning node, in the order they are read.
    let turning = |o: &SceneObject| -> Option<(usize, f32, [f32; 3])> {
        let node = o.parent?;
        let c = dec.get(dec.get(node as i32)?.block_ref("controller")?)?;
        let seconds = c.float("stop_time")? - c.float("start_time")?;
        let i = dec.get(c.block_ref("interpolator")?)?;
        let keys = dec.get(i.block_ref("data")?)?.list("xyz_rotations")?;
        let last = |k: usize| -> f32 {
            let Some(fnv_nif::value::Value::Struct(s)) = keys.get(k) else { return 0.0 };
            match s.list("keys").and_then(|l| l.last()) {
                Some(fnv_nif::value::Value::Struct(s)) => s.float("value").unwrap_or(0.0),
                _ => 0.0,
            }
        };
        // A quarter of the way round tells which way.
        let q = fnv_nif::anim::euler_xyz_to_quat([last(0) / 4.0, last(1) / 4.0, last(2) / 4.0]);
        (seconds > 1.0).then_some((node, seconds, [q[1], q[2], q[3]]))
    };
    let shapes: Vec<_> = objects.iter().filter(|o| SHAPE_TYPES.contains(&o.type_name.as_str())).filter_map(turning).collect();
    if shapes.len() != m.parts.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for ((node, seconds, axis), part) in shapes.into_iter().zip(&m.parts) {
        // The node's place and the way its own axes point, up through its parents.
        let (mut pivot, mut axis, mut at) = ([0.0f32; 3], axis, Some(node));
        while let Some(o) = at.and_then(by) {
            let t = &o.transform;
            let turn = |v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| (0..3).map(|k| t.rotation[i * 3 + k] * v[k]).sum()) };
            let p = turn(pivot);
            pivot = std::array::from_fn(|k| p[k] * t.scale + t.translation[k]);
            axis = turn(axis);
            at = o.parent;
        }
        let verts = (0..part.positions.len()).map(|i| (part.positions[i], part.uvs.get(i).copied().unwrap_or_default(), part.colors.get(i).map_or(1.0, |c| c[3] as f32 / 255.0))).collect();
        out.push(Ring { model, seconds, pivot, axis, verts, tris: part.indices.iter().map(|&i| i as u16).collect() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The game's own files, where they are at hand (`NVV_TEST_BEAMS`: the folder of
    /// `beams-and-birds.zip`).
    #[test]
    fn the_games_beams_and_birds_read() {
        let Some(dir) = std::env::var_os("NVV_TEST_BEAMS").map(std::path::PathBuf::from) else { return };
        let schema = Schema::load_dir(std::path::Path::new("../../../nvforever/schemas/nif")).unwrap();
        let file = |n: &str| std::fs::read(dir.join(format!("meshes__effects__ambient__{n}.nif"))).unwrap();
        for n in 1..=2 {
            let r = rings(&file(&format!("fxvultures0{n}")), &schema, 0);
            assert_eq!(r.len(), 3);
            for g in &r {
                assert!((30.0..38.0).contains(&g.seconds) && g.axis[2].abs() > 0.6, "{:?} {:?}", g.pivot, g.axis);
                // Level flight: every bird keeps its height over the ring's plane.
                eprintln!("{n}: {} s round {:?} about {:?}, {} birds' corners", g.seconds, g.pivot, g.axis, g.verts.len());
            }
        }
        assert!(glowing(&file("fxlightbeam01"), &schema).unwrap().points.is_empty());
        for n in ["fxlightbeamw01dim", "fxlightbeamsuperwide01", "fxlightbeamsvaultwidow01", "industrial__indfxlightrays01"] {
            let g = glowing(&file(n), &schema).unwrap();
            eprintln!("{n}: {:?} {} points {:?}", g.looks, g.points.len(), g.points.first());
        }
        for n in ["brt01", "brt02", "brt03", "brt04", "brt05", "brt06", "brtw01", "brtw02", "brtw03"] {
            let g = glowing(&file(&format!("fxlightbeam{n}")), &schema).unwrap();
            assert!(g.looks[0].1 && g.looks[0].2 == [0.985, 0.174, 1.0, 0.0] && !g.points.is_empty() && g.points.iter().all(|p| p.1 == (2.5, [255; 3])), "{n}: {g:?}");
        }
    }
}
