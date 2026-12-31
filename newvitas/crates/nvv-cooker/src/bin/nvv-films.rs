//! nvv-films: turns the player's own films (`Data\Video\*.bik`) into the files the Vita's
//! film player reads — `cooked/video/<name>.nvj`, the pictures as baseline 4:2:0 JPEGs in
//! the `NVJ1` container (`nvv_game::jpeg::Film`), and `cooked/video/<name>.ogg`, the sound.
//! The step `tools/make_films.py` and `tools/make_intro_mjpeg.py` did by hand.
//!
//! With ffmpeg on the PC it does the work, as before; without it (or with `--builtin`,
//! `NVV_FILMS_BUILTIN=1`) the films are read here, and the sound is a WAV of IMA ADPCM under
//! the same `.ogg` name: the player's reader goes by what is in the file.
//!
//! The system's AvPlayer never showed a picture on the device, so New Vitas decodes the film
//! itself a picture at a time; the sound keeps the time and a missed picture is skipped.
//!
//! Usage: nvv-films <Data folder> <cooked folder> [options] [names...]
//!   --fps N          pictures a second for the films proper (default 24)
//!   --quality Q      ffmpeg -q:v for them, 2 best to 31 (default 4)
//!   --slides-fps N   for the ending's slides, b01.bik … b21.bik (default 24)
//!   --slides-quality Q   for those (default 7)
//!   --intro <name>   which film is written as intro.nvj (the one the menu plays when
//!                    the player leaves it alone, and New's opening). Without it: Fallout
//!                    3's own intro when it is there, else Fallout: New Vegas's.
//!   --again          convert a film even if its .nvj is already there (through the cooker:
//!                    set NVV_FILMS_AGAIN=1, the step's own arguments being fixed)
//!   --ffmpeg <path>  ffmpeg to run (else NVV_FFMPEG, else ffmpeg on the PATH)
//!   --builtin        without ffmpeg, though there is one (else NVV_FILMS_BUILTIN)
//!
//! Nothing of the game is in New Vitas: this is made from the player's own copy, for their
//! own use, and the films are never distributed.

use std::path::{Path, PathBuf};
use std::process::Command;

use infinitier_bik_decoder::{BikOutputFormat, BikPixels, BikStreamingDecoder};

/// The Vita's screen at three quarters: every film is scaled into it and letterboxed, never
/// stretched. (Half before 2026-12-31: soft.)
const W: u32 = 720;
const H: u32 = 408;

