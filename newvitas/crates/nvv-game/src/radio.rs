//! The Pip-Boy's radio (`cooked/radio`, made by `nvv-radio`, docs/spec-notes/radio.md).
//!
//! Live (the game layer running, the station's placed reference known): each line the
//! station says is asked of the game as the last one ends (`Radio::update`'s `next`, the
//! game's `radio_next`), so its conditions see the story as it stands: Radio New Vegas's
//! news follows the Courier's deeds, as in the game (its 154 news lines are conditioned on
//! globals and quest variables, FalloutNV.esm, read 2026-12-02). A song is its cooked file
//! (`song` lines), a DJ line its voice in the voice pack.
//!
//! Otherwise each station's cooked run of lines (songs and DJ lines from a new game, each a
//! file and its length, half a second apart), looping.
//!
//! A station runs on whether it is heard or not [design: radio.md §6 "it runs on from then,
//! heard or not"]; tuning in joins the line on the air at the point it has reached (the
//! stream is moved on without decoding, `Mixer::play_stream_from`). A station with a range
//! is heard within it, outside (Black Mountain Radio 50,000 units, Camp Guardian 5,000); the
//! others everywhere. Over the outer part of its range (the `station` line's static %, the
//! game's own figure) it fades evenly into static, all of it at the edge (radio.md §6). While the radio plays, the place's music is turned down (radio.md,
//! audio.md §13.2 item 9).

//!
//! Besides, the radios that stand in the world ([`Receiver`], `radio/receivers.txt`): the
//! caller says which of them is heard ([`Radio::hear_near`]: its station, how loud, from
//! which side) and that station's line on the air plays from there too, the station running on
//! as for the Pip-Boy.

use glam::Vec3;
use nvv_audio::Shared;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Gap between two lines (radio.md §5 "half a second of silence") [design].
const GAP: f32 = 0.5;
pub const RADIO_GAIN: f32 = 0.9;
/// The static at its loudest. Its record holds it 10.13 dB down (0.31; radio.md §2), and so,
/// half way into the fade, a song was still three times as loud as the static over it: Galaxy
/// News Radio could be listened to in Megaton before its dish was up (the player, 2026-12-31).
const STATIC_GAIN: f32 = 0.85;

/// How loud the station is and how loud the static over it, for `hiss` of static: the static
/// comes up fast and the station goes under it, a third of the way in already a struggle.
fn over(hiss: f32) -> (f32, f32) {
    let h = hiss.clamp(0.0, 1.0);
    ((1.0 - h).powf(1.8), STATIC_GAIN * h.powf(0.55))
}

/// A weak signal comes and goes: `hiss` at `clock` seconds, in steps, so the mixer is not
/// asked for a new loudness every frame.
fn wavering(hiss: f32, clock: f64) -> f32 {
    if hiss <= 0.0 || hiss >= 1.0 {
        return hiss;
    }
    let t = clock as f32;
    let w = 0.6 * (t * 1.7).sin() + 0.4 * (t * 4.3 + 1.0).sin();
    let h = hiss + 0.8 * hiss * (1.0 - hiss) * w;
    ((h * 16.0).round() / 16.0).clamp(0.03, 1.0)
}

/// Fallout 3's radio towers: the signal's reference and where its range is measured from,
/// the tower outside (XRDO's position reference). The signals themselves stand in bunkers,
/// and measured from there none was ever in range (device log 2026-12-31).
const TOWERS: [(u32, [f32; 3]); 9] = [
    (0x07_E4B4, [-67884.0, 74068.0, 13819.0]),
    (0x09_3BAB, [67605.0, 79924.0, 14340.0]),
    (0x01_FD0C, [-88966.0, 83419.0, 16264.0]),
    (0x02_362A, [-13986.0, 100689.0, 16022.0]),
    (0x02_A34E, [-42864.0, -15607.0, 14469.0]),
    (0x03_9220, [-103542.0, 40370.0, 15131.0]),
    (0x02_DCB6, [64248.0, 29831.0, 12715.0]),
    (0x03_D75B, [-79114.0, -52306.0, 17218.0]),
    (0x03_E920, [-95373.0, -11090.0, 16855.0]),
];
/// The static's own sound (`nvv-radio` copies the game's); without it one is made.
const STATIC_FILE: &str = "radio/static.wav";
/// A live station with nothing to say asks again after this many seconds [design].
const RETRY: f64 = 10.0;
/// Lines a live station may move on by in one frame (a long frame, a station behind).
const CATCH_UP: usize = 8;

/// A line the game gives a live station: its parts in turn, each a file (under the cooked
/// folder, or `pak:<part>:<offset>:<length>` in the voice pack; None: silent for its
/// length), its seconds and gain. `song`: the line is a song, its file the cooked one.
#[derive(Clone, Debug, Default)]
pub struct LiveLine {
    pub info: u32,
    pub song: bool,
    pub parts: Vec<(Option<String>, f32, f32)>,
}

impl LiveLine {
    fn seconds(&self) -> f32 {
        self.parts.iter().map(|p| p.1).sum()
    }
}

struct Live {
    line: LiveLine,
    /// Counts the station's lines (tells a line said again from the one before).
    seq: u64,
    started: f64,
}

pub struct Station {
    pub edid: String,
    pub name: String,
    pub pos: Vec3,
    /// Heard within this distance; 0: everywhere.
    pub radius: f32,
    /// The part of `radius`, at its edge, over which static is heard (0 to 1).
    pub static_part: f32,
    /// The station's placed reference (0: unknown, the cooked loop plays).
    pub reference: u32,
    /// The worldspace it stands in (`world` lines; 0: an interior, or an older cook).
    pub world: u32,
    /// The map family it is heard on (the caller's, from `world`): None, every one.
    pub family: Option<u32>,
    /// The map an indoor station is heard on, as the cooker worked it out from its plugin
    /// (`family` lines; 0: none given, the caller decides).
    pub cooked_family: u32,
    lines: Vec<(String, f32, f32)>,
    /// Start of each line within the loop (seconds).
    starts: Vec<f32>,
    total: f32,
    /// Where in its loop the station was at the game's start [design: spread apart].
    offset: f32,
    live: Option<Live>,
    /// When a live station with nothing to say asks again.
    retry: f64,
    /// The line a loaded save had on the air: the programme goes on after it.
    resume: Option<u32>,
    /// The next line, given and begun by the game, still being looked up ([`Next::Later`]).
    upcoming: Option<u32>,
    /// Not on the Pip-Boy's dial: only radios of the world play it.
    pub hidden: bool,
    /// Saying a conversation a script started (`StartRadioConversation`, played by the
    /// caller): its programme waits until it is over.
    held: bool,
}

