//! New Vitas sound: the game's sound files decoded (Ogg Vorbis voices, WAV effects, MP3
//! music; symphonia) and mixed into one 48 kHz stereo stream. The Vita app feeds the mix to
//! `sceAudioOut` from a thread of its own; the PC tools write it to a WAV file.
//!
//! Short sounds are decoded whole ([`Sound`]) and played as clips; music is decoded as it
//! plays ([`Mixer::play_stream`]). Every playing sound has a gain and a pan that the game
//! may change each frame (3D sounds: [`spatial`]); changes are ramped over one mix call so
//! they do not click.
//!
//! A stream's file is read and decoded ahead of the mix by a thread of its own
//! ([`feed`]), never under the mixer's lock: the mix read the memory card itself, and while
//! a new area streamed in a read took up to 0.9 s, with the game waiting for the lock all
//! that time (each of twelve silent freezes in a device log matched a mix of its length,
//! 2026-12-24). Without that thread ([`Mixer::set_fed`]: the PC's tools and tests) the mix
//! decodes what it needs as it goes.

use std::io::Cursor;
use std::sync::{Arc, Mutex};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// A stream opened outside the mixer ([`Mixer::prepare_stream`]).
pub struct Prepared(Box<Stream>);

/// Output rate (the Vita's main audio port runs at 48 kHz only).
pub const RATE: u32 = 48_000;

/// A decoded sound: interleaved 16-bit samples.
pub struct Sound {
    pub rate: u32,
    pub channels: u16,
    pub data: Vec<i16>,
}

impl Sound {
    pub fn frames(&self) -> usize {
        self.data.len() / self.channels.max(1) as usize
    }

    pub fn seconds(&self) -> f32 {
        self.frames() as f32 / self.rate.max(1) as f32
    }
}

struct Reader {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    rate: u32,
    channels: u16,
}

/// Where a stream's file is: its bytes in memory, or the file itself, read as it plays
/// (music: a battle track read whole, and copied into the stream, asked for 3.7 MiB at once
/// with the heap nearly full and the game stopped, 2026-12-06).
#[derive(Clone)]
enum Src {
    Bytes(Arc<[u8]>),
    File(std::path::PathBuf),
}

impl Src {
    fn media(&self) -> Result<Box<dyn symphonia::core::io::MediaSource>, String> {
        Ok(match self {
            Src::Bytes(b) => Box::new(Cursor::new(ArcBytes(b.clone()))),
            Src::File(p) => Box::new(std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?),
        })
    }
}

fn open(bytes: Arc<[u8]>, ext: &str) -> Result<Reader, String> {
    open_src(&Src::Bytes(bytes), ext)
}

fn open_src(src: &Src, ext: &str) -> Result<Reader, String> {
    let mss = MediaSourceStream::new(src.media()?, Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).map_err(|e| e.to_string())?;
    let format = probed.format;
    let track = format.default_track().ok_or("no audio track")?;
    let decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| e.to_string())?;
    let rate = track.codec_params.sample_rate.ok_or("no sample rate")?;
    let channels = track.codec_params.channels.map_or(1, |c| c.count()) as u16;
    Ok(Reader { track: track.id, format, decoder, rate, channels })
}

impl Reader {
    /// The next decoded packet's samples (interleaved), None at the end.
    fn next(&mut self, out: &mut Vec<i16>) -> Option<()> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(_) => return None,
            };
            if packet.track_id() != self.track {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    let mut sb = SampleBuffer::<i16>::new(buf.capacity() as u64, *buf.spec());
                    sb.copy_interleaved_ref(buf);
                    out.extend_from_slice(sb.samples());
                    return Some(());
                }
                Err(Error::DecodeError(_)) => continue,
                Err(_) => return None,
            }
        }
    }
}

/// `Arc<[u8]>` as a byte slice for a `Cursor` (symphonia wants `AsRef<[u8]> + Send + Sync`).
struct ArcBytes(Arc<[u8]>);

impl AsRef<[u8]> for ArcBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// A sound file's length in seconds, from its packets' lengths (nothing decoded).
pub fn duration(bytes: Arc<[u8]>, ext: &str) -> Option<f32> {
    let mut r = open(bytes, ext).ok()?;
    let mut frames = 0u64;
    while let Ok(p) = r.format.next_packet() {
        if p.track_id() == r.track {
            frames += p.dur;
        }
    }
    (r.rate > 0 && frames > 0).then(|| frames as f32 / r.rate as f32)
}

