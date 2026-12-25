//! The gas clouds of the place the player is in (`nvv_game::gas`): the shots and blasts that
//! reach them, given to the game by NVForever's rule (`gas_traps.rs`, `combat.rs` `gas_hit`),
//! and their haze. Known by their script (an `OnHitWith` for a list with the spark weapon in
//! it), so a mod's or an add-on's cloud is one too.

use crate::gamelayer::GameLayer;
use fnv_game::combat::HitInfo;
use fnv_game::game::event;
use fnv_script::{ir::Arg, unit::RefSlot};
use fnv_sim::FormId;
use glam::Vec3;
use nvv_cooked::interiors::Place;
use nvv_game::gas::{Cloud, Wisp};
use std::collections::{HashMap, HashSet};

/// The clouds this near the eye are looked after, units.
const NEAR: f32 = 7000.0;
/// Seconds between looks at which are there.
const LOOK_EVERY: f32 = 0.5;

/// A shot's way through the air.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub from: Vec3,
    pub to: Vec3,
    pub weapon: u32,
    pub by: u32,
    /// It left a gun's muzzle at `from`: a spark, if that is in a cloud.
    pub muzzle: bool,
    /// The first body on its way stops it (none yet looked for).
    pub bodies: bool,
    /// The projectile it is a step of (0: none), which meets each cloud once.
    pub flight: u32,
}

#[derive(Default)]
pub struct Gas {
    clouds: Vec<Cloud>,
    refs: HashSet<u32>,
    /// Those of the place that are there, nearest first.
    near: Vec<usize>,
    look_in: f32,
    place: Option<Place>,
    shots: Vec<Shot>,
    passed: HashSet<(u32, u32)>,
    told: HashSet<u32>,
    /// Seconds more the burning ones are looked at often.
    burning: f32,
    pub wisps: Vec<Wisp>,
}

impl Gas {
    /// Whether reference `r` is a cloud.
    pub fn is(&self, r: u32) -> bool {
        self.refs.contains(&r)
    }

    /// Whether there is a cloud near.
    pub fn any(&self) -> bool {
        !self.near.is_empty()
    }

    pub fn centre(&self, r: u32) -> Option<Vec3> {
        self.is(r).then(|| self.clouds.iter().find(|c| c.r == r).map(|c| c.centre)).flatten()
    }

    /// Whether one of them burns.
    pub fn lit(&self) -> bool {
        self.burning > 0.0
    }

    /// Looks for the clouds: the volumes of the cooked triggers (`triggers`) and the loose
    /// objects (`loose`: reference, base, place, middle, radius) whose base is one.
    pub fn find(&mut self, game: &GameLayer, triggers: &[(u32, Place, Vec3, f32, Vec3)], loose: impl Iterator<Item = (u32, u32, Place, Vec3, f32)>) {
        self.clouds.clear();
        self.refs.clear();
        self.place = None;
        let mut bases: HashMap<u32, Option<u32>> = HashMap::new();
        let mut spark = |r: u32, base: u32| *bases.entry(base).or_insert_with(|| game.gas_spark(r, base));
        for &(r, place, centre, turn, half) in triggers {
            let Some(s) = game.base_placed(r).and_then(|b| spark(r, b)) else { continue };
            if self.refs.insert(r) {
                self.clouds.push(Cloud { r, place, centre, turn, half, spark: s });
            }
        }
        let volumes = self.clouds.len();
        for (r, base, place, centre, radius) in loose {
            if self.refs.contains(&r) {
                continue;
            }
            let Some(s) = spark(r, base) else { continue };
            self.refs.insert(r);
            self.clouds.push(Cloud { r, place, centre, turn: 0.0, half: Vec3::splat(radius), spark: s });
        }
        crate::info!("Gas: {} clouds ({volumes} by their volumes), of {} kinds", self.clouds.len(), bases.values().flatten().count());
    }

    /// The clouds there near `eye`, looked at twice a second and on arriving.
    pub fn look(&mut self, game: &GameLayer, here: Place, eye: Vec3, dt: f32) {
        self.look_in -= dt;
        self.burning -= dt;
        if self.place == Some(here) && self.look_in > 0.0 {
            return;
        }
        let new = self.place != Some(here);
        self.place = Some(here);
        self.look_in = LOOK_EVERY;
        self.near.clear();
        for (k, c) in self.clouds.iter().enumerate() {
            if c.place == here && c.centre.distance(eye) < NEAR && game.gas_there(c.r) {
                self.near.push(k);
            }
        }
        let clouds = &self.clouds;
        self.near.sort_by(|&a, &b| clouds[a].centre.distance_squared(eye).total_cmp(&clouds[b].centre.distance_squared(eye)));
        if new {
            self.shots.clear();
            self.passed.clear();
            if self.any() {
                crate::info!("Gas: {} clouds near", self.near.len());
            }
        }
    }

    /// A shot goes by: kept for [`Gas::resolve`] where there is a cloud near.
    pub fn shot(&mut self, s: Shot) {
        if self.any() && self.shots.len() < 256 && s.from.is_finite() && s.to.is_finite() {
            self.shots.push(s);
        }
    }

