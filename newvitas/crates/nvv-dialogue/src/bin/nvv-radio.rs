//! nvv-radio: the Pip-Boy's radio stations and a long run of their programmes, made with
//! NVForever's game layer (docs/spec-notes/radio.md): from a new game, each station's lines
//! one after another as `Game::radio_next` gives them (the Radio-tab dialogue, its
//! conditions, Random pools and begin/end scripts), each begun and ended.
//!
//! The stations: talking activators marked Radio Station (record header bit 0x00020000)
//! without Non-Pipboy (0x10000000), placed [observed: radio.md §2]. A song is the stereo
//! MP3 its sound names, as the Pip-Boy plays [documented: Creating Radio Stations]; its
//! `_mono.ogg` in the sound archive only without it or with NVV_RADIO_MONO set; a DJ line
//! is its voice file in the voice type of the line's speaker, else the station's.
//!
//! Usage: nvv-radio <Data dir> <ESM schema dir> <cooked dir> <plugin>...
//! Writes `radio/stations.txt` and the files under `radio/`:
//! - `station <n> <EDID> <x> <y> <z> <radius|0 for everywhere> <static %> <name>`
//! - `line <n> <file> <seconds> <gain>`: the programme of station n, in order (it loops;
//!   played when the game layer does not run)
//! - `ref <n> <placed reference, hex>`: station n's reference, by which the Vita asks the
//!   game for each next line as it plays (the news follows the story, 2026-12-02)
//! - `world <n> <worldspace, hex>`: where station n stands (0 indoors): heard on that map only
//! - `song <line, hex> <file> <seconds> <gain>`: every song a line can play (all lines with
//!   a sound, not only those of the programme from a new game)
//!
//! `nvv-radio <Data dir> <ESM schema dir> <cooked dir> --receivers <plugin>...` writes only
//! `radio/receivers.txt`, the radios that stand in the world (activators that name a station,
//! RNAM; docs/spec-notes/radio.md §4 and §6):
//! - `receiver <base, hex> <station EDID> <min> <max> <1 on from the start|0>`: heard whole
//!   within min units and not past max
//! - `station <placed reference, hex> <EDID> <name>`: a station the Pip-Boy does not list
//!   that a receiver plays (the house jukebox's)

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::FormId;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Instant;

/// How long a programme to cook for each station (it loops after).
const PROGRAMME_SECONDS: f32 = 3.0 * 3600.0;
const MAX_LINES: usize = 1500;

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn cstr(d: &[u8]) -> String {
    d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect()
}

/// The archive path of the song sound `s` names: the loose MP3 the record names (256 kbps
/// stereo at 44.1 kHz), else its `_mono.ogg` in the archive (22 kHz, 35 kbps: dull and
/// gritty on the Vita's speakers, heard 2026-11-28; always with NVV_RADIO_MONO set).
fn song_file(lo: &LoadOrder, vfs: &fnv_vfs::Vfs, s: FormId) -> Option<String> {
    let path = fnv_world::fields::winner(lo, s.0).and_then(|(_, rec)| rec.subrecords().ok()?.iter().find(|x| &x.sig == b"FNAM").map(|x| cstr(&x.data)))?;
    let path = format!("sound\\{}", path.to_ascii_lowercase().replace('/', "\\"));
    let mono = path.rsplit_once('.').map_or(path.clone(), |(stem, _)| format!("{stem}_mono.ogg"));
    if std::env::var("NVV_RADIO_MONO").is_err() && vfs.read(&path).is_some_and(|r| r.is_ok()) {
        Some(path)
    } else {
        Some(mono)
    }
}

/// Copies `src` from the archives to `radio/<hash>.<ext>` once: (its cooked path, seconds).
fn copy_file(vfs: &fnv_vfs::Vfs, out_dir: &std::path::Path, copied: &mut HashMap<String, Option<(String, f32)>>, bytes_total: &mut u64, src: &str) -> Option<(String, f32)> {
    copied
        .entry(src.to_ascii_lowercase())
        .or_insert_with(|| {
            let b = vfs.read(src).and_then(|r| r.ok())?;
            let ext = if src.ends_with(".mp3") { "mp3" } else if src.ends_with(".wav") { "wav" } else { "ogg" };
            let arc: std::sync::Arc<[u8]> = b.clone().into();
            let d = nvv_audio::duration(arc, ext)?;
            let rel = format!("radio/{:016x}.{ext}", hash(&src.to_ascii_lowercase()));
            // Left alone when it is there already: a newer date would have it copied to the
            // card again, songs and all.
            if std::fs::metadata(out_dir.join(&rel)).map_or(true, |m| m.len() != b.len() as u64) {
                std::fs::write(out_dir.join(&rel), &b).ok()?;
            }
            *bytes_total += b.len() as u64;
            Some((rel, d))
        })
        .clone()
}