/// Whether a film cooked before is of this size and rate (an old one is made again).
fn is_new(nvj: &Path, fps: u32) -> bool {
    use std::io::Read;
    let mut head = [0u8; 16];
    std::fs::File::open(nvj).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head[4..8] == W.to_le_bytes() && head[8..12] == H.to_le_bytes() && head[12..16] == (fps * 1000).to_le_bytes()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 || args[0].starts_with("--") {
        eprintln!("usage: nvv-films <Data folder> <cooked folder> [--fps N] [--quality Q] [--slides-fps N] [--slides-quality Q] [--intro <name>] [--again] [--ffmpeg <path>] [--builtin] [names...]");
        std::process::exit(2);
    }
    let data = PathBuf::from(&args[0]);
    let out_dir = PathBuf::from(&args[1]).join("video");

    let opt = |name: &str| -> Option<String> { args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned() };
    let flag = |name: &str| -> bool { args.iter().any(|a| a == name) };
    let fps: u32 = opt("--fps").and_then(|v| v.parse().ok()).unwrap_or(24);
    let quality = opt("--quality").unwrap_or_else(|| "4".into());
    let slides_fps: u32 = opt("--slides-fps").and_then(|v| v.parse().ok()).unwrap_or(24);
    let slides_quality = opt("--slides-quality").unwrap_or_else(|| "7".into());
    // Through the cooker the step's own arguments are fixed, so the environment is how a
    // player asks for films they already have to be made again.
    let again = flag("--again") || std::env::var("NVV_FILMS_AGAIN").is_ok();
    // Anything left that is not an option or an option's value: the films named.
    let mut only: Vec<String> = Vec::new();
    let mut k = 2;
    while k < args.len() {
        let a = &args[k];
        if a.starts_with("--") {
            k += if matches!(a.as_str(), "--again" | "--builtin") { 1 } else { 2 };
            continue;
        }
        only.push(stem_of(a));
        k += 1;
    }

    let builtin = flag("--builtin") || std::env::var("NVV_FILMS_BUILTIN").is_ok();
    let ffmpeg = find_ffmpeg(opt("--ffmpeg")).filter(|_| !builtin);
    println!("films: {}", if ffmpeg.is_some() { "made with this PC's ffmpeg" } else { "made by the cooker itself (no ffmpeg needed); a few minutes" });

    // The game folder's films, and the player's own Fallout 3's that it has not got (its
    // opening, the ending's slides: the TTW installer does not always copy them).
    let mut biks = video_dir(&data).map(|v| list_biks(&v)).unwrap_or_default();
    let here = biks.len();
    if let Some(v) = std::env::var_os("NVV_F3DATA").map(PathBuf::from).and_then(|d| video_dir(&d)) {
        for b in list_biks(&v) {
            let stem = stem_of(&b.file_name().unwrap_or_default().to_string_lossy());
            if !biks.iter().any(|h| stem_of(&h.file_name().unwrap_or_default().to_string_lossy()) == stem) {
                biks.push(b);
            }
        }
    }
    biks.sort();
    if biks.is_empty() {
        println!("films: no .bik films in {} or in Fallout 3 (nothing to convert)", data.join("Video").display());
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        eprintln!("{}: {e}", out_dir.display());
        std::process::exit(1);
    }

    // A Fallout 3 cook has no use for Fallout: New Vegas's own opening, and it is 100 MiB
    // of card either way (`nvv-cooker --f3-only` writes `f3only true` into profile.txt).
    let f3_only = std::fs::read_to_string(PathBuf::from(&args[1]).join("profile.txt")).unwrap_or_default().lines().any(|l| l.trim() == "f3only true");

    // Which film the menu's and the opening's intro.nvj is made from. Chosen first, so it
    // is converted once under that name instead of twice under two (the same 119 MiB stood
    // on the card as both `fallout intro vsk.nvj` and `intro.nvj`, 2026-12-18). Fallout 3's
    // own openings are played by the game itself, never asked for by a script's PlayBink,
    // so nothing looks for the source's own name.
    let stems: Vec<String> = biks.iter().map(|b| stem_of(&b.file_name().unwrap_or_default().to_string_lossy())).collect();
    let intro_src = opt("--intro")
        .map(|n| stem_of(&n))
        .or_else(|| stems.iter().find(|s| is_f3_intro(s)).cloned())
        .or_else(|| (!f3_only).then(|| stems.iter().find(|s| s.as_str() == "fnvintro").cloned()).flatten());

    println!("films: {here} in the game folder, {} more in Fallout 3", biks.len() - here);
    let mut done = 0usize;
    let mut skipped = 0usize;
    let mut bad = 0usize;
    for src in &biks {
        let stem = stem_of(&src.file_name().unwrap_or_default().to_string_lossy());
        if !only.is_empty() && !only.contains(&stem) {
            continue;
        }
        // New Vegas's opening is New Vegas's.
        if f3_only && stem == "fnvintro" {
            println!("  fnvintro: left out, this cook is Fallout 3 only");
            continue;
        }
        // The intro is written once, below, as intro.nvj.
        if intro_src.as_deref() == Some(stem.as_str()) {
            continue;
        }
        // The ending's slides are stills with narration over them: a little more squeezed.
        let slides = is_slide(&stem);
        let (f, q) = if slides { (slides_fps, &slides_quality) } else { (fps, &quality) };
        match convert(ffmpeg.as_deref(), src, &out_dir, &stem, f, q, again) {
            Ok(true) => done += 1,
            Ok(false) => skipped += 1,
            Err(e) => {
                bad += 1;
                eprintln!("  {stem}: {e}");
            }
        }
    }

    // The menu's film and the opening are read as intro.nvj whatever the source was called.
    if let Some(name) = intro_src {
        if let Some(src) = biks.iter().find(|b| stem_of(&b.file_name().unwrap_or_default().to_string_lossy()) == name) {
            match convert(ffmpeg.as_deref(), src, &out_dir, "intro", fps, &quality, again) {
                Ok(true) => {
                    done += 1;
                    println!("  the menu's film and the opening are {name}");
                }
                Ok(false) => skipped += 1,
                Err(e) => {
                    bad += 1;
                    eprintln!("  intro: {e}");
                }
            }
        }
    } else {
        println!("  no intro film found, so the menu plays none");
    }
    println!("films: {done} converted, {skipped} already there{}, in {}", if bad > 0 { format!(", {bad} not read") } else { String::new() }, out_dir.display());
    // (Tells the game that these are of this size.)
    if only.is_empty() && bad == 0 {
        let _ = std::fs::write(out_dir.join("films.txt"), format!("{W} {H}\n"));
    }
}