impl Station {
    /// The line on the air `t` seconds into the game, and how far into it (None in a gap).
    pub fn at(&self, t: f64) -> (usize, Option<f32>) {
        if self.total <= 0.0 {
            return (0, None);
        }
        let x = ((t + self.offset as f64) % self.total as f64) as f32;
        let i = self.starts.partition_point(|&s| s <= x).saturating_sub(1);
        let into = x - self.starts[i];
        (i, (into < self.lines[i].1).then_some(into))
    }

    /// The live line's part on the air at `t` and how far into it (None in a gap or with no
    /// line).
    fn live_at(&self, t: f64) -> Option<(u64, usize, f32)> {
        let l = self.live.as_ref()?;
        let mut into = (t - l.started) as f32;
        for (k, p) in l.line.parts.iter().enumerate() {
            if into < p.1 {
                return Some((l.seq, k, into.max(0.0)));
            }
            into -= p.1;
        }
        None
    }
}

/// A station's next line, as the game gives it.
pub enum Next {
    Line(LiveLine),
    /// It has nothing to say now.
    Nothing,
    /// This one, not to be played yet (its voices are being looked up): ask again next frame.
    Later(u32),
}

/// A kind of radio that stands in the world: the station it plays, heard whole within `min`
/// units and not past `max`; `on`: from the start (one nobody can switch).
#[derive(Clone, Debug, PartialEq)]
pub struct Receiver {
    pub station: String,
    pub min: f32,
    pub max: f32,
    pub on: bool,
}

/// `receivers.txt`: the kinds by their base form, and the stations (reference, EDID, name)
/// the Pip-Boy does not list.
pub fn receivers(text: &str) -> (HashMap<u32, Receiver>, Vec<(u32, String, String)>) {
    let (mut kinds, mut stations) = (HashMap::new(), Vec::new());
    for l in text.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        let id = f.get(1).and_then(|x| u32::from_str_radix(x, 16).ok());
        match (f.first().copied(), id) {
            (Some("receiver"), Some(id)) if f.len() >= 6 => {
                let n = |i: usize, or: f32| f[i].parse::<f32>().unwrap_or(or);
                kinds.insert(id, Receiver { station: f[2].to_string(), min: n(3, 150.0), max: n(4, 1800.0), on: f[5] == "1" });
            }
            (Some("station"), Some(id)) if f.len() >= 3 => stations.push((id, f[2].to_string(), f[3..].join(" "))),
            _ => {}
        }
    }
    (kinds, stations)
}

/// Something that plays a station's line on the air: the part playing (station, line, part)
/// and its mixer id, filled in by the worker that reads it.
#[derive(Default)]
struct Channel {
    line: Option<(usize, u64, usize)>,
    id: Arc<Mutex<Option<u32>>>,
    generation: Arc<Mutex<u32>>,
    /// The gain of the part playing.
    gain: f32,
}

/// The radio of the world that is heard: its station, its gain and side, and what the mixer
/// was last given.
struct Near {
    station: usize,
    gain: f32,
    pan: f32,
    set: (f32, f32),
}

/// Asks the game for a station's next line: (its placed reference, the line it said last).
pub type NextLine<'a> = &'a mut dyn FnMut(u32, Option<u32>) -> Next;

pub struct Radio {
    pub stations: Vec<Station>,
    /// The songs a live station may play, by line: (file, seconds, gain).
    songs: HashMap<u32, (String, f32, f32)>,
    /// Lines for the log since the last [`Radio::take_notes`] (the songs live stations pick).
    notes: Vec<String>,
    mixer: Shared,
    dir: PathBuf,
    /// Seconds since the game started.
    clock: f64,
    pub tuned: Option<usize>,
    /// The map family the player is on (the caller's): a station of another is not heard
    /// (Galaxy News Radio in the Capital Wasteland, the Mojave's stations in the Mojave).
    pub family: u32,
    /// The Pip-Boy's own, and the radio of the world that is heard.
    main: Channel,
    beside: Channel,
    near: Option<Near>,
    /// The static the Pip-Boy was last set for, and the static's sound (read or made on a
    /// worker) and its mixer id while it is heard.
    hiss: f32,
    noise: Arc<Mutex<Option<Arc<nvv_audio::Sound>>>>,
    noise_asked: bool,
    noise_id: Option<u32>,
    /// The static of the radio of the world that is heard, and its loudness and side as set.
    near_noise: Option<u32>,
    near_set: (f32, f32),
}

/// Two seconds of radio static: noise with its top and bottom taken off, wandering a little
/// in loudness, that loops without a seam.
fn made_static() -> nvv_audio::Sound {
    const RATE: usize = 22_050;
    let n = RATE * 2;
    let mut seed = 0x2545_F491u32;
    let white: Vec<f32> = (0..n)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 * 2.0 - 1.0
        })
        .collect();
    let (mut low, mut slow) = (0.0f32, 0.0f32);
    let mut data = vec![0i16; n];
    // Twice round, so the filters end as they began.
    for i in 0..2 * n {
        low += (white[i % n] - low) * 0.55;
        slow += (low - slow) * 0.03;
        let t = (i % n) as f32 / n as f32 * std::f32::consts::TAU;
        let level = 0.75 + 0.15 * (t * 3.0).sin() + 0.10 * (t * 7.0).sin();
        data[i % n] = ((low - slow) * level * 16_000.0).clamp(-32_000.0, 32_000.0) as i16;
    }
    nvv_audio::Sound { rate: RATE as u32, channels: 1, data }
}

