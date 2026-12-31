//! nvv-cooker: makes Fallout3vitas's cooked data from the player's own Fallout 3, played
//! through Tale of Two Wastelands. `Fallout3vitas-cooker.exe` finds the folders, checks them
//! and starts this one, which runs every cook step in order (the list in `steps.txt`, built
//! in; the tools are the executables next to this one). The game's files are only read. A
//! finished step is not run again: a cook cut short goes on where it stopped.
//!
//! Usage (from Fallout3vitas-cooker, which gives the folders itself):
//!                   nvv-cooker --game <TTW Data folder> --f3-only --profile F3 --mods <a.esm,...>
//!                   [--out <folder>] [--from <step>] [--only <step>] [--steps <file>] [--list]
//!                   [--code-page <1252|1251|1250|936>] [--card <X:> | --copy | --no-copy]
//!
//! It cooks Fallout 3 and nothing else (`f3only`): started without `--f3-only` it stops. A
//! plain New Vegas or Tale of Two Wastelands cook made by mistake gave a player TTW's title
//! and no letters at all (2026-12-28).
//!
//! `NVV_F3DATA`, the Data folder of the player's real Fallout 3: its menu, music, fonts and
//! films, which the TTW folder has not got (`nvv-f3menu`, `nvv-films`).
//!
//! The Vita: at the end it looks for the card VitaShell shows over USB (ux0: as a drive) and,
//! run in its own window, asks whether to copy the cooked folder to it (robocopy: only what
//! changed, without the work files). `--card X:` copies to that drive, `--copy` to the one
//! found without asking, `--no-copy` never copies.
//!
//! Translations: a Russian copy's language plugins (`<master>_lang.esp`) are loaded after the
//! masters, and the code page of the text (Windows-1251 for Russian, 936/GBK for simplified
//! Chinese) is read from the plugins' text (NVForever's guess) unless `--code-page` (or
//! `NVF_CODE_PAGE`) names it. A copy in another code page than English's also has its Data
//! folder's loose files read (its fonts and translated files are loose); a Chinese text has
//! its characters drawn from a font of this PC (`nvv-cjkfont`; `NVV_CJK_FONT` names another).
//!
//! Nothing of the game is in this program: what it writes comes from the copy it is pointed
//! at, for that player's own use.

mod achievements;
mod f3only;
// Finding the games is the starting program's; Steam's folders are read here too.
#[allow(dead_code)]
mod find;
mod logic;
mod scriptcells;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// The steps, built in (`--steps` reads another list).
const STEPS: &str = include_str!("steps.txt");

