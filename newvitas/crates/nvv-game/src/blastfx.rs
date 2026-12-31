//! Bounded playback of cooked NIF emitters at a fixed sample rate.
use glam::{Mat3, Vec3};
use nvv_cooked::blastfx::{Catalog, Emitter, Frame, SAMPLE_HZ};

pub const MAX_PARTICLES: usize = 384;
const MAX_EMITTERS: usize = 64;
const STEP: f32 = 1.0 / SAMPLE_HZ;

struct Active {
    origin: Vec3,
    /// How the model is turned (a jet points its +Y down the shot).
    turn: Mat3,
    /// The sample it stops giving birth at, and how far its particles may go.
    until: usize,
    reach: f32,
    model: usize,
    emitter: usize,
    serial: u32,
    sample: usize,
    remainder: f32,
    /// Carried by a flying shot: its number, how far it came since the step before (its
    /// particles are born along the way, not in clumps), and the seconds it still lives
    /// without word of the shot.
    carried: Option<Carried>,
}

struct Carried {
    shot: u32,
    back: Vec3,
    left: f32,
}

/// Seconds a carried emitter outlives the last word of its shot.
const CARRY_KEEP: f32 = 0.05;

struct Particle {
    model: usize,
    emitter: usize,
    serial: u32,
    at: Vec3,
    velocity: Vec3,
    life: f32,
    age: f32,
    radius: f32,
    angle: f32,
    spin: f32,
}

pub struct Sprite<'a> {
    pub at: Vec3,
    pub size: f32,
    pub angle: f32,
    pub color: [f32; 4],
    pub uv: [f32; 4],
    pub texture: &'a str,
    pub blend: [u8; 2],
}

pub struct Player {
    pub defs: Catalog,
    active: Vec<Active>,
    particles: Vec<Particle>,
    seed: u32,
    serial: u32,
    clock: f32,
    pub dropped: usize,
    pub peak: usize,
}

impl Player {
    pub fn new(defs: Catalog) -> Self {
        Self { defs, active: Vec::with_capacity(MAX_EMITTERS), particles: Vec::with_capacity(MAX_PARTICLES), seed: 0xb8af73f1, serial: 0, clock: 0.0, dropped: 0, peak: 0 }
    }

    pub fn play(&mut self, effect: u32, origin: Vec3) -> bool {
        let Some(model) = self.defs.explosions.get(&effect) else { return false };
        let Some(model) = *model else { return true };
        self.start(model, origin)
    }

    /// Impact `id` at `origin`: its sparks or its dust, its model's +Z along `up`. False when
    /// it has none, or too much goes on already (a minigun's twenty a second).
    pub fn impact(&mut self, id: u32, origin: Vec3, up: Vec3) -> bool {
        const BUSY: usize = MAX_EMITTERS * 2 / 3;
        let Some((model, seconds)) = self.defs.impacts.get(&id).and_then(|i| Some((i.effect?, i.seconds))) else { return false };
        if self.active.len() >= BUSY {
            self.dropped += 1;
            return true;
        }
        let first = self.active.len();
        if !self.start(model, origin) {
            return false;
        }
        let z = up.normalize_or(Vec3::Z);
        let x = z.any_orthonormal_vector();
        for a in &mut self.active[first..] {
            let frames = &self.defs.models[a.model][a.emitter].frames;
            // Its first births at once, whenever its own clip has them.
            a.sample = frames.iter().position(|f| f.rate > 0.0).unwrap_or(0);
            a.until = a.sample + (seconds * SAMPLE_HZ).ceil().max(1.0) as usize;
            a.turn = Mat3::from_cols(x, z.cross(x), z);
        }
        true
    }

    fn start(&mut self, model: usize, origin: Vec3) -> bool {
        let Some(systems) = self.defs.models.get(model).filter(|s| !s.is_empty()) else { return false };
        // Budget pressure drops new emitters and births rather than drawing an unbounded fallback.
        let fit = systems.len().min(MAX_EMITTERS - self.active.len());
        self.dropped += systems.len() - fit;
        for emitter in 0..fit {
            self.serial = self.serial.wrapping_add(1);
            self.active.push(Active { origin, turn: Mat3::IDENTITY, until: usize::MAX, reach: f32::INFINITY, model, emitter, serial: self.serial, sample: 0, remainder: 0.0, carried: None });
        }
        true
    }

