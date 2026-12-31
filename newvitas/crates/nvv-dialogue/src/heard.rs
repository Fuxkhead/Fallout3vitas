//! Which voices a Fallout 3-only cook wants (`--only <its plugins>`, `nvv-voices` and
//! `nvv-lips`): every voice of those plugins' own lines, and of New Vegas's lines those in
//! the voice of somebody of Fallout 3's.
//!
//! Tale of Two Wastelands keeps under New Vegas's numbers what the two games share, and the
//! game looks for a line's voice in the folder of the plugin its number is of: what
//! Protectrons, Mister Handies, Talon Company, eyebots, water beggars and doctors say there
//! is in `sound\\voice\\falloutnv.esm\\robotprotectrondc` and the like. Those were left out
//! with New Vegas's own, and they spoke without a sound (device logs, 2026-12-27; a cook of
//! that folder found 1,407 of them, 35 MiB).

use fnv_voice::index::VoiceIndex;
use std::collections::HashSet;

pub struct Heard {
    /// The plugins whose lines are all wanted (lower case); None: every plugin's.
    only: Option<Vec<String>>,
    /// The voice types wanted of the other plugins' lines.
    theirs: HashSet<u32>,
}

impl Heard {
    pub fn new(index: &VoiceIndex, only: Option<Vec<String>>) -> Heard {
        let mut theirs = HashSet::new();
        if let Some(o) = &only {
            let own = |form: u32| index.plugins.get((form >> 24) as usize).is_some_and(|p| o.contains(&p.to_ascii_lowercase()));
            // (TTW's names for Fallout 3's voices end in DC, whatever their numbers.)
            // And the player, who grunts when hit in either game.
            let named = |name: &str| {
                let n = name.to_ascii_lowercase();
                n.ends_with("dc") || n == "playervoicemale" || n == "playervoicefemale"
            };
            theirs.extend(index.voice_types.iter().filter(|(id, name)| own(**id) || named(name)).map(|(id, _)| *id));
            theirs.extend(index.speakers.iter().filter(|(base, _)| own(**base)).map(|(_, v)| *v));
            // (New Vegas's two commonest voices, which five of Fallout 3's people have too:
            // thousands of lines about New Vegas for a few cries in a fight.)
            theirs.retain(|v| !index.voice_types.get(v).is_some_and(|n| matches!(n.to_ascii_lowercase().as_str(), "maleadult01default" | "femaleadult01default")));
        }
        Heard { only, theirs }
    }

    /// Whether a line of `plugin` (lower case) in voice type `voice` is wanted.
    pub fn wants(&self, plugin: &str, voice: u32) -> bool {
        self.only.as_ref().is_none_or(|o| o.iter().any(|p| p == plugin) || self.theirs.contains(&voice))
    }
}
