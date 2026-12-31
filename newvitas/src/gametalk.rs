//! Phase 3: conversations run by NVForever. CROSS on an NPC starts its greeting
//! (`Game::start_dialogue`, the game's own topics, conditions and result scripts: they give
//! items, set quest stages, change factions); the line shown is NVForever's, its voice the
//! game's own file cooked for the Vita (`nvv-voices`: `cooked/voice/xx/<hash>.ogg`, named by
//! the FNV-1a of the file's path in the game's archives), and the choices are the ones it
//! offers. Lines said outside a conversation (hellos, Goodbye greetings, actors talking to
//! each other) are shown as subtitles.

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Mutex;

/// What the conversation box shows.
pub enum TalkView {
    /// The actor says a line: its text, its cooked voice file (relative to the cooked
    /// folder) and a number that changes with each response said.
    Line { text: String, voice: Option<String>, key: u64 },
    /// The player chooses.
    Choices(Vec<ChoiceView>),
    /// Neither (a result script is running).
    Waiting,
}

pub struct ChoiceView {
    pub text: String,
    /// Chosen before: shown dimmer.
    pub darkened: bool,
}

/// A line said outside a conversation, near enough to hear: who, what, its voice.
pub struct Subtitle {
    pub speaker: FormId,
    pub text: String,
    pub voice: Option<String>,
    pub key: u64,
}

/// The line being said that a face shows (`crate::gamelips`): who says it, its voice's
/// key in the lip pack (the hash of its archive path), and the response's emotion (INFO
/// `TRDT`: 0 Neutral, 1 Anger … 7 Pained) and value.
pub struct LipLine {
    pub speaker: FormId,
    pub key: u64,
    pub emotion: u8,
    pub value: i32,
}

/// FNV-1a of a path, as `nvv-dialogue` and `nvv-voices` name the cooked voice files.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn head(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// The game's name for a response's voice file (`fnv_voice::path::voice_path`, voice.md §2):
/// `sound\voice\<plugin>\<voice type>\<quest>_<topic>_<form id>_<response>.<ext>`, the
/// quest and topic cut to 26 characters together.
fn voice_path(plugin: &str, voice_type: &str, quest: &str, topic: &str, form_id: u32, response: u8, ext: &str) -> String {
    let (q, t) = if quest.chars().count() + 1 + topic.chars().count() <= 26 {
        (quest, topic)
    } else {
        let q = head(quest, 10);
        (q, head(topic, 26 - 1 - q.chars().count()))
    };
    format!("sound\\voice\\{plugin}\\{voice_type}\\{q}_{t}_{:08x}_{response}.{ext}", form_id & 0x00FF_FFFF).to_ascii_lowercase()
}

/// The cooked voice files: where a response's file is, and how long it lasts (read from the
/// end of the Ogg file: its last granule position over its sample rate). NVForever times
/// each response by it (`fnv_game::voice::VoiceLengths`), so a line lasts as long as its
/// voice.
pub struct Voices {
    data: &'static fnv_game::GameData,
    dir: PathBuf,
    lengths: Mutex<HashMap<u64, Option<f64>>>,
    /// Lookups made: (line, response, voice type) to the voice found (each is a read of the
    /// card: asked several times a frame, 2026-11-28).
    found: Mutex<HashMap<(u32, usize, u32), Option<String>>>,
    /// `voice/voices.idx` (`nvv-voicepak`): its 257 bucket starts, when it is there.
    pak: Option<Vec<u32>>,
    /// The index kept open, and which parts are on the card: opening and looking for files
    /// on the card at each new line held the frame 34-53 ms (device log 2026-11-30).
    idx: Mutex<Option<std::fs::File>>,
    parts_here: Mutex<HashMap<u16, bool>>,
    /// Lines whose voices a worker is looking up ([`Voices::look_later`]).
    looking: Mutex<std::collections::HashSet<u32>>,
    /// Voices asked of the reading thread ([`Voices::ask`]), and the way to it.
    asked: Mutex<std::collections::HashSet<(u32, usize, u32)>>,
    reader: std::sync::OnceLock<std::sync::mpsc::Sender<(FormId, usize, FormId)>>,
    /// Responses the game was given no length for because the card had not been read yet
    /// (line, response), with the voice types asked: it timed them by their text, and is put
    /// right once they are known ([`GameLayer::lines_catch_up`]).
    owed: Mutex<HashMap<(u32, usize), Vec<FormId>>>,
}

/// The pack index's header: magic, version, count, 257 bucket starts; then 20-byte entries
/// (hash, part, padding, offset in the part, length).
const PAK_HEAD: u64 = 12 + 257 * 4;

impl Voices {
    pub fn new(data: &'static fnv_game::GameData, cooked: &std::path::Path) -> Voices {
        let pak = (|| {
            let mut f = std::fs::File::open(cooked.join("voice").join("voices.idx")).ok()?;
            let mut head = vec![0u8; PAK_HEAD as usize];
            f.read_exact(&mut head).ok()?;
            if &head[0..4] != b"NVVP" || u32::from_le_bytes(head[4..8].try_into().unwrap()) != 2 {
                return None;
            }
            Some(head[12..].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<u32>>())
        })();
        crate::info!("Voices: {}", match &pak {
            Some(b) => format!("the voice pack indexes {} files", b[256]),
            None => "no voice pack, voices.idx (loose files only)".into(),
        });
        Voices { data, dir: cooked.to_path_buf(), lengths: Mutex::new(HashMap::new()), found: Mutex::new(HashMap::new()), pak, idx: Mutex::new(None), parts_here: Mutex::new(HashMap::new()), looking: Default::default(), asked: Default::default(), reader: Default::default(), owed: Default::default() }
    }

