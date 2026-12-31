//! The loose objects of the world (`actors/loose.txt`, `nvv_cooked::loose`): where each
//! is now, which are near the player, and which one a ray from the eye meets first.

use glam::{Mat3, Mat4, Quat, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::loose::{ItemBody, Loose};
use std::collections::HashMap;
use std::path::Path;

/// How far from the eye a loose object can be taken or held, game units [NVForever
/// grab.md §3: the activation reach, 150].
pub const REACH: f32 = 150.0;
/// How far past a small item's box the crosshair may be and still pick it, game units
/// [design].
pub const BESIDE: f32 = 4.0;
/// A held object is kept at least this far ahead of the eye [NVForever grab.md §3: 50].
pub const MIN_HOLD: f32 = 50.0;
/// Heaviest object picked up, and the weight from which the player walks while holding,
/// kg [NVForever grab.md §3: 100 and 25, for the plugins set neither setting].
pub const MAX_WEIGHT: f32 = 100.0;
pub const WALK_WEIGHT: f32 = 25.0;
/// Touches this near the screen's edges are thumbs holding the Vita, not gestures,
/// points [design].
pub const BEZEL: f32 = 24.0;
/// Width and height of an exterior grid cell, game units.
const CELL: f32 = 4096.0;

/// One loose object and where it is now (kept small: there are some 22,000).
#[derive(Clone, Debug)]
pub struct LooseObj {
    pub form_id: u32,
    pub base: u32,
    pub place: Place,
    /// Where it is now and how it is turned (moved by physics or scripts since it was
    /// cooked), and its scale.
    pub pos: Vec3,
    pub rot: Quat,
    pub scale: f32,
    /// Indices into [`LooseSet::models`] and [`LooseSet::names`].
    pub model: u16,
    pub name: u16,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
    pub item: bool,
    pub holdable: bool,
    pub disabled: bool,
    /// Shown and hidden by the game's Enable and Disable, never moved
    /// (`nvv_cooked::loose::toggled`).
    pub fixed: bool,
    /// Taken by the player (gone from the world).
    pub taken: bool,
}

/// Room the list of them keeps for things put into the world later (dropped, made by a
/// script): it grows by so many, never to twice itself.
const SPARE: usize = 512;

impl LooseObj {
    /// Its world matrix now.
    pub fn pose(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(Vec3::splat(self.scale), self.rot, self.pos)
    }

    /// Puts it at world matrix `m` (uniform scale kept).
    pub fn set_pose(&mut self, m: &Mat4) {
        let (_, q, t) = m.to_scale_rotation_translation();
        if q.is_finite() && t.is_finite() {
            self.pos = t;
            self.rot = q.normalize();
        }
    }

    /// Its reference angles now (as the records and NVForever keep them).
    pub fn angles(&self) -> [f32; 3] {
        angles(Mat3::from_quat(self.rot))
    }

    /// Radius of its box at its scale.
    pub fn radius(&self) -> f32 {
        Vec3::from(self.half).length() * self.scale
    }
}

/// Loose objects nearer the player's feet than this (across) are walked against
/// ([`LooseSet::solids_near`]), game units: the player moves at most 34 a frame.
pub const SOLID_NEAR: f32 = 160.0;
/// A fixed object (shown and hidden by the game) bigger than this across (half size, game
/// units) is not walked against: one box would not be its shape (a building's piece, a
/// wall with a gap) [design].
pub const FIXED_SOLID_MAX: f32 = 150.0;
/// A fixed object of a world with at least this radius (game units) is seen from as far as
/// the scenery baked into its cell, which has it left out: the cooker's own bound for what
/// is only drawn close by (`nvv_cook::SMALL_RADIUS`). Megaton's outer wall is five such
/// pieces, 1,541 to 3,327 units in radius, since the bomb can take them away.
pub const BIG_FIXED: f32 = 150.0;
/// A loose object whose box is at least this big across and up (half sizes, game units)
/// stands in the player's way; smaller ones (cans, books, tools) are kicked aside instead
/// [design: the original's character controller pushes every Havok object it meets; what
/// it walks against is the game's, unmeasured].
pub const SOLID_HALF: f32 = 8.0;
/// The heaviest object the player pushes by walking into it, kg; heavier ones stand fast
/// [design: the barrels weigh 45-50 kg (`Barrel01`, `NVWoodBarrel`, `ToxicBarrel`), the
/// Nellis crates 60 and up].
pub const PUSH_MAX: f32 = 55.0;

/// A loose object near the player as a box: its index, world centre and axes (each
/// scaled by its half size), mass, and whether it stands in the way.
#[derive(Clone, Copy, Debug)]
pub struct Solid {
    pub k: usize,
    pub centre: Vec3,
    pub axes: [Vec3; 3],
    pub mass: f32,
    pub solid: bool,
}

impl Solid {
    /// The box's nearest gap to the player's capsule at `feet` (its spheres' centres at
    /// `spheres` above the feet), and from which sphere.
    pub fn gap(&self, feet: Vec3, spheres: &[f32]) -> f32 {
        spheres
            .iter()
            .map(|&z| {
                let c = feet + Vec3::Z * z;
                c.distance(nvv_phys::box_closest(c, self.centre, self.axes))
            })
            .fold(f32::MAX, f32::min)
    }
}

/// Where loose objects are grouped: an interior, or an exterior grid cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Bucket {
    Interior(u32),
    Cell(u32, i32, i32),
}

