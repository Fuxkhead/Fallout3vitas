//! Loose objects: the placed references the player can take (items lying in the world) or
//! hold (a reference whose collision is one dynamic body: clutter, the brahmin skull in Doc
//! Mitchell's house). The cell cook (`nvv-cook`) leaves them out of its baked batches and
//! the actor cook (`nvv-actors --loose`) writes them to `actors/loose.txt` with their own
//! models, so they can be taken, moved and thrown.
//!
//! What can be held follows NVForever (docs/spec-notes/grab.md §3): a reference whose
//! collision became one dynamic body, not on the non-collidable layer; not a reference with
//! several dynamic bodies, nor static or keyframed collision. Items are the base types the
//! player picks up with Activate [NVForever `fnv_sim` activation: `Outcome::PickedUp`].
//!
//! `actors/loose.txt`, a line a reference:
//! `<REF> <BASE> <W|I><space> <x> <y> <z> <rx> <ry> <rz> <scale> <model|-> <mass> <cx> <cy>
//! <cz> <hx> <hy> <hz> <flags> <name>`: the placement, the cooked model (`actors/models`),
//! the dynamic body's mass (kg, 0 without one), the model's box (centre and half sizes,
//! model units), flags `t` (taken with Activate), `h` (held: one dynamic body), `d`
//! (hidden at the start: initially disabled, or its enable parent's state says so), `f`
//! (fixed: an object whose being shown is the game's to decide, [`toggled`], drawn here so
//! scripts' Enable and Disable show and hide it; never taken, held or pushed), `-` for
//! none, and the name (spaces as `_`).
//!
//! `actors/items.txt`, a line for every item there is, whether or not one lies anywhere:
//! what it looks like once it is dropped ([`ItemBody`]).

/// The base types picked up into the inventory by Activate.
pub const ITEM_SIGS: [[u8; 4]; 12] = [*b"ALCH", *b"AMMO", *b"ARMO", *b"BOOK", *b"CCRD", *b"CHIP", *b"CMNY", *b"IMOD", *b"KEYM", *b"MISC", *b"NOTE", *b"WEAP"];

/// Base types never loose though their model has a dynamic body: they are used in place
/// (searched, opened, sat on, read) or are actors, light or plants.
pub const NEVER_LOOSE: [[u8; 4]; 9] = [*b"CONT", *b"DOOR", *b"FURN", *b"TERM", *b"NPC_", *b"CREA", *b"LIGH", *b"TREE", *b"GRAS"];

/// Whether a placed reference's being shown is the game's to decide, so it is drawn on
/// its own rather than baked into its cell: initially disabled, or enabled with a parent
/// (XESP) [documented: GECK wiki "Enable Parent": the reference follows its parent's state,
/// or the opposite of it]. Not the base types used in place or drawn otherwise
/// ([`NEVER_LOOSE`]), which stay as they were (baked, or left out when disabled).
pub fn toggled(sig: [u8; 4], initially_disabled: bool, has_enable_parent: bool) -> bool {
    !NEVER_LOOSE.contains(&sig) && (initially_disabled || has_enable_parent)
}

/// The non-collidable layer: a body on it is passed through, never held.
pub const LAYER_NONCOLLIDABLE: i64 = 15;

/// The references scripts disable or enable (`actors/script_toggled.txt`, `nvv-actors
/// --objects`): `r <ref>` named by a script (`Ref.Disable`), `b <base>` for every reference
/// of a base whose own script does it. Drawn on their own like the references that follow
/// an enable parent ([`toggled`]), so the game can take them away.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptToggled {
    pub refs: std::collections::HashSet<u32>,
    pub bases: std::collections::HashSet<u32>,
}

impl ScriptToggled {
    pub fn write(&self) -> String {
        let mut r: Vec<_> = self.refs.iter().collect();
        r.sort();
        let mut b: Vec<_> = self.bases.iter().collect();
        b.sort();
        r.iter().map(|x| format!("r {x:08X}\n")).chain(b.iter().map(|x| format!("b {x:08X}\n"))).collect()
    }

    pub fn read(text: &str) -> ScriptToggled {
        let mut s = ScriptToggled::default();
        for l in text.lines() {
            let Some((k, v)) = l.split_once(' ') else { continue };
            let Ok(id) = u32::from_str_radix(v.trim(), 16) else { continue };
            match k {
                "r" => {
                    s.refs.insert(id);
                }
                "b" => {
                    s.bases.insert(id);
                }
                _ => {}
            }
        }
        s
    }

    /// Reads `actors/script_toggled.txt` under the cooked folder (empty without it).
    pub fn load(dir: &std::path::Path) -> ScriptToggled {
        std::fs::read_to_string(dir.join(crate::actors::ACTOR_DIR).join("script_toggled.txt")).map(|t| ScriptToggled::read(&t)).unwrap_or_default()
    }

