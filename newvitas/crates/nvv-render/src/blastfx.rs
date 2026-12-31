//! Depth-tested particle billboards. Alpha particles draw from far to near.
use crate::Renderer;
use glam::{Mat4, Vec3};
use glow::HasContext;

const VS: &str = r#"
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
attribute lowp vec4 a_col;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_Position = vec4(a_pos, 1.0);
    v_uv = a_uv;
    v_col = a_col;
}
"#;
const FS: &str = r#"
uniform sampler2D u_tex;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv) * v_col;
}
"#;
const MAX_PIXELS: f32 = 1_500_000.0;

pub struct Sprite {
    pub at: Vec3,
    pub size: f32,
    pub angle: f32,
    pub color: [f32; 4],
    pub uv: [f32; 4],
    pub texture: usize,
    pub blend: [u8; 2],
    /// Laid on a surface, not facing the view: from its middle to the middle of its right
    /// side and of its top (a bullet's mark).
    pub flat: Option<[Vec3; 2]>,
}

/// A mark is drawn this much nearer the eye than the surface it lies on (a share of its
/// distance, and at least so many units), as the world's own decals are.
const FLAT_PULL: f32 = crate::DECAL_PULL;
const FLAT_PULL_MIN: f32 = crate::DECAL_PULL_MIN;

struct Projected {
    /// A flat one's corners on the screen (x, y, depth), from the bottom left round.
    corners: Option<[[f32; 3]; 4]>,
    sprite: Sprite,
    depth: f32,
    x: f32,
    y: f32,
    size: f32,
}

pub struct Billboards {
    program: glow::Program,
    tex: Option<glow::UniformLocation>,
    vbo: glow::Buffer,
    projected: Vec<Projected>,
    verts: Vec<f32>,
    batches: Vec<((usize, [u8; 2]), i32, i32)>,
}

impl Billboards {
    pub fn new(r: &Renderer) -> Result<Self, String> {
        unsafe {
            let gl = &r.gl;
            let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
            let program = gl.create_program()?;
            if let Err(e) = crate::compile(gl, program, prelude, r.vita, "", VS, FS) {
                gl.delete_program(program);
                return Err(e);
            }
            let vbo = match gl.create_buffer() {
                Ok(vbo) => vbo,
                Err(e) => { gl.delete_program(program); return Err(e); }
            };
            Ok(Self { program, tex: gl.get_uniform_location(program, "u_tex"), vbo,
                projected: Vec::new(), verts: Vec::new(), batches: Vec::new() })
        }
    }

    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, eye: Vec3, focal: f32, sprites: impl Iterator<Item = Sprite>) {
        self.projected.clear();
        for sprite in sprites {
            if let Some([side, up]) = sprite.flat {
                if let Some(corners) = laid(viewproj, eye, sprite.at, side, up) {
                    let depth = corners.iter().map(|c| c[2]).sum::<f32>() / 4.0;
                    let (lo, hi) = corners.iter().fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(c[0]), b.max(c[0])));
                    self.projected.push(Projected { corners: Some(corners), sprite, depth, x: 0.0, y: 0.0, size: ((hi - lo) * 480.0).min(480.0) });
                }
                continue;
            }
            let p = *viewproj * sprite.at.extend(1.0);
            if !p.is_finite() || p.w <= 1.0 || p.z < -p.w || p.z > p.w { continue; }
            let x = (p.x / p.w * 0.5 + 0.5) * 960.0;
            let y = (0.5 - p.y / p.w * 0.5) * 544.0;
            let size = (sprite.size * focal / p.w).min(480.0);
            if size < 1.0 || x + size < 0.0 || x - size > 960.0 || y + size < 0.0 || y - size > 544.0 { continue; }
            self.projected.push(Projected { corners: None, sprite, depth: p.z / p.w, x, y, size });
        }
        if self.projected.is_empty() { return; }
        self.projected.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        let mut cost = 0.0;
        self.projected.retain(|p| {
            let pixels = p.size * p.size;
            if cost + pixels > MAX_PIXELS { return false; }
            cost += pixels;
            true
        });
        self.verts.clear();
        self.batches.clear();
        for p in self.projected.iter().rev() {
            let s = &p.sprite;
            let (sin, cos) = s.angle.sin_cos();
            let [u0, v0, u1, v1] = s.uv;
            let color = f32::from_bits(u32::from_le_bytes(s.color.map(|x| (x.clamp(0.0,1.0)*255.0).round() as u8)));
            let key = (s.texture, s.blend);
            if let Some((_, _, length)) = self.batches.last_mut().filter(|b| b.0 == key) {
                *length += 6;
            } else {
                self.batches.push((key, (self.verts.len()/6) as i32, 6));
            }
            if let Some(c) = &p.corners {
                for (k, u, v) in [(0, u0, v1), (1, u1, v1), (2, u1, v0), (0, u0, v1), (2, u1, v0), (3, u0, v0)] {
                    self.verts.extend_from_slice(&[c[k][0], c[k][1], c[k][2], u, v, color]);
                }
                continue;
            }
            for (x,y,u,v) in [(-1.0,-1.0,u0,v0),(1.0,-1.0,u1,v0),(1.0,1.0,u1,v1),(-1.0,-1.0,u0,v0),(1.0,1.0,u1,v1),(-1.0,1.0,u0,v1)] {
                let px = p.x + (x*cos-y*sin)*p.size*0.5;
                let py = p.y + (x*sin+y*cos)*p.size*0.5;
                self.verts.extend_from_slice(&[px/480.0-1.0,1.0-py/272.0,p.depth,u,v,color]);
            }
        }
        if self.verts.is_empty() { return; }
        r.draw_both();
        let gl = &r.gl;
        unsafe {
            gl.use_program(Some(self.program));
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.enable(glow::BLEND);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            let data = std::slice::from_raw_parts(self.verts.as_ptr() as *const u8, self.verts.len()*4);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, data, glow::STREAM_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.enable_vertex_attrib_array(2);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
            gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 24, 12);
            gl.vertex_attrib_pointer_f32(3, 4, glow::UNSIGNED_BYTE, true, 24, 20);
            for &((texture, [src,dst]), start, count) in &self.batches {
                gl.blend_func(blend(src, true), blend(dst, false));
                gl.bind_texture(glow::TEXTURE_2D, Some(r.textures.get(texture)));
                gl.draw_arrays(glow::TRIANGLES, start, count);
                r.stats.draws += 1;
                r.stats.triangles += count as u64 / 3;
            }
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
        r.release_program();
    }
}