fn bucket(place: Place, at: Vec3) -> Bucket {
    match place {
        Place::Interior(c) => Bucket::Interior(c),
        Place::Exterior(w) => Bucket::Cell(w, (at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32),
    }
}

/// Every loose object, grouped by place, and the models and names they share.
#[derive(Default)]
pub struct LooseSet {
    pub objs: Vec<LooseObj>,
    pub models: Vec<String>,
    pub names: Vec<String>,
    by: HashMap<Bucket, Vec<usize>>,
    /// The big fixed ones of each world ([`BIG_FIXED`]), for [`LooseSet::big_near`].
    big: HashMap<u32, Vec<usize>>,
    /// The first of each kind that lies somewhere to be taken, by base
    /// ([`LooseSet::body_of`]). Looked for among all of them each time, one thing the game
    /// made that is no item (an ash pile, a mine) went through 83,967 of them, nine of them
    /// a second in the frame: 150 ms (device log 2026-12-27).
    first: HashMap<u32, u32>,
    /// How each kind of item lies in the world, by base (`actors/items.txt`; empty before the
    /// cook of 2026-12-26).
    pub bodies: Vec<ItemBody>,
}

impl LooseSet {
    /// The loose objects among `near` within [`SOLID_NEAR`] of `feet` as boxes, at the pose
    /// `pose_of` gives (a moving one's, else its own); `skip` (the one held) is left out.
    pub fn solids_near(&self, near: &[usize], feet: Vec3, pose_of: &dyn Fn(&LooseObj) -> Mat4, skip: Option<u32>, out: &mut Vec<Solid>) {
        out.clear();
        for &k in near {
            let Some(o) = self.objs.get(k) else { continue };
            if o.taken || o.disabled || Some(o.form_id) == skip {
                continue;
            }
            let m = pose_of(o);
            let centre = m.transform_point3(Vec3::from(o.centre));
            let reach = SOLID_NEAR + o.radius();
            if (centre - feet).truncate().length() > reach || (centre.z - feet.z).abs() > reach + 200.0 {
                continue;
            }
            let h = Vec3::from(o.half);
            let axes = [m.transform_vector3(Vec3::X * h.x), m.transform_vector3(Vec3::Y * h.y), m.transform_vector3(Vec3::Z * h.z)];
            let across = axes[0].truncate().length().max(axes[1].truncate().length()).max(axes[2].truncate().length());
            let up = axes.iter().map(|a| a.z.abs()).fold(0.0, f32::max);
            let solid = across >= SOLID_HALF && up >= SOLID_HALF * 0.5 && !(o.fixed && across > FIXED_SOLID_MAX);
            // A fixed one never moves: it weighs as much as anything can.
            let mass = if o.fixed { f32::MAX } else { o.mass };
            out.push(Solid { k, centre, axes, mass, solid });
        }
    }

    /// Reads `actors/loose.txt` under the cooked folder `dir` (empty without it).
    pub fn read(dir: &Path) -> LooseSet {
        let text = std::fs::read_to_string(dir.join("actors").join("loose.txt")).unwrap_or_default();
        let mut set = LooseSet::default();
        let mut model_ix: HashMap<String, u16> = HashMap::new();
        let mut name_ix: HashMap<String, u16> = HashMap::new();
        let index = |table: &mut Vec<String>, ix: &mut HashMap<String, u16>, v: String| -> u16 {
            *ix.entry(v.clone()).or_insert_with(|| {
                table.push(v);
                (table.len() - 1) as u16
            })
        };
        for l in text.lines() {
            let Some(d) = Loose::parse(l) else { continue };
            let Some(place) = parse_place(&d.place) else { continue };
            let Some(model) = d.model else { continue };
            if set.models.len() >= u16::MAX as usize || set.names.len() >= u16::MAX as usize {
                break;
            }
            let model = index(&mut set.models, &mut model_ix, model);
            let name = index(&mut set.names, &mut name_ix, d.name);
            let scale = if d.scale.is_finite() && d.scale > 0.0 { d.scale } else { 1.0 };
            let rot = Quat::from_mat3(&rotation(d.rot)).normalize();
            let k = set.objs.len();
            set.by.entry(bucket(place, Vec3::from(d.pos))).or_default().push(k);
            set.objs.push(LooseObj {
                form_id: d.form_id,
                base: d.base,
                place,
                pos: Vec3::from(d.pos),
                rot,
                scale,
                model,
                name,
                mass: d.mass,
                centre: d.centre,
                half: d.half,
                item: d.item,
                holdable: d.holdable,
                disabled: d.disabled,
                fixed: d.fixed,
                taken: false,
            });
        }
        // Grown by pushing, a list holds up to twice what it uses: the 119266 objects of
        // Tale of Two Wastelands left about 1.5 MiB spare (2026-12-06). Not to the last one
        // either: with no room at all the first thing the player dropped doubled the list,
        // 7.7 MiB held for good (device log 2026-12-28).
        set.objs.shrink_to(set.objs.len() + SPARE);
        for (k, o) in set.objs.iter().enumerate() {
            if let (true, Place::Exterior(w)) = (o.fixed && o.radius() >= BIG_FIXED, o.place) {
                set.big.entry(w).or_default().push(k);
            }
            if o.item && !o.fixed {
                set.first.entry(o.base).or_insert(k as u32);
            }
        }
        set.first.shrink_to_fit();
        for v in set.by.values_mut() {
            v.shrink_to_fit();
        }
        set.models.shrink_to_fit();
        set.names.shrink_to_fit();
        set.bodies = std::fs::read_to_string(dir.join("actors").join("items.txt")).unwrap_or_default().lines().filter_map(ItemBody::parse).collect();
        set.bodies.sort_by_key(|b| b.base);
        set.bodies.shrink_to_fit();
        set
    }

    /// How item `base` lies in the world: its own line, else as one of its kind that lies
    /// somewhere does (cooked before 2026-12-26). None: nothing to show it with.
    pub fn body_of(&self, base: u32) -> Option<ItemBody> {
        if let Ok(k) = self.bodies.binary_search_by_key(&base, |b| b.base) {
            return Some(self.bodies[k]);
        }
        let k = *self.first.get(&base)? as usize;
        let o = &self.objs[k];
        Some(ItemBody { base, model: ItemBody::model_of(self.model(k))?, mass: o.mass, centre: o.centre, half: o.half, up: 0, down: 0 })
    }

    /// Adds an item the game made during play (dropped, fallen from a hand, placed by a
    /// script), drawn and taken as the cooked ones are. Its index.
    pub fn add(&mut self, form_id: u32, body: &ItemBody, place: Place, pos: Vec3, rot: Quat, name: &str) -> Option<usize> {
        let model = &body.model_file();
        let model_ix = match self.models.iter().position(|m| m == model) {
            Some(i) => i,
            None if self.models.len() < u16::MAX as usize => {
                self.models.push(model.to_string());
                self.models.len() - 1
            }
            None => return None,
        };
        let name_ix = match self.names.iter().position(|n| n == name) {
            Some(i) => i,
            None if self.names.len() < u16::MAX as usize => {
                self.names.push(name.to_string());
                self.names.len() - 1
            }
            None => return None,
        };
        let k = self.objs.len();
        if k == self.objs.capacity() {
            self.objs.reserve_exact(SPARE);
        }
        self.by.entry(bucket(place, pos)).or_default().push(k);
        self.first.entry(body.base).or_insert(k as u32);
        self.objs.push(LooseObj {
            form_id,
            base: body.base,
            place,
            pos,
            rot,
            scale: 1.0,
            model: model_ix as u16,
            name: name_ix as u16,
            mass: body.mass,
            centre: body.centre,
            half: body.half,
            item: true,
            holdable: true,
            disabled: false,
            fixed: false,
            taken: false,
        });
        Some(k)
    }

    /// Gives object `k` another cooked model (a destroyed object's hulk).
    pub fn set_model(&mut self, k: usize, model: &str) {
        let ix = match self.models.iter().position(|m| m == model) {
            Some(i) => i,
            None if self.models.len() < u16::MAX as usize => {
                self.models.push(model.to_string());
                self.models.len() - 1
            }
            None => return,
        };
        self.objs[k].model = ix as u16;
    }

    /// The sphere a shot or a blast tests object `k` against: where its box's centre is now and
    /// the most of its half sizes at its scale (a little under, so a graze misses).
    pub fn hit_sphere(&self, k: usize) -> (Vec3, f32) {
        let o = &self.objs[k];
        let centre = o.pos + o.rot * (Vec3::from(o.centre) * o.scale);
        (centre, (Vec3::from(o.half).max_element() * o.scale * 0.9).max(8.0))
    }

    /// The object's model (`actors/models`) and name.
    pub fn model(&self, k: usize) -> &str {
        &self.models[self.objs[k].model as usize]
    }

    pub fn name(&self, k: usize) -> &str {
        &self.names[self.objs[k].name as usize]
    }

    /// The objects of `place` within `radius` of `at` (all of an interior's), not taken.
    pub fn near(&self, place: Place, at: Vec3, radius: f32, out: &mut Vec<usize>) {
        out.clear();
        let mut add = |list: Option<&Vec<usize>>| {
            for &k in list.into_iter().flatten() {
                let o = &self.objs[k];
                if !o.taken && o.pos.distance(at) <= radius {
                    out.push(k);
                }
            }
        };
        match place {
            Place::Interior(c) => add(self.by.get(&Bucket::Interior(c))),
            Place::Exterior(w) => {
                let n = (radius / CELL).ceil() as i32;
                let (cx, cy) = ((at.x / CELL).floor() as i32, (at.y / CELL).floor() as i32);
                for x in cx - n..=cx + n {
                    for y in cy - n..=cy + n {
                        add(self.by.get(&Bucket::Cell(w, x, y)));
                    }
                }
            }
        }
    }

    /// The big fixed objects of `place` ([`BIG_FIXED`]) whose grid cell is within `cells` of
    /// the one `at` is in (none in an interior), the nearest first.
    pub fn big_near(&self, place: Place, at: Vec3, cells: i32, out: &mut Vec<usize>) {
        out.clear();
        let Place::Exterior(w) = place else { return };
        let grid = |p: Vec3| ((p.x / CELL).floor() as i32, (p.y / CELL).floor() as i32);
        let here = grid(at);
        for &k in self.big.get(&w).into_iter().flatten() {
            let o = &self.objs[k];
            let g = grid(o.pos);
            if !o.taken && (g.0 - here.0).abs() <= cells && (g.1 - here.1).abs() <= cells {
                out.push(k);
            }
        }
        out.sort_by(|&a, &b| self.objs[a].pos.distance_squared(at).total_cmp(&self.objs[b].pos.distance_squared(at)));
    }

    /// The first of `among` a ray from `origin` along unit `dir` meets within `max`
    /// units (its box, `which` deciding which count): the object, the distance and the
    /// point.
    pub fn pick(&self, among: &[usize], origin: Vec3, dir: Vec3, max: f32, which: impl Fn(&LooseObj) -> bool) -> Option<(usize, f32, Vec3)> {
        let mut best: Option<(usize, f32)> = None;
        for &k in among {
            let o = &self.objs[k];
            // Out of reach whatever its turn: not tested.
            if o.taken || o.pos.distance(origin) > max + o.radius() + Vec3::from(o.centre).length() * o.scale || !which(o) {
                continue;
            }
            if let Some(t) = ray_box(&o.pose(), Vec3::from(o.centre), Vec3::from(o.half), origin, dir).filter(|t| *t <= max) {
                if best.is_none_or(|b| t < b.1) {
                    best = Some((k, t));
                }
            }
        }
        best.map(|(k, t)| (k, t, origin + dir * t))
    }
}

impl LooseSet {
    /// As [`LooseSet::pick`], for a ray that passes within `beside` units of an object's
    /// box: of those, the one whose middle is nearest the ray's line for its distance.
    pub fn pick_beside(&self, among: &[usize], origin: Vec3, dir: Vec3, max: f32, beside: f32, which: impl Fn(&LooseObj) -> bool) -> Option<(usize, f32, Vec3)> {
        let mut best: Option<(usize, f32, f32)> = None;
        for &k in among {
            let o = &self.objs[k];
            if o.taken || o.pos.distance(origin) > max + o.radius() + Vec3::from(o.centre).length() * o.scale || !which(o) {
                continue;
            }
            let pose = o.pose();
            let half = Vec3::from(o.half) + Vec3::splat(beside / o.scale.max(0.01));
            let Some(t) = ray_box(&pose, Vec3::from(o.centre), half, origin, dir).filter(|t| *t <= max) else { continue };
            let to = pose.transform_point3(Vec3::from(o.centre)) - origin;
            let along = to.dot(dir).max(1.0);
            let off = (to - dir * along).length() / along;
            if best.is_none_or(|b| off < b.2) {
                best = Some((k, t, off));
            }
        }
        best.map(|(k, t, _)| (k, t, origin + dir * t))
    }
}

/// `W<world>` or `I<cell>` as the cooked files write a place.
pub fn parse_place(s: &str) -> Option<Place> {
    let (kind, hex) = s.split_at_checked(1)?;
    let id = u32::from_str_radix(hex, 16).ok()?;
    match kind {
        "W" => Some(Place::Exterior(id)),
        "I" => Some(Place::Interior(id)),
        _ => None,
    }
}

/// How an item is turned as it is let go by one facing `heading`: straight ahead [observed in
/// the original: NVForever physics.md §4.3], one that would come down standing on a narrow
/// edge (a rifle, a book) tipped over that edge far enough to end on its side, as the
/// original's fall and its rounder collision have it [design: a box can stand on any edge].
pub fn dropped_rotation(heading: f32, half: [f32; 3]) -> Quat {
    let straight = Quat::from_mat3(&rotation([0.0, 0.0, heading])).normalize();
    let (narrow, axis) = if half[0] < half[1] { (half[0], Vec3::Y) } else { (half[1], Vec3::X) };
    if half[2] <= narrow * 1.15 {
        return straight;
    }
    straight * Quat::from_axis_angle(axis, (narrow / half[2]).atan() + 0.25)
}

/// Where a ray from `origin` along unit `dir` enters the box of `half` sizes about
/// `centre` (model units) of an object at `pose`, as a distance along the ray (0 when it
/// starts inside).
pub fn ray_box(pose: &Mat4, centre: Vec3, half: Vec3, origin: Vec3, dir: Vec3) -> Option<f32> {
    let inv = pose.inverse();
    if !inv.is_finite() {
        return None;
    }
    // The pose is affine: a point at distance t along the ray maps to o + d t locally.
    let o = inv.transform_point3(origin) - centre;
    let d = inv.transform_vector3(dir);
    let (mut lo, mut hi) = (0.0f32, f32::INFINITY);
    for i in 0..3 {
        if d[i].abs() < 1e-9 {
            if o[i].abs() > half[i] {
                return None;
            }
            continue;
        }
        let (a, b) = ((-half[i] - o[i]) / d[i], (half[i] - o[i]) / d[i]);
        lo = lo.max(a.min(b));
        hi = hi.min(a.max(b));
        if lo > hi {
            return None;
        }
    }
    lo.is_finite().then_some(lo)
}

/// A placed reference's world matrix: translation, rotation Rx(-x)·Ry(-y)·Rz(-z), uniform
/// scale (as the cells' and the actors' placements).
pub fn placement(pos: [f32; 3], rot: [f32; 3], scale: f32) -> Mat4 {
    let r = rotation(rot) * scale;
    Mat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), Vec3::from(pos).extend(1.0))
}