/// The plugins New Vitas plays, in their load order: the game, its add-ons, the packs. Only
/// `FalloutNV.esm` is required; the others are used when the copy has them.
const LOAD_ORDER: [&str; 10] = [
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

/// About how much room the cooked folder takes (bytes), and the work files besides.
const ROOM_NEEDED: u64 = 14 << 30;

struct Step {
    name: String,
    tool: String,
    args: Vec<String>,
    optional: bool,
}

fn parse_steps(text: &str) -> Vec<Step> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let first = words.next()?;
            let (optional, name) = match first.strip_prefix('?') {
                Some(n) => (true, n.to_string()),
                None => (false, first.to_string()),
            };
            let tool = words.next()?.to_string();
            Some(Step { name, tool, args: words.map(str::to_string).collect(), optional })
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let steps_text = match opt("--steps") {
        Some(p) => std::fs::read_to_string(&p).unwrap_or_else(|e| fail(&format!("cannot read {p}: {e}"))),
        None => STEPS.to_string(),
    };
    let steps = parse_steps(&steps_text);
    if args.iter().any(|a| a == "--list") {
        for s in &steps {
            println!("{}{:12} {} {}", if s.optional { "?" } else { " " }, s.name, s.tool, s.args.join(" "));
        }
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", include_str!("main.rs").lines().take_while(|l| l.starts_with("//!")).map(|l| l.trim_start_matches("//!").trim_start()).collect::<Vec<_>>().join("\n"));
        return;
    }
    // Fallout 3 and nothing else.
    let f3_only = args.iter().any(|a| a == "--f3-only");
    if !f3_only {
        fail("This is the part that does the work. Start Fallout3vitas-cooker.exe instead: it finds your\nfolders, checks them, and cooks Fallout 3.");
    }

    // The game.
    let data = match opt("--game") {
        Some(g) => data_dir(Path::new(&g)).unwrap_or_else(|| fail(&format!("no FalloutNV.esm under {g} (give your Tale of Two Wastelands folder or its Data folder)"))),
        None => fail("--game <your Tale of Two Wastelands folder> is missing: start Fallout3vitas-cooker.exe, which asks for it"),
    };
    println!("Game: {}", data.display());
    let fallout3 = std::env::var_os("NVV_F3DATA").map(PathBuf::from).filter(|p| p.is_dir());
    match &fallout3 {
        Some(p) => println!("Fallout 3: {}", p.display()),
        None => println!("Fallout 3: not given, so its menu music and part of its menu will be missing"),
    }
    let base: Vec<&str> = LOAD_ORDER.iter().copied().filter(|p| data.join(p).is_file()).collect();
    let missing: Vec<&str> = LOAD_ORDER.iter().copied().filter(|p| !base.contains(p)).collect();
    // A mod profile: the plugins after the game's own.
    let profile = opt("--profile").map(|n| profile_name(&n).unwrap_or_else(|| fail(&format!("the profile name {n:?} must be 1-24 letters, digits, - or _"))));
    let mods = opt("--mods").map(|m| mod_list(&data, &base, &m)).unwrap_or_default();
    if !mods.iter().any(|m| m.eq_ignore_ascii_case("Fallout3.esm")) {
        fail("--mods must name Fallout3.esm and TTW's other plugins (Fallout3vitas-cooker.exe gives them)");
    }
    if !mods.is_empty() && profile.is_none() {
        fail("--mods needs --profile <name>: a mod profile is cooked apart from the plain game");
    }
    if !mods.is_empty() {
        // The tools read the Data folder's loose files too (nvv_cook::Vfs), as the game does.
        std::env::set_var("NVV_LOOSE_DATA", "1");
    }
    // A translated copy's language plugins (a Russian copy: the text of each master in
    // `<master>_lang.esp`, fonts.md §2.1), after the masters, as NVForever loads them.
    let langs: Vec<String> = base
        .iter()
        .map(|m| format!("{}_lang.esp", m.trim_end_matches(".esm")))
        .filter(|l| data.join(l).is_file() && !mods.iter().any(|m| m.eq_ignore_ascii_case(l)))
        .collect();
    let plugins: Vec<&str> = base.iter().copied().chain(langs.iter().map(String::as_str)).chain(mods.iter().map(String::as_str)).collect();
    println!("Plugins: {}", plugins.join(", "));
    // The code page of their text, for every tool (fnv_util::text reads NVF_CODE_PAGE).
    let page = code_page(opt("--code-page"), &data, &plugins);
    std::env::set_var(fnv_util::text::ENV, page.number().to_string());
    if page != fnv_util::text::CodePage::Windows1252 || !langs.is_empty() {
        // A translation's fonts and files are loose in the Data folder (a Russian copy's
        // fonts, fonts.md §2.1): read over the archives, as the game does.
        std::env::set_var("NVV_LOOSE_DATA", "1");
    }
    if let Some(p) = &profile {
        println!("Mod profile: {p} ({} mods)", mods.len());
    }
    if !missing.is_empty() {
        println!("Not in this copy (left out): {}", missing.join(", "));
    }

    // Where the tools and NVForever's schemas are: next to this program.
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
    let schemas = [here.join("schemas"), here.join("..").join("schemas"), here.join("../../../nvforever/schemas")]
        .into_iter()
        .find(|p| p.join("fnv").is_dir() && p.join("nif").is_dir())
        .unwrap_or_else(|| fail(&format!("NVForever's schemas (schemas/fnv and schemas/nif) are not next to {}", here.display())));

    // Where the cooked data goes.
    let default_out = match &profile {
        Some(p) => here.join("profiles").join(p).join("cooked"),
        None => here.join("cooked"),
    };
    let out = PathBuf::from(opt("--out").unwrap_or_else(|| default_out.to_string_lossy().into_owned()));
    std::fs::create_dir_all(&out).unwrap_or_else(|e| fail(&format!("cannot make {}: {e}", out.display())));
    // What the Vita's Mods screen shows of it.
    if let Some(p) = &profile {
        let text = format!("name {p}
mods {}
{}", mods.join(" "), if f3_only { "f3only true\n" } else { "" });
        std::fs::write(out.join("profile.txt"), text).unwrap_or_else(|e| fail(&format!("cannot write profile.txt: {e}")));
    }
    let work = out.join("_work");
    let done_dir = work.join("done");
    std::fs::create_dir_all(&done_dir).unwrap_or_else(|e| fail(&format!("cannot make {}: {e}", done_dir.display())));
    let logic_dir = work.join("logic");
    println!("Cooked data: {}", out.display());
    if let Some(free) = free_bytes(&out) {
        println!("Free there: {:.1} GiB (about {:.0} GiB are needed)", free as f64 / (1u64 << 30) as f64, ROOM_NEEDED as f64 / (1u64 << 30) as f64);
        if free < ROOM_NEEDED {
            println!("Warning: that may not be enough room.");
        }
    }

    // A different copy or load order than the cook already there: start again.
    let manifest = manifest_text(&data, &plugins, page);
    let old = std::fs::read_to_string(out.join("cook-manifest.txt")).unwrap_or_default();
    if !old.is_empty() && first_lines(&old) != first_lines(&manifest) {
        println!("The folder holds a cook of another copy or load order: every step runs again.");
        let _ = std::fs::remove_dir_all(&done_dir);
        let _ = std::fs::create_dir_all(&done_dir);
    }
    std::fs::write(out.join("cook-manifest.txt"), &manifest).unwrap_or_else(|e| fail(&format!("cannot write the manifest: {e}")));
    // The Vita reads its text in the same code page.
    nvv_cooked::text::write(&out, page).unwrap_or_else(|e| fail(&format!("cannot write {}: {e}", nvv_cooked::text::FILE)));

    // Fallout 3 only: every step reads the filtered copies of the plugins, with the Data
    // folder's archives and loose folders linked beside them (made once for this load order).
    let data = if f3_only {
        let dir = work.join("f3data");
        println!("Fallout 3 only: the plugins without the Mojave, in {}", dir.display());
        match f3only::prepare(&data, &dir, &plugins, base.len(), &manifest) {
            Ok(lines) => {
                for l in lines {
                    println!("  {l}");
                }
            }
            Err(e) => fail(&format!("Fallout 3 only: {e}")),
        }
        dir
    } else {
        data
    };

    let from = opt("--from");
    let only = opt("--only");
    if let Some(n) = from.as_ref().or(only.as_ref()) {
        if !steps.iter().any(|s| &s.name == n) {
            fail(&format!("no step named {n} (Fallout3vitas-cooker.exe --list shows them)"));
        }
    }
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(out.join("cook-log.txt")).ok();
    let fill = |a: &str| -> Vec<String> {
        if a == "{plugins}" {
            return plugins.iter().map(|p| p.to_string()).collect();
        }
        vec![a
            .replace("{data}", &data.to_string_lossy())
            .replace("{esm}", &schemas.join("fnv").to_string_lossy())
            .replace("{nif}", &schemas.join("nif").to_string_lossy())
            .replace("{out}", &out.to_string_lossy())
            .replace("{logic}", &logic_dir.to_string_lossy())]
    };

    let total = Instant::now();
    let mut started = from.is_none();
    let mut skipped_optional = Vec::new();
    let mut ran_again = false;
    for (k, s) in steps.iter().enumerate() {
        if let Some(o) = &only {
            if &s.name != o {
                continue;
            }
        } else if !started {
            if Some(&s.name) == from.as_ref() {
                started = true;
            } else {
                continue;
            }
        }
        let marker = done_dir.join(&s.name);
        // Done, but by an older cooker (or it cannot be told): run again, and with it the
        // steps that pack what it wrote.
        let stale = marker.exists() && nvv_cooked::revisions::WANTED.iter().any(|w| w.step == s.name && nvv_cooked::revisions::old(&out, w, &nvv_cooked::revisions::read(&out)) != Some(false));
        let repack = ran_again && matches!(s.name.as_str(), "shrink" | "texpak");
        // `--from`: that step and those after it run again, done or not.
        if only.is_none() && from.is_none() && marker.exists() && !stale && !repack {
            println!("[{}/{}] {}: done before", k + 1, steps.len(), s.name);
            continue;
        }
        // A step reading the logic plugins after they were dropped (a cook done, run again
        // with --from): they are made again first (a second's work).
        if s.tool != "@logic" && s.args.iter().any(|a| a.contains("{logic}")) && !logic_dir.join(plugins[0]).is_file() {
            println!("  (the logic plugins are made again first)");
            if let Err(e) = logic::write(&data, &logic_dir, &plugins) {
                fail(&format!("the logic plugins: {e}"));
            }
        }
        let mut args: Vec<String> = s.args.iter().flat_map(|a| fill(a)).collect();
        // Fallout 3 only: the Mojave's cells are gone, so not its distant land either (42 MiB
        // of a world never seen); its empty record still gives the sky and the water.
        if f3_only && s.name == "world" {
            args.retain(|a| a != "--lod");
        }
        // Fallout 3's loading screens without New Vegas's; its menu is the `menu` step's.
        if f3_only && s.tool == "nvv-loading" {
            args.push("--f3".to_string());
        }
        // Fallout 3 only: the voices and lip sync of Fallout 3's, its add-ons' and TTW's
        // lines; New Vegas's (its quests' and companions') are never heard there.
        if f3_only && (s.tool == "nvv-voices" || s.tool == "nvv-lips") {
            let own: Vec<String> = plugins[base.len()..].iter().map(|p| p.to_ascii_lowercase()).collect();
            args.push("--only".to_string());
            args.push(own.join(","));
        }
        if stale && only.is_none() && from.is_none() {
            println!("\n  (done before, by an older cooker: again)");
        }
        println!("\n[{}/{}] {} ...", k + 1, steps.len(), s.name);
        note(&mut log, &format!("== step {} ({} {})", s.name, s.tool, args.join(" ")));
        let t = Instant::now();
        let ok = if s.tool == "@achievements" {
            let res = achievements::schema_file(&find::steam_dirs())
                .ok_or_else(|| "Steam's copy of the game's achievement list is not on this PC".to_string())
                .and_then(|f| achievements::write(&f, &out));
            match res {
                Ok(l) => {
                    println!("  {l}");
                    note(&mut log, &l);
                    true
                }
                Err(e) => {
                    println!("  {e}");
                    note(&mut log, &e);
                    false
                }
            }
        } else if s.tool == "@scriptcells" {
            match scriptcells::write(&data, &out, &plugins) {
                Ok(lines) => {
                    for l in lines {
                        println!("  {l}");
                        note(&mut log, &l);
                    }
                    true
                }
                Err(e) => {
                    println!("  error: {e}");
                    note(&mut log, &format!("error: {e}"));
                    false
                }
            }
        } else if s.tool == "@logic" {
            match logic::write(&data, &logic_dir, &plugins) {
                Ok(lines) => {
                    for l in lines {
                        println!("  {l}");
                        note(&mut log, &l);
                    }
                    true
                }
                Err(e) => {
                    println!("  error: {e}");
                    note(&mut log, &format!("error: {e}"));
                    false
                }
            }
        } else {
            run_tool(&here, &s.tool, &args, &mut log)
        };
        let secs = t.elapsed().as_secs_f32();
        if ok {
            let _ = std::fs::write(&marker, format!("{secs:.0} s\n"));
            ran_again = true;
            // Of which revision, for the game (`cook-versions.txt`).
            if let Err(e) = nvv_cooked::revisions::finished(&out, &s.name) {
                println!("  ({} not written: {e})", nvv_cooked::revisions::FILE);
            }
            println!("  {} done in {}", s.name, duration(secs));
            note(&mut log, &format!("done in {secs:.0} s"));
        } else if s.optional {
            println!("  {} did not work; going on without it", s.name);
            skipped_optional.push(s.name.clone());
        } else {
            println!("\nThe step {} failed after {}. Its output is in {}.", s.name, duration(secs), out.join("cook-log.txt").display());
            println!("Run Fallout3vitas-cooker again to go on from there (the steps done are kept).");
            wait_if_own_window();
            std::process::exit(1);
        }
    }
    // The logic copies are work files (`hostility` reads them too): dropped once every step is done.
    if steps.iter().all(|s| done_dir.join(&s.name).exists()) {
        let _ = std::fs::remove_dir_all(&logic_dir);
    }
    println!("\nThe cook is done in {}.", duration(total.elapsed().as_secs_f32()));
    if !skipped_optional.is_empty() {
        println!("Left out: {}", skipped_optional.join(", "));
    }
    // Straight to the Vita when it is connected (VitaShell's USB), or the card named.
    let copied = match card_to_copy(opt("--card"), args.iter().any(|a| a == "--copy"), args.iter().any(|a| a == "--no-copy")) {
        Some(card) => copy_to_card(&out, &card, profile.as_deref()),
        None => false,
    };
    if !copied {
        match &profile {
            Some(p) => println!("Copy the folder {} to the Vita as ux0:data/newf3tas/profiles/{p}/cooked", out.display()),
            None => println!("Copy the folder {} to the Vita as ux0:data/newf3tas/cooked", out.display()),
        }
        println!("(VitaShell: USB or FTP; leave out its _work folder; or run the cooker again with the Vita connected and --copy).");
    }
    wait_if_own_window();
}

/// A profile's name as given, if it is one: 1 to 24 letters, digits, `-` or `_` (it names a
/// folder on the Vita's card).
fn profile_name(n: &str) -> Option<String> {
    let ok = (1..=24).contains(&n.len()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| n.to_string())
}

/// The mods of `--mods` (comma-separated plugin names in the Data folder), in load order:
/// the master files (.esm) first, then the others, each as given; each one's masters must be
/// loaded before it.
fn mod_list(data: &Path, base: &[&str], list: &str) -> Vec<String> {
    let mut mods: Vec<String> = Vec::new();
    for m in list.split(',').map(str::trim).filter(|m| !m.is_empty()) {
        let lower = m.to_ascii_lowercase();
        if !(lower.ends_with(".esp") || lower.ends_with(".esm")) {
            fail(&format!("{m} is not a plugin (.esp or .esm)"));
        }
        if !data.join(m).is_file() {
            fail(&format!("{m} is not in {}", data.display()));
        }
        if base.iter().any(|p| p.eq_ignore_ascii_case(m)) || mods.iter().any(|p| p.eq_ignore_ascii_case(m)) {
            continue;
        }
        mods.push(m.to_string());
    }
    // Masters before plugins (the game loads them so), else as given.
    mods.sort_by_key(|m| !m.to_ascii_lowercase().ends_with(".esm"));
    let mut loaded: Vec<String> = base.iter().map(|p| p.to_ascii_lowercase()).collect();
    for m in &mods {
        let masters = plugin_masters(&data.join(m)).unwrap_or_else(|e| fail(&format!("{m}: {e}")));
        let lacking: Vec<&String> = masters.iter().filter(|x| !loaded.contains(&x.to_ascii_lowercase())).collect();
        if !lacking.is_empty() {
            fail(&format!("{m} needs {} loaded before it (add it to --mods, or it is not in this copy)", lacking.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        loaded.push(m.to_ascii_lowercase());
    }
    mods
}

/// The masters a plugin names in its header (TES4's MAST fields).
fn plugin_masters(path: &Path) -> Result<Vec<String>, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0u8; 24];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    if &head[..4] != b"TES4" {
        return Err("not a Fallout: New Vegas plugin (no TES4 header)".into());
    }
    let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    let mut body = vec![0u8; size];
    f.read_exact(&mut body).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut p = 0;
    while p + 6 <= body.len() {
        let sig = &body[p..p + 4];
        let n = u16::from_le_bytes([body[p + 4], body[p + 5]]) as usize;
        let end = (p + 6 + n).min(body.len());
        if sig == b"MAST" {
            let s = &body[p + 6..end];
            let s = s.split(|b| *b == 0).next().unwrap_or(s);
            out.push(String::from_utf8_lossy(s).into_owned());
        }
        p = end;
    }
    Ok(out)
}

/// Runs `tool` (an executable next to the cooker) with `args`, its output shown and logged.
fn run_tool(here: &Path, tool: &str, args: &[String], log: &mut Option<std::fs::File>) -> bool {
    let exe = here.join(format!("{tool}{}", std::env::consts::EXE_SUFFIX));
    if !exe.is_file() {
        println!("  {} is missing next to the cooker", exe.display());
        note(log, &format!("missing tool {}", exe.display()));
        return false;
    }
    let child = Command::new(&exe).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            println!("  {tool} did not start: {e}");
            return false;
        }
    };
    // Both streams to the screen (the last lines) and the log (all of it).
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let readers: Vec<_> = [out.map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), err.map(|e| Box::new(e) as Box<dyn std::io::Read + Send>)]
        .into_iter()
        .flatten()
        .map(|r| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                for l in std::io::BufReader::new(r).lines().map_while(Result::ok) {
                    let _ = tx.send(l);
                }
            })
        })
        .collect();
    drop(tx);
    for l in rx {
        println!("  {l}");
        note(log, &l);
    }
    for r in readers {
        let _ = r.join();
    }
    match child.wait() {
        Ok(s) if s.success() => true,
        Ok(s) => {
            note(log, &format!("{tool} ended with {s}"));
            false
        }
        Err(e) => {
            note(log, &format!("{tool}: {e}"));
            false
        }
    }
}