    /// Where a voice (by its name's hash) is in the pack: part, offset and length.
    fn in_pak(&self, h: u64) -> Option<(u16, u32, u32)> {
        let starts = self.pak.as_ref()?;
        let b = (h & 0xFF) as usize;
        let (a, z) = (starts[b] as u64, starts[b + 1] as u64);
        if z <= a {
            return None;
        }
        let mut buf = vec![0u8; ((z - a) * 20) as usize];
        {
            let mut g = self.idx.lock().ok()?;
            if g.is_none() {
                *g = std::fs::File::open(self.dir.join("voice").join("voices.idx")).ok();
            }
            let f = g.as_mut()?;
            if f.seek(SeekFrom::Start(PAK_HEAD + a * 20)).is_err() || f.read_exact(&mut buf).is_err() {
                *g = None;
                return None;
            }
        }
        buf.chunks_exact(20)
            .find(|e| u64::from_le_bytes(e[0..8].try_into().unwrap()) == h)
            .map(|e| (u16::from_le_bytes(e[8..10].try_into().unwrap()), u32::from_le_bytes(e[12..16].try_into().unwrap()), u32::from_le_bytes(e[16..20].try_into().unwrap())))
            // Only once its part is on the card (looked for once).
            .filter(|e| {
                let Ok(mut here) = self.parts_here.lock() else { return false };
                *here.entry(e.0).or_insert_with(|| self.dir.join("voice").join(format!("voices.{:03}", e.0)).exists())
            })
    }

