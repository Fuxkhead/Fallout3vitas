//! The lamps of a room as they fall on what is not baked: people, what lies about, doors and
//! the hands. The walls have their lamps cooked into them; everybody else had the room's
//! ambient light alone, the same grey under a lamp as in a dark corner (the player,
//! 2026-12-31). A model takes one light from one side here, so the lamps that reach it are
//! made one: from where most of it comes, the rest spread round.

use crate::Lighting;
use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    pub at: Vec3,
    pub radius: f32,
    /// Its colour by its strength (display values, as the walls' bake counts it).
    pub colour: Vec3,
}

/// Of the light that comes from every side, so much reaches a surface [design: half faces
/// away from each lamp].
const SPREAD: f32 = 0.45;
/// The most light a lamp-lit thing takes: the walls' bake stops there too.
const MOST: f32 = 2.0;

/// `light` with `lamps` as they reach `at` (the middle of a thing).
pub fn lit(light: &Lighting, lamps: &[Lamp], at: Vec3) -> Lighting {
    let mut l = *light;
    let lum = |c: Vec3| c.dot(Vec3::new(0.3, 0.59, 0.11));
    let (mut sum, mut from, mut whole) = (Vec3::ZERO, Vec3::ZERO, 0.0f32);
    for p in lamps {
        let d = p.at - at;
        let d2 = d.length_squared();
        if d2 >= p.radius * p.radius {
            continue;
        }
        let c = p.colour * (1.0 - d2 / (p.radius * p.radius));
        let k = lum(c);
        sum += c;
        whole += k;
        // (A lamp inside the thing lights it from no side.)
        from += d / d2.sqrt().max(40.0) * k;
    }
    if whole < 0.003 {
        return l;
    }
    // The room's own light from a side joins in.
    let own = lum(l.sun_col);
    let all = l.sun_col + sum;
    let dir = from + l.sun_dir * own;
    let one = (dir.length() / (whole + own).max(1e-4)).clamp(0.0, 1.0);
    l.sun_dir = dir.try_normalize().unwrap_or(l.sun_dir);
    l.sun_col = (all * one).min(Vec3::splat(MOST));
    l.ambient = (l.ambient + all * (1.0 - one) * SPREAD).min(Vec3::splat(MOST));
    l
}

/// How bright a glow is at `seconds`: it breathes, slowly [design].
pub fn pulse(seconds: f32) -> f32 {
    0.86 + 0.14 * (seconds * 2.1).sin()
}

/// `light` on a thing that glows by itself in `colour`: seen in the dark as in the light.
pub fn aglow(light: &Lighting, colour: [f32; 3], seconds: f32) -> Lighting {
    let mut l = *light;
    l.ambient = (l.ambient + Vec3::from(colour) * 0.95 * pulse(seconds)).min(Vec3::splat(MOST));
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Lighting {
        Lighting { sun_dir: Vec3::Z, sun_col: Vec3::splat(0.1), ambient: Vec3::splat(0.2), ..Lighting::default() }
    }

    #[test]
    fn what_glows_is_seen_in_the_dark_in_its_colour() {
        let dark = Lighting { sun_col: Vec3::ZERO, ambient: Vec3::ZERO, ..Lighting::default() };
        for k in 0..60 {
            let l = aglow(&dark, [0.75, 1.0, 0.54], k as f32 * 0.1);
            assert!(l.ambient.y > 0.6 && l.ambient.y > l.ambient.x && l.ambient.x > l.ambient.z);
        }
    }

    #[test]
    fn a_lamp_lights_from_its_side_and_only_so_far() {
        let lamp = Lamp { at: Vec3::new(100.0, 0.0, 0.0), radius: 400.0, colour: Vec3::new(1.0, 0.8, 0.5) };
        let l = lit(&room(), &[lamp], Vec3::ZERO);
        assert!(l.sun_dir.x > 0.9 && l.sun_col.x > 0.8 && l.sun_col.x > l.sun_col.z, "{l:?}");
        let far = lit(&room(), &[lamp], Vec3::new(-400.0, 0.0, 0.0));
        assert_eq!((far.sun_col, far.ambient), (room().sun_col, room().ambient));
        // One each side: from no side, but light all the same.
        let two = lit(&room(), &[lamp, Lamp { at: Vec3::new(-100.0, 0.0, 0.0), ..lamp }], Vec3::ZERO);
        assert!(two.sun_col.x < 0.3 && two.ambient.x > 0.6, "{two:?}");
        let many = lit(&room(), &[Lamp { colour: Vec3::splat(9.0), ..lamp }; 5], Vec3::ZERO);
        assert!(many.sun_col.max_element() <= MOST && many.ambient.max_element() <= MOST);
    }
}
