//! Phase 10: terminals run by NVForever (`fnv_game::terminal`). X on a terminal in reach
//! opens it when NVForever says it opens (unlocked, hacked before, or the player holds its
//! password note): its welcome text, the menu items its conditions list, what choosing one
//! does (its result text, its result script, the note it shows, its sub menu). A locked one
//! says how hard it is (the hacking game is not on the Vita yet).

use crate::gamelayer::GameLayer;
use fnv_game::terminal::{self, Opening};
use fnv_sim::FormId;

/// A terminal being used: the reference, the menus opened (bases, the top one last), the
/// last result, the note shown, the item picked.
pub struct TermSession {
    pub reference: u32,
    pub name: String,
    pub stack: Vec<FormId>,
    pub result: String,
    pub note: Option<(String, String)>,
    /// The first line shown of the note.
    pub note_from: usize,
    pub sel: usize,
    /// The hacking game while the terminal is locked (`fnv_game::hacking`), and how long
    /// it has shown "granted" before the menu comes up.
    pub hack: Option<HackSession>,
}

/// One game of hacking: NVForever's puzzle (its rules: the dump, the words, likeness,
/// bracket pairs, attempts), the character under the cursor.
pub struct HackSession {
    pub puzzle: fnv_game::hacking::Puzzle,
    pub cursor: usize,
    pub granted_for: Option<f32>,
    rng: Xor,
}

/// What a pick in the hacking game did.
pub enum HackPick {
    /// The password: the terminal opens (the XP it gave).
    Granted(f64),
    /// The last attempt failed: locked for good.
    LockedOut,
    /// Anything else (a wrong word, a dud removed, the attempts back).
    Other,
}

/// A small generator for the puzzle (xorshift).
struct Xor(u64);