    /// The cooked file (relative to the cooked folder) of response `response` (index in
    /// record order) of line `info` in voice type `voice_type`, when it was cooked.
    pub fn file(&self, info: FormId, response: usize, voice_type: FormId) -> Option<String> {
        let key = (info.0, response, voice_type.0);
        if let Some(f) = self.found.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return f;
        }
        let f = self.look_up(info, response, voice_type);
        if let Ok(mut m) = self.found.lock() {
            if m.len() > 2048 {
                m.clear();
            }
            m.insert(key, f.clone());
        }
        f
    }

    /// What an earlier look found, without touching the card: None when it has not been
    /// looked up (its file, and that file's length); else whether it has a file.
    pub fn known(&self, info: FormId, response: usize, voice_type: FormId) -> Option<bool> {
        let f = self.found.lock().ok()?.get(&(info.0, response, voice_type.0)).cloned()?;
        match f {
            Some(rel) => self.lengths.lock().ok()?.contains_key(&hash(&rel)).then_some(true),
            None => Some(false),
        }
    }

    /// Starts the thread that reads the card for voices. The game asks for the length of
    /// every line someone says as they start to: read then and there, on the game's own
    /// thread with the frame waiting for it, that was the most common stutter left (97 of
    /// 194 windows of a device log, up to 324 ms, 2026-12-24).
    pub fn start(self: &std::sync::Arc<Self>) {
        let (tx, rx) = std::sync::mpsc::channel::<(FormId, usize, FormId)>();
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("nv_voices".into()).stack_size(256 * 1024).spawn(move || {
            crate::cpu::pin_current_thread(2);
            while let Ok((info, response, voice_type)) = rx.recv() {
                if let Some(f) = me.file(info, response, voice_type) {
                    me.seconds(&f);
                }
                if let Ok(mut a) = me.asked.lock() {
                    a.remove(&(info.0, response, voice_type.0));
                }
            }
        });
        match spawned {
            Ok(_) => drop(self.reader.set(tx)),
            Err(e) => crate::warn!("Voices: no reading thread ({e}); looked up as they are said"),
        }
    }

    /// Has a voice's file and length looked up on the reading thread, once: false when there
    /// is no such thread.
    fn ask(&self, info: FormId, response: usize, voice_type: FormId) -> bool {
        let Some(tx) = self.reader.get() else { return false };
        if self.asked.lock().is_ok_and(|mut a| a.insert((info.0, response, voice_type.0))) {
            return tx.send((info, response, voice_type)).is_ok();
        }
        true
    }

    /// The length of a response in a voice type, read now if it has to be.
    pub fn exact_seconds(&self, info: FormId, response: usize, voice_type: FormId) -> Option<f64> {
        self.seconds(&self.file(info, response, voice_type)?)
    }

    /// The length as the game is told it: None, for the text's, while it is being read.
    fn told_seconds(&self, info: FormId, response: usize, voice_type: FormId) -> Option<f64> {
        if let Ok(mut owed) = self.owed.lock() {
            // One length for all who ask until it is put right, or a line's place in its
            // responses would jump about.
            if owed.get(&(info.0, response)).is_some_and(|v| v.contains(&voice_type)) {
                // (Asked again when what was found has been let go since.)
                if self.known(info, response, voice_type).is_none() {
                    self.ask(info, response, voice_type);
                }
                return None;
            }
            if self.known(info, response, voice_type).is_none() && self.ask(info, response, voice_type) {
                owed.entry((info.0, response)).or_default().push(voice_type);
                return None;
            }
        }
        self.exact_seconds(info, response, voice_type)
    }

    /// The responses owed a length whose voices are all known by now.
    fn take_paid(&self) -> Vec<((FormId, usize), Vec<FormId>)> {
        let Ok(mut owed) = self.owed.lock() else { return Vec::new() };
        if owed.is_empty() {
            return Vec::new();
        }
        let paid: Vec<(u32, usize)> = owed.iter().filter(|((i, r), v)| v.iter().all(|vt| self.known(FormId(*i), *r, *vt).is_some())).map(|(k, _)| *k).collect();
        paid.into_iter().filter_map(|k| Some(((FormId(k.0), k.1), owed.remove(&k)?))).collect()
    }

    /// The file of a response in a voice type without reading the card: None while it is
    /// not known yet (it is asked for).
    fn file_now(&self, info: FormId, response: usize, voice_type: FormId) -> Option<Option<String>> {
        if self.known(info, response, voice_type).is_none() && self.ask(info, response, voice_type) {
            return None;
        }
        Some(self.file(info, response, voice_type))
    }

    /// Looks up voices of `info` (response, voice type) and their lengths on a worker, once
    /// at a time a line: [`Voices::known`] answers afterwards.
    pub fn look_later(self: &std::sync::Arc<Self>, info: FormId, what: Vec<(usize, FormId)>, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        if !self.looking.lock().is_ok_and(|mut l| l.insert(info.0)) {
            return;
        }
        let me = self.clone();
        spawn(Box::new(move || {
            for (response, voice_type) in what {
                if let Some(f) = me.file(info, response, voice_type) {
                    me.seconds(&f);
                }
            }
            if let Ok(mut l) = me.looking.lock() {
                l.remove(&info.0);
            }
        }));
    }

    /// The cooked file of SOUN `id` (`sound/script_sounds.txt`), the first of its takes.
    fn sound_file(&self, id: u32) -> Option<String> {
        let text = std::fs::read_to_string(self.dir.join("sound").join("script_sounds.txt")).ok()?;
        let line = text.lines().find(|l| l.split(' ').next().and_then(|i| u32::from_str_radix(i, 16).ok()) == Some(id))?;
        let file = line.split(' ').nth(3)?.split(',').next()?;
        Some(format!("sound/{file}"))
    }

    fn look_up(&self, info: FormId, response: usize, voice_type: FormId) -> Option<String> {
        let d = self.data;
        // A line that is a sound, played instead of a voice: Dogmeat's barks and whimpers,
        // which were looked for among the voices and never heard (device log 2026-12-28).
        if let Some(s) = d.infos.get(&info).and_then(|i| i.responses.get(response)).and_then(|r| r.sound) {
            if let Some(f) = self.sound_file(s.0) {
                return Some(f);
            }
            crate::info!("Voice: {:08X} response {response} is said by sound {:08X}, which is not cooked (nvv-cooker --only soun)", info.0, s.0);
        }
        // Each step named, so a line that comes out silent says which part of its voice's
        // name is missing rather than only that none was found: Micky's greeting and his
        // water lines were text only while another line of his played (device log
        // 2026-12-18). A name is built of the plugin, the voice type, the quest, the topic,
        // the INFO and the response's number.
        let miss = |what: &str| -> Option<String> {
            crate::info!("Voice: {:08X} response {response} has no {what} (no voice name can be built for it)", info.0);
            None
        };
        let Some(def) = d.infos.get(&info) else { return miss("INFO cooked") };
        let Some(number) = def.responses.get(response).map(|r| r.number) else { return miss("response") };
        let Some(plugin) = d.load_order.get((info.0 >> 24) as usize) else { return miss("plugin in the load order") };
        let Some(quest_id) = def.quest else { return miss("quest") };
        let Some(topic_id) = def.topic else { return miss("topic") };
        let Some(quest) = d.edid_of.get(&quest_id) else { return miss(&format!("name for its quest {:08X}", quest_id.0)) };
        let Some(topic) = d.edid_of.get(&topic_id) else { return miss(&format!("name for its topic {:08X}", topic_id.0)) };
        let Some(voice) = d.edid_of.get(&voice_type) else { return miss(&format!("name for its voice type {:08X}", voice_type.0)) };
        for ext in ["ogg", "wav"] {
            let h = hash(&voice_path(plugin, voice, quest, topic, info.0, number, ext));
            if let Some((part, off, len)) = self.in_pak(h) {
                return Some(format!("pak:{part}:{off}:{len}"));
            }
            let rel = format!("voice/{:02x}/{h:016x}.ogg", h & 0xFF);
            if self.dir.join(&rel).exists() {
                return Some(rel);
            }
        }
        crate::info!("Voice: no file for {}", voice_path(plugin, voice, quest, topic, info.0, number, "ogg"));
        None
    }

    /// The lip pack's key of a response's voice in `voice_type`: the hash of its archive
    /// path (as the cooked voice's own name; `nvv-lips`).
    pub fn key_of(&self, info: FormId, response: usize, voice_type: FormId) -> Option<u64> {
        let d = self.data;
        let def = d.infos.get(&info)?;
        let number = def.responses.get(response)?.number;
        let plugin = d.load_order.get((info.0 >> 24) as usize)?;
        let quest = d.edid_of.get(&def.quest?)?;
        let topic = d.edid_of.get(&def.topic?)?;
        let voice = d.edid_of.get(&voice_type)?;
        Some(hash(&voice_path(plugin, voice, quest, topic, info.0, number, "ogg")))
    }

    /// The voice type an actor base or talking activator speaks with.
    fn voice_of(&self, base: FormId) -> Option<FormId> {
        self.data.actors.get(&base).and_then(|a| a.voice).or_else(|| self.data.talking_voices.get(&base).copied())
    }

    /// Seconds of a cooked Ogg file (cached).
    fn seconds(&self, rel: &str) -> Option<f64> {
        let key = hash(rel);
        if let Some(s) = self.lengths.lock().ok()?.get(&key) {
            return *s;
        }
        let slice = rel.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<u64>().ok()?))
        });
        let s = match slice {
            Some((part, off, len)) => ogg_seconds(&self.dir.join("voice").join(format!("voices.{part:03}")), off, len),
            None => {
                let p = self.dir.join(rel);
                let len = std::fs::metadata(&p).map_or(0, |m| m.len());
                ogg_seconds(&p, 0, len)
            }
        };
        if let Ok(mut m) = self.lengths.lock() {
            if m.len() > 4096 {
                m.clear();
            }
            m.insert(key, s);
        }
        s
    }
}