/// The rotation a reference's angles stand for: Rx(-x)·Ry(-y)·Rz(-z).
pub fn rotation(rot: [f32; 3]) -> Mat3 {
    Mat3::from_rotation_x(-rot[0]) * Mat3::from_rotation_y(-rot[1]) * Mat3::from_rotation_z(-rot[2])
}

/// The reference angles of a rotation (the inverse of [`rotation`]).
pub fn angles(m: Mat3) -> [f32; 3] {
    // R = Rx(a)·Ry(b)·Rz(c) with a = -x, b = -y, c = -z: R[0][2] = sin b,
    // R[1][2] = -sin a cos b, R[2][2] = cos a cos b, R[0][1] = -cos b sin c,
    // R[0][0] = cos b cos c (rows, columns).
    let b = m.z_axis.x.clamp(-1.0, 1.0).asin();
    let a = (-m.z_axis.y).atan2(m.z_axis.z);
    let c = (-m.y_axis.x).atan2(m.x_axis.x);
    [-a, -b, -c]
}

/// The ray from the eye through screen point (`x`, `y`) of a `w` × `h` view whose
/// view-projection is `viewproj`: its origin (on the near plane) and unit direction.
pub fn screen_ray(viewproj: &Mat4, x: f32, y: f32, w: f32, h: f32) -> Option<(Vec3, Vec3)> {
    let inv = viewproj.inverse();
    let (nx, ny) = (x / w * 2.0 - 1.0, 1.0 - y / h * 2.0);
    let near = inv.project_point3(Vec3::new(nx, ny, -1.0));
    let far = inv.project_point3(Vec3::new(nx, ny, 1.0));
    let d = (far - near).normalize_or_zero();
    (near.is_finite() && d != Vec3::ZERO).then_some((near, d))
}