/// Decodes a whole sound file; `ext` (`ogg`, `wav`, `mp3`) is a hint for the format.
pub fn decode(bytes: Vec<u8>, ext: &str) -> Result<Sound, String> {
    let mut r = open(bytes.into(), ext)?;
    let mut data = Vec::new();
    while r.next(&mut data).is_some() {}
    if data.is_empty() {
        return Err("no samples".into());
    }
    Ok(Sound { rate: r.rate, channels: r.channels, data })
}

/// A sound decoded as it plays (music): a window of decoded samples ahead of the play point.
struct Stream {
    src: Src,
    ext: String,
    reader: Reader,
    buf: Vec<i16>,
    /// Frames of `buf` already played (the rest is ahead).
    start: usize,
}

impl Stream {
    /// Makes sure `need` frames are ahead (fewer at the end of the file).
    fn fill(&mut self, need: usize, looping: bool) {
        let ch = self.reader.channels.max(1) as usize;
        if self.start > 0 {
            self.buf.drain(..self.start * ch);
            self.start = 0;
        }
        while self.buf.len() / ch < need {
            if self.reader.next(&mut self.buf).is_none() && !self.restart(looping) {
                return;
            }
        }
    }

    /// The decoded samples not played yet, taken.
    fn take_ready(&mut self) -> Vec<i16> {
        let ch = self.reader.channels.max(1) as usize;
        let mut b = std::mem::take(&mut self.buf);
        b.drain(..(self.start * ch).min(b.len()));
        self.start = 0;
        b
    }

    /// Passes over `owed` frames, then decodes `want` (0: only what the place it came to
    /// left): the samples, and whether the file is over.
    fn serve(&mut self, owed: usize, want: usize, looping: bool) -> (Vec<i16>, bool) {
        if owed > 0 && !self.skip(owed, looping) {
            return (self.take_ready(), true);
        }
        if want > 0 {
            self.fill(want, looping);
        }
        let ch = self.reader.channels.max(1) as usize;
        let got = self.take_ready();
        let ended = want > 0 && got.len() / ch < want;
        (got, ended)
    }

    /// Back to the start of the file when looping; false at the end otherwise.
    fn restart(&mut self, looping: bool) -> bool {
        if !looping {
            return false;
        }
        match open_src(&self.src, &self.ext) {
            Ok(r) if r.channels == self.reader.channels => {
                self.reader = r;
                true
            }
            _ => false,
        }
    }

    /// Moves `n` frames on without decoding them, where it can (a silent stream keeping its
    /// place, music layers being stems of one length): whole packets are passed over by
    /// their length, the one the new place falls in is decoded after a decoder reset (its
    /// first frames may be off; the stream is silent while skipping). False at the end.
    fn skip(&mut self, mut n: usize, looping: bool) -> bool {
        let ch = self.reader.channels.max(1) as usize;
        let ahead = self.buf.len() / ch - self.start;
        if ahead >= n {
            self.start += n;
            return true;
        }
        n -= ahead;
        self.buf.clear();
        self.start = 0;
        let mut reset = true;
        loop {
            let packet = match self.reader.format.next_packet() {
                Ok(p) => p,
                Err(_) => {
                    if !self.restart(looping) {
                        return false;
                    }
                    reset = false; // a fresh decoder
                    continue;
                }
            };
            if packet.track_id() != self.reader.track {
                continue;
            }
            let dur = packet.dur as usize;
            if dur > n || dur == 0 {
                if reset {
                    self.reader.decoder.reset();
                }
                if let Ok(buf) = self.reader.decoder.decode(&packet) {
                    let mut sb = SampleBuffer::<i16>::new(buf.capacity() as u64, *buf.spec());
                    sb.copy_interleaved_ref(buf);
                    self.buf.extend_from_slice(sb.samples());
                }
                self.start = n.min(self.buf.len() / ch);
                return true;
            }
            n -= dur;
        }
    }
}

/// A stream as the mixer plays it: samples decoded ahead, and the decoder, which is away
/// while [`feed`] works on it.
struct Fed {
    rate: u32,
    channels: u16,
    /// Decoded samples; the first `from` frames of them are played.
    ready: Vec<i16>,
    from: usize,
    decoder: Option<Box<Stream>>,
    /// Frames to pass over before the next are decoded: a silent stream keeping its place,
    /// or music that ran dry and stays in time with its other layers.
    owed: usize,
    /// Nothing comes after `ready`.
    ended: bool,
    /// Heard in the last mix (a silent one is not decoded ahead).
    heard: bool,
}