impl Radio {
    pub fn parse(text: &str, dir: &Path, mixer: Shared) -> Radio {
        let mut stations: Vec<Station> = Vec::new();
        let mut songs = HashMap::new();
        let mut alts: Vec<(usize, u32, u32, Vec3, f32, Option<f32>)> = Vec::new();
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.first().copied() {
                Some("station") if f.len() >= 9 => {
                    let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                    stations.push(Station {
                        edid: f[2].to_string(),
                        name: f[8..].join(" "),
                        pos: Vec3::new(n(3), n(4), n(5)),
                        radius: n(6),
                        static_part: (n(7) / 100.0).clamp(0.0, 1.0),
                        reference: 0,
                        world: 0,
                        family: None,
                        cooked_family: 0,
                        lines: Vec::new(),
                        starts: Vec::new(),
                        total: 0.0,
                        offset: 0.0,
                        live: None,
                        retry: 0.0,
                        resume: None,
                        upcoming: None,
                        hidden: false,
                        held: false,
                    });
                }
                Some("line") if f.len() >= 5 => {
                    if let (Some(s), Ok(secs)) = (stations.last_mut(), f[3].parse::<f32>()) {
                        s.starts.push(s.total);
                        s.total += secs + GAP;
                        s.lines.push((f[2].to_string(), secs, f[4].parse().unwrap_or(1.0)));
                    }
                }
                // `ref <n> <reference, hex>`: the station's placed reference.
                Some("ref") if f.len() >= 3 => {
                    if let (Some(s), Ok(r)) = (f[1].parse::<usize>().ok().and_then(|n| stations.get_mut(n)), u32::from_str_radix(f[2], 16)) {
                        s.reference = r;
                    }
                }
                // `alt <n> <reference> <worldspace> <x> <y> <z> <radius> [<static %>]`: station
                // n placed again (made a station of its own below, the same programme). An
                // older cook gives no static: as much as the first placing's.
                Some("alt") if f.len() >= 8 => {
                    if let (Ok(n), Ok(r), Ok(w)) = (f[1].parse::<usize>(), u32::from_str_radix(f[2], 16), u32::from_str_radix(f[3], 16)) {
                        let v = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                        alts.push((n, r, w, Vec3::new(v(4), v(5), v(6)), v(7), f.get(8).and_then(|s| s.parse::<f32>().ok()).map(|p| (p / 100.0).clamp(0.0, 1.0))));
                    }
                }
                // `world <n> <worldspace, hex>`: where station n stands (0 indoors).
                Some("world") if f.len() >= 3 => {
                    if let (Some(s), Ok(w)) = (f[1].parse::<usize>().ok().and_then(|n| stations.get_mut(n)), u32::from_str_radix(f[2], 16)) {
                        s.world = w;
                    }
                }
                // `family <n> <worldspace, hex>`: the map station n, placed indoors, is heard on.
                Some("family") if f.len() >= 3 => {
                    if let (Some(s), Ok(w)) = (f[1].parse::<usize>().ok().and_then(|n| stations.get_mut(n)), u32::from_str_radix(f[2], 16)) {
                        s.cooked_family = w;
                    }
                }
                // `song <line, hex> <file> <seconds> <gain>`.
                Some("song") if f.len() >= 5 => {
                    if let (Ok(info), Ok(secs)) = (u32::from_str_radix(f[1], 16), f[3].parse::<f32>()) {
                        songs.insert(info, (f[2].to_string(), secs, f[4].parse().unwrap_or(1.0)));
                    }
                }
                _ => {}
            }
        }
        // Each other placing: a copy of its station with that reference, place and range
        // (the Pip-Boy lists one of a name: the one heard and enabled).
        for (n, r, w, pos, radius, hiss) in alts {
            if let Some(src) = stations.get(n) {
                let c = Station {
                    edid: src.edid.clone(),
                    name: src.name.clone(),
                    pos,
                    radius,
                    static_part: hiss.unwrap_or(src.static_part),
                    reference: r,
                    world: w,
                    family: None,
                    cooked_family: if w == 0 { src.cooked_family } else { 0 },
                    lines: src.lines.clone(),
                    starts: src.starts.clone(),
                    total: src.total,
                    offset: 0.0,
                    live: None,
                    retry: 0.0,
                    resume: None,
                    upcoming: None,
                    hidden: false,
                    held: false,
                };
                stations.push(c);
            }
        }
        for s in stations.iter_mut().filter(|s| s.world == 0 && s.name.starts_with("Radio Signal")) {
            if let Some((_, at)) = TOWERS.iter().find(|t| t.0 == s.reference & 0x00FF_FFFF) {
                s.pos = Vec3::from(*at);
            }
        }
        for (k, s) in stations.iter_mut().enumerate() {
            s.offset = (k as f32 * 977.0) % s.total.max(1.0);
        }
        Radio { stations, songs, notes: Vec::new(), mixer, dir: dir.to_path_buf(), clock: 0.0, tuned: None, family: 0, main: Channel::default(), beside: Channel::default(), near: None, hiss: 0.0, noise: Default::default(), noise_asked: false, noise_id: None, near_noise: None, near_set: (0.0, 0.0) }
    }

    /// Reads `radio/stations.txt` under the cooked folder (no stations without it).
    pub fn load(dir: &Path, mixer: Shared) -> Radio {
        let text = std::fs::read_to_string(dir.join("radio").join("stations.txt")).unwrap_or_default();
        Radio::parse(&text, dir, mixer)
    }

    /// The stations heard at `pos` (`outside`: in the worldspace; ranged stations only reach
    /// there).
    pub fn audible(&self, pos: Vec3, outside: bool) -> Vec<usize> {
        (0..self.stations.len()).filter(|&i| self.heard(i, pos, outside)).collect()
    }

    /// Adds the stations of `receivers.txt` the Pip-Boy does not list.
    pub fn add_hidden(&mut self, list: &[(u32, String, String)]) {
        for (reference, edid, name) in list {
            if self.stations.iter().any(|s| s.reference == *reference) {
                continue;
            }
            self.stations.push(Station {
                edid: edid.clone(),
                name: name.clone(),
                pos: Vec3::ZERO,
                radius: 0.0,
                static_part: 0.0,
                reference: *reference,
                world: 0,
                family: None,
                cooked_family: 0,
                lines: Vec::new(),
                starts: Vec::new(),
                total: 0.0,
                offset: 0.0,
                live: None,
                retry: 0.0,
                resume: None,
                upcoming: None,
                hidden: true,
                held: false,
            });
        }
    }

    /// The radio of the world that is heard now: its station, how loud and from which side
    /// (None: none is).
    pub fn hear_near(&mut self, heard: Option<(usize, f32, f32)>) {
        self.near = heard.filter(|h| h.0 < self.stations.len()).map(|(station, gain, pan)| Near {
            station,
            gain,
            pan,
            set: self.near.as_ref().filter(|n| n.station == station).map_or((-1.0, 0.0), |n| n.set),
        });
    }

    /// The station of the radio of the world that is heard.
    pub fn near_station(&self) -> Option<usize> {
        self.near.as_ref().map(|n| n.station)
    }

    fn heard(&self, i: usize, pos: Vec3, outside: bool) -> bool {
        let s = &self.stations[i];
        // One on no dial is heard on its radios only ([`Radio::hear_near`]).
        if s.hidden || s.family.is_some_and(|f| f != self.family) {
            return false;
        }
        // Indoors too, from where the player went in (`pos` is then the last place outside):
        // the Pip-Boy radio plays in interiors in the original; before, a ranged station
        // (Galaxy News Radio's weak signal) went silent at every door (2026-12-10).
        let _ = outside;
        s.radius <= 0.0 || s.pos.truncate().distance(pos.truncate()) <= s.radius
    }

    /// How much of what is heard of station `i` at `pos` is static: none (0) but over the
    /// outer part of its range, evenly up to all of it (1) at the edge.
    pub fn static_at(&self, i: usize, pos: Vec3) -> f32 {
        let Some(s) = self.stations.get(i) else { return 0.0 };
        let band = s.radius * s.static_part;
        if s.radius <= 0.0 || band <= 0.0 {
            return 0.0;
        }
        ((s.pos.truncate().distance(pos.truncate()) - (s.radius - band)) / band).clamp(0.0, 1.0)
    }

    /// Static `hiss` loud is wanted: its sound is read (or made) on a worker, once.
    fn want_static(&mut self, hiss: f32, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        if hiss > 0.0 && !self.noise_asked {
            self.noise_asked = true;
            let (slot, path) = (self.noise.clone(), self.dir.join(STATIC_FILE));
            spawn(Box::new(move || {
                let s = std::fs::read(path).ok().and_then(|b| nvv_audio::decode(b, "wav").ok()).unwrap_or_else(made_static);
                *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(s));
            }));
        }
    }

    /// How much of what a radio of the world plays of station `i` is static, the player at
    /// `pos`: as on the Pip-Boy, and all of it out of a weak station's range (Moriarty's radio
    /// before Galaxy News Radio's dish is up).
    fn near_static(&self, i: usize, pos: Vec3) -> f32 {
        match self.stations.get(i) {
            Some(s) if s.static_part > 0.0 => self.static_at(i, pos),
            _ => 0.0,
        }
    }

    /// The static of the radio of the world that is heard, `loud` and from side `pan` (0: none).
    fn set_near_static(&mut self, loud: f32, pan: f32) {
        let noise = self.noise.lock().unwrap_or_else(|p| p.into_inner()).clone();
        match (self.near_noise, noise) {
            (Some(id), _) if loud <= 0.002 => {
                self.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
                self.near_noise = None;
            }
            (Some(id), _) if (loud - self.near_set.0).abs() > 0.005 || (pan - self.near_set.1).abs() > 0.03 => {
                self.mixer.lock().unwrap_or_else(|p| p.into_inner()).set(id, loud, pan);
                self.near_set = (loud, pan);
            }
            (None, Some(n)) if loud > 0.002 => {
                self.near_noise = Some(self.mixer.lock().unwrap_or_else(|p| p.into_inner()).play_on(n, loud, pan, true, nvv_audio::Volume::Radio));
                self.near_set = (loud, pan);
            }
            _ => {}
        }
    }

    /// The tuned station and the static over it at their loudness for `hiss` of static; the
    /// mixer is asked only when it has changed enough to hear.
    fn set_static(&mut self, hiss: f32, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        self.want_static(hiss, spawn);
        let starting = hiss > 0.0 && self.noise_id.is_none();
        if !starting && (hiss - self.hiss).abs() < 0.02 && (hiss > 0.0) == (self.hiss > 0.0) {
            return;
        }
        let line = *self.main.id.lock().unwrap_or_else(|p| p.into_inner());
        let noise = self.noise.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut m = self.mixer.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(id) = line {
            m.set(id, self.main.gain * RADIO_GAIN * over(hiss).0, 0.0);
        }
        match (self.noise_id, noise) {
            (Some(id), _) if hiss <= 0.0 => {
                m.stop(id);
                self.noise_id = None;
            }
            (Some(id), _) => m.set(id, RADIO_GAIN * over(hiss).1, 0.0),
            (None, Some(n)) if hiss > 0.0 => self.noise_id = Some(m.play_on(n, RADIO_GAIN * over(hiss).1, 0.0, true, nvv_audio::Volume::Radio)),
            _ => {}
        }
        self.hiss = hiss;
    }

    /// Whether station `i` has a cooked programme (a station quiet in a new game has none:
    /// with the game layer it is listed once the game enables it).
    pub fn has_programme(&self, i: usize) -> bool {
        self.stations.get(i).is_some_and(|s| !s.lines.is_empty())
    }

    /// Whether the radio is playing (for the place's music).
    pub fn on(&self) -> bool {
        self.tuned.is_some()
    }

    fn stop_line(&mut self) {
        self.main.stop(&self.mixer);
    }

    /// Tunes to station `i` (None: off).
    pub fn tune(&mut self, i: Option<usize>) {
        self.stop_line();
        if let Some(id) = self.noise_id.take() {
            self.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
        }
        self.hiss = 0.0;
        self.tuned = i.filter(|&i| i < self.stations.len());
    }

    /// The stations (placed references) saying a conversation a script started: it
    /// interrupts the programme's line on the air, whose end script then does not run, and
    /// the programme goes on afresh once it is over (NVForever radio.md §5, GECK wiki
    /// StartRadioConversation "interrupt the broadcast with the new conversation").
    pub fn set_held(&mut self, refs: &[u32]) {
        for i in 0..self.stations.len() {
            let s = &mut self.stations[i];
            let held = s.reference != 0 && refs.contains(&s.reference);
            let starts = held && !s.held;
            if starts {
                s.live = None;
            }
            if !held && s.held {
                s.retry = 0.0;
            }
            s.held = held;
            if starts && self.tuned == Some(i) {
                self.stop_line();
            }
            if starts && self.beside.line.is_some_and(|l| l.0 == i) {
                self.beside.stop(&self.mixer);
            }
        }
    }

    /// The station whose placed reference is `reference`.
    pub fn by_reference(&self, reference: u32) -> Option<usize> {
        (reference != 0).then(|| self.stations.iter().position(|s| s.reference == reference)).flatten()
    }

    /// Each live station's line on the air, by its reference (for the save).
    pub fn on_air(&self) -> Vec<(u32, u32)> {
        self.stations.iter().filter(|s| s.reference != 0).filter_map(|s| Some((s.reference, s.upcoming.or(s.live.as_ref().map(|l| l.line.info)).or(s.resume)?))).collect()
    }

    /// A loaded save's lines on the air: each station goes on after its own.
    pub fn resume(&mut self, on_air: &[(u32, u32)]) {
        for s in self.stations.iter_mut() {
            s.upcoming = None;
            s.resume = on_air.iter().find(|(r, _)| *r == s.reference && s.reference != 0).map(|(_, i)| *i);
        }
    }

    /// The log lines gathered since the last call.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// Live station `i` moves on to the lines the game gives it as the ones on the air end.
    fn advance(&mut self, i: usize, next: NextLine) {
        let clock = self.clock;
        for _ in 0..CATCH_UP {
            let s = &mut self.stations[i];
            let (after, start, seq) = match &s.live {
                Some(l) => (Some(l.line.info), l.started + (l.line.seconds() + GAP) as f64, l.seq + 1),
                None => (s.resume, clock, 0),
            };
            if clock < start || (s.live.is_none() && clock < s.retry) {
                return;
            }
            // Far behind (a long pause): it goes on from now.
            let start = if clock - start > 60.0 { clock } else { start };
            let given = next(s.reference, after);
            if let Next::Later(info) = given {
                s.upcoming = Some(info);
                return;
            }
            // One that was waited for starts as it comes, not cut short by the wait.
            let start = if s.upcoming.take().is_some() { clock } else { start };
            let resumed = s.live.is_none() && s.resume.take().is_some();
            match given {
                Next::Line(mut line) => {
                    if resumed {
                        self.notes.push(format!("radio: {} goes on after line {:08X} (the save's)", self.stations[i].name, after.unwrap_or(0)));
                    }
                    if line.song {
                        line.parts = self.songs.get(&line.info).map(|(f, secs, g)| vec![(Some(f.clone()), *secs, *g)]).unwrap_or_default();
                        // A song the game picked that has no cooked file is skipped at once:
                        // told, so a DJ promising music and none coming shows why.
                        if line.parts.is_empty() {
                            self.notes.push(format!("radio: {} picked song line {:08X}, which has no cooked file (skipped)", self.stations[i].name, line.info));
                        } else {
                            self.notes.push(format!("radio: {} picked song line {:08X} ({:.0} s)", self.stations[i].name, line.info, line.seconds()));
                        }
                    }
                    self.stations[i].live = Some(Live { line, seq, started: start });
                }
                Next::Nothing | Next::Later(_) => {
                    s.live = None;
                    s.retry = clock + RETRY;
                    return;
                }
            }
        }
    }

    /// One frame: the clock moves on; with `next` (the game running) the live stations move
    /// on; the tuned station's line on the air is played (read on a worker, joined where the
    /// station has got to); a ranged station out of reach is lost. Returns a line for the log
    /// when something changes.
    pub fn update(&mut self, dt: f32, pos: Vec3, outside: bool, spawn: &dyn Fn(Box<dyn FnOnce() + Send>), next: Option<NextLine>) -> Option<String> {
        self.clock += dt as f64;
        let live = next.is_some();
        if let Some(next) = next {
            for i in 0..self.stations.len() {
                // A ranged station runs its lines (and their scripts) only within its range:
                // Camp Guardian's lines ShowMessage their words ("Bravo, come in, Bravo"),
                // which filled the corner far from it (2026-12-02).
                // Or while a radio of the world plays it, wherever that stands.
                if self.stations[i].reference != 0 && !self.stations[i].held && (self.heard(i, pos, outside) || self.near_station() == Some(i)) {
                    self.advance(i, next);
                }
            }
        }
        let beside = self.play_near(live, pos, spawn);
        let Some(i) = self.tuned else { return beside };
        if !self.heard(i, pos, outside) {
            let name = self.stations[i].name.clone();
            self.tune(None);
            return Some(format!("radio: {name} lost (out of range)"));
        }
        let hiss = wavering(self.static_at(i, pos), self.clock);
        self.set_static(hiss, spawn);
        let mut ch = std::mem::take(&mut self.main);
        let told = self.play_on(&mut ch, i, live, over(hiss).0, 0.0, spawn);
        self.main = ch;
        told.or(beside)
    }

    /// The radio of the world that is heard plays its station's line on the air, as loud and
    /// from the side it is; the one the Pip-Boy is tuned to is heard on that alone.
    fn play_near(&mut self, live: bool, pos: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<String> {
        let Some((i, gain, pan)) = self.near.as_ref().filter(|n| self.tuned != Some(n.station)).map(|n| (n.station, n.gain, n.pan)) else {
            if self.beside.line.is_some() {
                self.beside.stop(&self.mixer);
            }
            self.set_near_static(0.0, 0.0);
            return None;
        };
        // Its static, between its station's lines too.
        let hiss = wavering(self.near_static(i, pos), self.clock);
        self.want_static(hiss, spawn);
        let (station, noise) = over(hiss);
        self.set_near_static(RADIO_GAIN * noise * gain, pan);
        let gain = gain * station;
        let mut ch = std::mem::take(&mut self.beside);
        let told = self.play_on(&mut ch, i, live, gain, pan, spawn);
        let id = *ch.id.lock().unwrap_or_else(|p| p.into_inner());
        if let (Some(id), Some(n)) = (id, self.near.as_mut()) {
            // The mixer is asked only when it has changed enough to hear.
            let want = (ch.gain * RADIO_GAIN * gain, pan);
            if told.is_some() || (want.0 - n.set.0).abs() > 0.01 || (want.1 - n.set.1).abs() > 0.03 {
                n.set = want;
                self.mixer.lock().unwrap_or_else(|p| p.into_inner()).set(id, want.0, want.1);
            }
        } else if let Some(n) = self.near.as_mut() {
            // Still being read: set once it plays.
            n.set = (-1.0, 0.0);
        }
        self.beside = ch;
        told.map(|t| format!("{t}, on a radio here"))
    }

    /// Station `i`'s line on the air on `ch`, begun `loud` as loud as it is (read on a
    /// worker, joined where the station has got to). A line for the log when another begins.
    fn play_on(&self, ch: &mut Channel, i: usize, live: bool, loud: f32, pan: f32, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) -> Option<String> {
        let s = &self.stations[i];
        let (key, into, file, secs, gain) = if live && s.reference != 0 {
            match s.live_at(self.clock) {
                Some((seq, k, into)) => {
                    let (file, secs, gain) = s.live.as_ref().map(|l| l.line.parts[k].clone()).unwrap_or_default();
                    ((i, seq, k), Some(into), file, secs, gain)
                }
                None => ((i, u64::MAX, 0), None, None, 0.0, 1.0),
            }
        } else {
            let (line, into) = s.at(self.clock);
            let (file, secs, gain) = s.lines.get(line).cloned().unwrap_or_default();
            ((i, line as u64, 0), into, Some(file), secs, gain)
        };
        if ch.line == Some(key) {
            return None;
        }
        let (Some(into), Some(file)) = (into, file) else {
            if ch.line.is_some() {
                ch.stop(&self.mixer);
            }
            return None;
        };
        ch.stop(&self.mixer);
        ch.line = Some(key);
        ch.gain = gain;
        let gain = gain * loud;
        // "pak:<part>:<offset>:<length>": a voice in `voice/voices.<part>` (`nvv-voicepak`).
        let slice = file.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<usize>().ok()?))
        });
        let (path, ext) = match slice {
            Some((part, ..)) => (self.dir.join("voice").join(format!("voices.{part:03}")), "ogg".to_string()),
            None => (self.dir.join(&file), file.rsplit('.').next().unwrap_or("ogg").to_string()),
        };
        let (slot, mixer, gen_now, gens) = (ch.id.clone(), self.mixer.clone(), *ch.generation.lock().unwrap_or_else(|p| p.into_inner()), ch.generation.clone());
        spawn(Box::new(move || {
            // A song read as it plays (`Mixer::prepare_stream_file`); a voice line from the
            // pack (small) read whole.
            let prep = match slice {
                Some((_, off, len)) => crate::sound::read_slice(&path, off, len).and_then(|b| nvv_audio::Mixer::prepare_stream(b.into(), &ext, into).ok()),
                None => nvv_audio::Mixer::prepare_stream_file(&path, &ext, into).ok(),
            };
            // Opened and wound on here, then started under the lock at once.
            let Some(prep) = prep else { return };
            let mut m = mixer.lock().unwrap_or_else(|p| p.into_inner());
            if *gens.lock().unwrap_or_else(|p| p.into_inner()) != gen_now {
                return; // another line by now
            }
            let id = m.add_prepared(prep, gain * RADIO_GAIN, false, nvv_audio::Volume::Radio);
            if pan != 0.0 {
                m.set(id, gain * RADIO_GAIN, pan);
            }
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
        }));
        let what = if live && s.reference != 0 { s.live.as_ref().map_or(String::new(), |l| format!("line {:08X} part {}", l.line.info, key.2)) } else { format!("line {}", key.1) };
        Some(format!("radio: {} {what} ({file}, {secs:.0} s) from {into:.1} s", s.name))
    }
}