/// The length of a WAV file: its data's bytes over the bytes a second its format tells.
fn wav_seconds(f: &mut (impl Read + Seek), start: u64, len: u64) -> Option<f64> {
    let (mut at, end) = (start + 12, start + len);
    let mut rate = 0u32;
    while at + 8 <= end {
        let mut head = [0u8; 8];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut head).ok()?;
        let size = u32::from_le_bytes(head[4..8].try_into().ok()?);
        match &head[0..4] {
            b"fmt " => {
                let mut fmt = [0u8; 12];
                f.read_exact(&mut fmt).ok()?;
                rate = u32::from_le_bytes(fmt[8..12].try_into().ok()?);
            }
            b"data" => return (rate > 0).then(|| u64::from(size).min(end - at - 8) as f64 / f64::from(rate)).filter(|s| *s > 0.0),
            _ => {}
        }
        at += 8 + u64::from(size) + u64::from(size & 1);
    }
    None
}

/// The length of an Ogg Vorbis file: the granule position of its last page over the
/// sample rate of its identification header. Of a WAV file: [`wav_seconds`].
fn ogg_seconds(path: &std::path::Path, start: u64, len: u64) -> Option<f64> {
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut first = [0u8; 64];
    f.read_exact(&mut first).ok()?;
    if &first[0..4] == b"RIFF" {
        return wav_seconds(&mut f, start, len);
    }
    if &first[0..4] != b"OggS" {
        return None;
    }
    let packet = 27 + first[26] as usize;
    if first.get(packet..packet + 7)? != b"\x01vorbis" {
        return None;
    }
    let rate = u32::from_le_bytes(first.get(packet + 12..packet + 16)?.try_into().ok()?);
    let back = len.min(16 * 1024);
    f.seek(SeekFrom::Start(start + len - back)).ok()?;
    let mut tail = vec![0u8; back as usize];
    f.read_exact(&mut tail).ok()?;
    let at = tail.windows(4).rposition(|w| w == b"OggS")?;
    let granule = i64::from_le_bytes(tail.get(at + 6..at + 14)?.try_into().ok()?);
    (rate > 0 && granule > 0).then(|| granule as f64 / rate as f64)
}

impl fnv_game::voice::VoiceLengths for Voices {
    fn response_seconds(&self, info: FormId, response: usize, speaker_base: Option<FormId>) -> Option<f64> {
        self.told_seconds(info, response, self.voice_of(speaker_base?)?)
    }

    fn response_seconds_in_voice(&self, info: FormId, response: usize, voice_type: FormId) -> Option<f64> {
        self.told_seconds(info, response, voice_type)
    }
}

/// Whether an actor has a greeting for the player, asked a few lines a frame. The game's own
/// check (`Game::has_greeting`) goes through every greeting there is, 9,129 of them, up to
/// the first that fits: 320 to 343 ms in one frame, every 4 s, for as long as the crosshair
/// was on someone with little to say (device log 2026-12-24, 24 times).
#[derive(Default)]
pub struct GreetCheck {
    /// Every greeting, in the order the game tries them.
    lines: Vec<FormId>,
    /// Who is being asked about and the next line to try.
    at: Option<(u32, usize)>,
    /// The greeting each had when last asked.
    had: std::collections::HashMap<u32, FormId>,
}

impl GreetCheck {
    /// The time a frame may spend, µs.
    const SLICE_US: u64 = 2_500;

    /// The answer for `actor`, or None while there are lines left to try.
    pub fn ask(&mut self, game: &mut GameLayer, actor: u32) -> Option<bool> {
        if !game.free_to_talk(actor) {
            self.at = None;
            return Some(false);
        }
        let GameLayer::Running(g, ..) = game else { return Some(false) };
        let (who, player) = (FormId(actor), Some(FormId::PLAYER_REF));
        if self.lines.is_empty() {
            let Some(topic) = g.data.greeting else { return Some(false) };
            self.lines = g.data.lines_tried(topic);
        }
        if let Some(&line) = self.had.get(&actor) {
            if g.can_say(who, player, line) {
                return Some(true);
            }
            self.had.remove(&actor);
        }
        let mut k = self.at.filter(|a| a.0 == actor).map_or(0, |a| a.1);
        let start = crate::now_us();
        while k < self.lines.len() {
            if g.can_say(who, player, self.lines[k]) {
                self.had.insert(actor, self.lines[k]);
                self.at = None;
                return Some(true);
            }
            k += 1;
            if k % 8 == 0 && crate::now_us() - start > Self::SLICE_US {
                self.at = Some((actor, k));
                return None;
            }
        }
        self.at = None;
        Some(false)
    }
}