    /// Gives the game what reached a cloud: the shots kept, then the `blasts` (where, how
    /// far). `body` is how far a shot goes before a body stops it.
    pub fn resolve(&mut self, game: &mut GameLayer, blasts: &[(Vec3, f32, f32)], flying: bool, body: impl Fn(&Shot) -> Option<f32>) {
        if !flying {
            self.passed.clear();
        }
        let shots = std::mem::take(&mut self.shots);
        if self.near.is_empty() {
            return;
        }
        let mut hits: Vec<(usize, Option<u32>, Option<u32>, bool, &str)> = Vec::new();
        for s in &shots {
            let mut stop: Option<f32> = None;
            for &k in &self.near {
                let c = &self.clouds[k];
                let Some(t) = c.crossed(s.from, s.to) else { continue };
                if s.bodies && t > 0.0 {
                    let far = s.from.distance(s.to);
                    if t * far > *stop.get_or_insert_with(|| body(s).unwrap_or(far)) {
                        continue;
                    }
                }
                if s.flight != 0 && !self.passed.insert((s.flight, c.r)) {
                    continue;
                }
                let inside = s.muzzle && c.holds(s.from);
                hits.push((k, Some(s.by), Some(s.weapon), inside, if inside { "a gun fired inside it" } else { "a shot through it" }));
            }
        }
        for &(at, radius, _) in blasts {
            hits.extend(self.near.iter().filter(|&&k| self.clouds[k].reached(at, radius)).map(|&k| (k, None, None, true, "a blast")));
        }
        let mut gone = false;
        for (k, by, weapon, spark, what) in hits {
            let (r, dummy) = (self.clouds[k].r, self.clouds[k].spark);
            match game.gas_hit(r, by, weapon, spark.then_some(dummy)) {
                Some(true) => {
                    crate::info!("Gas: {r:08X} catches fire ({what}{})", weapon.map_or(String::new(), |w| format!(", {w:08X}")));
                    self.burning = 1.0;
                    gone = true;
                }
                Some(false) if self.told.insert(r) => crate::info!("Gas: {r:08X}: {what} does not light it ({:08X})", weapon.unwrap_or(0)),
                _ => {}
            }
        }
        if gone {
            self.look_in = 0.0;
        }
    }

    /// The haze of the clouds near, as seen from `eye` at `t` seconds ([`Gas::wisps`]).
    pub fn haze(&mut self, here: Place, eye: Vec3, t: f32, focal: f32) {
        let clouds = &self.clouds;
        let near = if self.place == Some(here) { self.near.as_slice() } else { &[] };
        nvv_game::gas::haze(near.iter().map(|&k| &clouds[k]), eye, t, focal, &mut self.wisps);
    }
}

impl GameLayer {
    /// The base of `r` as the game has it, or as it is placed.
    pub fn base_placed(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        g.world.peek(id).map(|s| s.base).or_else(|| g.world.placed.get(id).map(|p| p.base)).map(|b| b.0)
    }

    /// The weapon that stands for a spark to the script of `r`, of `base`, if it is a gas
    /// cloud: breakable, with an `OnHitWith` for a list holding `GasTrapDummy`. NVForever
    /// asks for New Vegas's (0x000001F6); Fallout 3's clouds know only their own plugin's
    /// (0A0001F6 in the owner's load order), so it is taken from the list itself.
    pub fn gas_spark(&self, r: u32, base: u32) -> Option<u32> {
        if !self.base_destructible(base) {
            return None;
        }
        let GameLayer::Running(g, ..) = self else { return None };
        spark_of(g, r)
    }

    /// Whether cloud `r` is there and has not caught fire.
    pub fn gas_there(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let id = FormId(r);
        g.present(id) && !g.extra.get(&id).is_some_and(|e| e.destroyed)
    }

    /// Cloud `r` reached by `by`'s `weapon`, or with `spark` by fire of any kind. True when
    /// its script answered, None when it is gone.
    pub fn gas_hit(&mut self, r: u32, by: Option<u32>, weapon: Option<u32>, spark: Option<u32>) -> Option<bool> {
        if !self.gas_there(r) {
            return None;
        }
        let items: Vec<FormId> = weapon.and_then(|w| crate::gamecombat::data()?.forms.weapons.get(&FormId(w))?.enchantment).into_iter().collect();
        let GameLayer::Running(g, ..) = self else { return None };
        Some(hit(g, r, by, weapon, spark, &items))
    }
}

pub fn spark_of(g: &fnv_game::Game<'static>, r: u32) -> Option<u32> {
    let script = g.data.script(g.ref_script(FormId(r))?)?;
    let asked: Vec<_> = script.with_program(|p| {
        let with = p.blocks.iter().filter(|b| b.event == event::ON_HIT_WITH);
        with.flat_map(|b| b.params.iter().flatten()).filter_map(|a| if let Arg::Ref(i) = a { Some(*i) } else { None }).collect()
    });
    let lists = asked.into_iter().filter_map(|i| if let Some(RefSlot::Form(f)) = script.unit.slot(i) { Some(FormId(f)) } else { None });
    lists.filter_map(|l| g.data.form_lists.get(&l)).flatten().find(|f| f.0 & 0x00FF_FFFF == 0x1F6).map(|f| f.0)
}

pub fn hit(g: &mut fnv_game::Game<'static>, r: u32, by: Option<u32>, weapon: Option<u32>, spark: Option<u32>, items: &[FormId]) -> bool {
    let (r, by) = (FormId(r), by.filter(|b| *b != 0).map(FormId));
    let info = HitInfo { attacker: by, weapon: weapon.filter(|w| *w != 0).map(FormId), location: -1, ..HitInfo::default() };
    if g.hit_object(r, info) | g.magic_effect_hits(r, items, by) {
        return true;
    }
    spark.is_some_and(|s| g.hit_object(r, HitInfo { weapon: Some(FormId(s)), ..info }))
}
