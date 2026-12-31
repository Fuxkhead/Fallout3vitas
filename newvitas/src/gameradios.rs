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
    /// On until it is switched: its placing is marked "Open by Default" (ONAM, with XACT's
    /// open-by-default bit). Fallout 3's designers did so to sixteen: all ten loudspeakers of
    /// Vault 101 (without a script: nothing else could have them on), Moriarty's radio, both of
    /// Underworld's bars [observed: Fallout3.esm, 2026-12-27; NVForever radio.md §4 knows only
    /// the "start on" scripts].
    on: bool,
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
        .filter_map(|p| Some(Placed { id: p.id, base: p.base.0, cell: p.cell?, world: p.cell.and_then(|c| refs.world_of(c)), pos: Vec3::from(p.pos), on: p.open_by_default }))
        .collect();
    let line = format!("Radios of the world: {} of {} kinds, {} marked as on from the start", list.len(), k.len(), list.iter().filter(|p| p.on).count());
    let _ = PLACED.set(list);
    line
}

/// The station an actor with ability `ability` is a radio of.
fn carried_station(ability: &str) -> Option<&'static str> {
    match ability.to_ascii_lowercase().as_str() {
        "eyebotenclavebroadcast" => Some("RadioEnclave"),
        "ms15gnrbroadcast" => Some("RadioGalaxyNews"),
        _ => None,
    }
}

/// How a radio of station `edid` is heard: as the sets of that station are, the one heard
/// farthest.
fn heard_as(edid: &str) -> Option<&'static Receiver> {
    kinds().0.values().filter(|k| k.station == edid).max_by(|a, b| a.max.total_cmp(&b.max))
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
            if g.radio_on(p.id) != (kind.on || p.on) && g.present(p.id) && !g.extra.get(&p.id).is_some_and(|e| e.destroyed) {
                out.push(On { id: p.id.0, kind, pos });
            }
        }
        out
    }

    /// The radios that actors carry: `near` those alive and near enough to be heard (their
    /// reference and where they are). An Enclave eyebot has the ability EyebotEnclaveBroadcast,
    /// whose effect's script makes it a radio of the Enclave's station until it dies
    /// (SetNPCRadio, EnclaveBroadcastEffectSCRIPT); MS15GNRBroadcast does so for Galaxy News
    /// Radio. The ability is asked for, not its script: Tale of Two Wastelands' eyebots stand on
    /// New Vegas's records, whose effect of that name has lost it. And whatever a script made
    /// one itself.
    pub fn radios_carried(&self, near: &[(u32, Vec3)]) -> Vec<On> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        // Which station each kind of actor plays, by its base: looked up once.
        static OF_BASE: std::sync::Mutex<Option<HashMap<u32, Option<&'static Receiver>>>> = std::sync::Mutex::new(None);
        let mut of_base = OF_BASE.lock().unwrap_or_else(|p| p.into_inner());
        let of_base = of_base.get_or_insert_with(HashMap::new);
        let mut out = Vec::new();
        for &(r, pos) in near {
            let id = FormId(r);
            let made = g.radio.npc_radios.get(&id).and_then(|s| heard_as(&g.data.name(fnv_game::functions::base_of(g, *s)?)));
            let kind = made.or_else(|| {
                let base = fnv_game::functions::base_of(g, id)?;
                *of_base.entry(base.0).or_insert_with(|| g.record_abilities(id).iter().find_map(|&a| carried_station(&g.data.name(a))).and_then(heard_as))
            });
            if let Some(kind) = kind.filter(|_| g.present(id) && !g.is_dead(id)) {
                out.push(On { id: r, kind, pos });
            }
        }
        out
    }

    /// Galaxy News Radio's signal is the weak one, that fades into static away from downtown,
    /// until its dish is on the Washington Monument: the strong one, heard everywhere, is only
    /// ever switched on with that (`GNRDishDone`, set by the relay's own script; the add-ons'
    /// scripts ask for it too). The owner's save had the strong one on and no dish that any
    /// log shows (2026-12-27): put back, and told. Returns the line for the log, with the two
    /// transmitters when they were changed (strong, weak).
    pub fn gnr_signal(&mut self) -> Option<(String, u32, u32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let (weak, strong) = (g.world.placed.by_edid("RadioGalaxyNewsRef01")?, g.world.placed.by_edid("RadioGalaxyNewsRef02")?);
        if !g.present(strong) {
            return None;
        }
        // The plugin's own, and New Vegas's of the same name left over from Fallout 3.
        let own = FormId((strong.0 & 0xFF00_0000) | 0x0009_935F);
        let dish = [Some(own), g.data.by_edid("GNRDishDone")].into_iter().flatten().any(|v| g.world.global(v).is_ok_and(|n| n >= 1.0));
        let stage = g.data.by_edid("MQ02").and_then(|q| g.quests.get(&q)).map(|q| (q.stage(), q.stages_done.contains(&50)));
        if dish || stage.is_some_and(|s| s.1) {
            return None;
        }
        let _ = g.world.set_enabled(strong, false);
        let _ = g.world.set_enabled(weak, true);
        Some((format!("Radio: Galaxy News Radio's strong signal was on without its dish (GNRDishDone 0, MQ02 at {}): the weak one is back until the dish is up", stage.map_or("no stage".to_string(), |s| format!("stage {}", s.0))), strong.0, weak.0))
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