    /// A flamer's jet for one round: effect `effect` turned to point along `dir`, giving birth
    /// for `seconds` (the next round goes on from there), its flames ending `reach` away.
    pub fn jet(&mut self, effect: u32, origin: Vec3, dir: Vec3, reach: f32, seconds: f32) -> bool {
        let first = self.active.len();
        if !self.play(effect, origin) || self.active.len() == first {
            return false;
        }
        let f = dir.normalize_or(Vec3::Y);
        let r = f.cross(Vec3::Z).normalize_or(Vec3::X);
        let turn = Mat3::from_cols(r, f, r.cross(f));
        for a in &mut self.active[first..] {
            let frames = &self.defs.models[a.model][a.emitter].frames;
            a.sample = frames.iter().position(|f| f.rate > 0.0).unwrap_or(0);
            a.until = a.sample + (seconds * SAMPLE_HZ).ceil().max(1.0) as usize;
            (a.turn, a.reach) = (turn, reach);
        }
        true
    }

    /// Flying shot number `shot` is at `at`, going along `dir`: the particles of its own model
    /// (a centaur's spit, a robobrain's rings, a missile's smoke) follow it, for as long as
    /// this is told every frame. False without any.
    pub fn carry(&mut self, shot: u32, effect: u32, at: Vec3, dir: Vec3) -> bool {
        if !matches!(self.defs.explosions.get(&effect), Some(Some(_))) || !at.is_finite() {
            return false;
        }
        let mut known = false;
        for a in &mut self.active {
            if let Some(c) = a.carried.as_mut().filter(|c| c.shot == shot) {
                (c.back, c.left, known) = (a.origin - at, CARRY_KEEP, true);
                a.origin = at;
            }
        }
        if known {
            return true;
        }
        let first = self.active.len();
        if !self.play(effect, at) || self.active.len() == first {
            return false;
        }
        let f = dir.normalize_or(Vec3::Y);
        let r = f.cross(Vec3::Z).normalize_or(Vec3::X);
        for a in &mut self.active[first..] {
            let frames = &self.defs.models[a.model][a.emitter].frames;
            a.sample = frames.iter().position(|f| f.rate > 0.0).unwrap_or(0);
            a.turn = Mat3::from_cols(r, f, r.cross(f));
            a.carried = Some(Carried { shot, back: Vec3::ZERO, left: CARRY_KEEP });
        }
        true
    }

    pub fn clear(&mut self) {
        self.active.clear();
        self.particles.clear();
        self.clock = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        if dt <= 0.0 || !dt.is_finite() || (self.particles.is_empty() && self.active.is_empty()) { return; }
        self.clock += dt.min(0.1);
        while self.clock + 1.0e-6 >= STEP {
            self.clock = (self.clock - STEP).max(0.0);
            let defs = &self.defs;
            self.particles.retain_mut(|p| {
                p.age += STEP;
                if p.age >= p.life { return false; }
                let d = &defs.models[p.model][p.emitter];
                p.velocity = (p.velocity + Vec3::from(d.gravity) * STEP) * (1.0 - d.drag * STEP);
                p.at += p.velocity * STEP;
                p.angle += p.spin * STEP;
                true
            });
            for a in &mut self.active {
                let d = &defs.models[a.model][a.emitter];
                let Some(frame) = d.frames.get(a.sample) else { continue };
                a.sample += 1;
                if let Some(c) = a.carried.as_mut() {
                    // Round again for as long as the shot flies.
                    c.left -= STEP;
                    if a.sample >= d.frames.len() {
                        a.sample = d.frames.iter().position(|f| f.rate > 0.0).unwrap_or(0);
                    }
                }
                a.remainder += frame.rate * STEP;
                let births = (a.remainder + 1e-5).floor() as usize;
                a.remainder = (a.remainder - births as f32).max(0.0);
                if births == 0 { continue; }
                let living = self.particles.iter().filter(|p| p.serial == a.serial).count();
                let accept = births.min(d.max as usize - living.min(d.max as usize)).min(MAX_PARTICLES - self.particles.len());
                self.dropped += births - accept;
                for _ in 0..accept {
                    self.particles.push(birth(a, d, frame, &mut self.seed));
                }
            }
            self.active.retain(|a| a.carried.as_ref().is_none_or(|c| c.left > 0.0) && a.sample < a.until.min(defs.models[a.model][a.emitter].frames.len()));
            self.peak = self.peak.max(self.particles.len());
        }
    }