fn note(log: &mut Option<std::fs::File>, line: &str) {
    if let Some(f) = log.as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    wait_if_own_window();
    std::process::exit(2)
}

/// Started on its own (a double click in Explorer: its console window is its own), it waits
/// for Enter before it ends, so the window does not close before what it said is read; from
/// a terminal it ends at once (2026-12-03: on another PC it "did not open", its window gone
/// with its error).
/// The drives VitaShell shows over USB (SELECT in VitaShell, ux0: as a drive: `id.dat`,
/// `app` and `data` at its root), those holding New Vitas's folder first.
fn vita_cards() -> Vec<String> {
    let mut found: Vec<(bool, String)> = (b'C'..=b'Z')
        .map(|l| format!("{}:", l as char))
        .filter(|d| {
            let r = PathBuf::from(format!("{d}\\"));
            r.join("id.dat").is_file() && r.join("app").is_dir() && r.join("data").is_dir()
        })
        .map(|d| (!PathBuf::from(format!("{d}\\data\\newf3tas")).is_dir(), d))
        .collect();
    found.sort();
    found.into_iter().map(|(_, d)| d).collect()
}

/// A drive as `X:` (`E`, `e:`, `E:\` given).
fn drive_name(d: &str) -> Option<String> {
    let l = d.trim().trim_end_matches(['\\', '/']).trim_end_matches(':');
    (l.len() == 1 && l.chars().all(|c| c.is_ascii_alphabetic())).then(|| format!("{}:", l.to_ascii_uppercase()))
}