/// Samples kept decoded ahead of the mix, in seconds: more than the longest the card has
/// been seen to hold a read up (1.2 s).
const AHEAD: f32 = 2.0;
/// Decoded at a time by [`feed`], in seconds, so one stream does not keep another waiting.
const FEED: f32 = 0.25;
/// A stream is started with this much decoded (seconds), off the lock.
const START: f32 = 0.5;

impl Fed {
    fn new(mut st: Box<Stream>) -> Fed {
        let (rate, channels) = (st.reader.rate, st.reader.channels.max(1));
        let ready = st.take_ready();
        Fed { rate, channels, ready, from: 0, decoder: Some(st), owed: 0, ended: false, heard: true }
    }

    /// Without a feeding thread: what is owed passed over and `need` frames made ready.
    fn serve_here(&mut self, need: usize, looping: bool) {
        if self.ended || (self.owed == 0 && self.ahead() >= need) {
            return;
        }
        let Some(mut st) = self.decoder.take() else { return };
        let owed = std::mem::take(&mut self.owed);
        let want = need.saturating_sub(self.ahead());
        let (samples, ended) = st.serve(owed, want, looping);
        self.give(samples, ended);
        self.decoder = Some(st);
    }

    fn ahead(&self) -> usize {
        self.ready.len() / self.channels as usize - self.from
    }

    /// Passes over `n` frames without playing them.
    fn pass(&mut self, n: usize) {
        let now = n.min(self.ahead());
        self.from += now;
        self.owed += n - now;
    }

    /// Takes back samples decoded for it (`ended`: the file is over): those owed since are
    /// passed over.
    fn give(&mut self, samples: Vec<i16>, ended: bool) {
        let ch = self.channels as usize;
        if self.from > 0 {
            self.ready.drain(..self.from * ch);
            self.from = 0;
        }
        if self.ready.is_empty() {
            self.ready = samples;
        } else {
            // (To the size wanted, not doubled: the heap has few big pieces.)
            self.ready.reserve_exact(samples.len());
            self.ready.extend_from_slice(&samples);
        }
        let owed = std::mem::take(&mut self.owed);
        self.pass(owed);
        self.ended = ended;
        if ended {
            self.owed = 0;
        }
    }
}

enum Body {
    Clip(Arc<Sound>),
    Stream(Box<Fed>),
}

/// Decodes on for one of `mixer`'s streams, the one with the least ahead, without holding
/// the mixer meanwhile. False when none wants any now. For a thread that does nothing else.
pub fn feed(mixer: &Shared) -> bool {
    let lock = || mixer.lock().unwrap_or_else(|p| p.into_inner());
    let Some((id, looping, owed, want, mut st)) = lock().take_hungry() else { return false };
    let (samples, ended) = st.serve(owed, want, looping);
    let mut m = lock();
    if let Some(Playing { body: Body::Stream(f), .. }) = m.playing.iter_mut().find(|p| p.id == id) {
        f.give(samples, ended);
        f.decoder = Some(st);
        return true;
    }
    // Stopped meanwhile: its file is closed once the mixer is let go.
    drop(m);
    drop(st);
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Volume {
    Master,
    Effects,
    Footsteps,
    Voice,
    Music,
    Radio,
}

impl Volume {
    pub const ALL: [Self; 6] = [Self::Master, Self::Effects, Self::Footsteps, Self::Voice, Self::Music, Self::Radio];
}

struct Playing {
    id: u32,
    volume: Volume,
    body: Body,
    /// Position in source frames (fractional: resampling).
    pos: f64,
    looping: bool,
    /// Left and right gain wanted, and those of the last mix (ramped between).
    target: [f32; 2],
    current: [f32; 2],
}

/// The sounds playing and their mix.
pub struct Mixer {
    playing: Vec<Playing>,
    next_id: u32,
    volumes: [f32; Volume::ALL.len()],
    /// Scratch for one mix call (f32 stereo).
    acc: Vec<f32>,
    /// The world's time rate (1 normal): the world's sounds play that much slower and
    /// lower, as the original's slow motion (the death camera's time ×0.5); music and the
    /// radio keep theirs.
    speed: f32,
    /// The world's sound effects (all but music, the radio and voices) faded to this, 0 to
    /// 1, by a script (Fallout 3's FadeSFX), over the user's volumes.
    sfx_fade: f32,
    /// One sound heard alone (a film's track): the rest silent meanwhile, keeping their
    /// places. `Some(0)`: all silent (a film before its track starts).
    solo: Option<u32>,
    /// A thread feeds the streams ([`feed`]).
    fed: bool,
    /// Mixes that found a heard stream with nothing decoded since the last [`Mixer::take_dry`].
    dry: u32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self { playing: Vec::new(), next_id: 1, volumes: [1.0; Volume::ALL.len()], acc: Vec::new(), speed: 1.0, sfx_fade: 1.0, solo: None, fed: false, dry: 0 }
    }
}