impl rand_core::RngCore for Xor {
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn fill_bytes(&mut self, dst: &mut [u8]) {
        for c in dst.chunks_mut(8) {
            let v = self.next_u64().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
}

/// The game's own word list (`menusalloutdict.txt`, cooked to `ui/falloutdict.txt`),
/// read once.
fn dictionary() -> Option<&'static fnv_game::hacking::Dictionary> {
    static DICT: std::sync::OnceLock<Option<fnv_game::hacking::Dictionary>> = std::sync::OnceLock::new();
    DICT.get_or_init(|| {
        let t = std::fs::read_to_string(std::path::Path::new(crate::config::cooked_dir()).join("ui").join("falloutdict.txt")).ok()?;
        let d = fnv_game::hacking::Dictionary::parse(&t);
        crate::info!("Hacking: {} words in the game's list", d.len());
        (!d.is_empty()).then_some(d)
    })
    .as_ref()
}

/// What the terminal screen shows now.
pub struct TermView {
    /// "-Server 1-", the header's last line.
    pub server: String,
    pub text: String,
    /// (item index, label).
    pub items: Vec<(usize, String)>,
}

/// A script's hold on the player's controls, as [`GameLayer::release_dead_hold`] follows it.
#[derive(Default)]
pub struct ControlsHold {
    /// Seconds waited through, and the story events and last quest stage when it began.
    secs: f32,
    story: u64,
    stage: Option<(FormId, i32)>,
    /// The script whose dead hold was undone, and for how long it has not asked again.
    undone: Option<String>,
    quiet: f32,
    /// This hold was written down and left alone.
    told: bool,
    /// Moira's fade was played for a save's heal.
    faded: bool,
    /// Seconds since the game began to run.
    age: f32,
    /// The cure of the doctor who holds the player (`crate::doctors`).
    cure: u8,
}

/// Moira Brown in Craterside Supply, her script and her quest, the Wasteland Survival Guide.
const MOIRA: FormId = FormId(0x0A02_D2BC);
const MOIRAS_SCRIPT: &str = "SCPT 0x0A02D2C0";
const MS03: FormId = FormId(0x0A01_4E96);

/// Variable `name` of Moira's script.
fn moiras_var(g: &fnv_game::Game<'static>, name: &str) -> Option<f64> {
    let i = g.data.script(g.ref_script(MOIRA)?)?.var_index(name)?;
    Some(g.var(fnv_game::game::InstKey::Ref { reference: MOIRA }, i).num())
}

/// The end of Moira's heal, as her script writes it [decompiled by the owner's fnvtool,
/// 2026-12-24, TaleOfTwoWastelands.esm]:
///
/// ```text
/// if MS03.ms03a2 == 2 || MS03.ms03a2 == 3    player.RestoreActorValue RadiationRads 1000, ms03a2turnin 1
/// elseif MS03.ms03b3 == 2 || == 3            player.ResetHealth, ms03b3turnin 1
/// EnablePlayerControls, SetRestrained 0, AddScriptPackage 000278C4
/// ```
///
/// Tale of Two Wastelands' version of the script clears `beginmedicalservices` in any frame
/// in which none of MS03's objectives 20, 24, 60 and 64 is completed. Once that happens in
/// the 8 s between the start and this end, the end never runs: the player stays held, not
/// healed, and the quest never hears of it. The controls are the caller's. Returns a line
/// for the log.
fn finish_moiras_heal(g: &mut fnv_game::Game<'static>) -> Option<String> {
    use fnv_game::game::{InstKey, RunCtx};
    use fnv_script::vm::Value;
    let player = FormId::PLAYER_REF;
    let quest = InstKey::Quest { quest: MS03 };
    let script = g.data.quests.get(&MS03)?.script?;
    let index = |g: &fnv_game::Game<'static>, n: &str| g.data.script(script).and_then(|u| u.var_index(n));
    let read = |g: &fnv_game::Game<'static>, n: &str| index(g, n).map(|i| g.var(quest, i).num());
    let (a2, b3) = (read(g, "ms03a2"), read(g, "ms03b3"));
    let objectives: Vec<String> = [20, 24, 60, 64]
        .iter()
        .map(|i| {
            let o = g.quests.get(&MS03).and_then(|q| q.objectives.get(i));
            format!("{i} {}", o.map_or("not shown", |o| if o.completed { "completed" } else if o.displayed { "shown" } else { "not shown" }))
        })
        .collect();
    let due = |v: Option<f64>| matches!(v, Some(x) if x == 2.0 || x == 3.0);
    let (what, turnin) = if due(a2) {
        let ctx = RunCtx { self_ref: Some(player), ..Default::default() };
        match g.run_source("player.RestoreActorValue RadiationRads 1000", ctx) {
            Ok(_) => ("radiation taken away".to_string(), "ms03a2turnin"),
            Err(e) => (format!("radiation NOT taken away: {e}"), "ms03a2turnin"),
        }
    } else if due(b3) {
        // ResetHealth.
        if let Some(e) = g.extra.get_mut(&player) {
            e.av_damage.remove(&fnv_game::combat::HEALTH);
            for limb in fnv_game::combat::LIMB_CONDITIONS {
                e.av_damage.remove(&limb);
            }
        }
        ("health and limbs healed".to_string(), "ms03b3turnin")
    } else {
        ("nothing to heal by the quest".to_string(), "")
    };
    if let Some(i) = index(g, turnin) {
        g.store(quest, Some(script), i, Value::Num(1.0), MOIRAS_SCRIPT, false);
    }
    if let Some(e) = g.extra.get_mut(&MOIRA) {
        e.restrained = false;
    }
    if let Some(name) = g.data.edid_of.get(&FormId(0x0002_78C4)).cloned() {
        if let Err(e) = g.run_source(&format!("AddScriptPackage {name}"), RunCtx { self_ref: Some(MOIRA), ..Default::default() }) {
            crate::warn!("Moira's heal: her package {name}: {e}");
        }
    } else {
        crate::warn!("Moira's heal: her package 000278C4 has no name to give it by");
    }
    Some(format!("her heal finished for her script: {what} (ms03a2 {a2:?}, ms03b3 {b3:?}, stage {:?}, objectives {})", g.quests.get(&MS03).map(|q| q.stage()), objectives.join(", ")))
}

/// What the game says of the hold this frame.
struct HeldNow {
    by: Option<String>,
    held: bool,
    stage: Option<(FormId, i32)>,
    /// A line that is not chatter is being said.
    line: bool,
    story: u64,
}

#[derive(Debug, PartialEq)]
enum Hold {
    Wait,
    /// Dead, but it began in play: written down once.
    Tell,
    Undo,
    /// The script just undone asked again.
    UndoAgain,
}

impl ControlsHold {
    /// One frame of the rule of [`GameLayer::release_dead_hold`].
    fn step(&mut self, now: &HeldNow, from_save: bool, busy: bool, dt: f32) -> Hold {
        const MOIRA_S: f32 = 10.0;
        const OTHERS_S: f32 = 30.0;
        if !now.held {
            self.secs = 0.0;
            self.told = false;
            self.faded = false;
            self.quiet += dt;
            if self.quiet > 1.0 {
                self.undone = None;
            }
            return Hold::Wait;
        }
        self.quiet = 0.0;
        if self.undone.is_some() && self.undone == now.by {
            return Hold::UndoAgain;
        }
        let moira = now.by.as_deref().is_some_and(|b| b.contains(MOIRAS_SCRIPT));
        if !moira && (now.stage != self.stage || now.line) {
            self.secs = 0.0;
        }
        self.stage = now.stage;
        if self.secs == 0.0 {
            self.story = now.story;
        }
        if !busy {
            self.secs += dt;
        }
        if self.told || self.secs < if moira { MOIRA_S } else { OTHERS_S } {
            return Hold::Wait;
        }
        if !moira && !from_save {
            self.told = true;
            return Hold::Tell;
        }
        self.undone = now.by.clone();
        Hold::Undo
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    fn held(by: &str, line: bool, story: u64) -> HeldNow {
        HeldNow { by: Some(by.to_string()), held: true, stage: None, line, story }
    }

    /// Seconds until something other than waiting, up to `most`.
    fn run(h: &mut ControlsHold, by: &str, line: bool, from_save: bool, busy: bool, most: f32) -> Option<(f32, Hold)> {
        let mut t = 0.0;
        let mut n = 0;
        while t < most {
            t += DT;
            n += 1; // a story event every frame, as in Craterside Supply
            match h.step(&held(by, line, n), from_save, busy, DT) {
                Hold::Wait => {}
                x => return Some((t, x)),
            }
        }
        None
    }

    const MOIRAS: &str = "TaleOfTwoWastelands.esm|SCPT 0x0A02D2C0";
    const OTHER: &str = "Fallout3.esm|SCPT 0x0A000001";

    #[test]
    fn moiras_hold_ends_whatever_goes_on() {
        for from_save in [true, false] {
            let (t, x) = run(&mut ControlsHold::default(), MOIRAS, true, from_save, false, 60.0).unwrap();
            assert_eq!(x, Hold::Undo);
            assert!((9.9..10.2).contains(&t), "{t}");
        }
        // Not while the player talks to her.
        assert_eq!(run(&mut ControlsHold::default(), MOIRAS, false, true, true, 60.0), None);
    }

    #[test]
    fn asking_again_every_frame_is_undone_and_a_later_call_waits() {
        let mut h = ControlsHold::default();
        run(&mut h, MOIRAS, false, true, false, 60.0).unwrap();
        assert_eq!(h.step(&held(MOIRAS, false, 0), true, false, DT), Hold::UndoAgain);
        let free = HeldNow { by: None, held: false, stage: None, line: false, story: 0 };
        for _ in 0..40 {
            assert_eq!(h.step(&free, false, false, DT), Hold::Wait);
        }
        h.secs = 0.0;
        assert_eq!(h.step(&held(MOIRAS, false, 0), false, false, DT), Hold::Wait);
    }

    #[test]
    fn other_scenes_are_left_alone_in_play() {
        let mut h = ControlsHold::default();
        assert_eq!(run(&mut h, OTHER, false, false, false, 60.0).unwrap().1, Hold::Tell);
        assert_eq!(run(&mut h, OTHER, false, false, false, 60.0), None, "told once");
        // From a save: after 30 s, never while a line is being said.
        assert_eq!(run(&mut ControlsHold::default(), OTHER, false, true, false, 60.0).unwrap().1, Hold::Undo);
        assert_eq!(run(&mut ControlsHold::default(), OTHER, true, true, false, 60.0), None);
    }
}

impl GameLayer {
    /// The player uses terminal `r`: a session when it opens, else why not.
    /// The player activates placed reference `r` by hand (an activator: its script's
    /// OnActivate runs, the Vit-o-matic opens the S.P.E.C.I.A.L. menu). A line for the log.
    pub fn activate_ref(&mut self, r: u32) -> Result<String, String> {
        let GameLayer::Running(g, ..) = self else { return Err("the game is not running".into()) };
        crate::gamecrime::activate(g, FormId(r)).map(|v| v.to_string())
    }