/// The card to copy to: `--card`'s, else the one VitaShell shows (with `--copy`, or when the
/// player says yes in the cooker's own window); none with `--no-copy`.
fn card_to_copy(given: Option<String>, copy: bool, never: bool) -> Option<String> {
    if never {
        return None;
    }
    if let Some(g) = given {
        let Some(d) = drive_name(&g) else {
            println!("--card {g}: not a drive letter (E: for one); not copied.");
            return None;
        };
        if !PathBuf::from(format!("{d}\\")).is_dir() {
            println!("--card {d}: no such drive now (VitaShell: SELECT for USB); not copied.");
            return None;
        }
        return Some(d);
    }
    let cards = vita_cards();
    match cards.as_slice() {
        [] => {
            if copy {
                println!("--copy: no Vita connected (VitaShell: SELECT, USB, ux0:); not copied.");
            }
            None
        }
        [one] if copy => Some(one.clone()),
        [one] if own_console() => {
            print!("\nA Vita is connected through VitaShell ({one}). Copy the cooked data to it now? [y/N] ");
            let _ = std::io::stdout().flush();
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes" | "s" | "si" | "sí").then(|| one.clone())
        }
        [_] => None,
        many => {
            println!("More than one Vita drive ({}): run again with --card <its letter> to copy.", many.join(", "));
            None
        }
    }
}

