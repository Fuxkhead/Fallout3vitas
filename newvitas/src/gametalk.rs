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
        Voices { data, dir: cooked.to_path_buf(), lengths: Mutex::new(HashMap::new()), found: Mutex::new(HashMap::new()), pak, idx: Mutex::new(None), parts_here: Mutex::new(HashMap::new()) }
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

    fn look_up(&self, info: FormId, response: usize, voice_type: FormId) -> Option<String> {
        let d = self.data;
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

/// The length of an Ogg Vorbis file: the granule position of its last page over the
/// sample rate of its identification header.
fn ogg_seconds(path: &std::path::Path, start: u64, len: u64) -> Option<f64> {
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut first = [0u8; 64];
    f.read_exact(&mut first).ok()?;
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
        let vt = self.voice_of(speaker_base?)?;
        self.seconds(&self.file(info, response, vt)?)
    }

    fn response_seconds_in_voice(&self, info: FormId, response: usize, voice_type: FormId) -> Option<f64> {
        self.seconds(&self.file(info, response, voice_type)?)
    }
}

impl GameLayer {
    /// The cooked voice file of response `r` (record order) of `info` said by `speaker` (a
    /// reference): in its own voice, else in the line's fixed speaker's.
    fn voice_file(g: &fnv_game::Game<'static>, voices: &Voices, speaker: FormId, info: FormId, r: usize) -> Option<String> {
        let own = g.voice_type_of(speaker).and_then(|vt| voices.file(info, r, vt));
        own.or_else(|| {
            let fixed = g.data.infos.get(&info)?.speaker?;
            voices.file(info, r, voices.voice_of(fixed)?)
        })
    }

    /// The lip pack's key of response `r` of `info` said by `speaker`: in the voice type
    /// whose file `voice_file` plays.
    fn voice_key(g: &fnv_game::Game<'static>, voices: &Voices, speaker: FormId, info: FormId, r: usize) -> Option<u64> {
        let own = g.voice_type_of(speaker).filter(|&vt| voices.file(info, r, vt).is_some());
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

    /// Diagnostic: why `actor`'s GREETING lines were or were not picked when the player
    /// talked to it (NVForever's dialogue debugger, the lines written for this speaker):
    /// Vault 112's greeter Robobrain gave its generic robot line, not its welcome that
    /// hands out the jumpsuit (2026-12-10).
    pub fn explain_greeting(&mut self, actor: u32) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let Some(topic) = g.data.greeting else { return Vec::new() };
        g.explain_topic_text(FormId(actor), Some(FormId::PLAYER_REF), topic, false)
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

    /// Whether actor `r`'s current package is a Sleep package (in a bed, as a rule).
    pub fn package_is_sleep(&mut self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let Some(p) = g.current_package(FormId(r)) else { return false };
        g.package_def(&p).is_some_and(|d| format!("{:?}", d.ty) == "Sleep")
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
            let voice = Self::voice_file(g, voices, c.actor, l.info, r);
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

    /// CIRCLE: the player leaves.
    pub fn talk_end(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.end_dialogue();
        }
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
                let voice = Self::voice_file(g, voices, s.speaker, s.info, r);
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
        let voice = Self::voice_file(g, voices, s.speaker, s.info, r);
        Some(Subtitle { speaker: s.speaker, text, voice, key: ((s.speaker.0 as u64) << 32) ^ ((s.info.0 as u64) << 4) ^ s.response as u64 })
    }
}