    /// The player sits on furniture `r`: when its script has an OnActivate block, the game
    /// runs it first, and the player sits only if the script let the activation through (a
    /// bare `Activate`). Vault 112's pod (MQ04PlayerPodScript) refuses without the Vault 112
    /// jumpsuit on and has the Robobrain say so; seats were sat on without asking, so the
    /// player went into Tranquility Lane in any clothes (2026-12-10). True: sit.
    pub fn seat_activation(&mut self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return true };
        let rf = FormId(r);
        let scripted = g.ref_script(rf).and_then(|s| g.data.script(s)).is_some_and(|u| u.has_block(fnv_game::game::event::ON_ACTIVATE));
        if !scripted {
            return true;
        }
        let first = g.events.len();
        let Ok(result) = crate::gamecrime::activate(g, rf) else { return true };
        if result["result"] != "script" {
            return result["result"] != "prevented" && result["result"] != "destroyed";
        }
        g.events[first..].iter().any(|e| matches!(&e.kind, fnv_game::trace::EventKind::Activated { reference, outcome: Some(_), .. } if *reference == rf))
    }

    /// A container the player opens: as a seat ([`Self::seat_activation`]), its OnActivate
    /// runs first and the menu opens only if the script lets the activation through. Raven
    /// Rock's locker (MQ09PlayerContainerScript) sets the quest's ContAct, which unlocks
    /// the holding cell's door, only when opened at stage 20 or later; the menu opened
    /// without the script, so the door stayed locked for good (2026-12-11).
    pub fn container_activation(&mut self, r: u32) -> bool {
        self.seat_activation(r)
    }

    /// Whether placed door `r` is flagged Inaccessible (record flag 0x100 [documented: GECK
    /// wiki GetFormFlag]): a door for show that leads nowhere (Vault 101's), which the
    /// original will not open, saying "Inaccessible".
    pub fn inaccessible(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.world.placed.get(FormId(r)).is_some_and(|p| p.flags & fnv_sim::refs::INACCESSIBLE != 0 && g.data.sig(p.base) == Some(*b"DOOR"))
    }

    /// A disabled trigger reports no leave. If its cell unloads, only the player leaves it.
    pub fn trigger_leaves(&self, trigger: u32, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let trigger = FormId(trigger);
        g.present(trigger) && (actor == FormId::PLAYER_REF.0 || g.cell_of(trigger).is_some_and(|cell| g.loaded_cells.contains(&cell)))
    }

    /// Sends Enter (0), OnTrigger (1), or Leave (2) for an actor touching this volume.
    /// `first`: the first OnTrigger run of this trigger this frame (the others count no
    /// time, `Game::trigger_again`).
    pub fn trigger_event_by(&mut self, t: u32, code: u8, actor: u32, first: bool) -> bool {
        use fnv_game::game::event;
        let GameLayer::Running(g, ..) = self else { return false };
        let (t, p) = (FormId(t), FormId(actor));
        let ev = match code {
            0 => event::ON_TRIGGER_ENTER,
            1 => {
                if first {
                    g.trigger_frame(t);
                } else {
                    g.trigger_again(t);
                }
                event::ON_TRIGGER
            }
            _ => event::ON_TRIGGER_LEAVE,
        };
        g.ref_event(t, ev, Some(fnv_script::vm::Value::Ref(p.0)), Some(p))
    }

    /// The image space modifiers NVForever's scripts have on screen: (IMAD, seconds since
    /// applied).
    /// The player's death as the data has it: the death camera's shot `PlayerDeathDefault`
    /// (CAMS: the world's time multiplier, how long it plays, its image space modifier) and
    /// `fPlayerDeathReloadTime` [documented: GECK wiki, default 5; NVForever
    /// player-death-recovery.md]. FalloutNV.esm: ×0.5 for 2.5 s, VATScamNoDOF.
    pub fn death_shot(&self) -> DeathShot {
        let mut d = DeathShot::default();
        let GameLayer::Running(g, ..) = self else { return d };
        if let Some(s) = g.data.camera_shots.iter().find(|(id, _)| g.data.edid_of.get(id).is_some_and(|e| e.eq_ignore_ascii_case("PlayerDeathDefault"))).map(|(_, s)| s) {
            if s.time_global > 0.0 {
                d.time = s.time_global;
            }
            if s.max_time > 0.0 {
                d.seconds = s.max_time;
            }
            d.imod = s.imod.map(|m| m.0);
        }
        if let Some(r) = g.world.setting_f32("fPlayerDeathReloadTime").filter(|r| r.is_finite() && *r >= 0.0) {
            d.reload = r;
        }
        d
    }