/// Copies the cooked folder to the card with robocopy: the files that changed, without the
/// work folder, the loose models, clips and parts the packs hold, nor backups and logs.
fn copy_to_card(out: &Path, card: &str, profile: Option<&str>) -> bool {
    let dest = match profile {
        Some(p) => format!("{card}\\data\\newf3tas\\profiles\\{p}\\cooked"),
        None => format!("{card}\\data\\newf3tas\\cooked"),
    };
    println!("\nCopying to the Vita: {dest} (only what changed; the first time takes a while) ...");
    let actors = out.join("actors");
    let status = Command::new("robocopy")
        .arg(out)
        .arg(&dest)
        .args(["/E", "/MT:8", "/R:2", "/W:2", "/NFL", "/NDL", "/NJH", "/NP", "/XD"])
        .arg(out.join("_work"))
        .arg(actors.join("models"))
        .arg(actors.join("anims"))
        .arg(actors.join("parts"))
        .args(["/XF", "*.bak*", "*.zip", "cook-log.txt"])
        .status();
    match status.map(|s| s.code().unwrap_or(16)) {
        // robocopy: 0 to 7 are success (what it copied, skipped or found extra).
        Ok(code) if code < 8 => {
            println!("Copied to the Vita ({dest}).");
            true
        }
        Ok(code) => {
            println!("The copy to the Vita failed (robocopy {code}): is the card still connected and has it room?");
            false
        }
        Err(e) => {
            println!("robocopy did not run ({e}); copy the folder by hand.");
            false
        }
    }
}

