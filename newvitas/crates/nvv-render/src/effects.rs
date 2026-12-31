//! The light beams and the circling vultures (`nvv_cooked::effects`).
//!
//! A beam is a few planes of added light crossing each other. The game draws them with no
//! light on them, each plane fading as it is seen aslant (BSShaderNoLightingProperty's
//! falloff), so that no plane shows as one [observed: fxlightbeam*.nif, 2026-12-31: opaque to
//! cosine 0.98, gone at 0.17]. The vultures' groups each turn once round their own tilted
//! line in 32 to 37 seconds [fxvultures01.nif, 02].

use crate::{Alpha, Lighting, Renderer};
use glam::{Mat3, Mat4, Quat, Vec3};
use nvv_cooked::effects::{cooked_name, Beams, Birds, Fall, Glows, Shine, BEAM_TEXTURE, BIRD_TEXTURE, DIR};
use nvv_cooked::{AlphaKind, Batch, POS_SCALE, VERTEX_BYTES};
use nvv_mesh::Part;
use std::path::Path;
use std::sync::OnceLock;

/// The beams' own falloff, and none at all.
const BEAM_FALL: Fall = [0.985, 0.174, 1.0, 0.0];
pub(crate) const NO_FALL: Fall = [1.0, 0.0, 1.0, 1.0];
/// A bright beam's point is this near the one written (the cells keep steps of 0.5).
const NEAR: f32 = 1.6;
/// Where a cooked vertex keeps its alpha.
const ALPHA: usize = VERTEX_BYTES - 1;

struct Known {
    beams: Beams,
    glows: Glows,
    birds: bool,
    bird_texture: String,
}
static KNOWN: OnceLock<Known> = OnceLock::new();

/// Reads what the cooked folder has of them, before any cell is.
fn known(dir: &Path) -> &'static Known {
    KNOWN.get_or_init(|| {
        let read = |n: &str| std::fs::read_to_string(dir.join(DIR).join(n)).unwrap_or_default();
        Known { beams: Beams::read(&read("beams.txt")), glows: { let mut g = Glows::read(&read("glows.txt")); g.of.entry((cooked_name(BEAM_TEXTURE), true)).or_insert(BEAM_FALL); g }, birds: Birds::read(&read("birds.txt")).is_some(), bird_texture: cooked_name(BIRD_TEXTURE) }
    })
}

/// How a cell's batch with picture `name` fades, when it is a glow: drawn with no light on it.
pub(crate) fn glow(dir: &Path, name: &str, alpha: AlphaKind) -> Option<Fall> {
    let add = match alpha {
        AlphaKind::Add => true,
        AlphaKind::Blend => false,
        _ => return None,
    };
    known(dir).glows.of.get(&(name.to_string(), add)).copied()
}

/// Whether a cell's batch of `names` is left out: the birds, once they fly by themselves.
pub(crate) fn left_out(dir: &Path, b: &Batch, names: &[String]) -> bool {
    let k = known(dir);
    k.birds && b.alpha == AlphaKind::Blend && names.get(b.texture as usize).is_some_and(|n| *n == k.bird_texture)
}

/// The glows of a batch of worldspace or room `place`: rid of the light baked into the room's
/// vertices, the bright and coloured ones made so. How many of its planes were.
pub(crate) fn brighten(dir: &Path, place: u32, origin: Vec3, b: &mut Batch, names: &[String]) -> usize {
    let Some(name) = names.get(b.texture as usize) else { return 0 };
    if glow(dir, name, b.alpha).is_none() {
        return 0;
    }
    for v in b.vertices.chunks_exact_mut(VERTEX_BYTES) {
        v[ALPHA - 3..ALPHA].fill(255);
    }
    known(dir).beams.at.get(&place).map_or(0, |points| brighter(points, origin, b))
}

/// The planes of `b` with one of `points` at a corner that is lit, their alpha multiplied.
fn brighter(points: &[([f32; 3], Shine)], origin: Vec3, b: &mut Batch) -> usize {
    let n = b.vertex_count();
    // The planes: vertices joined by triangles.
    let mut to: Vec<usize> = (0..n).collect();
    fn root(to: &mut [usize], mut i: usize) -> usize {
        while to[i] != i {
            to[i] = to[to[i]];
            i = to[i];
        }
        i
    }
    for t in b.indices.chunks_exact(3) {
        let r = root(&mut to, t[0] as usize);
        for &i in &t[1..] {
            let q = root(&mut to, i as usize);
            to[q] = r;
        }
    }
    let centre = origin + Vec3::from(b.center);
    let near: Vec<(Vec3, Shine)> = points.iter().map(|p| (Vec3::from(p.0), p.1)).filter(|p| p.0.distance(centre) < b.radius + 8.0).collect();
    let mut shine: Vec<Option<Shine>> = vec![None; n];
    let mut found = 0;
    for i in 0..n {
        let v = &b.vertices[i * VERTEX_BYTES..];
        if v[ALPHA] == 0 {
            continue;
        }
        let at = origin + Vec3::from_array([0, 2, 4].map(|o| i16::from_le_bytes([v[o], v[o + 1]]) as f32 * POS_SCALE));
        if let Some(p) = near.iter().find(|p| p.0.distance_squared(at) < NEAR * NEAR) {
            let r = root(&mut to, i);
            found += usize::from(shine[r].is_none());
            shine[r] = Some(p.1);
        }
    }
    if found > 0 {
        for i in 0..n {
            let Some((times, c)) = shine[root(&mut to, i)] else { continue };
            let v = &mut b.vertices[i * VERTEX_BYTES..];
            v[ALPHA - 3..ALPHA].copy_from_slice(&c);
            v[ALPHA] = (v[ALPHA] as f32 * times).round().min(255.0) as u8;
        }
    }
    found
}