    /// The kill camera for a V.A.T.S. shot that killed its target, as the masters' camera
    /// paths choose it (NVForever `Game::pick_camera_path`, CPTH and CAMS): the path's
    /// first shot started by the hit (`camera_paths::hit_shots`). None when no path with
    /// a model passes (the player's own view stays).
    pub fn kill_camera(&mut self, shot: fnv_game::vats::VatsShot, room: fnv_game::vats::CameraRoom) -> Option<KillShot> {
        let GameLayer::Running(g, ..) = self else { return None };
        let outcome = g.kill_outcome(shot.target);
        let path = g.pick_camera_path(shot, outcome, room)?;
        let data = g.data;
        let def = data.camera_paths.get(&path)?;
        let picked = fnv_game::camera_paths::hit_shots(def, &data.camera_shots);
        let (id, s) = picked.iter().find_map(|id| data.camera_shots.get(id).filter(|s| s.model.is_some()).map(|s| (*id, s)))?;
        let name = |f: FormId| data.edid_of.get(&f).cloned().unwrap_or_else(|| format!("{:08X}", f.0));
        use fnv_game::camera_paths::ShotActor;
        Some(KillShot {
            path: format!("{} ({:08X})", name(path), path.0),
            shot: name(id),
            model: s.model.clone().unwrap_or_default(),
            on_target: s.location == ShotActor::Target,
            looks_at_attacker: s.target == ShotActor::Attacker,
            time: if s.time_global > 0.0 { s.time_global } else { 0.25 },
            seconds: if s.max_time > 0.0 { s.max_time } else { 4.0 },
            focus: if s.target_pct > 1.0 { s.target_pct / 100.0 } else { s.target_pct }.clamp(0.0, 1.0),
            imod: s.imod.map(|m| m.0),
        })
    }

    /// Plays image space modifier `id` (ApplyImageSpaceModifier's way).
    pub fn apply_imod(&mut self, id: u32) {
        if let GameLayer::Running(g, ..) = self {
            if g.data.image_modifiers.contains_key(&FormId(id)) {
                g.apply_image_modifier(FormId(id));
            }
        }
    }

    /// An explosion's image space modifier for an eye within its IS radius: played from its
    /// start, a second one restarting it; one that is not animatable is left out (it would
    /// stay until removed) [NVForever explosion-effects.md §5].
    pub fn explosion_imod(&mut self, id: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let m = FormId(id);
        if !g.data.image_modifiers.get(&m).is_some_and(|d| d.animatable) {
            return false;
        }
        g.image_modifiers.retain(|a| a.modifier != m);
        g.apply_image_modifier(m);
        true
    }

    pub fn active_imods(&self) -> Vec<(u32, f32)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.image_modifiers.iter().map(|m| (m.modifier.0, m.elapsed as f32)).collect()
    }

    /// The editor ID of the package a script gave the player (AddScriptPackage), if any:
    /// the opening keeps the player in Doc Mitchell's bed with `VCG01PlayerSection0`
    /// (lying, VCG01 stage 0) and `VCG01PlayerSection1` ("player tries to get up", stage 5).
    pub fn player_script_package(&self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = g.extra.get(&FormId::PLAYER_REF)?.script_package?;
        g.data.edid_of.get(&p).cloned()
    }

    /// Tells the game the player sits on furniture `r` by entry point `marker`, or got up
    /// (`None`): GetSitting, IsCurrentFurnitureRef (the opening's couch:
    /// VCG01DocMitchellCouchTriggerSCRIPT starts the psych test once the player is on it).
    pub fn set_player_furniture(&mut self, seat: Option<(u32, u8)>) {
        self.set_player_furniture_state(seat, 3);
    }

    /// Whether actor `r` is a woman now (`u32::MAX`: the player), as GetIsSex sees it.
    pub fn actor_female(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.actor_female(if r == u32::MAX { FormId::PLAYER_REF } else { FormId(r) })
    }

    /// As [`Self::set_player_furniture`], with GetSitting's value: [`GETTING_ON`], 3 on it,
    /// [`GETTING_OFF`] (NVForever furniture.md §3).
    pub fn set_player_furniture_state(&mut self, seat: Option<(u32, u8)>, state: u8) {
        let GameLayer::Running(g, ..) = self else { return };
        g.set_furniture_use(FormId::PLAYER_REF, seat.map(|(r, m)| fnv_game::game::FurnitureUse { reference: FormId(r), marker_id: m, state }));
    }

    /// A locked door or container the player uses (NVForever's lockpicking rules,
    /// `fnv_game::lockpick`): Ok(Some((level 0-100, pins))) to pick it, Ok(None) when it
    /// is not locked (a key the player carries opened it), Err(why) refused (the skill,
    /// no bobby pins, only its key, broken).
    pub fn lock_opening(&mut self, r: u32) -> Result<Option<(u8, i32)>, String> {
        use fnv_game::lockpick::{self as lp, Opening as O, Refusal};
        let GameLayer::Running(g, ..) = self else { return Ok(None) };
        let skill = lp::skill(g);
        match lp::opening(g, FormId(r), skill) {
            O::Pick { level, pins, .. } => Ok(Some((level.required_skill().unwrap_or(100.0) as u8, pins))),
            O::NotLocked => Ok(None),
            O::Refused(Refusal::RequiresKey) => Err("Requires a key".into()),
            O::Refused(Refusal::Broken) => Err("The lock is broken".into()),
            O::Refused(Refusal::Skill { needed }) => Err(format!("Lockpick {needed:.0} needed ({skill:.0})")),
            O::Refused(Refusal::NoPins) => Err("No bobby pins".into()),
        }
    }