/// The file's name in lower case without its `.bik`, which is how the game's scripts and the
/// player's cooked folder both name a film.
fn stem_of(name: &str) -> String {
    let n = name.rsplit(['\\', '/']).next().unwrap_or(name).to_ascii_lowercase();
    n.strip_suffix(".bik").unwrap_or(&n).to_string()
}

/// One of Fallout 3's ending slides (b01 … b21): a still, not a film.
fn is_slide(stem: &str) -> bool {
    let rest = stem.strip_prefix('b').unwrap_or("");
    !rest.is_empty() && rest.len() <= 2 && rest.chars().all(|c| c.is_ascii_digit())
}

/// Fallout 3's own opening film, whatever its exact name in this copy ("Fallout INTRO Vsk").
fn is_f3_intro(stem: &str) -> bool {
    stem.contains("intro") && stem.contains("fallout") && !stem.contains("fnv")
}

/// `Data\Video`, whatever its case on this filesystem.
fn video_dir(data: &Path) -> Option<PathBuf> {
    let plain = data.join("Video");
    if plain.is_dir() {
        return Some(plain);
    }
    std::fs::read_dir(data).ok()?.flatten().map(|e| e.path()).find(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("video")))
}

/// Every `.bik` in the folder, once each (Windows lists `.bik` and `.BIK` alike).
fn list_biks(video: &Path) -> Vec<PathBuf> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for e in std::fs::read_dir(video).into_iter().flatten().flatten() {
        let p = e.path();
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".bik") && !seen.contains(&name) {
            seen.push(name);
            out.push(p);
        }
    }
    out
}

/// ffmpeg to run: the one named, else `NVV_FFMPEG`, else one on the PATH. None when it does
/// not answer `-version`.
fn find_ffmpeg(given: Option<String>) -> Option<String> {
    let tries: Vec<String> = given.into_iter().chain(std::env::var("NVV_FFMPEG").ok()).chain(["ffmpeg".to_string()]).collect();
    tries.into_iter().find(|f| Command::new(f).arg("-version").output().is_ok_and(|o| o.status.success()))
}

/// One film. Ok(true) when it was converted, Ok(false) when its `.nvj` was already there.
fn convert(ffmpeg: Option<&str>, src: &Path, out_dir: &Path, stem: &str, fps: u32, quality: &str, again: bool) -> Result<bool, String> {
    let nvj = out_dir.join(format!("{stem}.nvj"));
    let ogg = out_dir.join(format!("{stem}.ogg"));
    if is_new(&nvj, fps) && !again {
        return Ok(false);
    }
    if let Some(f) = ffmpeg {
        match with_ffmpeg(f, src, &nvj, &ogg, stem, fps, quality) {
            Ok(()) => return Ok(true),
            Err(e) => println!("  {stem}: {e}; read by the cooker itself instead"),
        }
    }
    read_here(src, &nvj, &ogg, stem, fps, quality).map(|()| true)
}