/// Where the corners of a mark at `at` fall on the screen, a hair nearer than its surface;
/// None when it is out of sight or seen from behind.
fn laid(viewproj: &Mat4, eye: Vec3, at: Vec3, side: Vec3, up: Vec3) -> Option<[[f32; 3]; 4]> {
    let to = eye - at;
    let far = to.length();
    if side.cross(up).dot(to) <= 0.0 || far < 1.0 {
        return None;
    }
    let pull = to / far * (far * FLAT_PULL).max(FLAT_PULL_MIN).min(far * 0.5);
    let mut out = [[0.0; 3]; 4];
    for (c, k) in out.iter_mut().zip([-side - up, side - up, side + up, up - side]) {
        let p = *viewproj * (at + k + pull).extend(1.0);
        if !p.is_finite() || p.w <= 1.0 {
            return None;
        }
        *c = [p.x / p.w, p.y / p.w, p.z / p.w];
    }
    let off = |f: fn(&[f32; 3]) -> bool| out.iter().all(f);
    (!off(|c| c[0] < -1.0) && !off(|c| c[0] > 1.0) && !off(|c| c[1] < -1.0) && !off(|c| c[1] > 1.0)).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_lies_on_its_wall() {
        let eye = Vec3::new(0.0, 0.0, 100.0);
        let vp = Mat4::perspective_rh_gl(1.0, 960.0 / 544.0, 5.0, 10000.0) * Mat4::look_at_rh(eye, eye + Vec3::Y, Vec3::Z);
        // A wall ahead, facing back at the eye: its side to the right, its top up.
        let c = laid(&vp, eye, Vec3::new(0.0, 300.0, 100.0), Vec3::X * 10.0, Vec3::Z * 10.0).unwrap();
        assert!(c[0][0] < 0.0 && c[0][1] < 0.0 && c[2][0] > 0.0 && c[2][1] > 0.0, "{c:?}");
        let wall = vp * Vec3::new(0.0, 300.0, 100.0).extend(1.0);
        assert!(c[0][2] < wall.z / wall.w, "not in front of its wall");
        // From behind, or behind the eye: not at all.
        assert!(laid(&vp, eye, Vec3::new(0.0, 300.0, 100.0), -Vec3::X * 10.0, Vec3::Z * 10.0).is_none());
        assert!(laid(&vp, eye, Vec3::new(0.0, -300.0, 100.0), -Vec3::X * 10.0, Vec3::Z * 10.0).is_none());
    }
}

fn blend(factor: u8, source: bool) -> u32 {
    match factor {
        0 => glow::ONE,
        1 => glow::ZERO,
        2 if !source => glow::SRC_COLOR,
        3 if !source => glow::ONE_MINUS_SRC_COLOR,
        4 if source => glow::DST_COLOR,
        5 if source => glow::ONE_MINUS_DST_COLOR,
        6 => glow::SRC_ALPHA,
        7 => glow::ONE_MINUS_SRC_ALPHA,
        8 => glow::DST_ALPHA,
        9 => glow::ONE_MINUS_DST_ALPHA,
        10 if source => glow::SRC_ALPHA_SATURATE,
        _ if source => glow::SRC_ALPHA,
        _ => glow::ONE_MINUS_SRC_ALPHA,
    }
}
