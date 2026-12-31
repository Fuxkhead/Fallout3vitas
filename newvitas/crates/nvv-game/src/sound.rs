//! The game's sounds on top of `nvv_audio`: the player's shots, creatures' attack, hit and
//! death sounds where they are (`cooked/actors/sounds.txt`, made by `nvv-actors` from the
//! CREA records), and dialogue voices (`cooked/voice`, made by `nvv-dialogue`).
//!
//! Effects are WAV files decoded once and kept: the player's at boot ([`GameSound::preload`]),
//! the others on a worker the first time they are wanted (played as soon as they are
//! decoded; reading and decoding on the main thread cost the Vita 50-160 ms frames, observed
//! 2026-11-28). A voice is Ogg Vorbis decoded on a worker and played when ready.

use glam::Vec3;
use nvv_audio::{Mixer, Shared, Sound, Volume};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A creature sound of one kind: attenuation distances and the files picked from at random.
#[derive(Clone)]
struct Kind {
    min: f32,
    max: f32,
    files: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VoiceState {
    None,
    /// Being decoded (generation, to drop a voice that is no longer wanted).
    Decoding(u32),
    Playing(u32),
    /// Decoded wrong or missing.
    Failed,
}

pub struct GameSound {
    pub mixer: Shared,
    dir: PathBuf,
    cache: Arc<Mutex<HashMap<String, Option<Arc<Sound>>>>>,
    /// The sounds decoded at boot (the player's: steps, the weapon): kept whatever the
    /// cache's budget.
    pinned: Arc<Mutex<std::collections::HashSet<String>>>,
    /// Runs decoding jobs on a worker; None decodes here (the PC examples).
    pub spawn: Option<fn(Box<dyn FnOnce() + Send>)>,
    creatures: HashMap<u32, HashMap<String, Kind>>,
    /// Footstep takes by (material, kind) (`sound/footsteps.txt`).
    footsteps: HashMap<(String, String), Vec<String>>,
    /// The sounds scripts play, by SOUN (`sound/script_sounds.txt`, `nvv-actors --soun`).
    scripted: HashMap<u32, Kind>,
    voice: Arc<Mutex<VoiceState>>,
    /// Lines said by people near the player (not the conversation's): each its own voice,
    /// heard where its speaker stands, all at once and each to its end, as in the original
    /// (one voice for all cut each speaker off at the next, 2026-12-13). By line key.
    near: HashMap<u64, Arc<Mutex<VoiceState>>>,
    /// The sounds that go round while shots keep coming (a flamer's flame, a minigun), by
    /// who fires.
    rounds: HashMap<u32, Round>,
    generation: u32,
    rng: u32,
}

/// A sound going round until its time is up ([`GameSound::go_round`]).
struct Round {
    file: String,
    gain: f32,
    pan: f32,
    /// Seconds it still has; under 0 it is let fade, then stopped.
    left: f32,
    playing: Option<u32>,
}

/// The player among those whose weapons go round (the player's reference).
pub const PLAYER_WHO: u32 = 0x14;

/// Seconds a looping shot sound goes on after its weapon's last shot [NVForever
/// `nvf_play::combat` LOOP_SOUND_HOLD, combat-rules.md §16].
pub const ROUND_HOLD: f32 = 0.25;
/// Seconds it fades before it is stopped (cut at once it clicked).
const ROUND_FADE: f32 = 0.08;

/// Volumes of the kinds of sound [hypothesis: to taste until the game's settings are in].
pub const GUN_GAIN: f32 = 0.45;
pub const CREATURE_GAIN: f32 = 0.9;
pub const VOICE_GAIN: f32 = 1.0;
pub const FOOTSTEP_GAIN: f32 = 0.4;

impl GameSound {
    /// Reads `actors/sounds.txt` under the cooked folder `dir` (missing: no creature sounds).
    pub fn load(dir: &Path, mixer: Shared) -> GameSound {
        let mut creatures: HashMap<u32, HashMap<String, Kind>> = HashMap::new();
        if let Ok(t) = std::fs::read_to_string(dir.join("actors").join("sounds.txt")) {
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                let (Some(r), Some(kind), Some(min), Some(max), Some(files)) = (f.first().and_then(|r| u32::from_str_radix(r, 16).ok()), f.get(1), f.get(2).and_then(|v| v.parse().ok()), f.get(3).and_then(|v| v.parse().ok()), f.get(4)) else { continue };
                creatures.entry(r).or_default().insert(kind.to_string(), Kind { min, max, files: files.split(',').map(|s| format!("sound/{s}")).collect() });
            }
        }
        let mut footsteps = HashMap::new();
        if let Ok(t) = std::fs::read_to_string(dir.join("sound").join("footsteps.txt")) {
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                if f.len() == 4 && f[0] == "fst" {
                    footsteps.insert((f[1].to_string(), f[2].to_string()), f[3].split(',').map(|s| format!("sound/{s}")).collect::<Vec<_>>());
                }
            }
        }
        let mut scripted = HashMap::new();
        // The scripts' sounds, and the doors' and moving objects' (`nvv-actors --objects`).
        for file in ["script_sounds.txt", "object_sounds.txt", "weather_sounds.txt"] {
            let Ok(t) = std::fs::read_to_string(dir.join("sound").join(file)) else { continue };
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                let (Some(id), Some(min), Some(max), Some(files)) = (f.first().and_then(|r| u32::from_str_radix(r, 16).ok()), f.get(1).and_then(|v| v.parse().ok()), f.get(2).and_then(|v| v.parse().ok()), f.get(3)) else { continue };
                scripted.insert(id, Kind { min, max, files: files.split(',').map(|s| format!("sound/{s}")).collect() });
            }
        }
        GameSound { mixer, dir: dir.to_path_buf(), cache: Default::default(), pinned: Default::default(), spawn: None, creatures, footsteps, scripted, voice: Arc::new(Mutex::new(VoiceState::None)), near: HashMap::new(), rounds: HashMap::new(), generation: 0, rng: 0x1234_5678 }
    }

    /// Gives reference `new` the creature sounds cooked for `like` (a spawn template: the
    /// references the game creates from an actor base sound as it does).
    pub fn alias_creature(&mut self, new: u32, like: u32) {
        if let Some(k) = self.creatures.get(&like).cloned() {
            self.creatures.insert(new, k);
        }
    }

    /// How many sounds scripts can play.
    pub fn scripted_count(&self) -> usize {
        self.scripted.len()
    }

    /// A sound a script plays (`PlaySound`, `PlaySound3D`): SOUN `id`, at `at` (heard from
    /// `ear` facing `forward`, attenuated by its own distances) or, without a place, as
    /// it is. False when it was not cooked.
    pub fn scripted(&mut self, id: u32, at: Option<Vec3>, ear: Vec3, forward: Vec3) -> bool {
        let Some(k) = self.scripted.get(&id) else { return false };
        let (min, max, files) = (k.min, k.max, k.files.clone());
        match at {
            Some(p) => self.effect_at(&files, p, min, max.max(min + 1.0), ear, forward, CREATURE_GAIN),
            None => self.effect(&files, CREATURE_GAIN),
        }
        true
    }

    /// SOUN `id` (cooked as a script's) not placed, among the music: not slowed with the
    /// world ([`nvv_audio::Mixer::set_speed`]); the death's sting, MUSDeath.
    pub fn sting(&mut self, id: u32, gain: f32) -> bool {
        let Some(k) = self.scripted.get(&id) else { return false };
        let files = k.files.clone();
        self.effect_on(&files, gain, Volume::Music);
        true
    }

    /// The world's time rate for its sounds (1 normal; music and the radio keep theirs).
    pub fn set_speed(&mut self, speed: f32) {
        self.mixer().set_speed(speed);
    }

    /// The world's sound effects faded to `fade` (FadeSFX), 0 to 1.
    pub fn set_sfx_fade(&mut self, fade: f32) {
        self.mixer().set_sfx_fade(fade);
    }

    pub fn creature_count(&self) -> usize {
        self.creatures.len()
    }

    pub fn footstep_count(&self) -> usize {
        self.footsteps.len()
    }

    /// The footstep takes of `materials` (to preload).
    pub fn footstep_files(&self, materials: &[&str]) -> Vec<String> {
        self.footsteps.iter().filter(|((m, _), _)| materials.contains(&m.as_str())).flat_map(|(_, f)| f.iter().cloned()).collect()
    }

    /// The player's footstep of `kind` on `material` (dirt's when the material has none).
    pub fn footstep(&mut self, material: &str, kind: &str) {
        let files = self.footsteps.get(&(material.to_string(), kind.to_string())).or_else(|| self.footsteps.get(&("Dirt".to_string(), kind.to_string()))).cloned();
        if let Some(f) = files {
            self.effect_on(&f, FOOTSTEP_GAIN, Volume::Footsteps);
        }
    }

    fn random(&mut self, n: usize) -> usize {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as usize % n.max(1)
    }

    /// The decoded sounds held, at most this many bytes of samples. Every sound played was
    /// kept decoded for good before: doors, steps, shots, creatures, a session's worth, and
    /// the heap crept up to its end (Tale of Two Wastelands, 283 of 292 MiB in the Capital
    /// Wasteland, 2026-12-06). One evicted is decoded again when next played.
    const CACHE_BYTES: usize = 6 << 20;

    /// Files longer than this (bytes on the card) are streamed, not decoded whole.
    const STREAM_OVER: u64 = 384 << 10;

    /// Drops decoded sounds no one plays now (the mixer holds the playing ones) and not
    /// pinned, until the held samples are under three quarters of [`Self::CACHE_BYTES`].
    fn trim(cache: &mut HashMap<String, Option<Arc<Sound>>>, pinned: &std::collections::HashSet<String>) {
        let size = |s: &Arc<Sound>| s.data.len() * 2;
        let mut total: usize = cache.values().flatten().map(size).sum();
        if total <= Self::CACHE_BYTES {
            return;
        }
        let goal = Self::CACHE_BYTES / 4 * 3;
        let mut gone: Vec<String> = Vec::new();
        for (k, v) in cache.iter() {
            if total <= goal {
                break;
            }
            if let Some(s) = v {
                if Arc::strong_count(s) == 1 && !pinned.contains(k) {
                    total -= size(s);
                    gone.push(k.clone());
                }
            }
        }
        for k in gone {
            cache.remove(&k);
        }
    }

    /// No longer keeps `files` decoded for good (the sounds of a weapon put away: each
    /// weapon ever held kept its shots and reloads pinned, and the cache grew past its
    /// bound, 6 -> 12 MiB in a session, 2026-12-10); they go like any other when the cache
    /// is full.
    pub fn unpin(&self, files: &[String]) {
        let mut pinned = self.pinned.lock().unwrap_or_else(|p| p.into_inner());
        for f in files {
            pinned.remove(f);
        }
    }

    /// Drops every decoded sound no one plays now and not pinned (the heap near its end:
    /// before an autosave, which takes 5-7 MiB while it writes). Returns the bytes freed.
    pub fn shrink(&self) -> usize {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let pinned = self.pinned.lock().unwrap_or_else(|p| p.into_inner());
        let gone: Vec<(String, usize)> = cache
            .iter()
            .filter_map(|(k, v)| v.as_ref().filter(|s| Arc::strong_count(s) == 1 && !pinned.contains(k)).map(|s| (k.clone(), s.data.len() * 2)))
            .collect();
        let mut freed = 0;
        for (k, n) in gone {
            cache.remove(&k);
            freed += n;
        }
        freed
    }

    /// Bytes of decoded samples the cache holds now (the memory log).
    pub fn cache_bytes(&self) -> usize {
        self.cache.lock().unwrap_or_else(|p| p.into_inner()).values().flatten().map(|s| s.data.len() * 2).sum()
    }

    fn decode(dir: &Path, rel: &str) -> Option<Arc<Sound>> {
        let ext = rel.rsplit('.').next().unwrap_or("wav").to_string();
        std::fs::read(dir.join(rel)).ok().and_then(|b| nvv_audio::decode(b, &ext).ok()).map(Arc::new)
    }

    /// Decodes `files` now (the sounds the player makes, at boot); how many decoded.
    pub fn preload(&mut self, files: &[String]) -> usize {
        let mut n = 0;
        self.pinned.lock().unwrap_or_else(|p| p.into_inner()).extend(files.iter().cloned());
        for f in files {
            let s = Self::decode(&self.dir, f);
            n += s.is_some() as usize;
            self.cache.lock().unwrap_or_else(|p| p.into_inner()).insert(f.clone(), s);
        }
        n
    }

    /// Decodes `files` on workers (with `spawn` set; else here): each is ready when its job
    /// ends, and a sound wanted before plays once it is.
    pub fn preload_async(&mut self, files: &[String]) {
        let Some(spawn) = self.spawn else {
            self.preload(files);
            return;
        };
        self.pinned.lock().unwrap_or_else(|p| p.into_inner()).extend(files.iter().cloned());
        for f in files {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            if cache.contains_key(f) {
                continue;
            }
            cache.insert(f.clone(), None);
            drop(cache);
            let (dir, rel, cache) = (self.dir.clone(), f.clone(), self.cache.clone());
            spawn(Box::new(move || {
                let snd = Self::decode(&dir, &rel);
                cache.lock().unwrap_or_else(|p| p.into_inner()).insert(rel, snd);
            }));
        }
    }

    /// Plays a short sound (path relative to the cooked folder): now if it is decoded, else
    /// once a worker has decoded it.
    fn play(&mut self, rel: &str, gain: f32, pan: f32, volume: Volume) {
        let known = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(rel).cloned();
        match known {
            Some(Some(snd)) => {
                self.mixer().play_on(snd, gain, pan, false, volume);
            }
            Some(None) => {} // missing, or being decoded
            None => {
                self.cache.lock().unwrap_or_else(|p| p.into_inner()).insert(rel.to_string(), None);
                let (dir, rel, cache, mixer, pinned) = (self.dir.clone(), rel.to_string(), self.cache.clone(), self.mixer.clone(), self.pinned.clone());
                let job = move || {
                    // A long one (a script's music sting: the vault exit's, 9 MiB decoded,
                    // ran the heap out on 2026-12-06) is read as it plays, never held whole
                    // or cached.
                    let path = dir.join(&rel);
                    if std::fs::metadata(&path).map_or(0, |m| m.len()) > Self::STREAM_OVER {
                        let ext = rel.rsplit('.').next().unwrap_or("wav").to_string();
                        if let Ok(prep) = nvv_audio::Mixer::prepare_stream_file(&path, &ext, 0.0) {
                            mixer.lock().unwrap_or_else(|p| p.into_inner()).add_prepared(prep, gain, false, volume);
                        }
                        cache.lock().unwrap_or_else(|p| p.into_inner()).remove(&rel);
                        return;
                    }
                    let snd = Self::decode(&dir, &rel);
                    if let Some(x) = &snd {
                        mixer.lock().unwrap_or_else(|p| p.into_inner()).play_on(x.clone(), gain, pan, false, volume);
                    }
                    let mut c = cache.lock().unwrap_or_else(|p| p.into_inner());
                    c.insert(rel, snd);
                    Self::trim(&mut c, &pinned.lock().unwrap_or_else(|p| p.into_inner()));
                };
                match self.spawn {
                    Some(spawn) => spawn(Box::new(job)),
                    None => job(),
                }
            }
        }
    }

    fn mixer(&self) -> std::sync::MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// One of the player's sounds `sound/<base>_<1..n>.wav`, not placed.
    pub fn player(&mut self, base: &str, n: usize, gain: f32) {
        let k = self.random(n) + 1;
        self.play(&format!("sound/{base}_{k}.wav"), gain, 0.0, Volume::Effects);
    }

    /// One of `files` (relative to the cooked folder) at random, not placed (the player's
    /// weapon).
    pub fn effect(&mut self, files: &[String], gain: f32) {
        self.effect_on(files, gain, Volume::Effects);
    }

    fn effect_on(&mut self, files: &[String], gain: f32, volume: Volume) {
        if files.is_empty() {
            return;
        }
        let pick = files[self.random(files.len())].clone();
        self.play(&pick, gain, 0.0, volume);
    }

    /// One of `files` at `at`, heard from `ear` facing `forward`, attenuated between `min`
    /// and `max` (a gunman's shot).
    #[allow(clippy::too_many_arguments)]
    pub fn effect_at(&mut self, files: &[String], at: Vec3, min: f32, max: f32, ear: Vec3, forward: Vec3, gain: f32) {
        if files.is_empty() {
            return;
        }
        let (g, pan) = nvv_audio::spatial(ear, forward, at, min, max);
        if g <= 0.001 {
            return;
        }
        let pick = files[self.random(files.len())].clone();
        self.play(&pick, g * gain, pan, Volume::Effects);
    }

    /// `who`'s weapon has just fired a round and its sound goes round (`files`, one of them):
    /// it starts, or goes on for `hold` seconds more, at `gain` and `pan`.
    pub fn go_round(&mut self, who: u32, files: &[String], gain: f32, pan: f32, hold: f32) {
        if files.is_empty() {
            return;
        }
        if let Some(r) = self.rounds.get_mut(&who).filter(|r| files.contains(&r.file)) {
            (r.gain, r.pan, r.left) = (gain, pan, hold.max(r.left));
            return;
        }
        if gain <= 0.001 {
            return;
        }
        let file = files[self.random(files.len())].clone();
        if let Some(old) = self.rounds.insert(who, Round { file, gain, pan, left: hold, playing: None }) {
            if let Some(id) = old.playing {
                self.mixer().stop(id);
            }
        }
    }

    /// [`GameSound::go_round`] for an actor's weapon at `at`.
    #[allow(clippy::too_many_arguments)]
    pub fn go_round_at(&mut self, who: u32, files: &[String], at: Vec3, min: f32, max: f32, ear: Vec3, forward: Vec3) {
        if files.is_empty() {
            return;
        }
        let (gain, pan) = nvv_audio::spatial(ear, forward, at, min, max);
        self.go_round(who, files, gain * GUN_GAIN, pan, ROUND_HOLD);
    }

    /// A sound that goes round where it stands (`key`: whose it is) for as long as this is
    /// called each frame.
    #[allow(clippy::too_many_arguments)]
    pub fn stands_at(&mut self, key: u32, files: &[String], at: Vec3, min: f32, max: f32, ear: Vec3, forward: Vec3, gain: f32) {
        let (g, pan) = nvv_audio::spatial(ear, forward, at, min, max);
        self.go_round(key, files, g * gain, pan, ROUND_HOLD);
    }

    /// The sounds going round, `dt` seconds on (every frame, a menu open or not, so none is
    /// left going when its weapon stops): started once decoded, faded and stopped once their
    /// time is up.
    pub fn rounds_frame(&mut self, dt: f32) {
        if self.rounds.is_empty() {
            return;
        }
        let mut wanted = Vec::new();
        {
            let cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            // Not waiting for the mixer while it mixes: next frame.
            let Ok(mut mixer) = self.mixer.try_lock() else {
                self.rounds.values_mut().for_each(|r| r.left -= dt);
                return;
            };
            self.rounds.retain(|_, r| {
                r.left -= dt;
                if r.left <= -ROUND_FADE {
                    if let Some(id) = r.playing {
                        mixer.stop(id);
                    }
                    return false;
                }
                let gain = if r.left > 0.0 { r.gain } else { 0.0 };
                match r.playing {
                    Some(id) => mixer.set(id, gain, r.pan),
                    None if r.left > 0.0 => match cache.get(&r.file) {
                        Some(Some(s)) => r.playing = Some(mixer.play_on(s.clone(), gain, r.pan, true, Volume::Effects)),
                        // Missing, or being decoded.
                        Some(None) => {}
                        None => wanted.push(r.file.clone()),
                    },
                    None => {}
                }
                true
            });
        }
        for f in wanted {
            self.fetch(&f);
        }
    }

    /// Decodes `rel` on a worker, to be played later.
    fn fetch(&mut self, rel: &str) {
        self.cache.lock().unwrap_or_else(|p| p.into_inner()).insert(rel.to_string(), None);
        let (dir, rel, cache, pinned) = (self.dir.clone(), rel.to_string(), self.cache.clone(), self.pinned.clone());
        let job = move || {
            let snd = Self::decode(&dir, &rel);
            let mut c = cache.lock().unwrap_or_else(|p| p.into_inner());
            Self::trim(&mut c, &pinned.lock().unwrap_or_else(|p| p.into_inner()));
            c.insert(rel, snd);
        };
        match self.spawn {
            Some(spawn) => spawn(Box::new(job)),
            None => job(),
        }
    }

    /// The sounds scripts play, weapon sounds, etc.
    /// The sound of the player's weapon for `event`, from its cooked sounds (the shot falls
    /// back to `sound/gun_fire_<n>.wav`).
    pub fn gun(&mut self, def: &crate::weapon::WeaponDef, event: &crate::weapon::GunEvent) {
        self.gun_with_silence(def, event, false);
    }

    /// Plays `event` for `def`, using `fire_silenced` (or quieter `fire`) when `silenced` is true.
    pub fn gun_with_silence(&mut self, def: &crate::weapon::WeaponDef, event: &crate::weapon::GunEvent, silenced: bool) {
        use crate::weapon::GunEvent;
        let (kind, gain_mul) = match event {
            GunEvent::Shot if silenced && def.sounds.contains_key("fire_silenced") => ("fire_silenced".to_string(), 1.0),
            GunEvent::Shot if silenced => ("fire".to_string(), 0.45),
            GunEvent::Shot => ("fire".to_string(), 1.0),
            GunEvent::Dry | GunEvent::Jammed => ("dry".to_string(), 1.4),
            GunEvent::Drawn => ("equip".to_string(), 1.4),
            GunEvent::Holstering => ("unequip".to_string(), 1.4),
            GunEvent::ReloadSound(n) => (format!("reload{n}"), 1.4),
            GunEvent::ReloadStart if def.sounds.contains_key("reload") => ("reload".to_string(), 1.4),
            GunEvent::ReloadStart | GunEvent::ReloadDone => return,
        };
        match def.sounds.get(&kind) {
            Some(files) => {
                let files = files.clone();
                let base = if kind == "fire" || kind == "fire_silenced" { GUN_GAIN } else { GUN_GAIN * 1.4 };
                self.effect(&files, base * gain_mul);
            }
            None if kind == "fire" && stand_in_shot(def) => self.player("gun_fire", 4, GUN_GAIN * gain_mul),
            None => {}
        }
        // A flamer's flame, a minigun's barrels: round while the shots keep coming.
        if let (GunEvent::Shot, Some(files)) = (event, def.sounds.get("fire_loop")) {
            let files = files.clone();
            self.go_round(PLAYER_WHO, &files, GUN_GAIN * gain_mul, 0.0, ROUND_HOLD.max(def.delay + 0.05));
        }
    }

    /// Whether the creature has sounds of `kind` (`attack`, `hit`, `death`).
    pub fn creature_has(&self, form_id: u32, kind: &str) -> bool {
        self.creatures.get(&form_id).and_then(|c| c.get(kind)).is_some_and(|k| !k.files.is_empty())
    }

    /// A creature's sound of `kind` (`attack`, `hit`, `death`) where it is.
    pub fn creature(&mut self, form_id: u32, kind: &str, at: Vec3, ear: Vec3, forward: Vec3) {
        let Some(k) = self.creatures.get(&form_id).and_then(|c| c.get(kind)) else { return };
        let (min, max, n) = (k.min, k.max, k.files.len());
        let file = k.files[0..n].to_vec();
        let pick = file[self.random(n)].clone();
        let (gain, pan) = nvv_audio::spatial(ear, forward, at, min, max);
        if gain <= 0.001 {
            return;
        }
        self.play(&pick, gain * CREATURE_GAIN, pan, Volume::Effects);
    }

    /// What a creature's clip called for ([`crate::calls`]), where it is.
    pub fn call(&mut self, h: &crate::calls::Heard, at: Vec3, ear: Vec3, forward: Vec3) {
        self.effect_at(&h.files, at, h.min, h.max.max(h.min + 1.0), ear, forward, h.gain * CREATURE_GAIN);
    }

    /// Starts a voice file (relative to the cooked folder), stopping the one before. Decoded by
    /// `spawn` on a worker.
    pub fn voice(&mut self, rel: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        self.stop_voice();
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        *self.voice.lock().unwrap_or_else(|p| p.into_inner()) = VoiceState::Decoding(gen);
        // "pak:<part>:<offset>:<length>": a voice in `voice/voices.<part>` (`nvv-voicepak`).
        let slice = rel.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<usize>().ok()?))
        });
        let path = match slice {
            Some((part, ..)) => self.dir.join("voice").join(format!("voices.{part:03}")),
            None => self.dir.join(rel),
        };
        // (A line may be a sound, not a voice: Dogmeat's barks are `.wav`.)
        let ext = if slice.is_none() && rel.ends_with(".wav") { "wav" } else { "ogg" };
        let (state, mixer) = (self.voice.clone(), self.mixer.clone());
        spawn(Box::new(move || {
            let bytes = match slice {
                Some((_, off, len)) => read_slice(&path, off, len),
                None => std::fs::read(&path).ok(),
            };
            // Streamed, as music is: only the compressed line and a short window of samples
            // in memory. Decoded whole, a radio line of half a minute and more asked for 2.5
            // MiB in one block (its sample buffer doubling as it grew) with the heap at 270
            // of 292 MiB, and the game stopped (Tale of Two Wastelands, Vault 101, 2026-12-06).
            let stream = bytes.and_then(|b| nvv_audio::Mixer::prepare_stream(Arc::from(b), ext, 0.0).ok());
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            if *st != VoiceState::Decoding(gen) {
                return; // another line by now
            }
            *st = match stream {
                Some(p) => VoiceState::Playing(mixer.lock().unwrap_or_else(|p| p.into_inner()).add_prepared(p, VOICE_GAIN, false, Volume::Voice)),
                None => VoiceState::Failed,
            };
        }));
    }

    /// Starts line `key`'s voice as one said near (see [`GameSound::near`]), at `gain` and
    /// `pan` ([`nvv_audio::spatial`]); a line already started goes on.
    pub fn voice_near(&mut self, key: u64, rel: &str, gain: f32, pan: f32, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        if self.near.contains_key(&key) {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        let state = Arc::new(Mutex::new(VoiceState::Decoding(gen)));
        self.near.insert(key, state.clone());
        let slice = rel.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<usize>().ok()?))
        });
        let path = match slice {
            Some((part, ..)) => self.dir.join("voice").join(format!("voices.{part:03}")),
            None => self.dir.join(rel),
        };
        // (A line may be a sound, not a voice: Dogmeat's barks are `.wav`.)
        let ext = if slice.is_none() && rel.ends_with(".wav") { "wav" } else { "ogg" };
        let mixer = self.mixer.clone();
        spawn(Box::new(move || {
            let bytes = match slice {
                Some((_, off, len)) => read_slice(&path, off, len),
                None => std::fs::read(&path).ok(),
            };
            let stream = bytes.and_then(|b| nvv_audio::Mixer::prepare_stream(Arc::from(b), ext, 0.0).ok());
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            if *st != VoiceState::Decoding(gen) {
                return; // stopped by now
            }
            *st = match stream {
                Some(p) => {
                    let mut m = mixer.lock().unwrap_or_else(|p| p.into_inner());
                    let id = m.add_prepared(p, VOICE_GAIN * gain, false, Volume::Voice);
                    m.set(id, VOICE_GAIN * gain, pan);
                    VoiceState::Playing(id)
                }
                None => VoiceState::Failed,
            };
        }));
    }

    /// Moves line `key`'s voice said near to `gain` and `pan` (its speaker walked, the
    /// player turned).
    pub fn place_near(&mut self, key: u64, gain: f32, pan: f32) {
        let Some(st) = self.near.get(&key) else { return };
        if let VoiceState::Playing(id) = *st.lock().unwrap_or_else(|p| p.into_inner()) {
            if let Ok(mut m) = self.mixer.try_lock() {
                m.set(id, VOICE_GAIN * gain, pan);
            }
        }
    }

    /// Whether line `key`'s voice said near is over (or never could play); false while it
    /// is decoded or heard, and for a line not started.
    pub fn near_done(&self, key: u64) -> bool {
        let Some(st) = self.near.get(&key) else { return false };
        match *st.lock().unwrap_or_else(|p| p.into_inner()) {
            VoiceState::Decoding(_) => false,
            VoiceState::Playing(id) => match self.mixer.try_lock() {
                Ok(m) => !m.is_playing(id),
                Err(_) => false,
            },
            VoiceState::None | VoiceState::Failed => true,
        }
    }

    /// Forgets line `key` (stopping its voice if still heard).
    pub fn stop_near(&mut self, key: u64) {
        let Some(st) = self.near.remove(&key) else { return };
        let mut st = st.lock().unwrap_or_else(|p| p.into_inner());
        if let VoiceState::Playing(id) = *st {
            self.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
        }
        *st = VoiceState::None;
    }

    /// Every voice said near, stopped (a load, the game left).
    pub fn stop_all_near(&mut self) {
        let keys: Vec<u64> = self.near.keys().copied().collect();
        for k in keys {
            self.stop_near(k);
        }
    }

    /// Whether the voice started last is still being decoded (not heard yet): a face's
    /// lip sync waits for it.
    pub fn voice_decoding(&self) -> bool {
        matches!(*self.voice.lock().unwrap_or_else(|p| p.into_inner()), VoiceState::Decoding(_))
    }

    pub fn stop_voice(&mut self) {
        let mut st = self.voice.lock().unwrap_or_else(|p| p.into_inner());
        if let VoiceState::Playing(id) = *st {
            self.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
        }
        *st = VoiceState::None;
    }

    /// Whether the voice started last has finished (or could not play); false while it is
    /// being decoded or playing.
    pub fn voice_done(&self) -> bool {
        match *self.voice.lock().unwrap_or_else(|p| p.into_inner()) {
            VoiceState::Decoding(_) => false,
            // Not waiting for the mixer while the audio thread mixes: asked again next frame.
            VoiceState::Playing(id) => match self.mixer.try_lock() {
                Ok(m) => !m.is_playing(id),
                Err(_) => false,
            },
            VoiceState::None | VoiceState::Failed => true,
        }
    }
}