/// A film read, scaled and written here, with nothing else needed.
fn read_here(src: &Path, nvj: &Path, ogg: &Path, stem: &str, fps: u32, quality: &str) -> Result<(), String> {
    let f = std::fs::File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut film = BikStreamingDecoder::new(std::io::BufReader::with_capacity(1 << 20, f), stem).map_err(|e| format!("not a film the cooker reads ({e})"))?.with_output_format(BikOutputFormat::Rgba);
    let (w, h, us) = (film.width() as usize, film.height() as usize, film.frame_duration_us().max(1) as u64);
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
        return Err(format!("its size, {w} x {h}, is not a film's"));
    }
    let q = quality_of(quality);
    let fit = Fit::new(w, h);
    let (mut pics, mut sound, mut rate, mut channels): (Vec<Vec<u8>>, Vec<i16>, u32, u16) = (Vec::new(), Vec::new(), 0, 2);
    let mut i = 0u64;
    let mut told = std::time::Instant::now();
    let total = film.frame_count();
    loop {
        // A broken film ends there, with what it had, not the cook.
        let next = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| film.next_frame().map_err(|e| e.to_string()))).unwrap_or_else(|_| Err("the film is broken there".into()));
        let frame = match next {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) if pics.is_empty() => return Err(e),
            Err(e) => {
                println!("  {stem}: picture {i} of {total}: {e}; it ends there");
                break;
            }
        };
        for a in frame.audio {
            (rate, channels) = (a.sample_rate, a.channels.max(1) as u16);
            sound.extend(a.samples);
        }
        // Every picture due while this one is shown.
        let until = (i + 1) * us;
        if (pics.len() as u64) * 1_000_000 < until * fps as u64 {
            if let BikPixels::Rgba(px) = &frame.video.pixels {
                let jpg = jpeg(&fit.scale(px), q)?;
                while (pics.len() as u64) * 1_000_000 < until * fps as u64 {
                    pics.push(jpg.clone());
                }
            }
        }
        i += 1;
        if told.elapsed().as_secs() >= 10 {
            told = std::time::Instant::now();
            println!("  {stem}: {} of 100", i * 100 / total.max(1) as u64);
        }
    }
    if pics.is_empty() {
        return Err("it has no pictures".into());
    }
    let _ = std::fs::remove_file(ogg);
    if rate > 0 && !sound.is_empty() {
        std::fs::write(ogg, ima_wav(&sound, channels.min(2), rate)).map_err(|e| format!("{}: {e}", ogg.display()))?;
    }
    write_nvj(nvj, &pics, fps, stem, ogg.is_file())
}

/// ffmpeg's `-q:v` (2 best to 31) as a JPEG quality of about the same size.
fn quality_of(q: &str) -> u8 {
    let q: f32 = q.parse().unwrap_or(3.0);
    (100.0 - q.clamp(1.0, 31.0) * 3.6).clamp(20.0, 95.0) as u8
}

fn jpeg(rgb: &[u8], quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, quality);
    // Baseline, a colour for four pixels: what New Vitas's own decoder reads.
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
    e.set_progressive(false);
    e.encode(rgb, W as u16, H as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
    Ok(out)
}

/// A film's picture scaled into the Vita's: as wide or as high as fits, black beside it.
struct Fit {
    from: (usize, usize),
    to: (usize, usize),
    /// Of each column and row of the scaled picture: the first of those it is made of, and
    /// how much of each.
    cols: Vec<(usize, Vec<f32>)>,
    rows: Vec<(usize, Vec<f32>)>,
}

impl Fit {
    fn new(w: usize, h: usize) -> Fit {
        let k = (W as f32 / w as f32).min(H as f32 / h as f32);
        let to = (((w as f32 * k).round() as usize).clamp(1, W as usize), ((h as f32 * k).round() as usize).clamp(1, H as usize));
        // A triangle as wide as the pixels that go into one (at least one each side).
        let weights = |from: usize, to: usize| -> Vec<(usize, Vec<f32>)> {
            let step = from as f32 / to as f32;
            let reach = step.max(1.0);
            (0..to)
                .map(|i| {
                    let mid = (i as f32 + 0.5) * step - 0.5;
                    let first = (mid - reach).ceil().max(0.0) as usize;
                    let last = ((mid + reach).floor() as usize).min(from - 1);
                    let mut v: Vec<f32> = (first..=last).map(|j| (1.0 - (j as f32 - mid).abs() / reach).max(0.0)).collect();
                    let sum: f32 = v.iter().sum();
                    if sum > 0.0 {
                        v.iter_mut().for_each(|x| *x /= sum);
                    } else {
                        v = vec![1.0];
                    }
                    (first.min(from - 1), v)
                })
                .collect()
        };
        Fit { from: (w, h), to, cols: weights(w, to.0), rows: weights(h, to.1) }
    }

