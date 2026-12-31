//! Holotapes and radio conversations: the lines scripts and notes play that are not a
//! conversation with the player.
//!
//! - **Holotapes** (NVForever docs/spec-notes/holotapes.md): a Voice note plays one line of
//!   its topic in its speaker's voice, every response in order, its begin and end result
//!   scripts run on the player (`Game::holotape_script`: Dead Money's Dog command tape is
//!   its quest's only way on); a Sound note plays its sound.
//! - **Radio conversations** (radio.md, `StartRadioConversation`): the station says the
//!   topic's line (RadioHello without one), then the lines it links to, until one links
//!   nowhere; each line's begin and end result scripts run whether or not the player
//!   hears it (`Game::radio_line_begins`, `radio_line_ends`). Heard when the station is
//!   near the player or the Pip-Boy radio is tuned to it.

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;

/// One response of a line: its voice file (cooked), its text, and its seconds.
#[derive(Clone, Debug)]
pub struct Said {
    pub voice: Option<String>,
    pub text: String,
    pub seconds: f32,
}

/// What a note plays.
pub enum TapeKind {
    Voice { speaker: String, lines: Vec<Said> },
    Sound(u32),
}

/// Seconds a response without a voice is shown: by its text [design: about the reading
/// pace of subtitles].
fn text_seconds(text: &str) -> f32 {
    (text.chars().count() as f32 / 14.0).clamp(2.0, 12.0)
}

/// Radio conversations to begin, and those begun: (station, topic) and with the line chosen.
type Asked = (Vec<(u32, Option<u32>)>, Vec<(u32, Option<u32>, Option<u32>)>);
static RADIO: std::sync::Mutex<Asked> = std::sync::Mutex::new((Vec::new(), Vec::new()));

/// Asks for a conversation on `station` to be begun with the game's next tick
/// ([`radio_choose`]); [`radio_answers`] has its first line after.
pub fn radio_ask(station: u32, topic: Option<u32>) {
    RADIO.lock().unwrap_or_else(|p| p.into_inner()).0.push((station, topic));
}

/// Whether `station` was asked for and has not begun yet.
pub fn radio_asked(station: u32) -> bool {
    RADIO.lock().unwrap_or_else(|p| p.into_inner()).0.iter().any(|a| a.0 == station)
}

pub fn radio_answers() -> Vec<(u32, Option<u32>, Option<u32>)> {
    std::mem::take(&mut RADIO.lock().unwrap_or_else(|p| p.into_inner()).1)
}

/// Begins one of the conversations asked for (its begin result script runs); true when there
/// was one.
pub fn radio_choose(g: &mut fnv_game::Game) -> bool {
    let first = {
        let mut a = RADIO.lock().unwrap_or_else(|p| p.into_inner());
        if a.0.is_empty() {
            return false;
        }
        a.0.remove(0)
    };
    let (station, topic) = first;
    // A station the game has switched off says nothing (Vault 101's emergency frequency
    // before Trouble on the Homefront: MS16 stage 0 enables it; its "Message repeats." line
    // sets stage 10, and the quest began as the player left the vault, 2026-12-14).
    let line = g.present(FormId(station)).then(|| g.radio_start(FormId(station), topic.map(FormId))).flatten().map(|(_, info)| {
        g.radio_line_begins(FormId(station), info);
        info.0
    });
    RADIO.lock().unwrap_or_else(|p| p.into_inner()).1.push((station, topic, line));
    true
}

impl GameLayer {
    /// The player's notes' FormIDs, in the order of [`GameLayer::notes`].
    pub fn note_ids(&self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.player.notes.iter().filter(|id| g.data.notes.contains_key(id)).map(|id| id.0).collect()
    }

    /// The responses of `info` said by `speaker` (a reference, or a base for a tape's
    /// speaker): their voice files (the speaker's voice, else the line's fixed speaker's),
    /// texts and lengths.
    fn responses(g: &fnv_game::Game<'static>, voices: &crate::gametalk::Voices, speaker: FormId, info: FormId) -> Vec<Said> {
        let view = g.dialogue_view();
        let Some(def) = view.info(&info) else { return Vec::new() };
        let types = Self::voice_types(g, speaker, def.speaker);
        def.response_order()
            .iter()
            .map(|&r| {
                let text = g.expand_codes(&def.responses[r].text);
                // The voice it has a file in, and that file's length (the length was asked in
                // the first voice only: a line said in the other was timed by its text, 12 s
                // at most, and cut off).
                let said = types.iter().flatten().find_map(|&v| Some((v, voices.file(info, r, v)?)));
                let seconds = said
                    .as_ref()
                    .and_then(|(v, _)| voices.exact_seconds(info, r, *v))
                    .map(|s| s as f32 + 0.3)
                    .unwrap_or_else(|| text_seconds(&text));
                Said { voice: said.map(|(_, f)| f), text, seconds }
            })
            .collect()
    }