/// Whether a touch at (`x`, `y`) on the 960 × 544 screen is away from its edges.
pub fn in_play_area(x: f32, y: f32) -> bool {
    (BEZEL..=960.0 - BEZEL).contains(&x) && (BEZEL..=544.0 - BEZEL).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One gun dropped from the Pip-Boy must not double the list of everything loose in the
    /// game (7.7 MiB held for good, device log 2026-12-28), nor may the hundreds after it.
    #[test]
    fn dropped_things_do_not_double_the_list() {
        let dir = std::env::temp_dir().join(format!("nvv-loose-room-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("actors")).unwrap();
        let text: Vec<String> = (0..20_000u32).map(|i| Loose { form_id: i + 1, base: 1, place: "W0A00003C".into(), pos: [i as f32, 0.0, 0.0], rot: [0.0; 3], scale: 1.0, model: Some("a.nvm".into()), mass: 1.0, centre: [0.0; 3], half: [5.0; 3], item: true, holdable: true, disabled: false, fixed: false, name: "can".into() }.line()).collect();
        std::fs::write(dir.join("actors").join("loose.txt"), text.join("\n")).unwrap();
        std::fs::write(dir.join("actors").join("items.txt"), "").unwrap();
        let mut set = LooseSet::read(&dir);
        assert_eq!(set.objs.len(), 20_000);
        let body = ItemBody { base: 1, model: 0xa1a3_aa66_52b8_bf5b, mass: 8.0, centre: [0.0; 3], half: [5.0; 3], up: 0, down: 0 };
        for i in 0..1500 {
            assert!(set.add(0xFF00_0000 + i, &body, Place::Exterior(0x0A00_003C), Vec3::ZERO, Quat::IDENTITY, "Assault Rifle").is_some());
            assert!(set.objs.capacity() <= set.objs.len() + 2 * SPARE, "{} held for {}", set.objs.capacity(), set.objs.len());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Megaton's wall pieces are listed from the next cells off, past the 3,500 units the
    /// loose objects are; what is small, moves, or stands in another world is not.
    #[test]
    fn the_big_fixed_pieces_of_the_cells_around_are_listed() {
        let dir = std::env::temp_dir().join(format!("nvv-loose-big-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("actors")).unwrap();
        let line = |id: u32, place: &str, x: f32, half: f32, fixed: bool| {
            Loose { form_id: id, base: 1, place: place.into(), pos: [x, 100.0, 0.0], rot: [0.0; 3], scale: 1.0, model: Some("a.nvm".into()), mass: 0.0, centre: [0.0; 3], half: [half; 3], item: false, holdable: false, disabled: false, fixed, name: "wall".into() }.line()
        };
        let text = [line(1, "W0A00003C", 9000.0, 1500.0, true), line(2, "W0A00003C", 100.0, 1500.0, true), line(3, "W0A00003C", 100.0, 10.0, true), line(4, "W0A00003C", 100.0, 1500.0, false), line(5, "W0A00003D", 100.0, 1500.0, true), line(6, "W0A00003C", 40_000.0, 1500.0, true)].join("\n");
        std::fs::write(dir.join("actors").join("loose.txt"), text).unwrap();
        let set = LooseSet::read(&dir);
        assert_eq!(set.objs.len(), 6);
        let mut out = Vec::new();
        set.big_near(Place::Exterior(0x0A00_003C), Vec3::new(50.0, 100.0, 0.0), 3, &mut out);
        let ids: Vec<u32> = out.iter().map(|&k| set.objs[k].form_id).collect();
        assert_eq!(ids, [2, 1], "nearest first");
        // The first of a kind that can be taken shows how one lies; what is only scenery
        // does not.
        for base in set.objs.iter().map(|o| o.base).chain([0xDEAD]) {
            let first = set.objs.iter().position(|o| o.base == base && o.item && !o.fixed);
            assert_eq!(set.first.get(&base).map(|k| *k as usize), first);
        }
        set.big_near(Place::Interior(0x0A00_003C), Vec3::ZERO, 3, &mut out);
        assert!(out.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }


    /// A dropped item is listed where it lies, named and taken as the others; one with no line
    /// of its own looks as one of its kind.
    #[test]
    fn a_dropped_item_joins_the_others() {
        let mut set = LooseSet::default();
        assert_eq!(set.body_of(7), None);
        set.bodies = vec![ItemBody { base: 7, model: 0xAB, mass: 2.0, centre: [0.0, 0.0, 1.0], half: [3.0, 2.0, 1.0], up: 5, down: 6 }];
        let b = set.body_of(7).unwrap();
        let place = Place::Interior(3);
        let k = set.add(0xFF00_0001, &b, place, Vec3::new(10.0, 0.0, 0.0), dropped_rotation(0.5, b.half), "Stimpak (10)").unwrap();
        let mut near = Vec::new();
        set.near(place, Vec3::ZERO, 100.0, &mut near);
        assert_eq!((near.as_slice(), set.name(k), set.model(k)), ([k].as_slice(), "Stimpak (10)", "00000000000000ab.nvm"));
        assert!(set.objs[k].item && set.objs[k].holdable && (set.objs[k].angles()[2] - 0.5).abs() < 1e-3);
        set.bodies.clear();
        assert_eq!(set.body_of(7).map(|b| (b.model, b.half)), Some((0xAB, [3.0, 2.0, 1.0])));
    }

    /// What is taller than it is wide starts tipped past the point it would stand at.
    #[test]
    fn a_rifle_is_let_go_tipped_over_and_a_box_is_not() {
        let up = |half| dropped_rotation(1.0, half) * Vec3::Z;
        assert!(up([10.0, 8.0, 8.0]).z > 0.999);
        for half in [[24.0, 3.0, 8.0], [3.0, 24.0, 8.0], [2.0, 6.0, 9.0]] {
            let narrow = f32::min(half[0], half[1]);
            assert!(up(half).z.acos() > (narrow / half[2]).atan() + 0.2, "{half:?}");
        }
    }

    #[test]
    fn angles_read_back_from_their_rotation() {
        for rot in [[0.0, 0.0, 0.0], [0.3, -0.4, 2.0], [-1.2, 0.7, -2.9], [1.50169, -0.98579, 3.45811]] {
            let m = rotation(rot);
            let back = rotation(angles(m));
            assert!((m - back).abs_diff_eq(Mat3::ZERO, 1e-4), "{rot:?}");
        }
    }

    #[test]
    fn a_ray_meets_the_box_of_a_turned_scaled_object() {
        let pose = placement([100.0, 0.0, 0.0], [0.0, 0.0, 0.8], 2.0);
        let t = ray_box(&pose, Vec3::ZERO, Vec3::splat(5.0), Vec3::ZERO, Vec3::X).unwrap();
        // The box is 10 wide at scale 2 about x = 100, turned: entered before 95.
        assert!(t > 80.0 && t < 95.0, "{t}");
        assert!(ray_box(&pose, Vec3::ZERO, Vec3::splat(5.0), Vec3::ZERO, Vec3::Y).is_none());
    }

    /// A bobblehead 12 units across, 90 off: the crosshair 3 units past its side picks it,
    /// 8 past does not.
    #[test]
    fn a_small_item_is_picked_from_just_beside_it() {
        let pose = placement([90.0, 0.0, 0.0], [0.0; 3], 1.0);
        let wide = Vec3::splat(6.0 + BESIDE);
        let toward = |y: f32| Vec3::new(90.0, y, 0.0).normalize();
        assert!(ray_box(&pose, Vec3::ZERO, Vec3::splat(6.0), Vec3::ZERO, toward(9.0)).is_none());
        assert!(ray_box(&pose, Vec3::ZERO, wide, Vec3::ZERO, toward(9.0)).is_some());
        assert!(ray_box(&pose, Vec3::ZERO, wide, Vec3::ZERO, toward(14.0)).is_none());
    }

    #[test]
    fn the_screen_centre_looks_ahead() {
        let eye = Vec3::new(10.0, 20.0, 30.0);
        let vp = Mat4::perspective_rh_gl(1.0, 960.0 / 544.0, 10.0, 1000.0) * Mat4::look_at_rh(eye, eye + Vec3::Y, Vec3::Z);
        let (o, d) = screen_ray(&vp, 480.0, 272.0, 960.0, 544.0).unwrap();
        assert!((d - Vec3::Y).length() < 1e-3, "{d}");
        assert!((o - eye).length() < 11.0);
        // Right of centre turns right (-x looking along +y with z up is left).
        let (_, r) = screen_ray(&vp, 900.0, 272.0, 960.0, 544.0).unwrap();
        assert!(r.x > 0.0);
    }

    #[test]
    fn the_edges_are_not_gestures() {
        assert!(in_play_area(480.0, 272.0));
        assert!(!in_play_area(10.0, 272.0) && !in_play_area(480.0, 540.0));
    }
}

#[cfg(test)]
mod set_tests {
    use super::*;

    #[test]
    fn the_cooked_list_reads_and_picks() {
        let dir = std::path::Path::new("cooked");
        if !dir.join("actors").join("loose.txt").exists() {
            return; // no cooked data on this machine
        }
        let t = std::time::Instant::now();
        let set = LooseSet::read(dir);
        eprintln!("{} loose objects, {} models, {} names in {:?}", set.objs.len(), set.models.len(), set.names.len(), t.elapsed());
        assert!(set.objs.len() > 10_000);
        // Doc Mitchell's house: the brahmin skull of the tutorial can be held.
        let skull = set.objs.iter().position(|o| o.form_id == 0x0010_4C10);
        if let Some(k) = skull {
            let o = &set.objs[k];
            eprintln!("skull: {} at {:?}, {} kg, holdable {}", set.name(k), o.pos, o.mass, o.holdable);
            assert!(o.holdable);
            let mut near = Vec::new();
            set.near(o.place, o.pos, 300.0, &mut near);
            assert!(near.contains(&k));
            let eye = o.pos + Vec3::new(0.0, -100.0, 0.0);
            let c = o.pose().transform_point3(Vec3::from(o.centre));
            let hit = set.pick(&near, eye, (c - eye).normalize(), REACH, |o| o.holdable);
            assert_eq!(hit.map(|h| h.0), Some(k));
        }
    }
}

#[cfg(test)]
mod solid_tests {
    use super::*;

    fn obj(form_id: u32, pos: Vec3, half: [f32; 3], mass: f32) -> LooseObj {
        LooseObj { form_id, base: 0, place: Place::Interior(1), pos, rot: Quat::IDENTITY, scale: 1.0, model: 0, name: 0, mass, centre: [0.0, 0.0, half[2]], half, item: false, holdable: true, disabled: false, fixed: false, taken: false }
    }

    #[test]
    fn barrels_stand_in_the_way_and_cans_do_not() {
        let mut set = LooseSet::default();
        set.objs.push(obj(1, Vec3::new(50.0, 0.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // a barrel
        set.objs.push(obj(2, Vec3::new(-40.0, 0.0, 0.0), [3.0, 3.0, 5.0], 0.5)); // a can
        set.objs.push(obj(3, Vec3::new(900.0, 0.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // far off
        set.objs.push(obj(4, Vec3::new(0.0, 50.0, 0.0), [30.0, 30.0, 45.0], 50.0)); // held
        let mut out = Vec::new();
        set.solids_near(&[0, 1, 2, 3], Vec3::ZERO, &|o| o.pose(), Some(4), &mut out);
        assert_eq!(out.iter().map(|s| (s.k, s.solid)).collect::<Vec<_>>(), vec![(0, true), (1, false)]);
        // The barrel's near face is 20 away from the capsule's axis (its side at x = 20).
        assert!((out[0].gap(Vec3::ZERO, &nvv_phys::SPHERES) - 20.0).abs() < 1e-3);
        assert!((out[0].centre - Vec3::new(50.0, 0.0, 45.0)).length() < 1e-4);
    }
}
