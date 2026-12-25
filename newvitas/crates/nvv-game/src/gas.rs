//! The clouds of leaking gas in the metros and vaults (Fallout 3's `TrapGasFire01`): which a
//! shot crosses, which hold a muzzle, which a blast reaches, and the haze they are drawn as.
//!
//! The original draws one as a shell that bends the picture behind it, with nothing solid of
//! its own. Bending the picture needs a copy of it each frame, which the Vita has no time
//! for: the cloud is drawn as a few faint wisps turning and rising instead [design]. What
//! sets one off follows NVForever `gas_traps.rs`.

use nvv_cooked::interiors::Place;
use glam::Vec3;

/// A placed cloud and its volume.
#[derive(Clone, Debug)]
pub struct Cloud {
    pub r: u32,
    pub place: Place,
    pub centre: Vec3,
    /// Its turn about z, clockwise, as placements turn.
    pub turn: f32,
    pub half: Vec3,
    /// The weapon its script takes a spark for (`GasTrapDummy` of its own plugin).
    pub spark: u32,
}

impl Cloud {
    /// Whether its volume is a ball (its half sizes alike), else a box.
    fn round(&self) -> bool {
        self.half.max_element() - self.half.min_element() <= 0.05 * self.half.max_element()
    }

    /// `v` turned into its own frame.
    fn turned(&self, v: Vec3) -> Vec3 {
        let (s, c) = self.turn.sin_cos();
        Vec3::new(v.x * c - v.y * s, v.x * s + v.y * c, v.z)
    }

    /// Whether the way `a`-`b` goes through it, or lies in it: how far along it enters (0
    /// when it starts inside, 1 at `b`).
    pub fn crossed(&self, a: Vec3, b: Vec3) -> Option<f32> {
        let (o, d) = (self.turned(a - self.centre), self.turned(b - a));
        if self.round() {
            let r = self.half.max_element();
            if o.length_squared() <= r * r {
                return Some(0.0);
            }
            let dd = d.length_squared();
            if dd < 1e-6 {
                return None;
            }
            let (m, c) = (o.dot(d), o.length_squared() - r * r);
            let q = m * m - dd * c;
            let t = (-m - q.max(0.0).sqrt()) / dd;
            return (q >= 0.0 && (0.0..=1.0).contains(&t)).then_some(t);
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for i in 0..3 {
            if d[i].abs() < 1e-6 {
                if o[i].abs() > self.half[i] {
                    return None;
                }
                continue;
            }
            let (p, q) = ((-self.half[i] - o[i]) / d[i], (self.half[i] - o[i]) / d[i]);
            lo = lo.max(p.min(q));
            hi = hi.min(p.max(q));
        }
        (lo <= hi).then_some(lo)
    }

    /// Whether `p` is in it (a muzzle).
    pub fn holds(&self, p: Vec3) -> bool {
        self.crossed(p, p).is_some()
    }

    /// Whether a blast at `at` of `radius` reaches it.
    pub fn reached(&self, at: Vec3, radius: f32) -> bool {
        let o = self.turned(at - self.centre);
        if self.round() {
            return o.length() < radius + self.half.max_element();
        }
        (o - o.clamp(-self.half, self.half)).length() < radius
    }
}

/// One wisp of a cloud's haze, turned to the view.
#[derive(Clone, Copy, Debug)]
pub struct Wisp {
    pub at: Vec3,
    pub size: f32,
    pub angle: f32,
    pub color: [f32; 4],
}

/// Wisps in a cloud.
const WISPS: u32 = 3;
/// Seconds a wisp takes from the bottom of its cloud to the top.
const RISE: f32 = 7.0;
/// How much a wisp hides at its thickest [design: seen when looked for, and what is behind it
/// still plain].
const THICKEST: f32 = 0.55;
/// Where the haze starts to thin with distance, and where it is gone.
const THIN: (f32, f32) = (2200.0, 3600.0);
/// The most of the screen the haze may cover, pixels (every layer counted).
const MOST_PIXELS: f32 = 700_000.0;

/// The haze of `clouds` (nearest first) seen from `eye` at `t` seconds, laid in `out`.
/// `focal` is pixels per unit at distance 1.
pub fn haze<'a>(clouds: impl Iterator<Item = &'a Cloud>, eye: Vec3, t: f32, focal: f32, out: &mut Vec<Wisp>) {
    out.clear();
    let mut pixels = 0.0;
    for c in clouds {
        let far = c.centre.distance(eye);
        if far >= THIN.1 {
            break;
        }
        let thin = 1.0 - ((far - THIN.0) / (THIN.1 - THIN.0)).clamp(0.0, 1.0);
        let r = c.half.max_element();
        // Each cloud at its own point of the cycle.
        let own = (c.r.wrapping_mul(0x9E37_79B9) >> 16) as f32 / 65536.0;
        for k in 0..WISPS {
            let turn = own * 6.283 + k as f32 * 2.094;
            let rise = (t / RISE + own + k as f32 / WISPS as f32).fract();
            let way = turn + t * if k % 2 == 0 { 0.21 } else { -0.17 };
            let at = c.centre + Vec3::new(way.cos() * 0.38 * r, way.sin() * 0.38 * r, (rise - 0.5) * 0.9 * c.half.z);
            // One the eye comes up to thins out, so it never fills the screen at once.
            let near = ((at.distance(eye) - 40.0) / 160.0).clamp(0.0, 1.0);
            let a = THICKEST * (rise * std::f32::consts::PI).sin() * thin * near;
            let size = r * 1.75;
            let px = (size * focal / at.distance(eye).max(1.0)).min(480.0);
            if a < 0.004 || pixels + px * px > MOST_PIXELS {
                continue;
            }
            pixels += px * px;
            out.push(Wisp { at, size, angle: turn + t * if k % 2 == 0 { 0.13 } else { -0.1 }, color: [1.0, 1.0, 1.0, a] });
        }
    }
}