/// A mixer shared between the game (which starts and moves sounds) and the output thread.
pub type Shared = Arc<Mutex<Mixer>>;

/// Gain of each side for a pan in -1 (left) .. 1 (right), constant power.
fn sides(gain: f32, pan: f32) -> [f32; 2] {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    [gain * a.cos(), gain * a.sin()]
}

impl Mixer {
    pub fn new() -> Mixer {
        Self::default()
    }

    pub fn shared() -> Shared {
        Arc::new(Mutex::new(Mixer::new()))
    }

    /// A thread runs [`feed`] over and over from now on: the mix itself decodes nothing.
    pub fn set_fed(&mut self, fed: bool) {
        self.fed = fed;
    }

    /// The mixes since the last call that had nothing decoded of a stream being heard.
    pub fn take_dry(&mut self) -> u32 {
        std::mem::take(&mut self.dry)
    }

    /// The stream that wants decoding most, its decoder taken: (id, looping, frames to pass
    /// over, frames to decode, the decoder).
    fn take_hungry(&mut self) -> Option<(u32, bool, usize, usize, Box<Stream>)> {
        let mut best: Option<(f32, usize)> = None;
        for (k, p) in self.playing.iter().enumerate() {
            let Body::Stream(f) = &p.body else { continue };
            if f.decoder.is_none() || f.ended {
                continue;
            }
            let rate = f.rate.max(1) as f32;
            let ahead = f.ahead() as f32 / rate;
            // One not heard is only moved on, now and then; about to be heard, it is decoded.
            let wanted = if f.heard || p.target != [0.0; 2] { ahead < AHEAD } else { f.owed as f32 / rate > FEED };
            if wanted && best.is_none_or(|b| ahead < b.0) {
                best = Some((ahead, k));
            }
        }
        let p = &mut self.playing[best?.1];
        let (id, looping, audible) = (p.id, p.looping, p.target != [0.0; 2]);
        let Body::Stream(f) = &mut p.body else { return None };
        let want = if f.heard || audible { (f.rate as f32 * FEED) as usize } else { 0 };
        Some((id, looping, std::mem::take(&mut f.owed), want, f.decoder.take()?))
    }