    /// A bobby pin broke in a lock: one fewer in the game's inventory.
    pub fn lock_pin_broke(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            fnv_game::lockpick::pin_broke(g);
        }
    }

    /// The lock of `r` (level 0-100) was picked: unlocked for good and its XP given.
    pub fn lock_opened(&mut self, r: u32, level: fnv_game::lockpick::Level, picked: bool) {
        if let GameLayer::Running(g, ..) = self {
            crate::gamecrime::lock_opened(g, FormId(r), level, picked);
        }
    }

    /// The game's clock (the global GameHour as it is now; the game layer does not move it
    /// by itself: the engine does).
    pub fn game_hour(&self) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = g.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR)?.0;
        g.world.global(id).ok()
    }

    /// Moves the game's clock to `hour` (New Vitas's day passing), not as a script would.
    pub fn set_game_hour(&mut self, hour: f32) {
        let GameLayer::Running(g, ..) = self else { return };
        if let Some((id, _)) = g.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR) {
            let _ = g.world.set_global(id, hour);
        }
    }

    /// `hours` of the day go by in play: the hour, and with it the day, the date and
    /// GameDaysPassed (merchants restock at the midnights). Returns the hour it is then.
    ///
    /// Only the hour was moved before: GameDaysPassed stood still but for waits and sleep (a
    /// save with 4 hours of play in it had the 85 hours waited and nothing else, 2026-12-27),
    /// so no plant grew back, no quest's days went by, and a package set aside for an hour
    /// ([`fnv_game::Game::block_package`]) stayed set aside until the player next waited.
    pub fn pass_clock(&mut self, hours: f32) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.advance_hours(f64::from(hours.max(0.0))).ok().map(|c| c.hour.rem_euclid(24.0))
    }

    /// Whether a script has reference `r` destroyed (SetDestroyed): it cannot be used (Doc
    /// Mitchell's front door from VCG01 stage 0 until his farewell).
    pub fn ref_destroyed(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.extra.get(&FormId(r)).is_some_and(|e| e.destroyed)
    }

    /// Where the game has the player: cell and feet.
    pub fn player_place(&self) -> Option<(Option<u32>, [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId::PLAYER_REF).map(|p| (p.cell.map(|c| c.0), p.pos))
    }

    /// Whether the player carries item `item` in the game (the Pip-Boy: taken off at the
    /// opening's start, given back by Doc Mitchell).
    pub fn player_has(&self, item: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return true };
        g.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).is_some_and(|inv| inv.iter().any(|(i, n)| i.0 == item && n > 0))
    }

    /// The player's heading in the game (its z rotation, clockwise from north).
    pub fn player_rot_z(&self) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId::PLAYER_REF).map(|p| p.rot[2])
    }

    /// The texture a script swapped onto reference `r` (SwapTexture), the last one, as a
    /// game path (`textures\...dds`).
    pub fn swapped_texture(&self, r: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.texture_swaps.by_ref.get(&FormId(r)).and_then(|l| l.last()).map(|(_, t)| t.clone())
    }

    /// The reference a script has actor `r` look at (Look), if any.
    pub fn script_look(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.script_look(FormId(r)).map(|l| l.target.0)
    }

    /// Whether an actor other than the player is on furniture `r` (Doc Mitchell in his
    /// chair): not offered to sit on.
    pub fn seat_taken(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.furniture_used_by_other(FormId::PLAYER_REF, FormId(r))
    }

    /// The weather scripts asked for (SetWeather, ForceWeather) and whether one called
    /// ReleaseWeatherOverride, taken.
    pub fn take_weather(&mut self) -> (Option<nvv_game::weather::Request>, bool) {
        let GameLayer::Running(g, ..) = self else { return (None, false) };
        let req = g.take_weather_request().map(|r| nvv_game::weather::Request { weather: r.weather.0, instant: r.instant, hold: r.hold });
        (req, g.take_weather_release())
    }

    /// The weather the sky shows, told to the game (IsRaining, GetIsCurrentWeather).
    pub fn report_weather(&mut self, weather: u32) {
        if let GameLayer::Running(g, ..) = self {
            g.set_shown_weather(fnv_sim::FormId(weather), false);
        }
    }

    /// A global's value now (a weather list's gate, `VNight`), when the game runs.
    pub fn global_value(&self, id: u32) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.global(fnv_sim::FormId(id)).ok()
    }

    /// The music types scripts asked for (PlayMusic), taken.
    pub fn take_music(&mut self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.music_requests).into_iter().map(|m| m.0).collect()
    }

    /// Scripts' TriggerHitShader strengths since the last look, taken.
    pub fn take_hit_shaders(&mut self) -> Vec<f32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.ui.hit_shaders)
    }

    /// Scripts' FadeSFX calls since the last look (seconds of the fade), taken.
    pub fn take_sfx_fades(&mut self) -> Vec<f32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.ui.sfx_fades)
    }

    /// The films the game's scripts asked for (PlayBink): their paths under `Data`, taken.
    pub fn take_films(&mut self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.ui.films).into_iter().map(|f| f.path).collect()
    }

    /// Scripts' TriggerScreenSplatter calls since the last look (count, duration, size,
    /// opacity), and how many ClearScreenSplatter calls there have been in all.
    pub fn take_splatter(&mut self) -> (Vec<(u32, Option<f32>, f32, f32)>, u32) {
        let GameLayer::Running(g, ..) = self else { return (Vec::new(), 0) };
        let t = std::mem::take(&mut g.ui.splatter.triggers).into_iter().map(|t| (t.count, t.duration, t.size, t.opacity)).collect();
        (t, g.ui.splatter.clears as u32)
    }

    /// The control groups the game's scripts have turned off (DisablePlayerControls):
    /// movement, Pip-Boy, fighting, point of view, looking, rollover text (using things),
    /// sneaking. The opening keeps the player in bed while Doc Mitchell talks.
    pub fn controls_off(&self) -> [bool; 7] {
        let GameLayer::Running(g, ..) = self else { return [false; 7] };
        g.player.controls_disabled
    }

    /// Watches a script's hold on the player's movement and undoes one that is dead; `busy`: a
    /// conversation, a menu or a loading screen is up (its time does not count), `from_save`:
    /// the save came with the hold. Returns a line for the log.
    ///
    /// Moira's script in Craterside Supply holds them for her heal, a few seconds, and never
    /// gave them back: hers is undone after 10 s, in play or from a save, whatever else goes on.
    /// Any other script's is undone only when a save came with it, after 30 s with no line being
    /// said and no quest stage set: one that began in play may be a scene, and is written down.
    /// NVForever's own watch (`fnv_game::softlock`) also waits again at every other story event
    /// (anything a script enables, moves or shows, anywhere), and did not run out in 130 s there
    /// (device log 2026-12-24).
    ///
    /// The script may ask again every frame: its next calls are undone too, until it has been
    /// quiet for a second, after which a call is a new scene.
    pub fn release_dead_hold(&mut self, h: &mut ControlsHold, from_save: bool, busy: bool, dt: f32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else {
            *h = Default::default();
            return None;
        };
        let now = HeldNow {
            by: g.player.controls_disabled_by.as_ref().map(|c| c.unit.clone()),
            held: g.player.controls_disabled[0],
            stage: g.softlock_seen.stage,
            line: g.speech.iter().any(|s| s.remaining > 0.0 && !g.chatter_topic(s.topic)),
            story: g.softlock_seen.story,
        };
        // A doctor's cure that was cut short ends here, at once: it cannot by itself.
        if let Some(line) = crate::doctors::end_dead_cure(g, &mut h.cure, busy) {
            h.secs = 0.0;
            return Some(line);
        }
        // Moira held still with the player free: a save made after build 1224i let the player
        // go without the rest of her script. Her script holds and frees the two together.
        // Only in a save's first seconds: later, something else may hold her.
        h.age += dt;
        if h.age < 5.0 && !now.held && g.extra.get(&MOIRA).is_some_and(|e| e.restrained) && moiras_var(g, "beginmedicalservices") == Some(0.0) {
            return finish_moiras_heal(g).map(|t| format!("not held, but Moira was left standing still by her heal; {t}"));
        }
        let what = h.step(&now, from_save, busy, dt);
        // A save's heal plays its fade again a little before it is finished (in play her
        // script has just played it).
        if from_save && what == Hold::Wait && now.held && !h.faded && h.secs > 7.0 && now.by.as_deref().is_some_and(|b| b.contains(MOIRAS_SCRIPT)) {
            h.faded = true;
            const FADE: FormId = FormId(0x0002_69C4);
            if g.data.image_modifiers.get(&FADE).is_some_and(|d| d.animatable) {
                g.apply_image_modifier(FADE);
            }
        }
        let by = now.by;
        if what == Hold::Wait {
            return None;
        }
        // What the script that holds them is waiting for, for the cure.
        let state = (what != Hold::UndoAgain).then(|| {
            let r = g.player.controls_disabled_by.as_ref().and_then(|c| c.reference);
            let inst = r.and_then(|r| g.instances.get(&fnv_game::game::InstKey::Ref { reference: r }));
            let vars = inst.map_or("no variables of its own".to_string(), |x| {
                x.vars.iter().map(|(k, v)| format!("{}={v:?}", g.var_name(x.script, *k).unwrap_or_else(|| format!("#{k}")))).collect::<Vec<_>>().join(", ")
            });
            let ran = inst.and_then(|x| x.run_last).map_or("never ran a frame block".to_string(), |t| format!("last ran {:.1} s ago", g.time - t));
            format!("held {:.0} s by {}; its script {ran}; {vars}; {} story events meanwhile", h.secs, by.as_deref().unwrap_or("a script the save does not name"), g.softlock_seen.story.saturating_sub(h.story))
        });
        if what == Hold::Tell {
            return state.map(|s| format!("left as they are, it began in play (save and load that save to be let go); {s}"));
        }
        let healed = by.as_deref().is_some_and(|b| b.contains(MOIRAS_SCRIPT)).then(|| if what == Hold::UndoAgain { None } else { finish_moiras_heal(g) }).flatten();
        let state = state.map(|s| format!("given back; {s}{}", healed.map_or(String::new(), |h| format!("; {h}"))));
        g.player.controls_disabled = [false; 7];
        g.story_locked = [false; 7];
        g.player.controls_disabled_by = None;
        h.secs = 0.0;
        state
    }

    /// Whether the game wants actor `r`'s weapon out (None: the game is not running).
    pub fn wants_weapon_out(&self, r: u32) -> Option<bool> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(g.wants_weapon_out(fnv_sim::FormId(r)))
    }

    /// The person whose own script holds the player still (a doctor at their cure, Moira at
    /// hers); None when a quest or nobody does.
    pub fn controls_holder(&self) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let by = g.player.controls_disabled_by.as_ref().filter(|c| g.player.controls_disabled[0] && c.quest.is_none())?;
        by.reference.map(|r| r.0)
    }

    /// Who turned the player's controls off, as text: the script unit, the quest whose stage
    /// or script ran it, and the reference it ran on (`ControlsCaller`). This is the half of
    /// the soft-lock diagnosis that was missing: a save keeps the disabled state, so loading
    /// it again showed the controls off and nothing about which script left them that way
    /// (2026-12-24).
    pub fn controls_caller(&self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.player.controls_disabled_by.as_ref()?;
        Some(format!(
            "{}{}{}",
            c.unit,
            c.quest.map_or(String::new(), |q| format!(" in quest {:08X}", q.0)),
            c.reference.map_or(String::new(), |r| format!(" on {:08X}", r.0))
        ))
    }

    /// Gives every control group back, as `EnablePlayerControls 1 1 1 1 1 1` does, and says
    /// which were off. For a save stuck with them disabled: the script that gives them back
    /// never ran, and the save keeps that state [owner 2026-12-24, Craterside Supply after
    /// Moira's heal].
    pub fn give_controls_back(&mut self) -> Option<[bool; 7]> {
        let GameLayer::Running(g, ..) = self else { return None };
        let was = g.player.controls_disabled;
        if !was.iter().any(|&d| d) {
            return None;
        }
        g.player.controls_disabled = [false; 7];
        g.story_locked = [false; 7];
        g.player.controls_disabled_by = None;
        Some(was)
    }

    /// The player now holds reference `r` (a loose object grabbed) or nothing: the
    /// released one's OnRelease and the grabbed one's OnGrab blocks run (the opening's
    /// brahmin skull moves the CGTutorial quest on with them). Returns which ran.
    pub fn set_player_grab(&mut self, r: Option<u32>) -> (bool, bool) {
        let GameLayer::Running(g, ..) = self else { return (false, false) };
        g.set_player_grab(r.map(FormId))
    }

    /// Where NVForever has reference `r` now: its position and angles.
    pub fn ref_pose(&self, r: u32) -> Option<([f32; 3], [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId(r)).map(|s| (s.pos, s.rot))
    }

    /// Actor `r` stands at `pos` facing `heading` (moved by New Vitas's fight, out of the
    /// AI): the game has it there too, for its scripts' GetDistance and its saves.
    pub fn set_actor_where(&mut self, r: u32, pos: [f32; 3], heading: f32) {
        let GameLayer::Running(g, ..) = self else { return };
        let id = FormId(r);
        let cell = g.world.peek(id).and_then(|s| s.cell);
        let _ = g.set_actor_place(id, cell, pos, heading);
    }

    /// Reference `r` came to rest at `pos`, turned by `rot` (a loose object moved by the
    /// player): NVForever keeps it there, in its saves too.
    pub fn set_ref_pose(&mut self, r: u32, pos: [f32; 3], rot: [f32; 3]) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        match g.world.get(FormId(r)) {
            Ok(s) => {
                s.pos = pos;
                s.rot = rot;
                true
            }
            Err(_) => false,
        }
    }

    /// The Sleep / Wait menu opens or closes in NVForever's game: while it is open the
    /// scripts run their `MenuMode 1012` blocks (a bed's script sees the player sleeping
    /// there and casts Well Rested when the game goes on, wait-menu.md §8).
    pub fn wait_menu(&mut self, open: bool) {
        let GameLayer::Running(g, ..) = self else { return };
        let code = fnv_game::game::menus::SLEEP_WAIT;
        if open {
            g.open_menu(code);
        } else if g.menu == Some(code) {
            g.close_menu();
        }
    }

    /// Accepted hours start passing (`sleep`: in a bed) or stop: IsPCSleeping and
    /// IsTimePassing answer from it.
    pub fn rest_begin(&mut self, sleep: bool, hours: u32) {
        if let GameLayer::Running(g, ..) = self {
            // NVForever's own start of a rest: Times Slept, the extenders' sleep/wait
            // handlers, then the rest itself.
            g.begin_rest(sleep, hours);
        }
    }

    pub fn rest_end(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.rest.end();
        }
    }

    /// What scripts asked of the Sleep / Wait menu (ShowSleepWaitMenu, SetPCSleepHours,
    /// WakeUpPC), taken.
    pub fn take_rest_requests(&mut self) -> Vec<fnv_game::rest::RestRequest> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.rest.take_requests()
    }

    /// The game's calendar: year, month (from 0), day, hour, days passed.
    pub fn calendar(&self) -> Option<[f32; 5]> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.world.calendar().ok()?;
        Some([c.year, c.month, c.day, c.hour, c.days_passed])
    }

    /// One hour of a wait or a sleep passes (wait-menu.md §7, as NVForever's engine): the
    /// calendar moves on an hour (GameHour, GameDaysPassed, the date) and every actor the
    /// periodic choice covers picks its package for the new hour. Returns the calendar.
    pub fn pass_hour(&mut self) -> Option<[f32; 5]> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.world.advance_hours(1.0).ok()?;
        // What the hour does to the player (NVForever's `pass_hours`): effects run on by
        // its seconds, Hardcore's needs rise, and a sleep outside Hardcore restores Health
        // and heals crippled limbs. Only the clock moved before: an hour slept in a bed
        // healed nothing (device log 2026-12-09, health 76 before and after).
        let sleeping = g.rest.sleeping();
        let min = g.tweaks.sleep_heal_min_hours;
        let heal = min == 0 || g.rest.sleep_hours() >= min;
        let passed = g.pass_hours_healing(1.0, sleeping, heal);
        if passed.health_restored > 0.0 || !passed.limbs_healed.is_empty() {
            crate::info!("Sleep: {:.0} Health restored, {} crippled limb(s) healed", passed.health_restored, passed.limbs_healed.len());
        }
        g.choose_packages_now();
        Some([c.year, c.month, c.day, c.hour, c.days_passed])
    }

    /// The first of `actors` hostile to the player (the menu's "enemies are nearby"
    /// refusal, `fnv_game::rest::hostile_to_player`): its name.
    pub fn hostile_among(&mut self, actors: &[u32]) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let a = actors.iter().copied().map(FormId).find(|&a| fnv_game::rest::hostile_to_player(g, a))?;
        Some(g.data.name(a))
    }

    /// Who owns bed `bed`, when it is not the player's to sleep in.
    pub fn bed_owner(&mut self, bed: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let o = fnv_game::rest::bed_owned_by_another(g, FormId(bed))?;
        Some(g.data.name(o))
    }

    /// Whether reference `r` is in the world as NVForever has it: `Some(false)` taken,
    /// deleted or disabled, `None` when NVForever does not know it yet (its cell not
    /// loaded there: the caller's cooked default stands; entering the school the game had
    /// not read its cell yet and 66 objects went missing for a second, 2026-11-29).
    pub fn ref_shown(&self, r: u32) -> Option<bool> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        if g.world.peek(id).is_some_and(|s| s.deleted()) {
            return Some(false);
        }
        g.world.is_enabled(id).ok()
    }

    /// Whether NVForever has placed reference `r` in the world (not disabled).
    pub fn ref_enabled(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return true };
        g.present(FormId(r))
    }

    /// Whether the game has reference `r` on: None for a reference it does not know (set
    /// dressing left out of `game.snap` by an older cook), for the caller to fall back on
    /// how the reference is placed.
    pub fn ref_enabled_known(&self, r: u32) -> Option<bool> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        let enabled = g.world.is_enabled(id).ok()?;
        Some(enabled && g.world.peek(id).is_none_or(|s| !s.deleted()))
    }

    /// The player's hand on terminal `r`: its script's OnActivate first, as the original's.
    /// Whether the terminal's own screen comes up (its script may keep it: RobCo's mainframe
    /// asks for the processor widget, and its screen opened past that, device log 2026-12-29).
    pub fn term_touched(&mut self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return true };
        let t = FormId(r);
        if !g.ref_script(t).and_then(|s| g.data.script(s)).is_some_and(|u| u.has_block(fnv_game::game::event::ON_ACTIVATE)) {
            return true;
        }
        let first = g.events.len();
        match g.activate(FormId::PLAYER_REF, t, fnv_game::game::ActMode::Hand) {
            Ok(v) if v["result"] == "script" => g.events.iter().skip(first).any(|e| matches!(&e.kind, fnv_game::trace::EventKind::Activated { reference, by: FormId::PLAYER_REF, outcome: Some(_) } if *reference == t)),
            Ok(v) => v["result"] != "destroyed" && v["result"] != "prevented",
            Err(e) => {
                crate::warn!("Terminal {r:08X}: its script failed ({e}); it opens");
                true
            }
        }
    }

    pub fn term_open(&mut self, r: u32, name: &str) -> Result<TermSession, String> {
        let GameLayer::Running(g, ..) = self else { return Err("the game layer is not running".into()) };
        let reference = FormId(r);
        let base = g.world.get(reference).map(|s| s.base).map_err(|e| e.to_string())?;
        let sci = terminal::science(g);
        match terminal::opening(g, reference, base, sci) {
            Some(Opening::Menu) => Ok(TermSession { reference: r, name: name.to_string(), stack: vec![base], result: String::new(), note: None, note_from: 0, sel: 0, hack: None }),
            Some(Opening::Hack { difficulty, words }) => {
                let dict = dictionary().ok_or_else(|| "Locked: no word list (ui/falloutdict.txt)".to_string())?;
                let mut rng = Xor((crate::now_us() as u64 ^ 0x9E37_79B9_7F4A_7C15) | 1);
                let mut puzzle = fnv_game::hacking::Puzzle::new(dict, difficulty, words, &mut rng).ok_or_else(|| format!("Locked ({}): no words to make the puzzle", difficulty.name()))?;
                puzzle.rules = fnv_game::hacking::HackRules::from_tweaks(&g.tweaks);
                let cursor = puzzle.words.first().map_or(0, |w| w.start);
                crate::info!("Terminal: hacking {} ({} words of {} letters)", difficulty.name(), puzzle.words.len(), puzzle.password().len());
                Ok(TermSession { reference: r, name: name.to_string(), stack: vec![base], result: String::new(), note: None, note_from: 0, sel: 0, hack: Some(HackSession { puzzle, cursor, granted_for: None, rng }) })
            }
            Some(Opening::Refused(why)) => Err(format!("Locked: {why:?}")),
            Some(Opening::LockedOut) => Err("Locked out".to_string()),
            None => Err("not a terminal".to_string()),
        }
    }

    /// The hacking game's pick at the cursor ([`fnv_game::hacking::Puzzle::choose`]); a
    /// win or a lock-out goes to the game ([`terminal::hacked`]: the XP, or locked for
    /// good).
    pub fn term_hack_pick(&mut self, s: &mut TermSession) -> HackPick {
        let GameLayer::Running(g, ..) = self else { return HackPick::Other };
        let Some(h) = s.hack.as_mut() else { return HackPick::Other };
        let picked = h.puzzle.text(h.puzzle.target(h.cursor));
        let out = h.puzzle.choose(h.cursor, &mut h.rng);
        crate::info!("Terminal: hacking picked \"{picked}\": {out:?}");
        match out {
            fnv_game::hacking::Outcome::Granted => {
                h.granted_for = Some(0.0);
                HackPick::Granted(terminal::hacked(g, FormId(s.reference), true))
            }
            fnv_game::hacking::Outcome::LockedOut => {
                terminal::hacked(g, FormId(s.reference), false);
                HackPick::LockedOut
            }
            _ => HackPick::Other,
        }
    }

    /// The screen of the session's menu on top.
    pub fn term_view(&mut self, s: &TermSession) -> TermView {
        let GameLayer::Running(g, ..) = self else { return TermView { server: String::new(), text: String::new(), items: Vec::new() } };
        let Some(&base) = s.stack.last() else { return TermView { server: String::new(), text: String::new(), items: Vec::new() } };
        let def = g.data.terminals.get(&base);
        let server = terminal::server_text(def.map_or(0, |d| d.server));
        let text = def.map(|d| g.expand_codes(&d.welcome)).unwrap_or_default();
        let shown = terminal::items(g, FormId(s.reference), base);
        let items = shown.into_iter().filter_map(|i| terminal::item(g, base, i).map(|it| (i, g.expand_codes(&it.text)))).collect();
        TermView { server, text, items }
    }

    /// The player chooses item `i` of the menu on top: its result text, its note, its sub
    /// menu; ForceTerminalBack goes back a level. Returns false when the terminal closed.
    pub fn term_choose(&mut self, s: &mut TermSession, i: usize) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let Some(&base) = s.stack.last() else { return false };
        let Some(c) = terminal::choose(g, FormId(s.reference), base, i) else { return true };
        s.result = g.expand_codes(&c.result);
        if let Some(n) = c.note {
            let d = g.data.notes.get(&n);
            s.note = Some((d.and_then(|d| d.name.clone()).unwrap_or_default(), d.and_then(|d| d.text.clone()).map(|t| g.expand_codes(&t)).unwrap_or_default()));
        }
        if let Some(sub) = c.submenu {
            s.stack.push(sub);
            s.sel = 0;
        }
        if c.back {
            s.stack.pop();
            s.sel = 0;
        }
        !s.stack.is_empty()
    }
}