    pub fn sprites(&self) -> impl Iterator<Item = Sprite<'_>> {
        self.particles.iter().filter_map(move |p| {
            let d = &self.defs.models[p.model][p.emitter];
            let life = (p.age / p.life).clamp(0.0, 1.0);
            let n = d.color.len().saturating_sub(1);
            let age = life * n as f32;
            let i = age as usize;
            let color = if let Some(a) = d.color.get(i) {
                let b = d.color.get(i + 1).unwrap_or(a);
                std::array::from_fn(|j| a[j] + (b[j] - a[j]) * age.fract())
            } else {
                [1.0; 4]
            };
            let [grow, fade, scale] = d.grow_fade;
            let growth = if grow > 0.0 { (p.age / grow).min(1.0) } else { 1.0 };
            let shrink = if fade > 0.0 { ((p.life - p.age) / fade).min(1.0) } else { 1.0 };
            let size = p.radius * 2.0 * (scale + (1.0 - scale) * growth.min(shrink));
            if size <= 0.0 || color[3] <= 0.0 { return None; }
            let uv = d.uv.get((life * d.uv.len() as f32) as usize).copied().unwrap_or([0.0, 0.0, 1.0, 1.0]);
            Some(Sprite { at: p.at, size, angle: p.angle, color, uv, texture: &d.texture, blend: d.blend })
        })
    }
}

fn random(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    (*seed >> 8) as f32 / 16_777_216.0
}