/// The radios that stand in the world (`--receivers`).
fn cook_receivers(lo: &LoadOrder, schema: &Schema, dir: &std::path::Path) {
    let forms = fnv_world::radio::RadioForms::build(lo, schema);
    let refs = fnv_sim::RefTable::build(lo, schema);
    // How far one is heard: the station's radio template, else its own, else 150 and 1800
    // units (AMLRadio's), from the sound's SNDD (in 5 and 100 units).
    let reach = |s: Option<u32>| -> Option<(f32, f32)> {
        let (_, rec) = fnv_world::fields::winner(lo, s?)?;
        let subs = rec.subrecords().ok()?;
        let d = subs.iter().find(|s| &s.sig == b"SNDD" || &s.sig == b"SNDX")?;
        let (min, max) = (*d.data.first()? as f32 * 5.0, *d.data.get(1)? as f32 * 100.0);
        (max > min).then_some((min, max))
    };
    let mut text = String::new();
    let mut hidden: std::collections::BTreeSet<u32> = Default::default();
    for r in forms.receivers.values() {
        let Some(st) = forms.stations.get(&r.station) else { continue };
        let Some(edid) = st.edid.as_deref().filter(|e| !e.is_empty()) else { continue };
        let (min, max) = reach(st.template).or_else(|| reach(r.template)).unwrap_or((150.0, 1800.0));
        // One with neither a name nor a script nobody can switch on: it is on [radio.md §4].
        let on = r.name.is_none() && r.script.is_none();
        text += &format!("receiver {:08X} {edid} {min:.0} {max:.0} {}\n", r.form_id, on as u8);
        println!("{} ({}): plays {edid}, heard within {max:.0}{}", r.edid.as_deref().unwrap_or("?"), r.name.as_deref().unwrap_or("no name"), if on { ", on from the start" } else { "" });
        if !st.on_pipboy() {
            hidden.insert(st.form_id);
        }
    }
    for (id, p) in &refs.refs {
        if let Some(st) = forms.stations.get(&p.base.0).filter(|s| hidden.contains(&s.form_id) && p.flags & 0x20 == 0) {
            text += &format!("station {:08X} {} {}\n", id.0, st.edid.as_deref().unwrap_or("?"), st.name.as_deref().unwrap_or("Radio"));
        }
    }
    std::fs::create_dir_all(dir).expect("radio folder");
    std::fs::write(dir.join("receivers.txt"), &text).expect("receivers.txt");
    let placed = refs.refs.values().filter(|p| forms.receivers.contains_key(&p.base.0)).count();
    println!("radio: {} kinds of radio, {placed} of them placed, {} stations of their own", text.lines().filter(|l| l.starts_with("receiver")).count(), text.lines().filter(|l| l.starts_with("station")).count());
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let receivers = args.iter().any(|a| a == "--receivers");
    let args: Vec<String> = args.into_iter().filter(|a| a != "--receivers").collect();
    if args.len() < 4 {
        eprintln!("usage: nvv-radio <Data dir> <ESM schema dir> <cooked dir> [--receivers] <plugin>...");
        std::process::exit(2);
    }
    let t = Instant::now();
    let data = std::path::PathBuf::from(&args[0]);
    let schema_dir = std::path::PathBuf::from(&args[1]);
    let out_dir = std::path::PathBuf::from(&args[2]);
    let names: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    if receivers {
        cook_receivers(&lo, &schema, &out_dir.join("radio"));
        return;
    }
    let tp = schema_dir.join("..").join("script").join("functions.json");
    let fjson: Value = serde_json::from_str(&std::fs::read_to_string(&tp).expect("functions.json")).expect("functions.json");
    let table = fnv_script::FunctionTable::load(&tp).expect("function table");
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let refs = fnv_sim::RefTable::build(&lo, &schema);
    let gd = fnv_game::GameData::build(&lo, &schema, table, &fjson, &refs);
    let order = fnv_vfs::Vfs::archive_order(&data, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &names);
    let vfs = std::sync::Arc::new(fnv_vfs::Vfs::open(&data, &order).expect("archives"));
    let bank = fnv_voice::VoiceBank::build(&lo, vfs.clone());
    let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig { seed: 7, player_level: 1, ..Default::default() });
    let mut g = fnv_game::Game::new(&gd, world, fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, ..Default::default() });
    g.new_game();
    println!("game started in {:.1} s", t.elapsed().as_secs_f32());

    // The Pip-Boy's stations that are placed in the Mojave or an interior (not in an add-on's
    // own worldspace).
    let ix = fnv_world::WorldIndex::build(&lo, &schema);
    let mut stations: Vec<(FormId, FormId, String, String, [f32; 3], f32, f32, u32)> = Vec::new();
    let mut alts: Vec<(FormId, FormId, [f32; 3], f32, u32, f32)> = Vec::new();
    for (&r, p) in &refs.refs {
        let Some((_, rec)) = fnv_world::fields::winner(&lo, p.base.0) else { continue };
        if &rec.header.sig != b"TACT" || rec.header.flags & 0x0002_0000 == 0 || rec.header.flags & 0x1000_0000 != 0 || p.flags & 0x20 != 0 {
            continue;
        }
        // Every worldspace's: the Vita hears each only on its own map (`world` lines), so
        // Galaxy News Radio, placed in the Capital Wasteland, is listed there (it was left
        // out with every station outside the Mojave, 2026-12-09).
        let world = p.cell.and_then(|c| ix.cells.get(&c.0)).and_then(|c| c.world).unwrap_or(0);
        let Some((_, rrec)) = fnv_world::fields::winner(&lo, r.0) else { continue };
        let Ok(rsubs) = rrec.subrecords() else { continue };
        let Ok(bsubs) = rec.subrecords() else { continue };
        let edid = bsubs.iter().find(|s| &s.sig == b"EDID").map(|s| cstr(&s.data)).unwrap_or_default();
        let name = bsubs.iter().find(|s| &s.sig == b"FULL").map(|s| nvv_cooked::text::decode_z(&s.data)).unwrap_or_else(|| edid.clone());
        // XRDO: range radius, broadcast type (0 radius, 1 everywhere, ...), static % [documented: xEdit REFR].
        let (radius, static_pct) = rsubs.iter().find(|s| &s.sig == b"XRDO" && s.data.len() >= 12).map_or((0.0, 0.0), |s| {
            let f = |o: usize| f32::from_le_bytes([s.data[o], s.data[o + 1], s.data[o + 2], s.data[o + 3]]);
            let kind = u32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
            // 0 radius, 1 everywhere, 2 its worldspace and linked interiors (everywhere on its
            // map here), 3 linked interiors, 4 its cell only: the last two are heard only
            // inside, which the Vita does not do yet, so they get a radius of 1 (heard
            // nowhere) rather than everywhere (Vault 101's PA system, type 3, would play
            // all over the Capital Wasteland once indoor stations are put on their map).
            (match kind {
                0 => f(0),
                3 | 4 => 1.0,
                _ => 0.0,
            }, f(8))
        });
        // Its range is measured from its position reference when it has one (XRDO, the last
        // four bytes): a radio tower's signal stands in a bunker, its marker at the tower.
        let from = rsubs.iter().find(|s| &s.sig == b"XRDO" && s.data.len() >= 16).map(|s| u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]])).filter(|&x| x != 0).and_then(|x| lo.to_global(fnv_world::fields::winner(&lo, r.0)?.0, x)).and_then(|x| refs.refs.get(&FormId(x)));
        let pos = from.map_or(p.pos, |m| m.pos);
        // A station placed more than once (Galaxy News Radio's weak signal and the one
        // the game enables when the relay is fixed): the others as `alt` lines.
        if stations.iter().any(|s| s.1 == p.base) {
            alts.push((p.base, r, pos, radius, world, static_pct));
            continue;
        }
        stations.push((r, p.base, edid, name, pos, radius, static_pct, world));
    }
    // The map a station placed indoors is heard on (an interior has no worldspace): the
    // Capital Wasteland for Fallout 3's plugins under Tale of Two Wastelands, else none
    // (the Vita takes the Mojave's). Worked out here, where the plugins' names are known:
    // the Vita guessed it from the same plugin's stations placed outdoors, and Enclave
    // Radio, placed only inside, was heard on the Mojave's map only (2026-12-10).
    const FO3_PLUGINS: [&str; 8] = ["fallout3.esm", "anchorage.esm", "thepitt.esm", "brokensteel.esm", "pointlookout.esm", "zeta.esm", "taleoftwowastelands.esm", "yupttw.esm"];
    let capital = names.iter().position(|n| n.eq_ignore_ascii_case("Fallout3.esm")).map(|i| ((i as u32) << 24) | 0x0007_EA1F);
    let indoor_family = |r: FormId, world: u32| -> u32 {
        match (world, capital, names.get((r.0 >> 24) as usize)) {
            (0, Some(c), Some(n)) if FO3_PLUGINS.iter().any(|p| n.eq_ignore_ascii_case(p)) => c,
            _ => 0,
        }
    };
    let dir = out_dir.join("radio");
    std::fs::create_dir_all(&dir).expect("radio folder");
    let mut text = String::new();
    let mut copied: HashMap<String, Option<(String, f32)>> = HashMap::new();
    let mut bytes_total = 0u64;
    let mut cooked = 0;
    for (r, base, edid, name, pos, radius, static_pct, world) in &stations {
        let mut lines = String::new();
        let (mut secs, mut n, mut songs, mut missing) = (0f32, 0, 0, 0);
        let mut last = None;
        while secs < PROGRAMME_SECONDS && n < MAX_LINES {
            let Some((_topic, info)) = g.radio_next(*r, last) else { break };
            g.radio_line_begins(*r, info);
            g.radio_line_ends(*r, info);
            last = Some(info);
            n += 1;
            let Some(def) = gd.infos.get(&info) else { continue };
            let Some(resp) = def.responses.first() else { continue };
            // The file of the line: a song's file, else the voice file.
            let (src, gain) = match resp.sound {
                Some(s) => {
                    let Some(path) = song_file(&lo, &vfs, s) else {
                        missing += 1;
                        continue;
                    };
                    songs += 1;
                    (path, 1.0f32)
                }
                None => {
                    let speaker = def.speaker.unwrap_or(*base);
                    match bank.file(info.0, 0, speaker.0).or_else(|| bank.file(info.0, 0, base.0)) {
                        Some(p) => (p, 1.0),
                        None => {
                            missing += 1;
                            continue;
                        }
                    }
                }
            };
            let Some((rel, d)) = copy_file(&vfs, &out_dir, &mut copied, &mut bytes_total, &src) else {
                missing += 1;
                continue;
            };
            secs += d + 0.5;
            lines += &format!("line {cooked} {rel} {d:.2} {gain:.2}\n");
        }
        if lines.is_empty() {
            // Kept: quiet in a new game (the NCR Emergency Radio, the add-ons' broadcasts),
            // it is listed on the Vita once the game enables it and says what its scripts start.
            println!("{edid} ({name}): quiet in a new game ({n} lines asked, {missing} without a file); kept for the game to start");
        }
        text += &format!("station {cooked} {edid} {:.0} {:.0} {:.0} {radius:.0} {static_pct:.0} {name}\n", pos[0], pos[1], pos[2]);
        text += &format!("ref {cooked} {:08X}\n", r.0);
        text += &format!("world {cooked} {world:08X}\n");
        // `family <n> <worldspace>`: the map station n is heard on when placed indoors.
        let fam = indoor_family(*r, *world);
        if fam != 0 {
            text += &format!("family {cooked} {fam:08X}\n");
        }
        // `alt <n> <reference> <worldspace> <x> <y> <z> <radius> <static %>`: another placing
        // of it.
        for (_, ar, apos, arad, aworld, astatic) in alts.iter().filter(|a| a.0 == *base) {
            text += &format!("alt {cooked} {:08X} {aworld:08X} {:.0} {:.0} {:.0} {arad:.0} {astatic:.0}\n", ar.0, apos[0], apos[1], apos[2]);
        }
        text += &lines;
        println!("{edid} ({name}): {} lines ({songs} songs), {:.0} min, {missing} without a file; range {}", lines.lines().count(), secs / 60.0, if *radius > 0.0 { format!("{radius:.0}, {static_pct:.0}% of it static") } else { "everywhere".into() });
        cooked += 1;
    }
    // Every song a line can play: a station live on the Vita says what the game picks as the
    // story goes on, past the programme cooked from a new game.
    let mut song_lines: Vec<(FormId, FormId)> = gd.infos.iter().filter_map(|(&i, d)| Some((i, d.responses.first()?.sound?))).collect();
    song_lines.sort();
    let mut n_songs = 0;
    for (info, sound) in song_lines {
        let Some(src) = song_file(&lo, &vfs, sound) else { continue };
        let Some((rel, d)) = copy_file(&vfs, &out_dir, &mut copied, &mut bytes_total, &src) else { continue };
        text += &format!("song {:08X} {rel} {d:.2} 1.00\n", info.0);
        n_songs += 1;
    }
    println!("radio: {n_songs} song lines");
    // The static a weak station fades into (UIRadioStaticLP's file, radio.md §2).
    let hiss = dir.join("static.wav");
    match vfs.read("sound\\fx\\ui\\radio\\ui_radio_static_lp.wav").and_then(|r| r.ok()) {
        Some(b) if std::fs::metadata(&hiss).map_or(true, |m| m.len() != b.len() as u64) => std::fs::write(&hiss, &b).expect("static.wav"),
        Some(_) => {}
        None => println!("radio: the game's static (ui_radio_static_lp.wav) is not in its archives; the Vita makes its own"),
    }
    std::fs::write(dir.join("stations.txt"), &text).expect("stations.txt");
    println!("radio: {cooked} stations, {} files ({:.1} MiB), in {:.1} s", copied.values().filter(|v| v.is_some()).count(), bytes_total as f32 / 1048576.0, t.elapsed().as_secs_f32());
}