/// GetSitting while getting on furniture (NVForever `fnv_actor::furniture::state`).
pub const GETTING_ON: u8 = 2;
/// GetSitting while getting off furniture.
pub const GETTING_OFF: u8 = 4;

/// A V.A.T.S. kill camera's shot ([`GameLayer::kill_camera`]).
#[derive(Clone, Debug)]
pub struct KillShot {
    /// The camera path and the shot, by editor name (for the log).
    pub path: String,
    pub shot: String,
    /// The shot's model (`VATSCameras\....NIF`), its camera's path in `combat/vats_cameras.txt`.
    pub model: String,
    /// The camera is held by the target (else by the attacker).
    pub on_target: bool,
    /// It looks at the attacker (else at the target).
    pub looks_at_attacker: bool,
    /// The world's time multiplier while it plays, and how long it plays (real seconds).
    pub time: f32,
    pub seconds: f32,
    /// The focus's share of the way from the looked-at actor toward the other (0-1).
    pub focus: f32,
    pub imod: Option<u32>,
}

/// The player's death camera's numbers ([`GameLayer::death_shot`]).
#[derive(Clone, Copy, Debug)]
pub struct DeathShot {
    /// The world's time multiplier while the shot plays.
    pub time: f32,
    /// How long the shot plays, real seconds.
    pub seconds: f32,
    /// Its image space modifier.
    pub imod: Option<u32>,
    /// Real seconds from the death to the reload of the last save.
    pub reload: f32,
}

impl Default for DeathShot {
    fn default() -> Self {
        DeathShot { time: 0.5, seconds: 2.5, imod: None, reload: 5.0 }
    }
}