    pub fn has(&self, reference: u32, base: u32) -> bool {
        self.refs.contains(&reference) || self.bases.contains(&base)
    }
}

/// How a placed reference's model's collision counts for this: its dynamic bodies (not on
/// the non-collidable layer) and its other bodies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bodies {
    pub dynamic: usize,
    pub other: usize,
}

/// What a placed reference is here: `None` when it stays baked in its cell, else whether it
/// is taken with Activate and whether it can be held. `posed`: it lies in a stored ragdoll
/// pose (`XRGD`), which only the bake draws; but an item is an item however it was laid
/// down: baked, it was scenery that could never be taken (a bobblehead, whose head is a
/// body of its own on its spring; the user could not take Lucas Simms's, 2026-12-24). One of
/// more bodies than that is a skeleton, and stays.
pub fn kind(sig: [u8; 4], bodies: Bodies, posed: bool) -> Option<(bool, bool)> {
    if NEVER_LOOSE.contains(&sig) || (posed && !(ITEM_SIGS.contains(&sig) && bodies.dynamic + bodies.other <= POSED_ITEM_BODIES)) {
        return None;
    }
    let holdable = bodies.dynamic == 1 && bodies.other == 0;
    if ITEM_SIGS.contains(&sig) {
        return Some((true, holdable));
    }
    holdable.then_some((false, true))
}

/// The most bodies an item in a stored pose has and is still taken: a teddy bear has six, an
/// outfit two to four. (With three, the 98 teddy bears lying in Fallout 3 were left to the
/// bake, which has no picture of what bends: they were nowhere, 2026-12-28.)
pub const POSED_ITEM_BODIES: usize = 8;

/// One line of `actors/loose.txt`.
#[derive(Clone, Debug, PartialEq)]
pub struct Loose {
    pub form_id: u32,
    pub base: u32,
    /// `W<world>` or `I<cell>` as written.
    pub place: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    pub model: Option<String>,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
    pub item: bool,
    pub holdable: bool,
    pub disabled: bool,
    /// Shown and hidden by the game, never moved ([`toggled`]).
    pub fixed: bool,
    pub name: String,
}

impl Loose {
    pub fn line(&self) -> String {
        let flags: String = [(self.item, 't'), (self.holdable, 'h'), (self.disabled, 'd'), (self.fixed, 'f')].iter().filter(|f| f.0).map(|f| f.1).collect();
        let f = |v: f32| if v.is_finite() { v } else { 0.0 };
        format!(
            "{:08X} {:08X} {} {:.2} {:.2} {:.2} {:.5} {:.5} {:.5} {:.4} {} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {} {}",
            self.form_id,
            self.base,
            self.place,
            f(self.pos[0]),
            f(self.pos[1]),
            f(self.pos[2]),
            f(self.rot[0]),
            f(self.rot[1]),
            f(self.rot[2]),
            f(self.scale),
            self.model.as_deref().unwrap_or("-"),
            f(self.mass),
            f(self.centre[0]),
            f(self.centre[1]),
            f(self.centre[2]),
            f(self.half[0]),
            f(self.half[1]),
            f(self.half[2]),
            if flags.is_empty() { "-".to_string() } else { flags },
            self.name.replace(' ', "_"),
        )
    }

    pub fn parse(l: &str) -> Option<Loose> {
        let f: Vec<&str> = l.splitn(20, ' ').collect();
        if f.len() < 20 {
            return None;
        }
        let n = |k: usize| f[k].parse::<f32>().ok().filter(|v| v.is_finite());
        let hex = |k: usize| u32::from_str_radix(f[k], 16).ok();
        Some(Loose {
            form_id: hex(0)?,
            base: hex(1)?,
            place: f[2].to_string(),
            pos: [n(3)?, n(4)?, n(5)?],
            rot: [n(6)?, n(7)?, n(8)?],
            scale: n(9)?,
            model: (f[10] != "-").then(|| f[10].to_string()),
            mass: n(11)?,
            centre: [n(12)?, n(13)?, n(14)?],
            half: [n(15)?, n(16)?, n(17)?],
            item: f[18].contains('t'),
            holdable: f[18].contains('h'),
            disabled: f[18].contains('d'),
            fixed: f[18].contains('f'),
            name: f[19].replace('_', " "),
        })
    }
}

/// How an item lies in the world, for one put there while the game runs (dropped by the
/// player or an actor, placed by a script): `<BASE> <model> <mass> <cx> <cy> <cz> <hx> <hy>
/// <hz> <up> <down>`, the model and its box as in `loose.txt`, and the SOUNs of its being
/// taken up and put down (YNAM and ZNAM, 0 for none).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ItemBody {
    pub base: u32,
    /// The model's file name in `actors/models`, its sixteen hexadecimal digits (kept as a
    /// number: some thousands of them stay in memory).
    pub model: u64,
    pub mass: f32,
    pub centre: [f32; 3],
    pub half: [f32; 3],
    pub up: u32,
    pub down: u32,
}

