//! Mines the player lays (and any actor throws): a mine thrown comes to rest where it lands
//! (`fnv_combat::projectile::ProjEvent::Settled`), then waits there as one the plugins placed
//! does ([`MapMine`], NVForever combat-rules.md §11a): a live actor whose body comes within its
//! trigger radius starts its fuse (as long as that actor's Explosives makes it), a shot or a
//! blast sets it off at once, and it goes off through the flight it was thrown as (its blast,
//! fireball and sound, credited to who threw it). One the player laid is never set off by the
//! player or the player's companions; the player disarms it and picks it up again as any other.
//! Those the player laid are kept in the saves ([`nvv_game::save::MineSave`]).
//!
//! The mines the plugins place in the world (PGRE, about 300) are NVForever's references; they
//! are drawn where the game has them, and the player's activation disarms them (the game makes
//! them a loose item). A C-4 charge waits for the detonator (`DetonatePlacedExplosives`).

use fnv_combat::data::ProjectileStats;
use fnv_combat::mine::{is_mine, MineRules};
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_game::projectiles::Flight;

/// The most mines lying about at once (the oldest goes first).
pub const MAX_MINES: usize = 24;

/// Their numbers among the things the player can use: the game knows them not, and no plugin
/// loads at FE.
pub const LAID_IDS: u32 = 0xFE4D_0000;

/// Whether `r` is a mine laid here and not one of the game's references.
pub fn laid_id(r: u32) -> bool {
    r & 0xFFFF_0000 == LAID_IDS
}

pub struct Mine {
    /// The flight it was thrown as: its model, blast, sound and thrower.
    pub flight: Flight,
    pub normal: Vec3,
    /// Disarmed: it lies there to be picked up.
    pub safe: bool,
    core: MapMine,
}

impl std::ops::Deref for Mine {
    type Target = MapMine;
    fn deref(&self) -> &MapMine {
        &self.core
    }
}

impl Mine {
    /// Mine number `k`, named `name`, lying at `pos` on a surface facing `normal`.
    pub fn new(k: u32, flight: Flight, place: Place, pos: Vec3, normal: Vec3, name: String) -> Mine {
        let normal = if normal.length_squared() > 0.01 { normal.normalize() } else { Vec3::Z };
        let core = MapMine::new(LAID_IDS | (k & 0xFFFF), 0, place, pos, [0.0; 3], name);
        Mine { flight, normal, safe: false, core }
    }

    /// Where its model is drawn: lying on the surface it came to rest on.
    pub fn matrix(&self) -> Mat4 {
        let up = self.normal;
        let r = Vec3::Y.cross(up).normalize_or(Vec3::X);
        let f = up.cross(r);
        Mat4::from_cols(r.extend(0.0), f.extend(0.0), up.extend(0.0), self.pos.extend(1.0))
    }

    /// Whether the player's side laid it (nobody threw it but the player).
    pub fn players(&self) -> bool {
        self.flight.shooter.is_none()
    }

    /// Whether `actor` laid it (the player is 0x14).
    pub fn laid_by(&self, actor: u32) -> bool {
        self.flight.shooter.unwrap_or(0x14) == actor
    }

    /// A charge that waits for its detonator (C-4), not a mine.
    pub fn charge(&self) -> bool {
        self.flight.p.detonates
    }

    /// The detonator, a shot or a blast: it goes off at once.
    pub fn blow(&mut self) {
        if !self.safe {
            self.core.set_off(None);
        }
    }

    /// Put out by the player: it lies there, never to go off.
    pub fn disarm(&mut self) {
        self.safe = true;
        self.core.put_out();
    }

    /// One step: `bodies` are the live actors that set it off (id, feet, height), `skill` one's
    /// Explosives, `spares` whether one's perks keep the mine from going off: whether it ticks
    /// (its countdown sound) or goes off.
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, dt: f32, rules: &MineRules, p: &ProjectileStats, outside: bool, bodies: &[(u32, Vec3, f32)], skill: &mut dyn FnMut(u32) -> f32, spares: &mut dyn FnMut(u32) -> bool) -> MineStep {
        if self.safe {
            return MineStep::Quiet;
        }
        let bodies = if self.charge() { &[] } else { bodies };
        self.core.step(dt, rules, p, outside, bodies, skill, spares)
    }
}