impl Channel {
    fn stop(&mut self, mixer: &Shared) {
        *self.generation.lock().unwrap_or_else(|p| p.into_inner()) += 1;
        if let Some(id) = self.id.lock().unwrap_or_else(|p| p.into_inner()).take() {
            mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
        }
        self.line = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "station 0 RadioNewVegasTA 2073 3707 7403 0 0 Radio New Vegas\nline 0 radio/a.ogg 10.0 1.0\nline 0 radio/b.ogg 20.0 1.0\nstation 1 RadioBlackMountainTA 1422 5301 8765 50000 5 Black Mountain Radio\nline 1 radio/c.ogg 5.0 1.0\n";

    #[test]
    fn stations_loop_their_lines_and_have_ranges() {
        let r = Radio::parse(TEXT, Path::new("."), nvv_audio::Mixer::shared());
        assert_eq!(r.stations.len(), 2);
        assert_eq!(r.stations[0].name, "Radio New Vegas");
        let s = &r.stations[0]; // offset 0
        assert_eq!(s.at(3.0), (0, Some(3.0)));
        assert_eq!(s.at(10.2), (0, None), "the gap");
        assert_eq!(s.at(12.0).0, 1);
        assert_eq!(s.at(31.0 + 4.0), (0, Some(4.0)), "it loops after 31 s");
        assert_eq!(r.audible(Vec3::new(1422.0, 40000.0, 0.0), true), vec![0, 1]);
        assert_eq!(r.audible(Vec3::new(1422.0, 60000.0, 0.0), true), vec![0]);
        assert_eq!(r.audible(Vec3::new(1422.0, 5301.0, 0.0), false), vec![0, 1], "indoors too, from where the player went in");
    }

    #[test]
    fn live_stations_ask_the_game_for_each_line_as_the_last_ends() {
        let text = format!("{TEXT}ref 0 0010C0A1\nsong 00000777 radio/song.mp3 30.0 1.0\n");
        let mut r = Radio::parse(&text, Path::new("."), nvv_audio::Mixer::shared());
        assert_eq!(r.stations[0].reference, 0x0010_C0A1);
        assert_eq!(r.stations[1].reference, 0, "no ref: the cooked loop");
        let asked = std::cell::RefCell::new(Vec::new());
        let mut next = |station: u32, after: Option<u32>| {
            asked.borrow_mut().push((station, after));
            Next::Line(match after {
                None => LiveLine { info: 0x100, song: false, parts: vec![(Some("pak:0:0:10".into()), 4.0, 1.0), (None, 2.0, 1.0)] },
                Some(_) => LiveLine { info: 0x777, song: true, parts: Vec::new() },
            })
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(1.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(asked.borrow().as_slice(), &[(0x0010_C0A1, None)]);
        assert_eq!(r.stations[0].live_at(r.clock), Some((0, 0, 0.0)));
        assert_eq!(r.stations[0].live_at(r.clock + 5.0), Some((0, 1, 1.0)), "the second part");
        // The DJ line (6 s) and the gap are over: the song the game names next.
        r.update(6.6, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(asked.borrow().last(), Some(&(0x0010_C0A1, Some(0x100))));
        let l = r.stations[0].live.as_ref().unwrap();
        assert_eq!((l.seq, l.line.parts.len(), l.line.parts[0].1), (1, 1, 30.0), "the song's cooked file and length");
        assert_eq!(asked.borrow().len(), 2, "station 1 has no reference: never asked");
    }

    #[test]
    fn a_ranged_live_station_runs_only_within_its_range() {
        let mut r = Radio::parse(&format!("{TEXT}ref 1 00000BBB\n"), Path::new("."), nvv_audio::Mixer::shared());
        let n = std::cell::Cell::new(0);
        let mut next = |_: u32, _: Option<u32>| {
            n.set(n.get() + 1);
            Next::Line(LiveLine { info: 1, song: false, parts: vec![(None, 1.0, 1.0)] })
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(0.1, Vec3::new(1422.0, 60000.0, 0.0), true, &spawn, Some(&mut next));
        assert_eq!(n.get(), 0, "out of range");
        // In a house within its range too (`pos`: where the player went in).
        r.update(0.1, Vec3::new(1422.0, 40000.0, 0.0), false, &spawn, Some(&mut next));
        assert_eq!(n.get(), 1);
    }

    #[test]
    fn a_live_station_with_nothing_to_say_asks_again_later() {
        let mut r = Radio::parse(&format!("{TEXT}ref 0 00000AAA\n"), Path::new("."), nvv_audio::Mixer::shared());
        let mut n = 0;
        let mut next = |_: u32, _: Option<u32>| {
            n += 1;
            Next::Nothing
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.update(1.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.update(10.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(n, 2);
    }

    #[test]
    fn a_conversation_interrupts_the_programme_which_starts_afresh_after() {
        let mut r = Radio::parse(&format!("{TEXT}ref 0 00000AAA\n"), Path::new("."), nvv_audio::Mixer::shared());
        let asked = std::cell::RefCell::new(Vec::new());
        let mut next = |_: u32, after: Option<u32>| {
            asked.borrow_mut().push(after);
            Next::Line(LiveLine { info: 7, song: false, parts: vec![(None, 5.0, 1.0)] })
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.set_held(&[0xAAA]);
        r.update(20.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(asked.borrow().len(), 1, "held: nothing asked");
        r.set_held(&[]);
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(*asked.borrow(), vec![None, None], "afresh: the interrupted line is not ended");
    }

    #[test]
    fn a_line_looked_up_meanwhile_is_waited_for_and_then_said_whole() {
        let mut r = Radio::parse(&format!("{TEXT}ref 0 00000AAA\n"), Path::new("."), nvv_audio::Mixer::shared());
        let ready = std::cell::Cell::new(false);
        let asked = std::cell::RefCell::new(Vec::new());
        let mut next = |_: u32, after: Option<u32>| {
            asked.borrow_mut().push(after);
            match ready.get() {
                true => Next::Line(LiveLine { info: 9, song: false, parts: vec![(None, 5.0, 1.0)] }),
                false => Next::Later(9),
            }
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        // A save's line: gone on after once, and kept until the next is here.
        r.resume(&[(0xAAA, 4)]);
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert!(r.stations[0].live.is_none());
        assert_eq!(*asked.borrow(), vec![Some(4), Some(4)]);
        assert_eq!(r.on_air(), vec![(0xAAA, 9)], "a save made meanwhile goes on after the line begun");
        ready.set(true);
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(r.stations[0].live_at(r.clock), Some((0, 0, 0.0)), "from its start");
        assert_eq!(r.on_air(), vec![(0xAAA, 9)]);
        assert!(r.take_notes().iter().any(|n| n.contains("goes on after line 00000004")));
        // The one after it, late by two seconds: from its start too.
        ready.set(false);
        r.update(5.6, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.update(2.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        ready.set(true);
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(r.stations[0].live_at(r.clock), Some((1, 0, 0.0)));
    }

    #[test]
    fn a_weak_station_goes_under_its_static_and_a_tower_is_measured_from_outside() {
        let (song, noise) = over(0.5);
        assert!(noise > song * 1.8, "half way: {song} under {noise}");
        assert_eq!(over(0.0), (1.0, 0.0));
        assert!(over(0.64).0 < 0.2, "Megaton's {:?}", over(0.64));
        assert!((0..200).all(|k| (0.03..=1.0).contains(&wavering(0.3, k as f64 * 0.1))));
        assert_eq!((wavering(0.0, 3.0), wavering(1.0, 3.0)), (0.0, 1.0));
        // Papa November's bunker is far from its tower.
        let t = "station 0 FFRadioSignal09 19637 -13066 -1567 6000 100 Radio Signal Papa November\nref 0 0A03E920\nworld 0 00000000\nfamily 0 0A07EA1F\n";
        let r = Radio::parse(t, Path::new("/nowhere"), nvv_audio::Mixer::shared());
        assert_eq!(r.audible(Vec3::new(-95000.0, -11000.0, 16000.0), true), vec![0]);
        assert!(r.audible(Vec3::new(19637.0, -13066.0, 0.0), true).is_empty());
    }

    #[test]
    fn a_station_fades_into_static_toward_the_edge_of_its_range() {
        // 80,000 units with half of it static.
        let text = "station 0 RadioGalaxyNews 0 0 0 80000 50 Galaxy News Radio\nline 0 radio/a.ogg 10.0 1.0\nref 0 00022488\nalt 0 00022489 0007EA1F 0 0 0 0\n";
        let mixer = nvv_audio::Mixer::shared();
        let mut r = Radio::parse(text, Path::new("/nowhere"), mixer.clone());
        let at = |x: f32| Vec3::new(x, 0.0, 0.0);
        assert_eq!([0.0, 40000.0, 60000.0, 80000.0].map(|x| r.static_at(0, at(x))), [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(r.static_at(1, at(79000.0)), 0.0, "the other placing, heard everywhere, is clear");
        // Heard: only while tuned in, only where there is any.
        let spawn = |f: Box<dyn FnOnce() + Send>| f();
        let heard = || mixer.lock().unwrap().count();
        r.update(0.1, at(70000.0), true, &spawn, None);
        assert_eq!(heard(), 0);
        r.tune(Some(0));
        r.update(0.1, at(10000.0), true, &spawn, None);
        assert_eq!(heard(), 0, "close by it is clear");
        r.update(0.1, at(70000.0), true, &spawn, None);
        assert_eq!(heard(), 1);
        assert!((r.hiss - 0.75).abs() < 0.16, "about its place's: {}", r.hiss);
        let mut out = vec![0i16; 9600];
        mixer.lock().unwrap().mix(&mut out);
        assert!(out.iter().any(|s| s.unsigned_abs() > 100));
        r.update(0.1, at(10000.0), true, &spawn, None);
        assert_eq!(heard(), 0);
        r.update(0.1, at(70000.0), true, &spawn, None);
        r.tune(None);
        assert_eq!(heard(), 0, "off with the radio");
    }

    /// A radio that stands in the world plays its station's line from where it is, joins it
    /// where it has got to, falls silent out of earshot, and is not doubled by the Pip-Boy.
    #[test]
    fn a_radio_in_the_world_plays_its_station_from_where_it_stands() {
        let dir = std::env::temp_dir().join(format!("nvv-near-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("radio")).unwrap();
        // Ten seconds of a tone.
        let tone: Vec<i16> = (0..nvv_audio::RATE as usize * 10).flat_map(|i| { let v = ((i as f32 * 0.06).sin() * 12000.0) as i16; [v, v] }).collect();
        std::fs::write(dir.join("radio/a.wav"), nvv_audio::wav_bytes(&tone)).unwrap();
        let (kinds, hidden) = receivers("receiver 000770C5 RadioGalaxyNews 150 1800 0\nreceiver 0A0C4990 HD00HouseRadio 150 1800 1\nstation 0A0C4992 HD00HouseRadio House Radio\n");
        assert_eq!(kinds[&0x770C5], Receiver { station: "RadioGalaxyNews".into(), min: 150.0, max: 1800.0, on: false });
        assert!(kinds[&0x0A0C_4990].on);
        let mixer = nvv_audio::Mixer::shared();
        let mut r = Radio::parse("station 0 RadioGalaxyNews 0 0 0 0 0 Galaxy News Radio\nline 0 radio/a.wav 10.0 1.0\n", &dir, mixer.clone());
        r.add_hidden(&hidden);
        assert_eq!((r.stations.len(), r.audible(Vec3::ZERO, true)), (2, vec![0]), "the house's is on no dial");
        assert_eq!(r.by_reference(0x0A0C_4992), Some(1));
        let spawn = |f: Box<dyn FnOnce() + Send>| f();
        let count = || mixer.lock().unwrap().count();
        // How loud each side is over a tenth of a second (after a first one: the ramp).
        let sides = || {
            let mut out = vec![0i16; nvv_audio::RATE as usize / 10 * 2];
            for _ in 0..2 {
                mixer.lock().unwrap().mix(&mut out);
            }
            [0, 1].map(|s| out.iter().skip(s).step_by(2).map(|v| v.unsigned_abs() as u64).sum::<u64>())
        };
        r.update(1.0, Vec3::ZERO, true, &spawn, None);
        assert_eq!(count(), 0, "nothing near, the Pip-Boy off");
        r.hear_near(Some((0, 1.0, 0.8)));
        let told = r.update(0.1, Vec3::ZERO, true, &spawn, None).unwrap();
        assert!(told.contains("from 1.1 s") && told.ends_with("on a radio here"), "{told}");
        assert_eq!(count(), 1);
        let near = sides();
        assert!(near[1] > near[0] * 2, "from the right: {near:?}");
        // Further, on the other side: quieter.
        r.hear_near(Some((0, 0.2, -0.8)));
        assert_eq!(r.update(0.1, Vec3::ZERO, true, &spawn, None), None, "the same line goes on");
        let far = sides();
        assert!(far[0] > far[1] * 2 && far[0] * 3 < near[1], "{far:?} after {near:?}");
        // The Pip-Boy on the same station: once.
        r.tune(Some(0));
        r.update(0.1, Vec3::ZERO, true, &spawn, None);
        assert_eq!(count(), 1);
        r.tune(None);
        r.update(0.1, Vec3::ZERO, true, &spawn, None);
        assert_eq!(count(), 1);
        r.hear_near(None);
        r.update(0.1, Vec3::ZERO, true, &spawn, None);
        assert_eq!(count(), 0, "out of earshot");
        // One on no dial runs only on its radio.
        let asked = std::cell::Cell::new(0);
        let mut next = |s: u32, _: Option<u32>| {
            assert_eq!(s, 0x0A0C_4992);
            asked.set(asked.get() + 1);
            Next::Line(LiveLine { info: 5, song: false, parts: vec![(Some("radio/a.wav".into()), 10.0, 1.0)] })
        };
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(asked.get(), 0);
        r.hear_near(Some((1, 0.5, 0.0)));
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!((asked.get(), count()), (1, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A radio in the world crackles as the Pip-Boy does while its station is weak, is only
    /// static out of the station's reach, and is clear once the strong signal is on.
    #[test]
    fn a_radio_in_the_world_crackles_while_its_station_is_weak() {
        let text = "station 0 RadioGalaxyNews 0 0 0 80000 40 Galaxy News Radio\nline 0 radio/a.ogg 10.0 1.0\nref 0 0A022488\nalt 0 0A099360 0A07EA1F 0 0 0 0 0\nstation 1 RadioVault101 0 0 0 1 0 Vault 101 PA system\nline 1 radio/b.ogg 10.0 1.0\n";
        let mut r = Radio::parse(text, Path::new("."), nvv_audio::Mixer::shared());
        let strong = r.by_reference(0x0A09_9360).unwrap();
        let at = |x: f32| Vec3::new(x, 0.0, 0.0);
        assert_eq!((r.near_static(0, at(30_000.0)), r.near_static(0, at(48_000.0))), (0.0, 0.0));
        assert!((r.near_static(0, at(72_000.0)) - 0.75).abs() < 1e-4, "about Megaton");
        assert_eq!((r.near_static(0, at(95_000.0)), r.near_static(strong, at(95_000.0))), (1.0, 0.0));
        assert_eq!(r.near_static(1, at(95_000.0)), 0.0, "loudspeakers have no static of their own");
        // Read here at once: the made one.
        let spawn = |f: Box<dyn FnOnce() + Send>| f();
        r.hear_near(Some((0, 0.5, 0.2)));
        r.update(0.1, at(72_000.0), true, &spawn, None);
        assert!(r.near_noise.is_some());
        assert!((r.near_set.0 - RADIO_GAIN * over(wavering(0.75, r.clock)).1 * 0.5).abs() < 0.006 && r.near_set.1 == 0.2);
        // Nearer downtown: less of it; the strong signal, or no radio near: none.
        r.update(0.1, at(52_000.0), true, &spawn, None);
        assert!(r.near_set.0 < 0.2 && r.near_noise.is_some());
        r.hear_near(Some((strong, 0.5, 0.2)));
        r.update(0.1, at(72_000.0), true, &spawn, None);
        assert!(r.near_noise.is_none());
        r.hear_near(Some((0, 0.5, 0.2)));
        r.update(0.1, at(72_000.0), true, &spawn, None);
        assert!(r.near_noise.is_some());
        r.hear_near(None);
        r.update(0.1, at(72_000.0), true, &spawn, None);
        assert!(r.near_noise.is_none());
    }

    #[test]
    fn the_made_static_loops_without_a_seam() {
        let s = made_static();
        assert_eq!(s.seconds(), 2.0);
        let step = |a: i16, b: i16| (a as i32 - b as i32).abs();
        let most = s.data.windows(2).map(|w| step(w[0], w[1])).max().unwrap();
        assert!(step(s.data[0], *s.data.last().unwrap()) <= most);
        let loud = (s.data.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / s.data.len() as f64).sqrt();
        assert!((1500.0..9000.0).contains(&loud), "{loud}");
    }
}