impl GameLayer {
    /// The cooked voice file of response `r` (record order) of `info` said by `speaker` (a
    /// reference): in its own voice, else in the line's fixed speaker's. None while the card
    /// is read for it (a few frames, on a thread of its own).
    fn voice_file(g: &fnv_game::Game<'static>, voices: &Voices, speaker: FormId, info: FormId, r: usize) -> Option<Option<String>> {
        let fixed = || voices.voice_of(g.data.infos.get(&info)?.speaker?);
        for vt in [g.voice_type_of(speaker), fixed()].into_iter().flatten() {
            if let Some(f) = voices.file_now(info, r, vt)? {
                return Some(Some(f));
            }
        }
        Some(None)
    }

    /// The lines being said whose lengths were read meanwhile last as long as their voices:
    /// each was timed by its text when it began ([`Voices::told_seconds`]).
    pub fn lines_catch_up(&mut self) {
        let GameLayer::Running(g, _, voices) = self else { return };
        for ((info, r), types) in voices.take_paid() {
            let view = g.dialogue_view();
            let Some(def) = view.info(&info) else { continue };
            let told = fnv_game::game::fitted_seconds(def.response_chars.get(r).copied().unwrap_or(0));
            let order: Vec<usize> = def.response_order().to_vec();
            let Some(place) = order.iter().position(|&x| x == r) else { continue };
            let fixed = def.speaker.and_then(|s| voices.voice_of(s));
            let asked = |g: &fnv_game::Game<'static>, who: FormId| g.voice_type_of(who).is_some_and(|v| types.contains(&v)) || fixed.is_some_and(|v| types.contains(&v));
            let said: Vec<(usize, FormId)> = g
                .speech
                .iter()
                .enumerate()
                .filter(|(_, s)| s.info == info && !s.remote && if s.conversation.is_some() { place == 0 } else { place >= s.response })
                .map(|(k, s)| (k, s.speaker))
                .collect();
            for (k, who) in said {
                if asked(g, who) {
                    let more = g.response_seconds(who, info, r) - told;
                    let s = &mut g.speech[k];
                    s.remaining = (s.remaining + more).max(0.0);
                }
            }
            let talk = g.dialogue.as_ref().and_then(|c| c.line.as_ref().filter(|l| l.info == info && l.response == place).map(|_| c.actor));
            if let Some(who) = talk.filter(|&w| asked(g, w)) {
                let more = g.response_seconds(who, info, r) - told;
                if let Some(l) = g.dialogue.as_mut().and_then(|c| c.line.as_mut()) {
                    l.remaining = (l.remaining + more).max(0.0);
                }
            }
        }
    }

    /// The lip pack's key of response `r` of `info` said by `speaker`: in the voice type
    /// whose file `voice_file` plays.
    fn voice_key(g: &fnv_game::Game<'static>, voices: &Voices, speaker: FormId, info: FormId, r: usize) -> Option<u64> {
        let own = match g.voice_type_of(speaker) {
            Some(vt) => voices.file_now(info, r, vt)?.map(|_| vt),
            None => None,
        };
        let vt = own.or_else(|| voices.voice_of(g.data.infos.get(&info)?.speaker?))?;
        voices.key_of(info, r, vt)
    }