fn wait_if_own_window() {
    if own_console() {
        println!("\nPress Enter to close this window.");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

/// Whether this program is the only one on its console (Windows' `GetConsoleProcessList`:
/// a console opened for it alone counts one process; a terminal's counts its shell too).
#[cfg(windows)]
fn own_console() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut ids = [0u32; 4];
    // SAFETY: the list has room for `count` process ids, as the function asks.
    let n = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
    n == 1
}

#[cfg(not(windows))]
fn own_console() -> bool {
    false
}

fn duration(secs: f32) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, s / 60 % 60)
    } else if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}

/// What the cook was made from: the cooker's version, the copy, the plugins and their sizes.
fn manifest_text(data: &Path, plugins: &[&str], page: fnv_util::text::CodePage) -> String {
    let mut t = format!("data {}\nplugins {}\ntext {}\n", data.display(), plugins.join(" "), page.number());
    for p in plugins {
        let size = std::fs::metadata(data.join(p)).map(|m| m.len()).unwrap_or(0);
        t += &format!("plugin {p} {size}\n");
    }
    t += &format!("cooker {}\n", env!("CARGO_PKG_VERSION"));
    t
}

/// The lines naming the copy and its plugins (not the cooker's version).
fn first_lines(t: &str) -> String {
    t.lines().filter(|l| l.starts_with("data ") || l.starts_with("plugin") || l.starts_with("text ")).collect::<Vec<_>>().join("\n")
}