    /// The world's time rate for its sounds ([`Mixer::speed`]), 0.1 to 1.
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.1, 1.0);
    }

    /// Only sound `id` heard (`Some(0)`: none), or all again (`None`): a film's track over
    /// a silent world (the music, the radio and the place's sounds played under Fallout 3's
    /// opening films, 2026-12-13).
    pub fn set_solo(&mut self, id: Option<u32>) {
        self.solo = id;
    }

    /// The world's sound effects at `fade` (0 silent, 1 as set): FadeSFX.
    pub fn set_sfx_fade(&mut self, fade: f32) {
        self.sfx_fade = fade.clamp(0.0, 1.0);
    }

    pub fn set_volume(&mut self, volume: Volume, gain: f32) {
        self.volumes[volume as usize] = gain.clamp(0.0, 1.0);
    }

    fn add(&mut self, body: Body, gain: f32, pan: f32, looping: bool, volume: Volume) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let s = sides(gain, pan);
        let faded = if matches!(volume, Volume::Effects | Volume::Footsteps) { self.sfx_fade } else { 1.0 };
        let volume_gain = self.volumes[Volume::Master as usize] * self.volumes[volume as usize] * faded;
        self.playing.push(Playing { id, volume, body, pos: 0.0, looping, target: s, current: s.map(|x| x * volume_gain) });
        id
    }

    /// Starts a decoded sound; returns its id.
    pub fn play(&mut self, sound: Arc<Sound>, gain: f32, pan: f32, looping: bool) -> u32 {
        self.play_on(sound, gain, pan, looping, Volume::Effects)
    }

    pub fn play_on(&mut self, sound: Arc<Sound>, gain: f32, pan: f32, looping: bool, volume: Volume) -> u32 {
        self.add(Body::Clip(sound), gain, pan, looping, volume)
    }

    /// Opens a stream (and passes `seconds` into it) without the mixer: the work that held the
    /// mixer's lock for 50-160 ms on the Vita, the audio thread waiting (observed 2026-11-28:
    /// a late buffer on each battle music start and radio tune). [`Mixer::add_prepared`]
    /// then starts it at once.
    pub fn prepare_stream(bytes: Arc<[u8]>, ext: &str, seconds: f32) -> Result<Prepared, String> {
        Mixer::prepare_src(Src::Bytes(bytes), ext, seconds)
    }

    /// [`Mixer::prepare_stream`] for a file read as it plays: none of it held whole in
    /// memory (music, the radio's songs).
    pub fn prepare_stream_file(path: &std::path::Path, ext: &str, seconds: f32) -> Result<Prepared, String> {
        Mixer::prepare_src(Src::File(path.to_path_buf()), ext, seconds)
    }

    fn prepare_src(src: Src, ext: &str, seconds: f32) -> Result<Prepared, String> {
        let reader = open_src(&src, ext)?;
        let frames = (seconds.max(0.0) * reader.rate as f32) as usize;
        let mut st = Stream { src, ext: ext.to_string(), reader, buf: Vec::new(), start: 0 };
        if frames > 0 && !st.skip(frames, false) {
            return Err("past the end".into());
        }
        let first = (st.reader.rate as f32 * START) as usize;
        st.fill(first, false);
        Ok(Prepared(Box::new(st)))
    }

    /// Starts a stream made by [`Mixer::prepare_stream`]; returns its id.
    pub fn add_prepared(&mut self, p: Prepared, gain: f32, looping: bool, volume: Volume) -> u32 {
        self.add(Body::Stream(Box::new(Fed::new(p.0))), gain, 0.0, looping, volume)
    }

    /// Starts a sound decoded as it plays (music); `ext` as for [`decode`].
    pub fn play_stream(&mut self, bytes: Arc<[u8]>, ext: &str, gain: f32, looping: bool) -> Result<u32, String> {
        let reader = open(bytes.clone(), ext)?;
        Ok(self.add(Body::Stream(Box::new(Fed::new(Box::new(Stream { src: Src::Bytes(bytes), ext: ext.to_string(), reader, buf: Vec::new(), start: 0 })))), gain, 0.0, looping, Volume::Effects))
    }

    /// Starts a stream `seconds` into the file (tuning in to a radio station mid-song): the
    /// packets before are passed over by their length, not decoded.
    pub fn play_stream_from(&mut self, bytes: Arc<[u8]>, ext: &str, gain: f32, seconds: f32) -> Result<u32, String> {
        let reader = open(bytes.clone(), ext)?;
        let frames = (seconds.max(0.0) * reader.rate as f32) as usize;
        let mut st = Stream { src: Src::Bytes(bytes), ext: ext.to_string(), reader, buf: Vec::new(), start: 0 };
        if frames > 0 && !st.skip(frames, false) {
            return Err("past the end".into());
        }
        Ok(self.add(Body::Stream(Box::new(Fed::new(Box::new(st)))), gain, 0.0, false, Volume::Effects))
    }

    /// Changes a playing sound's gain and pan (ramped over the next mix).
    pub fn set(&mut self, id: u32, gain: f32, pan: f32) {
        if let Some(p) = self.playing.iter_mut().find(|p| p.id == id) {
            p.target = sides(gain, pan);
        }
    }

    pub fn stop(&mut self, id: u32) {
        self.playing.retain(|p| p.id != id);
    }

    pub fn is_playing(&self, id: u32) -> bool {
        self.playing.iter().any(|p| p.id == id)
    }

    pub fn count(&self) -> usize {
        self.playing.len()
    }

    /// Mixes the next `out.len() / 2` frames (interleaved stereo at [`RATE`]).
    pub fn mix(&mut self, out: &mut [i16]) {
        let frames = out.len() / 2;
        self.acc.clear();
        self.acc.resize(frames * 2, 0.0);
        let acc = &mut self.acc;
        let volumes = self.volumes;
        let speed = self.speed as f64;
        let sfx_fade = self.sfx_fade;
        let solo = self.solo;
        let fed = self.fed;
        let dry = &mut self.dry;
        self.playing.retain_mut(|p| {
            let (rate, channels) = match &p.body {
                Body::Clip(s) => (s.rate, s.channels as usize),
                Body::Stream(s) => (s.rate, s.channels as usize),
            };
            let slowed = !matches!(p.volume, Volume::Music | Volume::Radio);
            let step = rate as f64 / RATE as f64 * if slowed { speed } else { 1.0 };
            // The source frames this call reads: from the play point to past the last.
            let need = (p.pos + step * frames as f64).ceil() as usize + 2;
            let clip = matches!(p.body, Body::Clip(_));
            let faded = if matches!(p.volume, Volume::Effects | Volume::Footsteps) { sfx_fade } else { 1.0 };
            let volume = match solo {
                // The solo sound at the master volume alone (a script's FadeSFX not on it).
                Some(id) if id == p.id => volumes[Volume::Master as usize],
                Some(_) => 0.0,
                None => volumes[Volume::Master as usize] * volumes[p.volume as usize] * faded,
            };
            let (g0, g1) = (p.current, p.target.map(|x| x * volume));
            // A silent stream keeps its place without being decoded.
            if let (Body::Stream(s), true) = (&mut p.body, g0 == [0.0; 2] && g1 == [0.0; 2]) {
                let to = p.pos + step * frames as f64;
                let n = to.floor() as usize;
                p.pos = to - n as f64;
                s.pass(n);
                s.heard = false;
                if !fed {
                    s.serve_here(0, p.looping);
                }
                return !(s.ended && s.ahead() == 0);
            }
            let alive_after;
            let mut over = true;
            let data: &[i16] = match &mut p.body {
                Body::Clip(s) => &s.data,
                Body::Stream(s) => {
                    // Whole frames played are behind; `pos` is what is left of one.
                    let skip = p.pos.floor() as usize;
                    p.pos -= skip as f64;
                    s.pass(skip);
                    s.heard = true;
                    if !fed {
                        s.serve_here(need - skip, p.looping);
                    }
                    over = s.ended;
                    &s.ready[s.from * s.channels as usize..]
                }
            };
            let total = data.len() / channels.max(1);
            if total == 0 && over {
                return false;
            }
            let mut pos = p.pos;
            let mut ended = false;
            // Frames of this mix a stream had nothing decoded for.
            let mut missing = 0;
            for f in 0..frames {
                let mut i = pos.floor() as usize;
                if !over && i + 1 >= total {
                    missing = frames - f;
                    break;
                }
                if i >= total {
                    if clip && p.looping {
                        pos -= total as f64;
                        i = pos.floor() as usize;
                    } else {
                        ended = true;
                        break;
                    }
                }
                let frac = (pos - i as f64) as f32;
                let j = if i + 1 < total { i + 1 } else if clip && p.looping { 0 } else { i };
                let t = f as f32 / frames as f32;
                let gl = g0[0] + (g1[0] - g0[0]) * t;
                let gr = g0[1] + (g1[1] - g0[1]) * t;
                let sample = |c: usize| {
                    let a = data[i * channels + c] as f32;
                    let b = data[j * channels + c] as f32;
                    a + (b - a) * frac
                };
                let (l, r) = if channels >= 2 { (sample(0), sample(1)) } else { let m = sample(0); (m, m) };
                acc[f * 2] += l * gl;
                acc[f * 2 + 1] += r * gr;
                pos += step;
            }
            if missing > 0 {
                *dry += 1;
                // Music goes on in time (its layers play together), and so does a stream just
                // back from silence; a voice cut short waits for the rest.
                if p.volume == Volume::Music || g0 == [0.0; 2] {
                    pos += step * missing as f64;
                }
            }
            p.pos = pos;
            p.current = g1;
            alive_after = !ended;
            alive_after
        });
        for (o, a) in out.iter_mut().zip(self.acc.iter()) {
            // Soft knee above 3/4 of full scale, so sounds that pile up do not clip: past it
            // the level bends smoothly toward full scale and never reaches it (a hard clip
            // is heard as crackling).
            let x = *a;
            let knee = 24_576.0;
            let room = 32_767.0 - knee;
            let y = if x.abs() <= knee { x } else { x.signum() * (knee + room * ((x.abs() - knee) / room).tanh()) };
            *o = y.clamp(-32768.0, 32767.0) as i16;
        }
    }
}