    /// The line a face shows now: the conversation's (its actor saying a response), else
    /// the nearest line said within `reach` of the player (SayTo, Say, hellos).
    pub fn lip_line(&self, reach: f32) -> Option<LipLine> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        let line = |speaker: FormId, info: FormId, position: usize| -> Option<LipLine> {
            let view = g.dialogue_view();
            let r = *view.info(&info)?.response_order().get(position)?;
            let resp = g.data.infos.get(&info)?.responses.get(r)?;
            Some(LipLine { speaker, key: Self::voice_key(g, voices, speaker, info, r)?, emotion: resp.emotion, value: resp.emotion_value })
        };
        if let Some(c) = g.dialogue.as_ref() {
            let l = c.line.as_ref()?;
            return line(c.actor, l.info, l.response);
        }
        let me = g.world.peek(FormId::PLAYER_REF)?.pos;
        let dist = |r: FormId| g.world.peek(r).map_or(f32::MAX, |s| ((s.pos[0] - me[0]).powi(2) + (s.pos[1] - me[1]).powi(2) + (s.pos[2] - me[2]).powi(2)).sqrt());
        let s = g.speech.iter().filter(|s| dist(s.speaker) < reach).min_by(|a, b| dist(a.speaker).total_cmp(&dist(b.speaker)))?;
        line(s.speaker, s.info, s.response)
    }

    /// The text of position `position` (in the order said) of a line, its index in record
    /// order.
    fn response_text(g: &fnv_game::Game<'static>, info: FormId, position: usize) -> Option<(String, usize)> {
        let view = g.dialogue_view();
        let def = view.info(&info)?;
        let r = *def.response_order().get(position)?;
        Some((g.expand_codes(&def.responses[r].text), r))
    }

    /// Whether `actor` has a greeting for the player now (it can be talked to).
    pub fn can_talk(&mut self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.dialogue.is_none() && !g.is_dead(FormId(actor)) && g.has_greeting(FormId(actor)) && !g.is_talking(FormId(actor))
    }

    /// Whether `actor` could start a conversation now, its lines aside ([`GreetCheck`]).
    fn free_to_talk(&self, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.dialogue.is_none() && !g.is_dead(FormId(actor)) && !g.is_talking(FormId(actor))
    }

    /// The player starts talking to `actor`. Ok(true): a conversation opened; Ok(false): the
    /// actor just said its greeting (a Goodbye line, shown as a subtitle).
    pub fn talk_start(&mut self, actor: u32) -> Result<bool, String> {
        let GameLayer::Running(g, ..) = self else { return Err("the game layer is not running".into()) };
        // Not while the actor says a line: a conversation cuts it without its end script,
        // and the opening's lines carry the next step in theirs (Doc Mitchell's line after
        // the face menu gives the player VCG01PlayerSection2, standing up: cut by a talk
        // the player started, the opening stood still, device 2026-11-29).
        if g.is_talking(FormId(actor)) {
            return Err(format!("{} is saying a line", g.data.name(FormId(actor))));
        }
        g.start_dialogue(FormId(actor), None)?;
        Ok(g.dialogue.is_some())
    }

    /// Whether `actor` is in the middle of a line.
    pub fn saying(&self, actor: u32) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.is_talking(FormId(actor)))
    }

    /// Whether someone is saying a Goodbye greeting to the player now (said as a subtitle;
    /// its end script runs when it is over). The autosave waits for it.
    pub fn greeting_player(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.speech.iter().any(|s| s.greeting && s.target == Some(FormId::PLAYER_REF))
    }

    /// A save made while Vault 112's greeter Robobrain was saying its welcome (an autosave
    /// mid-line: the line counted as said, its end script never ran) keeps the player
    /// from the jumpsuit for good: the welcome is Say Once, and its end script is what
    /// gives the suit and sets MQ03 stage 65. When that line has been said, MQ03 is still
    /// short of 65 and the player has no Vault 112 suit, its end script is run now
    /// (Fallout3.esm INFO 0009296B; 2026-12-10). True when it ran.
    pub fn vault112_welcome_repair(&mut self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let Some(mq03) = g.data.by_edid("MQ03") else { return false };
        let welcome = FormId((mq03.0 & 0xFF00_0000) | 0x0009_296B);
        if !g.said_once(welcome) {
            return false;
        }
        let ctx = fnv_game::game::RunCtx { self_ref: None, action_ref: None, quest: Some(mq03) };
        let check = "if ( GetStage MQ03 < 65 ) && ( Player.GetItemCount VaultSuit112 == 0 )\n SetStage MQ03 65\n Player.AddItem VaultSuit112 1\nendif";
        let done = |g: &fnv_game::Game<'static>| g.quests.get(&mq03).is_some_and(|q| q.stages_done.contains(&65));
        if done(g) {
            return false;
        }
        let _ = g.run_source(check, ctx);
        done(g)
    }

    /// Vault 101's G.O.A.T. day (CG03): once the Tunnel Snakes scene is over (stage 30,
    /// which talking to Mr. Brotch sets too, stage 40, with the player's fighting turned
    /// off and `player.scaonactor`), Butch, Wally and Paul fight the player no more. A
    /// fight that came back (a save loaded mid-fight, a grudge or StartCombat left over)
    /// went on for good: the player cannot hit back, CG03's half-health rule never ends
    /// it, and Mr. Brotch would not start the test (device log 2026-12-10). Each one still
    /// fighting or hostile is stopped (`StopCombat`: its grudge, StartCombat and crimes
    /// go with it). Returns the actors stopped and a line for the log each.
    pub fn tunnel_snakes_repair(&mut self) -> Vec<(u32, String)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let Some(cg03) = g.data.by_edid("CG03") else { return Vec::new() };
        if !g.quests.get(&cg03).is_some_and(|q| q.running && q.stages_done.contains(&30)) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for edid in ["CG03ButchREF", "CG03WallyMackREF", "CG03PaulHannonREF"] {
            let Some(r) = g.data.by_edid(edid) else { continue };
            let fighting = g.awareness.state(r).in_combat();
            let why = g.hostility_text(r, FormId::PLAYER_REF);
            if fighting || why.is_some() {
                let why = why.map_or(String::new(), |w| format!(" ({w})"));
                out.push((r.0, format!("Vault 101: {edid} still fought the player after the Tunnel Snakes scene ended (CG03 stage 30){why}: its fight stopped")));
                g.stop_combat(r);
            }
        }
        out
    }

    /// The talker a script's bare `Activate` asked to talk to the player (an intercom's
    /// OnActivate calling `Activate`: GNR's outer door, Fallout3.esm SCPT 0x0A06EC63).
    /// NVForever only queues these (`Game::script_talks`); the last one is taken.
    pub fn take_script_talk(&mut self) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        std::mem::take(&mut g.script_talks).pop().map(|t| t.0)
    }

    /// The actor of the conversation running (one NVForever started itself: a force
    /// greet, a Dialogue package) and its name.
    pub fn talk_actor(&self) -> Option<(u32, String)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.dialogue.as_ref()?;
        let base = g.world.peek(c.actor).map(|s| s.base);
        let name = base.and_then(|b| g.world.forms.get(b)).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(c.actor));
        Some((c.actor.0, name))
    }

    /// Whether NVForever's rules have `r` attack the player (factions, crimes, grudges).
    pub fn would_attack_player(&mut self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.would_attack(FormId(r), FormId::PLAYER_REF)
    }

    /// Diagnostic: `r`'s current AI package (its type, whether it carries Dialogue data,
    /// and how many conditions gate it), for tracing a scripted scene against a nearby
    /// actor's independent hostility (a package racing a forced greet, 2026-12-10).
    /// Whether `r`'s current package is a Dialogue package that talks to the player (a
    /// force greet still to come): of two NPCs standing in one another, the one the
    /// player is picked to talk to (`World::find_npc`).
    pub fn greets_player_by_package(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let Some(p) = g.extra.get(&FormId(r)).and_then(|e| e.current_package) else { return false };
        g.package_def(&p).is_some_and(|d| d.ty == fnv_game::package::PackageType::Dialogue && matches!(d.target.map(|t| t.kind), Some(fnv_game::package::TargetKind::Reference(Some(t))) if t == FormId::PLAYER_REF))
    }

    pub fn package_debug(&mut self, r: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = g.current_package(FormId(r))?;
        let def = g.package_def(&p);
        let ty = def.map_or("?".to_string(), |d| format!("{:?}", d.ty));
        let conds = def.map_or(0, |d| d.conditions.len());
        let dialogue = def.is_some_and(|d| d.dialogue.is_some());
        Some(format!("{ty} ({:08X}), {conds} condition(s){}", p.0, if dialogue { ", Dialogue data" } else { "" }))
    }

    /// Whether actor `r`'s package has it asleep, and the reference it names to sleep at (none:
    /// wherever it is). One with no package yet: the one that would be chosen now.
    pub fn sleeps_at(&mut self, r: u32) -> Option<Option<u32>> {
        let GameLayer::Running(g, ..) = self else { return None };
        let sleep = |g: &fnv_game::Game<'static>, p: FormId| g.package_def(&p).filter(|d| format!("{:?}", d.ty) == "Sleep").map(|d| match d.location.map(|l| l.kind) {
            Some(fnv_game::package::LocationKind::NearReference(Some(b))) => Some(b.0),
            _ => None,
        });
        let now = g.current_package(FormId(r)).and_then(|p| sleep(g, p));
        now.or_else(|| g.select_package(FormId(r)).and_then(|p| sleep(g, p)))
    }

    /// Actor `r` is at `at` in the game too, in the cell it is in.
    pub fn put_actor(&mut self, r: u32, at: [f32; 3], heading: f32) {
        let GameLayer::Running(g, ..) = self else { return };
        let id = FormId(r);
        let cell = g.world.peek(id).and_then(|s| s.cell);
        let _ = g.set_actor_place(id, cell, at, heading);
    }

    pub fn talking(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.dialogue.is_some())
    }

    /// What the conversation box shows; None without a conversation.
    pub fn talk_view(&self) -> Option<TalkView> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        let c = g.dialogue.as_ref()?;
        if let Some(l) = &c.line {
            let (text, r) = Self::response_text(g, l.info, l.response)?;
            // (Shown a few frames later while its voice is looked for.)
            let Some(voice) = Self::voice_file(g, voices, c.actor, l.info, r) else { return Some(TalkView::Waiting) };
            let key = ((c.lines as u64) << 40) | ((l.info.0 as u64) << 8) | l.response as u64;
            return Some(TalkView::Line { text, voice, key });
        }
        if c.choices.is_empty() {
            return Some(TalkView::Waiting);
        }
        let choices = c
            .choices
            .iter()
            .map(|ch| {
                let mut text = g.shown_choice_text(ch);
                if let Some(x) = &ch.challenge {
                    // The tag the original puts before the line: its shown name (the skill's
                    // or the perk's), else the record's EDID without its "AV".
                    let skill = g.data.full_names.get(&x.form).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| {
                        let e = g.data.name(x.form);
                        e.strip_prefix("AV").filter(|s| s.starts_with(|c: char| c.is_ascii_uppercase())).unwrap_or(&e).to_string()
                    });
                    let perk = g.data.sig(x.form).is_some_and(|s| &s == b"PERK");
                    let fo3 = crate::config::f3_only();
                    match (x.chance, x.needed, x.have) {
                        // Fallout 3's speech challenge: its chance ("[Speech 45%]").
                        (Some(c), ..) => text = format!("[{skill} {:.0}%] {text}", (c * 100.0).clamp(0.0, 100.0)),
                        // Fallout 3 shows the level asked ("[Medicine 50]"); New Vegas the
                        // player's beside it ("[Science 37/50]").
                        (None, Some(n), Some(h)) if !fo3 => text = format!("[{skill} {h:.0}/{n:.0}] {text}"),
                        (None, Some(n), _) => text = format!("[{skill} {n:.0}] {text}"),
                        // A perk's line ("[Child at Heart]", "[Lady Killer]").
                        (None, None, _) if perk => text = format!("[{skill}] {text}"),
                        _ => {}
                    }
                }
                ChoiceView { text, darkened: ch.darkened }
            })
            .collect();
        Some(TalkView::Choices(choices))
    }

    /// CROSS on a line: the rest of the response is skipped.
    pub fn talk_skip(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.skip_response();
        }
    }

    /// CROSS on the choices: choice `i`. A line for the log.
    pub fn talk_choose(&mut self, i: usize) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let text = g.dialogue_choices().get(i).map(|c| g.shown_choice_text(c));
        match g.choose(i) {
            Ok(_) => text.map(|t| format!("Dialogue: chose \"{t}\"")),
            Err(e) => Some(format!("Dialogue: choice {i} refused ({e})")),
        }
    }

    /// CIRCLE: a conversation is left by what the player says, as in the original. Broken off
    /// at any point, the line being said lost its end script and a quest its step
    /// (`Game::end_dialogue`) [owner 2026-12-25: "vanilla doesnt allow it"]. Only a topic list
    /// with no Goodbye in it is left so (NVForever #1595, Julie Farkas's), and a conversation
    /// that has stood still (`stuck`: no line, no choices). False: refused, and why.
    pub fn talk_leave(&mut self, stuck: bool) -> Result<(), &'static str> {
        let GameLayer::Running(g, ..) = self else { return Err("the game is not running") };
        let Some(c) = g.dialogue.as_ref() else { return Err("nobody is talking") };
        may_leave(c.line.is_some(), c.topic_list, c.choices.iter().any(|c| c.goodbye), c.choices.is_empty(), stuck)?;
        g.end_dialogue();
        Ok(())
    }

    /// CIRCLE on a companion's list: its "Let's go." is said ([`crate::companions`]). None:
    /// there is none to say now.
    pub fn talk_farewell(&mut self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let bye = g.data.goodbye?;
        let c = g.dialogue.as_ref().filter(|c| c.line.is_none())?;
        let k = c.choices.iter().position(|x| x.topic == bye && x.prompt)?;
        if !crate::config::f3_only() || !g.is_teammate(c.actor) {
            return None;
        }
        self.talk_choose(k)
    }

    /// The line said nearest the player outside a conversation (hellos, Goodbye greetings,
    /// actors talking to each other), within `reach` units; an actor whose script asked
    /// for its subtitles always (AlwaysShowActorSubtitles: Dead Money's speakers over the
    /// Sierra Madre's intercoms) at any distance.
    /// Every line being said within `reach` (or always subtitled), nearest first: the
    /// world queues them so one speaker is not cut off by the next.
    pub fn subtitles(&self, reach: f32) -> Vec<Subtitle> {
        let GameLayer::Running(g, _, voices) = self else { return Vec::new() };
        let Some(me) = g.world.peek(FormId::PLAYER_REF).map(|p| p.pos) else { return Vec::new() };
        let dist = |r: FormId| g.world.peek(r).map_or(f32::MAX, |s| ((s.pos[0] - me[0]).powi(2) + (s.pos[1] - me[1]).powi(2) + (s.pos[2] - me[2]).powi(2)).sqrt());
        let mut said: Vec<_> = g.speech.iter().filter(|s| dist(s.speaker) < reach || g.always_subtitles(s.speaker)).collect();
        said.sort_by(|a, b| dist(a.speaker).total_cmp(&dist(b.speaker)));
        said.into_iter()
            .filter_map(|s| {
                let (text, r) = Self::response_text(g, s.info, s.response)?;
                let voice = Self::voice_file(g, voices, s.speaker, s.info, r)?;
                Some(Subtitle { speaker: s.speaker, text, voice, key: ((s.speaker.0 as u64) << 32) ^ ((s.info.0 as u64) << 4) ^ s.response as u64 })
            })
            .collect()
    }

    pub fn subtitle(&self, reach: f32) -> Option<Subtitle> {
        let GameLayer::Running(g, _, voices) = self else { return None };
        let me = g.world.peek(FormId::PLAYER_REF)?.pos;
        let dist = |r: FormId| g.world.peek(r).map_or(f32::MAX, |s| ((s.pos[0] - me[0]).powi(2) + (s.pos[1] - me[1]).powi(2) + (s.pos[2] - me[2]).powi(2)).sqrt());
        let s = g.speech.iter().filter(|s| dist(s.speaker) < reach || g.always_subtitles(s.speaker)).min_by(|a, b| dist(a.speaker).total_cmp(&dist(b.speaker)))?;
        let (text, r) = Self::response_text(g, s.info, s.response)?;
        let voice = Self::voice_file(g, voices, s.speaker, s.info, r)?;
        Some(Subtitle { speaker: s.speaker, text, voice, key: ((s.speaker.0 as u64) << 32) ^ ((s.info.0 as u64) << 4) ^ s.response as u64 })
    }
}