/// The code page of the plugins' text: `--code-page`, else `NVF_CODE_PAGE`, else guessed
/// from their names and lines (NVForever's `fnv_esm::text_guess`: Cyrillic in 1251, GBK
/// Chinese in 936), else Windows-1252 (English, and the Western European languages).
fn code_page(given: Option<String>, data: &Path, plugins: &[&str]) -> fnv_util::text::CodePage {
    use fnv_util::text::CodePage;
    if let Some(n) = given {
        let page = CodePage::from_name(&n).unwrap_or_else(|| fail(&format!("--code-page {n}: not one of 1252, 1251, 1250 or 936 (gbk)")));
        println!("Text: {page} (--code-page)");
        return page;
    }
    match fnv_util::text::configured(None) {
        Ok(Some(page)) => {
            println!("Text: {page} ({})", fnv_util::text::ENV);
            return page;
        }
        Ok(None) => {}
        Err(e) => fail(&e),
    }
    let opened: Vec<fnv_esm::Plugin> = plugins.iter().filter_map(|p| fnv_esm::Plugin::open(data.join(p)).ok()).collect();
    let guess = fnv_esm::text_guess::guess(&opened);
    match guess.code_page {
        Some(page) => {
            println!("Text: {page} (read from {})", guess.supporting_plugins().join(", "));
            page
        }
        None => {
            println!("Text: {} (--code-page names another)", CodePage::Windows1252);
            CodePage::Windows1252
        }
    }
}