/// Gain and pan of a sound at `at` heard from `ear` facing `forward` (z up): full volume
/// within `min` units, falling linearly to silence at `max` [hypothesis: a stand-in for the
/// game's attenuation curve].
pub fn spatial(ear: glam::Vec3, forward: glam::Vec3, at: glam::Vec3, min: f32, max: f32) -> (f32, f32) {
    let to = at - ear;
    let d = to.length();
    let gain = if d <= min { 1.0 } else if d >= max { 0.0 } else { 1.0 - (d - min) / (max - min) };
    let right = glam::Vec3::new(forward.y, -forward.x, 0.0).normalize_or_zero();
    let pan = if d > 1.0 { (to / d).dot(right) * 0.8 } else { 0.0 };
    (gain * gain, pan)
}

/// A WAV file (16-bit stereo at [`RATE`]) of interleaved samples, for the PC tests.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 4).to_le_bytes());
    v.extend_from_slice(&4u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, seconds: f32) -> Sound {
        let n = (rate as f32 * seconds) as usize;
        Sound { rate, channels: 1, data: (0..n).map(|i| ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 10000.0) as i16).collect() }
    }

    #[test]
    fn volume_changes_apply_to_a_playing_channel_and_master() {
        let sound = Arc::new(tone(RATE, 0.5));
        let mut mixer = Mixer::new();
        mixer.set_volume(Volume::Music, 0.0);
        let id = mixer.play_on(sound.clone(), 1.0, 0.0, true, Volume::Music);
        let mut buffer = [0; 512];
        mixer.mix(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0));

        mixer.play(sound, 0.25, 0.0, false);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().any(|&sample| sample != 0), "effects remain audible");
        mixer.set_volume(Volume::Master, 0.0);
        mixer.set_volume(Volume::Music, 1.0);
        mixer.mix(&mut buffer);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0));
        mixer.set_volume(Volume::Master, 1.0);
        mixer.set_volume(Volume::Effects, 0.0);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().any(|&sample| sample != 0));
        assert!(mixer.is_playing(id));
    }

    #[test]
    fn clips_resample_end_and_pan() {
        let mut m = Mixer::new();
        // 0.5 s at 22,050 Hz: 24,000 output frames.
        let id = m.play(Arc::new(tone(22_050, 0.5)), 1.0, -1.0, false);
        let mut out = vec![0i16; 2 * 1000];
        let mut frames = 0;
        let mut right_energy = 0i64;
        while m.is_playing(id) && frames < 100_000 {
            m.mix(&mut out);
            right_energy += out.chunks(2).map(|f| (f[1] as i64).abs()).sum::<i64>();
            frames += 1000;
        }
        assert!((24_000..=25_000).contains(&frames), "{frames}");
        assert!(right_energy < 1000, "panned hard left, right side silent: {right_energy}");
    }

    #[test]
    fn a_silent_stream_keeps_its_place() {
        // 4 s of a slow ramp at 44.1 kHz mono as a WAV stream.
        let n = 44_100 * 4;
        let mono: Vec<i16> = (0..n).map(|i| ((i % 20_000) as i32 - 10_000) as i16).collect();
        let stereo: Vec<i16> = mono.iter().flat_map(|&s| [s, s]).collect();
        let bytes: Arc<[u8]> = wav_bytes(&stereo).into();
        let (mut heard, mut muted) = (Mixer::new(), Mixer::new());
        let a = heard.play_stream(bytes.clone(), "wav", 1.0, true).unwrap();
        let b = muted.play_stream(bytes, "wav", 0.0, true).unwrap();
        let (mut x, mut y) = (vec![0i16; 2000], vec![0i16; 2000]);
        for _ in 0..150 {
            heard.mix(&mut x);
            muted.mix(&mut y);
        }
        assert!(y.iter().all(|&s| s == 0));
        heard.set(a, 1.0, 0.0);
        muted.set(b, 1.0, 0.0);
        heard.mix(&mut x); // the unmuted one ramps up during this call
        muted.mix(&mut y);
        heard.mix(&mut x);
        muted.mix(&mut y);
        assert_eq!(x, y, "the stream that was silent plays from the same place");
    }

    #[test]
    fn a_stream_starts_part_way_in() {
        // Two seconds of a 1 kHz-ish square wave at 48 kHz.
        let samples: Vec<i16> = (0..96_000).map(|i| if (i / 24) % 2 == 0 { 8000 } else { -8000 }).collect();
        let stereo: Vec<i16> = samples.iter().flat_map(|&v| [v, v]).collect();
        let bytes: Arc<[u8]> = wav_bytes(&stereo).into();
        assert!((duration(bytes.clone(), "wav").unwrap() - 2.0).abs() < 0.01);
        let mut m = Mixer::new();
        let id = m.play_stream_from(bytes.clone(), "wav", 1.0, 1.5).unwrap();
        let mut buf = vec![0i16; 2 * 4800];
        let mut mixed = 0;
        while m.is_playing(id) && mixed < 40 {
            m.mix(&mut buf);
            mixed += 1;
        }
        // Half a second left: about five 0.1 s buffers.
        assert!((4..=7).contains(&mixed), "{mixed}");
        assert!(m.play_stream_from(bytes, "wav", 1.0, 5.0).is_err());
    }

    /// Three seconds of a ramp at 44.1 kHz, as a WAV file.
    fn ramp() -> Arc<[u8]> {
        let v: Vec<i16> = (0..44_100 * 3).flat_map(|i| [((i % 20_000) - 10_000) as i16; 2]).collect();
        wav_bytes(&v).into()
    }

    #[test]
    fn a_fed_stream_sounds_as_one_decoded_in_the_mix() {
        for looping in [false, true] {
            let mut alone = Mixer::new();
            let fed: Shared = Default::default();
            fed.lock().unwrap().set_fed(true);
            let a = alone.play_stream(ramp(), "wav", 1.0, looping).unwrap();
            let b = fed.lock().unwrap().play_stream(ramp(), "wav", 1.0, looping).unwrap();
            let (mut x, mut y) = (vec![0i16; 1024], vec![0i16; 1024]);
            for k in 0..600 {
                while feed(&fed) {}
                alone.mix(&mut x);
                fed.lock().unwrap().mix(&mut y);
                assert_eq!(x, y, "mix {k}, looping {looping}");
            }
            assert_eq!(alone.is_playing(a), looping);
            assert_eq!(fed.lock().unwrap().is_playing(b), looping);
            assert_eq!(fed.lock().unwrap().take_dry(), 0);
        }
    }

    #[test]
    fn a_slow_card_holds_up_neither_the_mixer_nor_the_music() {
        let m: Shared = Default::default();
        m.lock().unwrap().set_fed(true);
        let id = m.lock().unwrap().play_stream(ramp(), "wav", 1.0, true).unwrap();
        while feed(&m) {}
        // The decoder is away on a long read: the mixer answers, and plays what is ahead.
        let away = m.lock().unwrap().playing.iter_mut().find_map(|p| match &mut p.body {
            Body::Stream(f) => f.decoder.take(),
            _ => None,
        });
        assert!(away.is_some());
        assert!(!feed(&m), "nothing else to decode meanwhile");
        let mut out = vec![0i16; 1024];
        let mut mixes = 0;
        while m.lock().unwrap().take_dry() == 0 {
            m.lock().unwrap().mix(&mut out);
            mixes += 1;
            assert!(mixes < 1000);
        }
        let ahead = mixes as f32 * 512.0 / RATE as f32;
        assert!(ahead >= AHEAD, "{ahead} s played on");
        // Run dry it is still playing, and goes on once the read is done.
        assert!(m.lock().unwrap().is_playing(id));
        for p in &mut m.lock().unwrap().playing {
            if let Body::Stream(f) = &mut p.body {
                f.decoder = None;
            }
        }
        for p in &mut m.lock().unwrap().playing {
            if let Body::Stream(f) = &mut p.body {
                f.decoder = Some(Box::new(Stream { src: Src::Bytes(ramp()), ext: "wav".into(), reader: open(ramp(), "wav").unwrap(), buf: Vec::new(), start: 0 }));
            }
        }
        while feed(&m) {}
        m.lock().unwrap().mix(&mut out);
        m.lock().unwrap().mix(&mut out);
        assert!(out.iter().any(|&s| s != 0));
        // Stopped while its decoder is away: no fault, and nothing comes back.
        m.lock().unwrap().stop(id);
        for _ in 0..3 {
            m.lock().unwrap().mix(&mut out);
        }
        assert!(!feed(&m));
    }

    #[test]
    fn wav_round_trip() {
        let s: Vec<i16> = (0..9600).map(|i| (i % 200) as i16 * 100).collect();
        let d = decode(wav_bytes(&s), "wav").unwrap();
        assert_eq!((d.rate, d.channels, d.data.len()), (RATE, 2, s.len()));
        assert_eq!(&d.data[..10], &s[..10]);
    }
}