/// The rule of [`GameLayer::talk_leave`].
fn may_leave(line: bool, topic_list: bool, goodbye: bool, no_choices: bool, stuck: bool) -> Result<(), &'static str> {
    match (line, no_choices) {
        (true, _) => Err("a line is being said (X goes on)"),
        (false, true) if stuck => Ok(()),
        (false, true) => Err("the next line is coming"),
        (false, false) if topic_list && !goodbye => Ok(()),
        (false, false) if goodbye => Err("a choice ends it"),
        (false, false) => Err("it wants an answer"),
    }
}

#[cfg(test)]
mod leave_tests {
    use super::may_leave;

    #[test]
    fn a_conversation_is_left_by_an_answer() {
        assert!(may_leave(true, false, false, true, false).is_err(), "never in the middle of a line");
        assert!(may_leave(true, true, false, false, true).is_err());
        assert!(may_leave(false, true, true, false, false).is_err(), "a topic list with a Goodbye");
        assert!(may_leave(false, false, false, false, false).is_err(), "a question");
        assert!(may_leave(false, true, false, false, false).is_ok(), "a topic list without a Goodbye traps nobody");
        assert!(may_leave(false, false, false, true, false).is_err());
        assert!(may_leave(false, false, false, true, true).is_ok(), "one that stands still traps nobody");
    }
}