pub use nvv_game::mines::{MapMine, MineStep, NEAR};

impl crate::gamelayer::GameLayer {
    /// Whether `weapon` is laid and waits (a mine, a C-4 charge), not thrown on a fuse.
    pub fn lays_mines(&self, weapon: u32) -> bool {
        let Some(cd) = crate::gamecombat::data() else { return false };
        cd.forms.weapons.get(&fnv_sim::FormId(weapon)).and_then(|w| w.projectile).and_then(|p| cd.forms.projectiles.get(&p)).is_some_and(|p| is_mine(p) || p.has("Detonates"))
    }

    /// Whether `r` is one of the player's companions.
    pub fn teammate(&self, r: u32) -> bool {
        match self {
            crate::gamelayer::GameLayer::Running(g, ..) => g.is_teammate(fnv_sim::FormId(r)),
            _ => false,
        }
    }

    /// The mines the plugins placed: references whose base is a mine's PROJ, in the cells
    /// the game knows (not those it already took away).
    pub fn placed_mines(&mut self, forms: &fnv_combat::CombatForms) -> Vec<MapMine> {
        let Some(g) = self.game_mut() else { return Vec::new() };
        let mut out = Vec::new();
        for r in g.world.placed.refs.values() {
            if &r.sig != b"PGRE" {
                continue;
            }
            let Some(p) = forms.projectiles.get(&r.base).filter(|p| is_mine(p)) else { continue };
            let Some(cell) = r.cell else { continue };
            let place = match g.world.placed.world_of(cell) {
                Some(w) => Place::Exterior(w.0),
                None => Place::Interior(cell.0),
            };
            let name = p.default_weapon.and_then(|w| forms.weapons.get(&w)).and_then(|w| w.name.clone()).or_else(|| p.name.clone()).unwrap_or_else(|| "Mine".into());
            out.push(MapMine::new(r.id.0, r.base.0, place, Vec3::from(r.pos), r.rot, name.trim().to_string()));
        }
        out
    }

    /// Whether the game has reference `r` in the world (not taken, not disabled).
    pub fn mine_present(&self, r: u32) -> bool {
        match self {
            crate::gamelayer::GameLayer::Running(g, ..) => g.present(fnv_sim::FormId(r)),
            _ => true,
        }
    }

    /// A mine that went off or was taken: gone for good. Its own enable flag counts from now
    /// on, as NVForever does it, and it is deleted too: that flag is not in a save, so those
    /// that follow an enable parent (13 of the 446 on the owner's save) lay there again after
    /// a load, disarmed and pocketed (2026-12-27).
    pub fn put_out_mine(&mut self, r: u32) {
        let Some(g) = self.game_mut() else { return };
        g.world.keep_own_enable(fnv_sim::FormId(r));
        let _ = g.world.set_enabled(fnv_sim::FormId(r), false);
        let _ = g.world.set_deleted(fnv_sim::FormId(r), true);
    }

    /// How many times DisableAllMines has been called.
    pub fn mines_disabled(&self) -> u64 {
        match self {
            crate::gamelayer::GameLayer::Running(g, ..) => g.ui.mines_disabled,
            _ => 0,
        }
    }

    /// Whether `actor`'s perks keep a mine from going off under them (Light Step: the
    /// chance to set one off is 0).
    pub fn mine_spared(&mut self, actor: u32) -> bool {
        let Some(g) = self.game_mut() else { return false };
        g.entry_point(fnv_sim::FormId(actor), fnv_game::perks::CALCULATE_MINE_EXPLODE_CHANCE, 1.0).0 <= 0.0
    }

    /// The things the game created that are of `bases` and in the world near `pos`:
    /// (reference, base, name), for the item a disarm leaves.
    pub fn created_near(&mut self, bases: &std::collections::HashSet<u32>, pos: Vec3, within: f32) -> Vec<(u32, u32)> {
        let Some(g) = self.game_mut() else { return Vec::new() };
        g.world.created().filter(|(_, s)| bases.contains(&s.base.0) && !s.deleted() && s.enabled() && Vec3::from(s.pos).distance(pos) < within).map(|(id, s)| (id.0, s.base.0)).collect()
    }
}