impl ItemBody {
    pub fn model_file(&self) -> String {
        format!("{:016x}.nvm", self.model)
    }

    /// The number of a cooked model's file name; None for one named otherwise.
    pub fn model_of(file: &str) -> Option<u64> {
        let digits = file.strip_suffix(".nvm").filter(|d| d.len() == 16)?;
        u64::from_str_radix(digits, 16).ok()
    }

    pub fn line(&self) -> String {
        let f = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (c, h) = (self.centre, self.half);
        format!("{:08X} {:016x} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} {:08X} {:08X}", self.base, self.model, f(self.mass), f(c[0]), f(c[1]), f(c[2]), f(h[0]), f(h[1]), f(h[2]), self.up, self.down)
    }

    pub fn parse(l: &str) -> Option<ItemBody> {
        let f: Vec<&str> = l.split_ascii_whitespace().collect();
        if f.len() != 11 {
            return None;
        }
        let n = |k: usize| f[k].parse::<f32>().ok().filter(|v| v.is_finite());
        let hex = |k: usize| u32::from_str_radix(f[k], 16).ok();
        Some(ItemBody { base: hex(0)?, model: u64::from_str_radix(f[1], 16).ok()?, mass: n(2)?, centre: [n(3)?, n(4)?, n(5)?], half: [n(6)?, n(7)?, n(8)?], up: hex(9)?, down: hex(10)? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_items_line_reads_back() {
        let b = ItemBody { base: 0x0A00_4334, model: ItemBody::model_of("00ab12cd34ef5678.nvm").unwrap(), mass: 2.5, centre: [1.0, -2.0, 0.5], half: [24.0, 2.0, 6.25], up: 0x0A01_0203, down: 0 };
        assert_eq!(ItemBody::parse(&b.line()), Some(b));
        assert_eq!(b.model_file(), "00ab12cd34ef5678.nvm");
        assert_eq!((ItemBody::model_of("ab.nvm"), ItemBody::parse("0A004334 - 1")), (None, None));
    }

    #[test]
    fn items_are_taken_and_held_with_one_dynamic_body() {
        let one = Bodies { dynamic: 1, other: 0 };
        assert_eq!(kind(*b"MISC", one, false), Some((true, true)));
        assert_eq!(kind(*b"WEAP", Bodies::default(), false), Some((true, false)));
        assert_eq!(kind(*b"ACTI", one, false), Some((false, true)), "the brahmin skull");
        assert_eq!(kind(*b"STAT", Bodies { dynamic: 0, other: 1 }, false), None);
        assert_eq!(kind(*b"MISC", Bodies { dynamic: 2, other: 0 }, false), Some((true, false)));
        assert_eq!(kind(*b"MISC", Bodies { dynamic: 18, other: 0 }, true), None, "posed skeletons stay baked");
        assert_eq!(kind(*b"STAT", one, true), None);
        assert_eq!(kind(*b"MISC", Bodies { dynamic: 2, other: 0 }, true), Some((true, false)), "a bobblehead");
        assert_eq!(kind(*b"MISC", Bodies { dynamic: 6, other: 0 }, true), Some((true, false)), "a teddy bear");
        assert_eq!(kind(*b"WEAP", one, true), Some((true, true)));
        assert_eq!(kind(*b"CONT", one, false), None);
    }

    #[test]
    fn a_line_reads_back() {
        let l = Loose {
            form_id: 0x00104C10,
            base: 0x00104C0F,
            place: "I00103DF9".into(),
            pos: [1.5, -2.0, 3.25],
            rot: [0.0, 0.1, -3.0],
            scale: 1.0,
            model: Some("ab12.nvm".into()),
            mass: 5.0,
            centre: [0.0, 1.0, 2.0],
            half: [4.0, 5.0, 6.0],
            item: false,
            holdable: true,
            disabled: false,
            fixed: false,
            name: "Brahmin Skull".into(),
        };
        assert_eq!(Loose::parse(&l.line()), Some(l.clone()));
        let f = Loose { item: false, holdable: false, disabled: true, fixed: true, mass: 0.0, ..l };
        assert_eq!(Loose::parse(&f.line()), Some(f));
    }

    #[test]
    fn toggled_references() {
        assert!(toggled(*b"STAT", true, false));
        assert!(toggled(*b"SCOL", false, true));
        assert!(!toggled(*b"STAT", false, false));
        assert!(!toggled(*b"DOOR", false, true), "doors stay as they are");
    }
}