/// The vultures, ready to draw.
pub struct Flying {
    birds: Birds,
    parts: Vec<(crate::GpuPart, f32)>,
}

impl Flying {
    /// None where they are not cooked.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Flying> {
        let birds = Birds::read(&std::fs::read_to_string(dir.join(DIR).join("birds.txt")).ok()?)?;
        let texture = match r.textures.lookup(&birds.texture) {
            Some(known) => known?,
            None => {
                let bytes = nvv_cooked::read_texture(dir, &birds.texture)?;
                r.textures.load_dds(&r.gl, &birds.texture, &bytes, 0)?
            }
        };
        let parts = birds.rings.iter().map(|g| {
            // Their material is black: shapes against the sky.
            let part = Part {
                positions: g.verts.iter().map(|v| v.0).collect(),
                normals: vec![[0.0, 0.0, 1.0]; g.verts.len()],
                uvs: g.verts.iter().map(|v| v.1).collect(),
                colors: g.verts.iter().map(|v| [0, 0, 0, (v.2 * 255.0) as u8]).collect(),
                indices: g.tris.iter().map(|&i| i as u32).collect(),
                alpha: Some(Alpha::Blend),
                ..Default::default()
            };
            let reach = g.verts.iter().map(|v| Vec3::from(v.0).length()).fold(0.0, f32::max);
            r.upload_part(&part, Some(texture)).map(|mut p| {
                p.pull = 0;
                (p, reach)
            })
        });
        let parts = parts.collect::<Result<Vec<_>, _>>().ok()?;
        Some(Flying { birds, parts })
    }

    pub fn count(&self) -> usize {
        self.birds.flocks.len()
    }

    /// Those of `place` that `on` says are there, after the scene's own drawing.
    pub fn draw(&self, r: &mut Renderer, place: (bool, u32), planes: &[glam::Vec4; 6], camera: Vec3, light: &Lighting, seconds: f32, on: impl Fn(u32) -> bool) {
        let mut begun = false;
        for f in self.birds.flocks.iter().filter(|f| f.place == place) {
            let at = Vec3::from(f.pos);
            let t = f.turn;
            let m = Mat4::from_translation(at) * Mat4::from_mat3(Mat3::from_cols_array_2d(&t).transpose());
            let size = Vec3::from(t[0]).length();
            if at.distance(camera) > light.fog_far + 2500.0 * size || !on(f.reference) {
                continue;
            }
            for (g, (part, reach)) in self.birds.rings.iter().zip(&self.parts).filter(|(g, _)| g.model == f.model) {
                if planes.iter().any(|p| p.truncate().dot(at) + p.w < -reach * size * p.truncate().length()) {
                    continue;
                }
                if !std::mem::replace(&mut begun, true) {
                    r.resume();
                }
                r.draw(part, &(m * turned(g, seconds)), false);
            }
        }
        if begun {
            r.end();
        }
    }
}

/// How a ring stands at `seconds`.
fn turned(g: &nvv_cooked::effects::Ring, seconds: f32) -> Mat4 {
    let pivot = Vec3::from(g.pivot);
    let share = (seconds / g.seconds).rem_euclid(1.0);
    Mat4::from_translation(pivot) * Mat4::from_quat(Quat::from_axis_angle(Vec3::from(g.axis).normalize_or(Vec3::Z), share * std::f32::consts::TAU)) * Mat4::from_translation(-pivot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_comes_round() {
        let g = nvv_cooked::effects::Ring { seconds: 34.0, pivot: [100.0, 0.0, 0.0], axis: [0.0, 0.0, -1.0], ..Default::default() };
        let p = Vec3::new(1100.0, 0.0, 0.0);
        assert!(turned(&g, 34.0).transform_point3(p).distance(p) < 0.1);
        assert!(turned(&g, 8.5).transform_point3(p).distance(Vec3::new(100.0, -1000.0, 0.0)) < 0.5);
    }

    #[test]
    fn only_a_bright_beams_planes_are_made_brighter() {
        // Two planes; the first has the bright beam's point.
        let mut v = Vec::new();
        for (x, a) in [(0.0, 64u8), (100.0, 0), (50.0, 32), (300.0, 64), (400.0, 0), (350.0, 32)] {
            let mut one = [0u8; VERTEX_BYTES];
            one[..2].copy_from_slice(&((x / POS_SCALE) as i16).to_le_bytes());
            one[ALPHA] = a;
            v.extend_from_slice(&one);
        }
        let mut b = Batch { texture: 0, alpha: AlphaKind::Add, alpha_ref: 0, tier: nvv_cooked::Tier::Large, cell: 0, center: [200.0, 0.0, 0.0], radius: 250.0, vertices: v, indices: vec![0, 1, 2, 3, 4, 5] };
        let n = brighter(&[([1000.4, 0.0, 0.0], (2.5, [9, 255, 0])), ([9000.0, 0.0, 0.0], (2.5, [255; 3]))], Vec3::new(1000.0, 0.0, 0.0), &mut b);
        let a: Vec<u8> = b.vertices.chunks_exact(VERTEX_BYTES).map(|v| v[ALPHA]).collect();
        assert_eq!((n, a), (1, vec![160, 0, 80, 64, 0, 32]));
        assert_eq!(b.vertices[ALPHA - 3..ALPHA], [9, 255, 0]);
    }
}