/// `len` bytes of a file from `off` (a voice in a part of the voice pack).
pub fn read_slice(path: &std::path::Path, off: u64, len: usize) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut b = vec![0u8; len];
    f.read_exact(&mut b).ok()?;
    Some(b)
}

/// Whether a weapon with no sound of its own for a shot is given a pistol's: a gun, not what
/// is thrown or laid, nor a blade. A grenade and a mine went off with a gunshot as they left
/// the hand [owner 2026-12-25].
fn stand_in_shot(def: &crate::weapon::WeaponDef) -> bool {
    !def.thrown && def.melee.is_none() && !def.sounds.contains_key("fire") && !def.sounds.contains_key("fire_loop")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flame's sound goes round while its rounds keep coming, and stops after the last.
    #[test]
    fn a_shot_that_goes_round_starts_once_and_ends_after_the_last_round() {
        let dir = std::env::temp_dir().join("nvv_go_round_test");
        std::fs::create_dir_all(dir.join("sound")).unwrap();
        std::fs::write(dir.join("sound/flame.wav"), nvv_audio::wav_bytes(&[1000i16; 2 * 4800])).unwrap();
        let mixer = Mixer::shared();
        let mut s = GameSound::load(&dir, mixer.clone());
        let files = vec!["sound/flame.wav".to_string()];
        let mut out = vec![0i16; 2 * 1600];
        // Eight rounds a second for two seconds: one voice all along (the file is 0.1 s).
        for f in 0..60 {
            if f % 4 == 0 {
                s.go_round_at(7, &files, Vec3::X * 100.0, 255.0, 2900.0, Vec3::ZERO, Vec3::Y);
            }
            s.rounds_frame(1.0 / 30.0);
            mixer.lock().unwrap().mix(&mut out);
            if f > 1 {
                assert_eq!(mixer.lock().unwrap().count(), 1, "frame {f}");
                assert!(out.iter().any(|v| *v != 0), "silent at frame {f}");
            }
        }
        // No more rounds: gone within half a second.
        for _ in 0..15 {
            s.rounds_frame(1.0 / 30.0);
            mixer.lock().unwrap().mix(&mut out);
        }
        assert_eq!(mixer.lock().unwrap().count(), 0);
        assert!(s.rounds.is_empty());
        // Out of hearing it is not started at all.
        s.go_round_at(8, &files, Vec3::X * 9000.0, 255.0, 2900.0, Vec3::ZERO, Vec3::Y);
        assert!(s.rounds.is_empty());
    }

    #[test]
    fn what_is_thrown_makes_no_gunshot() {
        use crate::weapon::WeaponDef;
        assert!(stand_in_shot(&WeaponDef::fallback()));
        assert!(!stand_in_shot(&WeaponDef { thrown: true, ..WeaponDef::fallback() }));
        assert!(!stand_in_shot(&WeaponDef::fists()));
        let mut own = WeaponDef::fallback();
        own.sounds.insert("fire".into(), vec!["a.wav".into()]);
        assert!(!stand_in_shot(&own));
    }
}