/// The side of the wisp's picture.
pub const PICTURE: u32 = 128;

/// The picture of a wisp, RGBA: streaks of light and dark in a soft round patch, clear at its
/// edge.
pub fn picture() -> Vec<u8> {
    let hash = |x: i32, y: i32| {
        let mut h = (x as u32).wrapping_mul(0x27D4_EB2D) ^ (y as u32).wrapping_mul(0x1656_67B1);
        h = (h ^ (h >> 15)).wrapping_mul(0x85EB_CA6B);
        ((h ^ (h >> 13)) & 0xFFFF) as f32 / 65535.0
    };
    let noise = |x: f32, y: f32| {
        let (ix, iy) = (x.floor(), y.floor());
        let (fx, fy) = (x - ix, y - iy);
        let (u, v) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
        let (ix, iy) = (ix as i32, iy as i32);
        let top = hash(ix, iy) * (1.0 - u) + hash(ix + 1, iy) * u;
        let low = hash(ix, iy + 1) * (1.0 - u) + hash(ix + 1, iy + 1) * u;
        top * (1.0 - v) + low * v
    };
    let clouds = |x: f32, y: f32| noise(x, y) * 0.5 + noise(x * 2.1 + 9.0, y * 2.1) * 0.3 + noise(x * 4.3, y * 4.3 + 5.0) * 0.2;
    let n = PICTURE as usize;
    let mut out = Vec::with_capacity(n * n * 4);
    for j in 0..n {
        for i in 0..n {
            let (x, y) = ((i as f32 + 0.5) / n as f32 * 2.0 - 1.0, (j as f32 + 0.5) / n as f32 * 2.0 - 1.0);
            let r = (x * x + y * y).sqrt();
            // The noise pushed about by itself: streaks, not blots.
            let (wx, wy) = (clouds(x * 2.0 + 3.0, y * 2.0) - 0.5, clouds(x * 2.0, y * 2.0 + 7.0) - 0.5);
            let a = clouds(x * 3.2 + wx * 4.0 + 20.0, y * 3.2 + wy * 4.0 + 20.0);
            let light = clouds(x * 4.5 + wy * 4.0 + 40.0, y * 4.5 + wx * 4.0);
            let edge = ((1.0 - r) / 0.7).clamp(0.0, 1.0);
            let edge = edge * edge * (3.0 - 2.0 * edge);
            let a = ((a - 0.34) / 0.30).clamp(0.0, 1.0) * edge;
            let l = 0.12 + 0.76 * ((light - 0.34) / 0.32).clamp(0.0, 1.0);
            let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            out.extend_from_slice(&[b(l), b(l * 0.97), b(l * 0.88), b(a)]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ball(r: u32, x: f32) -> Cloud {
        Cloud { r, place: Place::Interior(1), centre: Vec3::new(x, 0.0, 0.0), turn: 0.7, half: Vec3::splat(128.0), spark: 0x0A00_01F6 }
    }

    /// As NVForever's own test of its rule.
    #[test]
    fn shots_muzzles_and_blasts_find_the_clouds_they_reach() {
        let (a, b) = (ball(1, 0.0), ball(2, 1000.0));
        let v = |x: f32, y: f32| Vec3::new(x, y, 0.0);
        let t = a.crossed(v(-500.0, 0.0), v(500.0, 0.0)).expect("through the middle");
        assert!((t - 0.372).abs() < 1e-3, "{t}");
        assert!(b.crossed(v(-500.0, 0.0), v(500.0, 0.0)).is_none(), "short of the second");
        assert!(b.crossed(v(-500.0, 0.0), v(1500.0, 0.0)).is_some());
        assert!(a.crossed(v(-500.0, 200.0), v(500.0, 200.0)).is_none(), "beside it");
        assert!(a.crossed(v(-500.0, 0.0), v(-200.0, 0.0)).is_none(), "stops short of it");
        assert!(a.crossed(v(500.0, 0.0), v(900.0, 0.0)).is_none(), "leaves it behind");
        assert_eq!(a.crossed(v(10.0, 10.0), v(20.0, 10.0)), Some(0.0), "all of it inside");
        assert!(a.holds(v(50.0, 0.0)) && !a.holds(v(500.0, 0.0)));
        assert!(a.reached(v(300.0, 0.0), 200.0), "reaches its edge");
        assert!(!a.reached(v(500.0, 0.0), 200.0) && a.reached(v(500.0, 0.0), 400.0));
    }

    #[test]
    fn a_box_is_crossed_through_its_faces_and_turned() {
        let mut c = Cloud { half: Vec3::new(20.0, 60.0, 20.0), turn: 0.0, ..ball(1, 0.0) };
        let v = |x: f32, y: f32| Vec3::new(x, y, 0.0);
        assert!(c.crossed(v(-100.0, 50.0), v(100.0, 50.0)).is_some());
        assert!(c.crossed(v(-100.0, 65.0), v(100.0, 65.0)).is_none());
        assert!(c.crossed(v(30.0, 0.0), v(100.0, 0.0)).is_none(), "beyond it");
        // A quarter turn: long along x now.
        c.turn = std::f32::consts::FRAC_PI_2;
        assert!(c.crossed(v(50.0, -100.0), v(50.0, 100.0)).is_some() && c.crossed(v(-100.0, 50.0), v(100.0, 50.0)).is_none());
        assert!(c.holds(v(50.0, 0.0)) && !c.holds(v(0.0, 50.0)));
        assert!(c.reached(v(100.0, 0.0), 45.0) && !c.reached(v(0.0, 100.0), 45.0));
    }

    /// The haze stays faint, inside its cloud, within its share of the screen, moves smoothly,
    /// and is gone far off and at the eye.
    #[test]
    fn the_haze_is_faint_and_bounded() {
        let clouds: Vec<Cloud> = (0..12).map(|k| ball(100 + k, k as f32 * 260.0)).collect();
        let (mut out, mut last) = (Vec::new(), Vec::<Wisp>::new());
        for f in 0..900 {
            let eye = Vec3::new(-200.0, 30.0, 40.0);
            haze(clouds.iter(), eye, f as f32 / 60.0, 480.0, &mut out);
            assert!(!out.is_empty());
            assert!(out.iter().map(|w| (w.size * 480.0 / w.at.distance(eye)).min(480.0).powi(2)).sum::<f32>() <= MOST_PIXELS);
            for w in &out {
                assert!(w.color[3] <= THICKEST && w.at.is_finite());
                assert!(clouds.iter().any(|c| c.holds(w.at)));
            }
            for w in &out {
                if let Some(o) = last.iter().find(|o| o.at.distance(w.at) < 5.0) {
                    assert!((o.color[3] - w.color[3]).abs() < 0.03);
                }
            }
            last = out.clone();
        }
        haze(clouds.iter(), Vec3::new(0.0, 9000.0, 0.0), 1.0, 480.0, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn the_picture_is_clear_at_its_edge() {
        let (p, n) = (picture(), PICTURE as usize);
        assert_eq!(p.len(), n * n * 4);
        for i in 0..n {
            for (x, y) in [(i, 0), (i, n - 1), (0, i), (n - 1, i)] {
                assert!(p[(y * n + x) * 4 + 3] <= 2);
            }
        }
        assert!((0..n * n).any(|k| p[k * 4 + 3] > 150));
    }
}