/// The Data folder of a game folder (or the Data folder itself).
fn data_dir(p: &Path) -> Option<PathBuf> {
    [p.to_path_buf(), p.join("Data")].into_iter().find(|d| d.join("FalloutNV.esm").is_file())
}

/// Free room on the drive holding `p`, from Windows' `fsutil` (None elsewhere or if it is
/// not told).
fn free_bytes(p: &Path) -> Option<u64> {
    if !cfg!(windows) {
        return None;
    }
    let full = std::fs::canonicalize(p).ok()?;
    let s = full.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let drive = s.get(..2)?;
    let out = Command::new("fsutil").args(["volume", "diskfree", drive]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // The first number on the "free bytes" line (the wording follows Windows' language; the
    // first line is the free bytes available to the caller).
    let line = text.lines().next()?;
    let digits: String = line.split(':').nth(1)?.split('(').next()?.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_letters() {
        assert_eq!(drive_name("e"), Some("E:".to_string()));
        assert_eq!(drive_name("E:\\"), Some("E:".to_string()));
        assert_eq!(drive_name("f:/"), Some("F:".to_string()));
        assert_eq!(drive_name("EE:"), None);
        assert_eq!(drive_name("1:"), None);
        assert_eq!(card_to_copy(Some("E:".into()), false, true), None);
    }

    /// Dead Money names FalloutNV.esm as its master (run where the game is installed).
    #[test]
    fn reads_a_plugins_masters() {
        let Some(game) = std::env::var_os("NVV_TEST_DATA").map(PathBuf::from) else { return };
        let dm = game.join("DeadMoney.esm");
        if !dm.is_file() {
            return;
        }
        assert_eq!(plugin_masters(&dm).unwrap(), vec!["FalloutNV.esm".to_string()]);
        assert!(profile_name("My_Mods-1").is_some() && profile_name("").is_none() && profile_name("a b").is_none());
    }
}