    /// RGBA of the film's size in, RGB of the Vita's out.
    fn scale(&self, px: &[u8]) -> Vec<u8> {
        let (w, h) = self.from;
        let (tw, th) = self.to;
        let mut out = vec![0u8; (W * H * 3) as usize];
        if px.len() < w * h * 4 {
            return out;
        }
        let mut wide = vec![0f32; tw * h * 3];
        for y in 0..h {
            let line = &px[y * w * 4..(y + 1) * w * 4];
            for (x, (first, ws)) in self.cols.iter().enumerate() {
                let to = &mut wide[(y * tw + x) * 3..][..3];
                for (j, k) in ws.iter().enumerate() {
                    let p = &line[(first + j) * 4..][..3];
                    for c in 0..3 {
                        to[c] += p[c] as f32 * k;
                    }
                }
            }
        }
        let (x0, y0) = ((W as usize - tw) / 2, (H as usize - th) / 2);
        let mut row = vec![0f32; tw * 3];
        for (y, (first, ws)) in self.rows.iter().enumerate() {
            row.fill(0.0);
            for (j, k) in ws.iter().enumerate() {
                for (r, v) in row.iter_mut().zip(&wide[(first + j) * tw * 3..][..tw * 3]) {
                    *r += v * k;
                }
            }
            let at = ((y0 + y) * W as usize + x0) * 3;
            for (o, v) in out[at..at + tw * 3].iter_mut().zip(&row) {
                *o = (v + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
        out
    }
}

/// Sound as a WAV of IMA ADPCM (four bits a sample) [documented: Microsoft's and IMA's
/// "Recommended Practices for Enhancing Digital Audio Compatibility", DVI ADPCM Wave type].
fn ima_wav(pcm: &[i16], channels: u16, rate: u32) -> Vec<u8> {
    const STEPS: [i32; 89] = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282,
        1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
    ];
    const MOVES: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];
    let ch = channels.max(1) as usize;
    let block = 1024 * ch;
    // A block: a sample and its step's place a channel, then eight samples a channel at a time.
    let per = (block / ch - 4) * 2 + 1;
    let frames = pcm.len() / ch;
    let mut data = Vec::with_capacity(pcm.len() / 2 + block);
    let mut index = vec![0i32; ch];
    for b in 0..frames.div_ceil(per) {
        let at = |i: usize, c: usize| pcm[(b * per + i).min(frames - 1) * ch + c] as i32;
        let mut last: Vec<i32> = (0..ch).map(|c| at(0, c)).collect();
        for c in 0..ch {
            data.extend_from_slice(&(last[c] as i16).to_le_bytes());
            data.extend_from_slice(&[index[c] as u8, 0]);
        }
        for g in 0..(per - 1) / 8 {
            for c in 0..ch {
                let mut byte = 0u8;
                for k in 0..8 {
                    let step = STEPS[index[c] as usize];
                    let mut d = at(1 + g * 8 + k, c) - last[c];
                    let mut code = if d < 0 { 8 } else { 0 };
                    d = d.abs();
                    let mut moved = step >> 3;
                    for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
                        if d >= part {
                            code |= bit;
                            d -= part;
                            moved += part;
                        }
                    }
                    last[c] = (last[c] + if code & 8 != 0 { -moved } else { moved }).clamp(-32768, 32767);
                    index[c] = (index[c] + MOVES[(code & 7) as usize]).clamp(0, 88);
                    if k % 2 == 0 {
                        byte = code as u8;
                    } else {
                        data.push(byte | (code as u8) << 4);
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(data.len() + 60);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(52 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&20u32.to_le_bytes());
    for v in [0x11u16, ch as u16] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&((rate as u64 * block as u64 / per as u64) as u32).to_le_bytes());
    for v in [block as u16, 4, 2, per as u16] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"fact");
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&(frames as u32).to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

fn with_ffmpeg(ffmpeg: &str, src: &Path, nvj: &Path, ogg: &Path, stem: &str, fps: u32, quality: &str) -> Result<(), String> {
    let work = std::env::temp_dir().join(format!("nvv-film-{stem}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let clean = || {
        let _ = std::fs::remove_dir_all(&work);
    };

    // The pictures: into the Vita's screen, letterboxed rather than stretched, and baseline
    // 4:2:0 because that is what New Vitas's own decoder reads.
    let vf = format!("fps={fps},scale={W}:{H}:force_original_aspect_ratio=decrease:flags=lanczos,pad={W}:{H}:(ow-iw)/2:(oh-ih)/2");
    let pics = work.join("f%06d.jpg");
    let st = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(src)
        .args(["-an", "-vf", &vf, "-q:v", quality, "-pix_fmt", "yuvj420p"])
        .arg(&pics)
        .status()
        .map_err(|e| format!("ffmpeg would not start: {e}"))?;
    if !st.success() {
        clean();
        return Err(format!("ffmpeg could not read {}", src.display()));
    }

    // The sound, when the film has any (a silent one leaves no .ogg behind).
    let _ = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(src)
        .args(["-vn", "-ac", "2", "-ar", "44100", "-c:a", "libvorbis", "-q:a", "4"])
        .arg(ogg)
        .status();
    if std::fs::metadata(ogg).map(|m| m.len() == 0).unwrap_or(false) {
        let _ = std::fs::remove_file(ogg);
    }

    let mut frames: Vec<PathBuf> = std::fs::read_dir(&work).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jpg")).collect();
    frames.sort();
    if frames.is_empty() {
        clean();
        return Err("ffmpeg wrote no pictures".into());
    }
    let pics: Result<Vec<Vec<u8>>, String> = frames.iter().map(|f| std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))).collect();
    clean();
    write_nvj(nvj, &pics?, fps, stem, ogg.is_file())
}

/// `NVJ1`, the size, the pictures a second times 1000 and how many there are, then each
/// picture's offset and length, then the JPEGs themselves.
fn write_nvj(nvj: &Path, pics: &[Vec<u8>], fps: u32, stem: &str, sound: bool) -> Result<(), String> {
    let n = pics.len();
    let mut table = Vec::with_capacity(n * 8);
    let mut data: Vec<u8> = Vec::new();
    let mut off: u32 = 20 + 8 * n as u32;
    for b in pics {
        table.extend_from_slice(&off.to_le_bytes());
        table.extend_from_slice(&(b.len() as u32).to_le_bytes());
        off = off.checked_add(b.len() as u32).ok_or("the film is over 4 GiB")?;
        data.extend_from_slice(b);
    }
    let mut file = Vec::with_capacity(data.len() + table.len() + 20);
    file.extend_from_slice(b"NVJ1");
    for v in [W, H, fps * 1000, n as u32] {
        file.extend_from_slice(&v.to_le_bytes());
    }
    file.extend_from_slice(&table);
    file.extend_from_slice(&data);
    std::fs::write(nvj, &file).map_err(|e| format!("{}: {e}", nvj.display()))?;
    println!("  {stem}: {n} pictures at {fps} a second ({:.1} s), {:.1} MiB, {}", n as f32 / fps as f32, file.len() as f32 / 1048576.0, if sound { "with sound" } else { "no sound" });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The player's own reader takes the sound under its `.ogg` name, as it was.
    #[test]
    fn the_sound_plays_back_as_it_was() {
        let rate = 48_000;
        let pcm: Vec<i16> = (0..rate * 2).flat_map(|i| {
            let t = i as f32 / rate as f32 * std::f32::consts::TAU;
            [((t * 220.0).sin() * 9000.0 + (t * 1310.0).sin() * 3000.0) as i16, ((t * 330.0).sin() * 12000.0) as i16]
        }).collect();
        let wav = ima_wav(&pcm, 2, rate as u32);
        assert!(wav.len() < pcm.len() * 2 / 3);
        let s = nvv_audio::decode(wav, "ogg").unwrap();
        assert_eq!((s.rate, s.channels), (48_000, 2));
        assert!(s.data.len() >= pcm.len(), "{} {}", s.data.len(), pcm.len());
        let off: f64 = pcm.iter().zip(&s.data).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>() / pcm.len() as f64;
        assert!(off.sqrt() < 350.0, "off by {}", off.sqrt());
    }

    /// A 4:3 picture stands in the middle, its colours kept, black beside it, and New
    /// Vitas's own decoder reads it.
    #[test]
    fn a_picture_fits_the_screen() {
        let (w, h) = (640usize, 480usize);
        let px: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [200, 40, 40, 255] } else { [40, 60, 210, 255] }).collect();
        let jpg = jpeg(&Fit::new(w, h).scale(&px), 90).unwrap();
        let img = nvv_game::jpeg::decode(&jpg).unwrap();
        assert_eq!((img.w as u32, img.h as u32), (W, H));
        let at = |x: usize, y: usize| -> [i32; 3] { std::array::from_fn(|c| img.rgba[(y * W as usize + x) * 4 + c] as i32) };
        let near = |a: [i32; 3], b: [i32; 3]| (0..3).all(|c| (a[c] - b[c]).abs() < 14);
        assert!(near(at(8, 200), [0; 3]) && near(at(220, 200), [200, 40, 40]) && near(at(500, 200), [40, 60, 210]), "{:?} {:?} {:?}", at(8, 200), at(220, 200), at(500, 200));
    }
}
