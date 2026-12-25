//! A doctor's cure cut short.
//!
//! Every doctor runs one script (`DoctorTemplateSCRIPT`, TaleOfTwoWastelands.esm over
//! Fallout3.esm, SCPT 0001FF00). The line that takes the caps sets the doctor's Variable01 to
//! 1 (wounds) or 2 (addiction); from then on the script takes the player's controls, waits 8
//! or 10 s, fades to black, sets the quest Doctors to stage 10 or 20 (the cure itself) and
//! only then gives the controls back. The doctor's next greeting ("that wasn't so bad") sets
//! Variable01 to 0. In the original the held player can talk to nobody; here X still did, and
//! a greeting heard before the end left the script nothing to go on with: held for good, paid
//! and not cured (Doc Church, device log 2026-12-25; the same on the owner's save run on the
//! PC: left alone it ends after 9.97 s, talked to at 5 s never).
//!
//! `World::held_still` keeps the player from cutting it short; this ends one that was.

use fnv_game::game::{InstKey, RunCtx};
use fnv_script::vm::Value;
use fnv_sim::FormId;

const SCRIPT: &str = "SCPT 0x0001FF00";
const VARIABLE01: u16 = 62;
/// A cure under way whose doctor's script has not run for so long (the player elsewhere),
/// seconds of the game's own time.
const LEFT: f64 = 5.0;

/// Ends the cure of the doctor who holds the player, when their script no longer can: its
/// Variable01 is neither cure, or it has stopped running. `cure` keeps which was paid for
/// while it runs (0: not seen); `busy`: a conversation, a menu or a loading screen is up.
/// Returns a line for the log; the controls are given back here.
pub fn end_dead_cure(g: &mut fnv_game::Game<'static>, cure: &mut u8, busy: bool) -> Option<String> {
    let player = FormId::PLAYER_REF;
    let by = g.player.controls_disabled_by.as_ref().filter(|c| g.player.controls_disabled[0] && c.unit.contains(SCRIPT));
    let Some(doctor) = by.and_then(|c| c.reference) else {
        *cure = 0;
        return None;
    };
    let now = g.actor_value_now(doctor, VARIABLE01);
    let running = now == 1.0 || now == 2.0;
    if running {
        *cure = now as u8;
    }
    let inst = InstKey::Ref { reference: doctor };
    let idle = g.instances.get(&inst).and_then(|i| i.run_last).map_or(0.0, |t| g.time - t);
    if busy || (running && idle < LEFT) {
        return None;
    }
    // From a save that no longer says which: the addiction if there is one.
    let addicted = *cure == 2 || (*cure == 0 && !g.addictions(player).is_empty());
    let stage = if addicted { 20 } else { 10 };
    let ctx = RunCtx { self_ref: Some(doctor), ..Default::default() };
    let done = g.run_source(&format!("SetStage Doctors {stage}"), ctx).map_or_else(|e| format!("NOT given: {e}"), |_| "given".to_string());
    if running {
        let _ = g.run_source("SetActorValue Variable01 0", ctx);
    }
    // The script's own blocker, for the next cure.
    if let Some(script) = g.ref_script(doctor) {
        if let Some(i) = g.data.script(script).and_then(|u| u.var_index("doonce")) {
            g.store(inst, Some(script), i, Value::Num(0.0), SCRIPT, false);
        }
    }
    g.player.controls_disabled = [false; 7];
    g.story_locked = [false; 7];
    g.player.controls_disabled_by = None;
    *cure = 0;
    Some(format!(
        "given back: the cure by {} ({doctor}) was cut short ({}); {} {done} (Doctors stage {stage})",
        g.data.name(doctor),
        if running { format!("the doctor's script last ran {idle:.0} s ago") } else { format!("Variable01 {now}") },
        if addicted { "addictions" } else { "wounds" },
    ))
}

/// Lets Tale of Two Wastelands' cures cure. Every one of them (the doctors' stage 20, the
/// laboratory in the player's house, the Auto-Docs) calls `TTWFunctionAddictionRemoval`, which
/// goes through its list of withdrawals with `player.Dispel`; NVForever's Dispel leaves an
/// addiction alone [hypothesis there, `functions/magic.rs`], so a paid cure changed nothing
/// (the owner's save, addicted to Med-X, run on the PC). Fallout 3's own stage 20 calls
/// `RemoveSpell` for the same spells: the function is made to call that, which takes the same
/// one argument. Returns whether it was there and changed.
pub fn mend_cure(data: &mut fnv_game::GameData) -> bool {
    const DISPEL: [u8; 2] = 0x1142u16.to_le_bytes();
    const REMOVE_SPELL: [u8; 2] = 0x101Du16.to_le_bytes();
    let Some(id) = data.by_edid("TTWFunctionAddictionRemoval") else { return false };
    let Some(&k) = data.scripts.get(&id) else { return false };
    let Some(unit) = data.units.get_mut(k) else { return false };
    let bytes = &mut unit.unit.bytes;
    let at: Vec<usize> = bytes.windows(2).enumerate().filter(|(_, w)| *w == DISPEL).map(|(i, _)| i).collect();
    // Only the script as it is known: one call, and no other bytes that look like it.
    let [at] = at[..] else { return false };
    bytes[at..at + 2].copy_from_slice(&REMOVE_SPELL);
    unit.forget_program();
    true
}