fn birth(a: &Active, d: &Emitter, f: &Frame, seed: &mut u32) -> Particle {
    let [x, y, z] = f.axis.map(Vec3::from);
    let mut rand = || random(seed);
    let mesh = d.shape == 4 && !d.points.is_empty();
    let point = if mesh {
        Vec3::from(d.points[(rand() * d.points.len() as f32) as usize])
    } else {
        let turn = rand() * std::f32::consts::TAU;
        let (s, c) = turn.sin_cos();
        let height = rand() * 2.0 - 1.0;
        let q = match d.shape {
            1 => Vec3::new(rand()-0.5, rand()-0.5, height*0.5),
            2 => Vec3::new(s * (1.0-height*height).sqrt(), c * (1.0-height*height).sqrt(), height) * rand().cbrt(),
            3 => { let radius = rand().sqrt(); Vec3::new(s*radius, c*radius, height*0.5) }
            _ => Vec3::ZERO,
        };
        let v = q * Vec3::from(d.volume);
        x*v.x + y*v.y + z*v.z
    };
    let mut vary = |value: f32, spread: f32| value + spread * (rand() * 2.0 - 1.0);
    let speed = vary(f.speed, d.variation[0]);
    let radius = vary(f.radius, d.variation[1]).clamp(0.01, 10000.0);
    let life = vary(f.life, d.variation[2]).clamp(STEP, 12.0);
    let (ds, dc) = vary(f.declination, d.variation[3]).sin_cos();
    let (ps, pc) = vary(f.planar_angle, d.variation[4]).sin_cos();
    let angle = vary(d.spin[0], d.spin[1]);
    let spin = vary(d.spin[2], d.spin[3]) * if d.spin_random_sign && rand() < 0.5 { -1.0 } else { 1.0 };
    let life = if a.reach.is_finite() && speed > 1.0 { life.min((a.reach / speed).max(STEP)) } else { life };
    let along = a.carried.as_ref().map_or(Vec3::ZERO, |c| c.back * rand());
    Particle { model: a.model, emitter: a.emitter, serial: a.serial, at: a.origin + along + a.turn * (Vec3::from(f.offset) + point),
        velocity: a.turn * (x * (ds * pc) + y * (ds * ps) + z * dc) * speed, life, age: 0.0, radius, angle, spin }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_waits_for_the_authored_frame_and_keeps_a_fixed_budget() {
        let frames = vec![
            Frame { rate: 0.0, offset: [1.0, 0.0, 0.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 5.0, radius: 8.0, life: 0.3, declination: 0.0, planar_angle: 0.0 },
            Frame { rate: 6000.0, offset: [1.0, 0.0, 0.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 5.0, radius: 8.0, life: 0.3, declination: 0.0, planar_angle: 0.0 },
        ];
        let d = Emitter { texture: "smoke.dds".into(), blend: [6,7], max: 96, shape: 0, volume: [0.0; 3], points: Vec::new(),
            variation: [0.0;5], spin: [0.0;4], spin_random_sign: false, gravity: [0.0;3], drag: 0.0, grow_fade: [0.0,0.0,1.0],
            color: vec![[1.0;4], [1.0,1.0,1.0,0.0]], uv: vec![[0.0,0.0,0.5,1.0],[0.5,0.0,1.0,1.0]], frames };
        let mut fx = Player::new(Catalog { explosions: [(1, Some(0)), (2, None)].into(), impacts: Default::default(), models: vec![vec![d; 20]] });
        assert!(fx.play(2, Vec3::ZERO));
        assert!(!fx.play(3, Vec3::ZERO));
        assert!(fx.play(1, Vec3::ZERO));
        fx.step(STEP);
        assert_eq!(fx.sprites().count(), 0);
        fx.step(STEP);
        assert_eq!(fx.sprites().count(), MAX_PARTICLES);
        for _ in 0..14 { fx.step(STEP); }
        let s = fx.sprites().next().unwrap();
        assert!(s.at.z > 0.0 && s.color[3] < 0.5 && s.uv[0] == 0.5);
        for _ in 0..10 { fx.step(STEP); }
        assert_eq!(fx.sprites().count(), 0);
        assert!(fx.dropped > 0);
        fx.clear();
        assert!(fx.jet(1, Vec3::ZERO, Vec3::X, 1.0, 0.05));
        fx.step(STEP);
        // Its own +Z emission stays up; the offset ahead of it (X) is turned aside, and the
        // flames end at the reach (1 unit at 5 a second: 0.2 s, not the authored 0.3).
        assert!(fx.particles.iter().all(|p| p.at.y < -0.9 && p.life <= 0.2001));
    }

    #[test]
    #[ignore = "requires NVV_EXPLOSION_CATALOG pointing to the user's cooked explosion_fx.json.gz"]
    fn spawn_and_age_every_cooked_explosion_model() {
        let path = std::env::var_os("NVV_EXPLOSION_CATALOG").expect("cooked catalog path");
        let defs = Catalog::read(std::fs::File::open(path).unwrap()).unwrap();
        // These two records use the original short flash/smoke pulse and a grenade launcher.
        for id in [17516, 1409813] {
            let model = defs.explosions.get(&id).copied().flatten().expect("vanilla grenade model");
            assert!(defs.models[model].len() >= 4);
        }
        let mut model_ids = std::collections::BTreeMap::new();
        for (&effect, &index) in &defs.explosions {
            if let Some(index) = index { model_ids.entry(index).or_insert(effect); }
        }
        assert_eq!(model_ids.len(), defs.models.len());
        let mut fx = Player::new(defs);
        for (model, effect) in model_ids {
            let mut drawn = 0;
            fx.clear();
            assert!(fx.play(effect, Vec3::ZERO));
            for _ in 0..(SAMPLE_HZ as usize * 25) {
                fx.step(STEP);
                assert!(fx.particles.len() <= MAX_PARTICLES);
                for s in fx.sprites() {
                    assert!(s.at.is_finite() && s.size.is_finite() && s.angle.is_finite());
                    drawn += 1;
                }
            }
            assert!(drawn > 0, "model {model}, explosion {effect:08X} never became visible");
            assert!(fx.active.is_empty() && fx.particles.is_empty());
        }
    }

    /// An impact's sparks fly off the surface, for as long as its record says.
    #[test]
    fn an_impact_bursts_off_its_surface() {
        let frame = |rate| Frame { rate, offset: [0.0, 0.0, 2.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 100.0, radius: 2.0, life: 0.5, declination: 0.0, planar_angle: 0.0 };
        let mut frames = vec![frame(0.0); 3];
        frames.extend(vec![frame(120.0); 60]);
        let d = Emitter { texture: "spark.dds".into(), blend: [6, 0], max: 96, shape: 0, volume: [0.0; 3], points: Vec::new(), variation: [0.0; 5], spin: [0.0; 4], spin_random_sign: false, gravity: [0.0; 3], drag: 0.0, grow_fade: [0.0, 0.0, 1.0], color: vec![[1.0; 4]], uv: vec![[0.0, 0.0, 1.0, 1.0]], frames };
        let hit = nvv_cooked::blastfx::Impact { effect: Some(0), seconds: 0.1, way: 0, mark: None };
        let mut fx = Player::new(Catalog { explosions: Default::default(), impacts: [(7, hit)].into(), models: vec![vec![d]] });
        assert!(!fx.impact(8, Vec3::ZERO, Vec3::X));
        let at = Vec3::new(50.0, 0.0, 0.0);
        assert!(fx.impact(7, at, -Vec3::X));
        fx.step(STEP);
        assert!(fx.sprites().count() > 0, "at once, not when its clip gets there");
        for _ in 0..10 {
            fx.step(STEP);
        }
        let born = fx.sprites().count();
        assert!((10..=14).contains(&born) && fx.active.is_empty(), "{born}");
        assert!(fx.sprites().all(|s| s.at.x < at.x - 1.0 && s.at.y.abs() < 0.01));
    }

    /// The particles of a shot that flies go with it, all along its way, and end with it.
    #[test]
    fn a_flying_shots_particles_follow_it() {
        let frame = Frame { rate: 120.0, offset: [0.0; 3], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 0.0, radius: 8.0, life: 0.3, declination: 0.0, planar_angle: 0.0 };
        let d = Emitter { texture: "spit.dds".into(), blend: [6, 7], max: 96, shape: 0, volume: [0.0; 3], points: Vec::new(), variation: [0.0; 5], spin: [0.0; 4], spin_random_sign: false, gravity: [0.0; 3], drag: 0.0, grow_fade: [0.0, 0.0, 1.0], color: vec![[1.0; 4]], uv: vec![[0.0, 0.0, 1.0, 1.0]], frames: vec![frame; 6] };
        let mut fx = Player::new(Catalog { explosions: [(1, Some(0)), (2, None)].into(), impacts: Default::default(), models: vec![vec![d]] });
        assert!(!fx.carry(7, 9, Vec3::ZERO, Vec3::X) && !fx.carry(7, 2, Vec3::ZERO, Vec3::X));
        // 1024 units a second for a second, at 30 frames: the emission's 0.1 s goes round.
        let mut widest: f32 = 0.0;
        for k in 0..30 {
            let at = Vec3::X * 1024.0 * k as f32 / 30.0;
            assert!(fx.carry(7, 1, at, Vec3::X));
            fx.step(1.0 / 30.0);
            assert_eq!(fx.active.len(), 1, "one emitter all along");
            let mut xs: Vec<f32> = fx.sprites().map(|s| s.at.x).collect();
            xs.sort_by(f32::total_cmp);
            if k > 12 {
                assert!(at.x - xs[xs.len() - 1] < 40.0 && xs[xs.len() - 1] <= at.x + 0.1, "the newest are at the shot");
                widest = xs.windows(2).map(|w| w[1] - w[0]).fold(widest, f32::max);
            }
        }
        assert!(widest < 60.0, "no gaps in the trail: {widest}");
        // The shot lands: nothing more is born, the last fade.
        for _ in 0..15 {
            fx.step(1.0 / 30.0);
        }
        assert!(fx.active.is_empty() && fx.sprites().count() == 0);
    }
}
