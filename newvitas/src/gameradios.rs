//! The radios that stand in the world: a set on a shelf, a jukebox, a loudspeaker (activators
//! that name a station; NVForever docs/spec-notes/radio.md §4, §6). The game's scripts switch
//! them (Fallout 3's "start on" radios activate themselves as their cell loads) and so does the
//! player's own use; the engine counts it. The loudest one that is on plays its station's
//! programme from where it stands (`nvv_game::radio::Radio::hear_near`), the same the Pip-Boy
//! would play. Which station each plays, and how far, is cooked: `radio/receivers.txt`
//! (`nvv-radio --receivers`).

use crate::gamelayer::GameLayer;
use fnv_game::game::InstKey;
use fnv_script::vm::Value;
use fnv_sim::FormId;
use glam::Vec3;
use nvv_game::radio::Receiver;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Stations the Pip-Boy does not list: reference, EDID, name.
type Hidden = Vec<(u32, String, String)>;

struct Placed {
    id: FormId,
    base: u32,
    cell: FormId,
    /// Its worldspace (None: an interior's).
    world: Option<FormId>,
    pos: Vec3,
}

static KINDS: OnceLock<(HashMap<u32, Receiver>, Hidden)> = OnceLock::new();
static PLACED: OnceLock<Vec<Placed>> = OnceLock::new();

fn kinds() -> &'static (HashMap<u32, Receiver>, Hidden) {
    KINDS.get_or_init(|| {
        let text = std::fs::read_to_string(std::path::Path::new(crate::config::cooked_dir()).join("radio").join("receivers.txt")).unwrap_or_default();
        nvv_game::radio::receivers(&text)
    })
}

/// The stations only radios of the world play.
pub fn hidden() -> &'static [(u32, String, String)] {
    &kinds().1
}

/// Every radio placed in the game, once (on the thread that reads the game). A line for the
/// log.
pub fn find(refs: &fnv_sim::RefTable) -> String {
    let k = &kinds().0;
    if k.is_empty() {
        return "Radios of the world: none play (radio/receivers.txt is not cooked: the cooker's step receivers)".into();
    }
    let list: Vec<Placed> = refs
        .refs
        .values()
        .filter(|p| k.contains_key(&p.base.0))
        .filter_map(|p| Some(Placed { id: p.id, base: p.base.0, cell: p.cell?, world: p.cell.and_then(|c| refs.world_of(c)), pos: Vec3::from(p.pos) }))
        .collect();
    let line = format!("Radios of the world: {} of {} kinds", list.len(), k.len());
    let _ = PLACED.set(list);
    line
}

/// A radio that is on near the player.
#[derive(Clone, Copy)]
pub struct On {
    pub id: u32,
    pub kind: &'static Receiver,
    pub pos: Vec3,
}

impl GameLayer {
    /// The radios that are on around `ear`, in interior cell `interior` or worldspace `world`.
    pub fn radios_on(&self, interior: Option<u32>, world: u32, ear: Vec3) -> Vec<On> {
        let (GameLayer::Running(g, ..), Some(list)) = (self, PLACED.get()) else { return Vec::new() };
        let mut out = Vec::new();
        for p in list {
            let here = match interior {
                Some(c) => p.cell.0 == c,
                None => p.world == Some(FormId(world)),
            };
            if !here {
                continue;
            }
            let Some(kind) = kinds().0.get(&p.base) else { continue };
            let pos = g.world.peek(p.id).map_or(p.pos, |s| Vec3::from(s.pos));
            // Those the player walks towards too: they are looked for a few times a second.
            if pos.distance(ear) > kind.max + 200.0 {
                continue;
            }
            // Switched once, or on from the start and never; there, and whole.
            if g.radio_on(p.id) != kind.on && g.present(p.id) && !g.extra.get(&p.id).is_some_and(|e| e.destroyed) {
                out.push(On { id: p.id.0, kind, pos });
            }
        }
        out
    }

    /// The radios of the world that were switched, for the save (the game's own keeps none).
    pub fn radios_switched(&self) -> Option<Vec<u32>> {
        let (GameLayer::Running(g, ..), Some(list)) = (self, PLACED.get()) else { return None };
        Some(list.iter().filter(|p| g.radio_on(p.id)).map(|p| p.id.0).collect())
    }

    /// A loaded save's radios as they were. A save from before they were kept: those whose
    /// script has switched them on as their cell loaded (it notes that it did, `init`, and
    /// does it once) are on.
    pub fn radios_restore(&mut self, saved: Option<&[u32]>) -> usize {
        let (GameLayer::Running(g, ..), Some(list)) = (self, PLACED.get()) else { return 0 };
        let mut n = 0;
        for p in list {
            let on = match saved {
                Some(l) => l.contains(&p.id.0),
                None => g.instances.get(&InstKey::Ref { reference: p.id }).is_some_and(|i| i.vars.values().any(|v| matches!(v, Value::Num(x) if *x != 0.0))),
            };
            if on {
                g.radio.activations.insert(p.id, 1);
                n += 1;
            } else {
                g.radio.activations.remove(&p.id);
            }
        }
        n
    }
}
