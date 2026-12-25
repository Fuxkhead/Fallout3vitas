//! What the game side of dismemberment and gore needs (`nvv_game::gore` has the rules and
//! the meshes; `World` the events, the pieces' physics and drawing): the facts of NVForever's
//! game about parts gone (`RefExtra::limbs_gone`, saved with the game), the weapon's On Hit,
//! Bloody Mess, and what is thrown about.

use crate::gamelayer::GameLayer;
use fnv_combat::dismember::OnHit;
use fnv_sim::FormId;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;

/// The most gore pieces (severed limbs, bits of an exploded part) kept in the world; the
/// oldest goes first [NVForever dismemberment.md §6: 64].
pub const MAX_BITS: usize = 48;

/// A hit or a kill that may take a part: whose body, which part, how.
#[derive(Clone, Debug)]
pub struct GoreEvent {
    pub actor: usize,
    /// The name of the part struck (the cooked body part files'), if known.
    pub part: Option<String>,
    /// Else the skeleton bone struck.
    pub bone: Option<usize>,
    /// The body was already dead (a shot corpse).
    pub corpse: bool,
    pub on_hit: OnHit,
    /// The way the blow went.
    pub dir: Vec3,
    /// A script's KillActor / DismemberLimb: the location and whether to explode (None: the
    /// part's own way).
    pub scripted: Option<(i32, Option<bool>)>,
    pub by_player: bool,
}

/// A gore piece in the world: moving (`World::gore_phys`) or lying where it came to rest.
pub struct GoreBit {
    pub id: u32,
    pub model: String,
    pub place: Place,
    pub scale: f32,
    pub rest: Option<Mat4>,
    /// A model made for it (a severed limb): let go when the piece goes.
    pub made: bool,
    /// The actor it came off: the crosshair on it names that body, and X searches it.
    pub owner: Option<usize>,
    /// How far from its middle the crosshair counts as on it.
    pub reach: f32,
}

/// The game's own name for the actor `r`, or `None` when it has none to give.
///
/// The cooked roster names a creature or an NPC placed as a leveled list (LVLC/LVLN) after
/// the list's *first* entry, which holds for New Vegas's uniform lists but not for Fallout
/// 3's mixed wasteland ones: giant ants and dogs came out called "Mole Rat" [owner
/// 2026-12-17]. The game knows which actor it drew for this reference ([`Game::display_base`]
/// picks from the list by the reference's own seed at its level), so its name is asked for
/// here. Only a real name (the record's FULL) is given back: the editor's id is never a
/// name to show, and taking it turned every raider into "LvlRaiderGunDC" [owner 2026-12-17].
pub fn actor_name(g: &fnv_game::Game<'static>, r: u32) -> Option<String> {
    let id = FormId(r);
    // One the game has not had to do with yet is as placed (it was left the cook's name).
    let base = g.world.peek(id).map(|s| s.base).or_else(|| g.world.placed.get(id).map(|p| p.base))?;
    let shown = g.display_base(base, id);
    g.world.forms.get(shown).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty())
}

impl GameLayer {
    /// The creature the game has for `r`, placed as a leveled list (or taking its body from
    /// one): the base that body is of, its size (the placement's), and the level it was
    /// picked at: the player's until the place is first entered, then for good.
    pub fn body_of(&self, r: u32) -> Option<(u32, f32, u16)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        let placed = g.world.placed.get(id)?;
        let base = g.world.peek(id).map_or(placed.base, |s| s.base);
        let (body, def) = g.template_source(base, id, |d| d.template_model)?;
        (&def.sig == b"CREA").then_some((body.0, placed.scale.filter(|s| *s > 0.0).unwrap_or(1.0), g.leveled_at(id).level))
    }

    /// The level `r` was picked at (its place's).
    pub fn level_of(&self, r: u32) -> Option<u16> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(g.leveled_at(FormId(r)).level)
    }

    /// The name the game has for `r` ([`actor_name`]).
    pub fn name_of(&self, r: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        actor_name(g, r)
    }

    /// The base of reference `r` in NVForever's world.
    pub fn ref_base(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId(r)).map(|s| s.base.0)
    }

    /// Whether `r`'s base is a creature flagged Immobile (turrets) [documented: GECK wiki
    /// GetIsImmobile].
    pub fn is_immobile(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        // Through its template's Base Data and a leveled list (the Capital Wasteland's
        // LvlTurret* bases carry no flags of their own: their Mark I-VI templates do).
        let Some(base) = fnv_game::functions::base_of(g, FormId(r)) else { return false };
        g.template_source(base, FormId(r), |d| d.template_base).is_some_and(|(_, d)| &d.sig == b"CREA" && d.immobile)
    }

    /// The parts of `r` that are gone (location, exploded).
    pub fn limbs_gone(&self, r: u32) -> Vec<(i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.limbs_gone(FormId(r))
    }

    /// The last hit `r` took (its weapon, 0 for none, and GetHitLocation's location, -1
    /// for none) and whether the player dealt it [NVForever combat.rs, `LastHit`].
    pub fn last_hit(&self, r: u32) -> Option<(u32, i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let h = g.extra.get(&FormId(r))?.last_hit?;
        Some((h.weapon.map_or(0, |w| w.0), h.location, h.attacker == Some(FormId::PLAYER_REF)))
    }

    /// `parts` (location, exploded) of `r` go, by the player's hit or not; those newly gone.
    pub fn dismember(&mut self, r: u32, parts: &[(i32, bool)], by_player: bool) -> Vec<(i32, bool)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.dismember(FormId(r), parts, by_player.then_some(FormId::PLAYER_REF))
    }

    /// Whether the player has Bloody Mess.
    pub fn player_bloody_mess(&mut self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.has_bloody_mess(FormId::PLAYER_REF)
    }
}

/// A weapon's On Hit choice (WEAP DNAM) from the cooked combat data.
pub fn weapon_on_hit(id: u32) -> OnHit {
    let w = crate::gamecombat::data().and_then(|d| d.forms.weapons.get(&FormId(id)));
    OnHit::from_label(w.and_then(|w| w.on_hit.as_deref()))
}