    /// The voices a line may be in: its speaker's, else the line's fixed speaker's.
    fn voice_types(g: &fnv_game::Game<'static>, speaker: FormId, fixed: Option<FormId>) -> [Option<FormId>; 2] {
        [
            g.voice_type_of(speaker).or_else(|| g.data.actors.get(&speaker).and_then(|a| a.voice)),
            fixed.and_then(|s| g.data.actors.get(&s).and_then(|a| a.voice)),
        ]
    }

    /// Whether what line `info` of station `station` is said with has been looked up. Finding
    /// a voice's file and its length reads the memory card, 14 to 136 ms a line, and was done
    /// on the main thread for every new line of every station, heard or not: 3,025 slow
    /// frames in the logs kept, 34 ms on average. False the first time: a worker looks.
    pub fn said_ready(&self, station: u32, info: u32, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> bool {
        let GameLayer::Running(g, _, voices) = self else { return true };
        let info = FormId(info);
        let view = g.dialogue_view();
        let Some(def) = view.info(&info) else { return true };
        let types = Self::voice_types(g, FormId(station), def.speaker);
        let mut want = Vec::new();
        for &r in def.response_order().iter() {
            for v in types.into_iter().flatten() {
                match voices.known(info, r, v) {
                    None => {
                        want.push((r, v));
                        break;
                    }
                    // No file in this voice: the next one's turn.
                    Some(false) => {}
                    Some(true) => break,
                }
            }
        }
        if want.is_empty() {
            return true;
        }
        voices.look_later(info, want, spawn);
        false
    }

    /// The responses of line `info` of station `station` (once [`Self::said_ready`]).
    pub fn said(&self, station: u32, info: u32) -> Vec<Said> {
        let GameLayer::Running(g, _, voices) = self else { return Vec::new() };
        Self::responses(g, voices, FormId(station), FormId(info))
    }

    /// What note `note` plays, starting it (its begin result script runs); None for a note
    /// that plays nothing.
    pub fn tape_start(&mut self, note: u32) -> Option<TapeKind> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        match g.note_tape(FormId(note))? {
            fnv_game::holotapes::Tape::Sound(s) => Some(TapeKind::Sound(s.0)),
            fnv_game::holotapes::Tape::Voice { speaker, .. } => {
                let info = g.holotape_script(FormId(note), 0)?;
                let lines = Self::responses(g, voices, speaker, info);
                Some(TapeKind::Voice { speaker: g.data.name(speaker), lines })
            }
        }
    }

    /// The tape `note` played to its end: the line's end result script runs.
    pub fn tape_end(&mut self, note: u32) {
        if let GameLayer::Running(g, ..) = self {
            let _ = g.holotape_script(FormId(note), 1);
        }
    }

