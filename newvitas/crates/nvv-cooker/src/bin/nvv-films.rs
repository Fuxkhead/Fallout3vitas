//! nvv-films: turns the player's own films (`Data\Video\*.bik`) into the files the Vita's
//! film player reads — `cooked/video/<name>.nvj`, the pictures as baseline 4:2:0 JPEGs in
//! the `NVJ1` container (`nvv_game::jpeg::Film`), and `cooked/video/<name>.ogg`, the sound.
//! The step `tools/make_films.py` and `tools/make_intro_mjpeg.py` did by hand.
//!
//! The system's AvPlayer never showed a picture on the device, so New Vitas decodes the film
//! itself a picture at a time; the sound keeps the time and a missed picture is skipped.
//!
//! Usage: nvv-films <Data folder> <cooked folder> [options] [names...]
//!   --fps N          pictures a second for the films proper (default 24)
//!   --quality Q      ffmpeg -q:v for them, 2 best to 31 (default 3)
//!   --slides-fps N   for the ending's slides, b01.bik … b21.bik (default 12)
//!   --slides-quality Q   for those (default 7)
//!   --intro <name>   which film is written as intro.nvj (the one the menu plays when
//!                    the player leaves it alone, and New's opening). Without it: Fallout
//!                    3's own intro when it is there, else Fallout: New Vegas's.
//!   --again          convert a film even if its .nvj is already there (through the cooker:
//!                    set NVV_FILMS_AGAIN=1, the step's own arguments being fixed)
//!   --ffmpeg <path>  ffmpeg to run (else NVV_FFMPEG, else ffmpeg on the PATH)
//!
//! Nothing of the game is in New Vitas: this is made from the player's own copy, for their
//! own use, and the films are never distributed.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The Vita's screen: every film is scaled into it and letterboxed, never stretched.
const W: u32 = 480;
const H: u32 = 272;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 || args[0].starts_with("--") {
        eprintln!("usage: nvv-films <Data folder> <cooked folder> [--fps N] [--quality Q] [--slides-fps N] [--slides-quality Q] [--intro <name>] [--again] [--ffmpeg <path>] [names...]");
        std::process::exit(2);
    }
    let data = PathBuf::from(&args[0]);
    let out_dir = PathBuf::from(&args[1]).join("video");

    let opt = |name: &str| -> Option<String> { args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned() };
    let flag = |name: &str| -> bool { args.iter().any(|a| a == name) };
    let fps: u32 = opt("--fps").and_then(|v| v.parse().ok()).unwrap_or(24);
    let quality = opt("--quality").unwrap_or_else(|| "3".into());
    let slides_fps: u32 = opt("--slides-fps").and_then(|v| v.parse().ok()).unwrap_or(12);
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
            k += if matches!(a.as_str(), "--again") { 1 } else { 2 };
            continue;
        }
        only.push(stem_of(a));
        k += 1;
    }

    let Some(ffmpeg) = find_ffmpeg(opt("--ffmpeg")) else {
        // Not a failure: a cook without films is a game without its opening, nothing more.
        println!("films: ffmpeg is not on this PC, so the films are left for later");
        println!("       (install it, or name it with --ffmpeg, and run this step again:");
        println!("        Fallout3vitas-cooker.exe --only films)");
        return;
    };

    let Some(video) = video_dir(&data) else {
        println!("films: no Video folder in {} (nothing to convert)", data.display());
        return;
    };
    let mut biks = list_biks(&video);
    biks.sort();
    if biks.is_empty() {
        println!("films: no .bik films in {}", video.display());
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

    println!("films: {} in {}", biks.len(), video.display());
    let mut done = 0usize;
    let mut skipped = 0usize;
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
        // The ending's slides are stills with narration over them: more pictures a second
        // would only make the file bigger.
        let slides = is_slide(&stem);
        let (f, q) = if slides { (slides_fps, &slides_quality) } else { (fps, &quality) };
        match convert(&ffmpeg, src, &out_dir, &stem, f, q, again) {
            Ok(true) => done += 1,
            Ok(false) => skipped += 1,
            Err(e) => eprintln!("  {stem}: {e}"),
        }
    }

    // The menu's film and the opening are read as intro.nvj whatever the source was called.
    if let Some(name) = intro_src {
        if let Some(src) = biks.iter().find(|b| stem_of(&b.file_name().unwrap_or_default().to_string_lossy()) == name) {
            match convert(&ffmpeg, src, &out_dir, "intro", fps, &quality, again) {
                Ok(true) => {
                    done += 1;
                    println!("  the menu's film and the opening are {name}");
                }
                Ok(false) => skipped += 1,
                Err(e) => eprintln!("  intro: {e}"),
            }
        }
    } else {
        println!("  no intro film found, so the menu plays none");
    }
    println!("films: {done} converted, {skipped} already there, in {}", out_dir.display());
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
fn convert(ffmpeg: &str, src: &Path, out_dir: &Path, stem: &str, fps: u32, quality: &str, again: bool) -> Result<bool, String> {
    let nvj = out_dir.join(format!("{stem}.nvj"));
    let ogg = out_dir.join(format!("{stem}.ogg"));
    if nvj.is_file() && !again {
        return Ok(false);
    }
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
        .arg(&ogg)
        .status();
    if std::fs::metadata(&ogg).map(|m| m.len() == 0).unwrap_or(false) {
        let _ = std::fs::remove_file(&ogg);
    }

    // `NVJ1`, the size, the pictures a second times 1000 and how many there are, then each
    // picture's offset and length, then the JPEGs themselves.
    let mut frames: Vec<PathBuf> = std::fs::read_dir(&work).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jpg")).collect();
    frames.sort();
    if frames.is_empty() {
        clean();
        return Err("ffmpeg wrote no pictures".into());
    }
    let n = frames.len();
    let mut table = Vec::with_capacity(n * 8);
    let mut data: Vec<u8> = Vec::new();
    let mut off: u32 = 20 + 8 * n as u32;
    for f in &frames {
        let b = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
        table.extend_from_slice(&off.to_le_bytes());
        table.extend_from_slice(&(b.len() as u32).to_le_bytes());
        off = off.checked_add(b.len() as u32).ok_or("the film is over 4 GiB")?;
        data.extend_from_slice(&b);
    }
    let mut file = Vec::with_capacity(data.len() + table.len() + 20);
    file.extend_from_slice(b"NVJ1");
    for v in [W, H, fps * 1000, n as u32] {
        file.extend_from_slice(&v.to_le_bytes());
    }
    file.extend_from_slice(&table);
    file.extend_from_slice(&data);
    std::fs::write(&nvj, &file).map_err(|e| format!("{}: {e}", nvj.display()))?;
    clean();

    let sound = if ogg.is_file() { "with sound" } else { "no sound" };
    println!("  {stem}: {n} pictures at {fps} a second ({:.1} s), {:.1} MiB, {sound}", n as f32 / fps as f32, file.len() as f32 / 1048576.0);
    Ok(true)
}