    /// The radio conversations scripts started since the last call: (station, topic).
    pub fn take_radio_conversations(&mut self) -> Vec<(u32, Option<u32>)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.take_radio_conversations().into_iter().map(|(s, t)| (s.0, t.map(|t| t.0))).collect()
    }

    /// Line `info` of `station` is over (its end result script runs): the next line of the
    /// conversation, begun, or None when it ends.
    pub fn radio_after(&mut self, station: u32, info: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.radio_line_ends(FormId(station), FormId(info));
        let (_, next) = g.radio_follow(FormId(station), FormId(info))?;
        g.radio_line_begins(FormId(station), next);
        Some(next.0)
    }

    /// The next line of `station`'s continuous programme after `after` (None at the start),
    /// as the game picks it now (its conditions see the story as it stands: the news): the
    /// line before ends (its end result script runs), this one begins. With it, whether it is
    /// a song (the radio plays its cooked file). None: nothing to say.
    pub fn radio_live_next(&mut self, station: u32, after: Option<u32>) -> Option<(u32, bool)> {
        let GameLayer::Running(g, ..) = self else { return None };
        if let Some(a) = after {
            g.radio_line_ends(FormId(station), FormId(a));
        }
        // A quiet station (no Continuous Broadcast, or SetBroadcastState 0: the NCR Emergency
        // Radio) says only the conversations its scripts start (radio.md §5).
        if !g.broadcasting(FormId(station)) || !g.present(FormId(station)) {
            return None;
        }
        // On from the line before, else the programme from its start ([`fnv_game::Game::radio_next`]).
        let (_, info) = match after.and_then(|a| g.radio_follow(FormId(station), FormId(a))) {
            Some(next) => next,
            None => {
                Self::songs_from_none(g, station);
                g.radio_start(FormId(station), None)?
            }
        };
        g.radio_line_begins(FormId(station), info);
        let song = g.dialogue_view().info(&info).and_then(|d| d.responses.first()).is_some_and(|r| r.sound.is_some());
        Some((info.0, song))
    }

    /// Galaxy News Radio's programme starts over: no song of it has been played. The count
    /// goes back to none only with the third song of a run (RadioGNRMusic2), and every first
    /// song wants it at none: a run cut short (a conversation a script starts, the other
    /// transmitter switched on, a load) left it at one or two, and Three Dog promised "some
    /// music" and greeted again, for good: 70 lines and no song (owner's save, 2026-12-27).
    fn songs_from_none(g: &mut fnv_game::Game<'static>, station: u32) {
        let base = fnv_game::functions::base_of(g, FormId(station));
        if base.is_some_and(|b| g.data.name(b) == "RadioGalaxyNews") {
            let ctx = fnv_game::game::RunCtx { self_ref: None, action_ref: None, quest: None };
            let _ = g.run_source("set RadioGalaxyNewsQuest.SongsPlayed to 0\nset RadioGalaxyNewsQuest.SongIntro to 0", ctx);
        }
    }

    /// A save from before the stations' lines on the air were kept: Galaxy News Radio's
    /// count of songs played is put back to none. The station was started afresh at each
    /// load, and when that cut it off between its songs (only the third song of a run puts
    /// the count back, RadioGNRMusic2) every song after "And now... some music" wanted a
    /// count of 0 and none was ever played again (Fallout3.esm RadioGNRScript, 2026-12-10).
    pub fn radio_old_save_repair(&mut self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let ctx = fnv_game::game::RunCtx { self_ref: None, action_ref: None, quest: None };
        g.run_source("set RadioGalaxyNewsQuest.SongsPlayed to 0\nset RadioGalaxyNewsQuest.SongIntro to 0", ctx).is_ok()
    }

    /// The player tuned the Pip-Boy to `station` (None: off): the game's Pip-Boy radio
    /// follows (the conversations scripts start on the station are heard on it). The
    /// station is kept while off, as the game does.
    pub fn pipboy_tuned(&mut self, station: Option<u32>) {
        let GameLayer::Running(g, ..) = self else { return };
        let p = &mut g.radio.pipboy;
        p.on = station.is_some();
        if let Some(s) = station {
            p.station = Some(FormId(s));
        }
        p.tune = None;
    }

    /// The game's Pip-Boy radio as scripts left it (`PipBoyRadio 0|1|tune`,
    /// `PipBoyRadioOff`): on, its station, and a tuning asked for (taken: it is done once).
    pub fn pipboy_radio_wanted(&mut self) -> Option<(bool, Option<u32>, Option<u32>)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = &mut g.radio.pipboy;
        Some((p.on, p.station.map(|s| s.0), p.tune.take().map(|t| t.0)))
    }

    /// Whether the player hears `station`: the Pip-Boy radio on and tuned to it, or the
    /// station's reference within `reach` of the player.
    pub fn hears_station(&self, station: u32, reach: f32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let p = &g.radio.pipboy;
        if p.on && (p.station == Some(FormId(station)) || p.tune == Some(FormId(station))) {
            return true;
        }
        // Near the station in its own cell only: the stations wait in a holding interior, and
        // comparing places across cells heard them in any room near its coordinates
        // (2026-12-02).
        let (Some(a), Some(b)) = (g.world.peek(FormId(station)), g.world.peek(FormId::PLAYER_REF)) else { return false };
        a.cell.is_some() && a.cell == b.cell && ((a.pos[0] - b.pos[0]).powi(2) + (a.pos[1] - b.pos[1]).powi(2)).sqrt() < reach
    }
}
